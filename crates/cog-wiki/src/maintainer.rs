//! Wiki 维护器诊断作为到达事实进入意图流。
//!
//! 维护器产出五类诊断；每一条都是一次外部发现，先写成 `intent_received`，
//! 由下游分诊定为 `talk` 或 `task`。适配器本身只翻译与写到达，不建任务。

use std::sync::Arc;

use cog_core::{EventStore, IntentRow};

/// 维护器能产出的五类诊断。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WikiDiagnosticKind {
    OutdatedPage,
    ContradictionReport,
    DataGap,
    MissingCrossRef,
    LintReport,
}

impl WikiDiagnosticKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OutdatedPage => "OutdatedPage",
            Self::ContradictionReport => "ContradictionReport",
            Self::DataGap => "DataGap",
            Self::MissingCrossRef => "MissingCrossRef",
            Self::LintReport => "LintReport",
        }
    }
}

/// 一条维护器诊断：类别、涉及的页面与具体说明。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WikiDiagnostic {
    pub kind: WikiDiagnosticKind,
    pub page: String,
    pub detail: String,
}

impl WikiDiagnostic {
    /// 写进到达事实的原话：类别放最前，保持原文可读。
    pub fn text(&self) -> String {
        format!(
            "[{}] page {}: {}",
            self.kind.as_str(),
            self.page,
            self.detail
        )
    }
}

/// 把一条诊断写成 `intent_received`。返回事件 id；事件流未接线时返回 `None`。
///
/// 只写到达；`talk`/`task` 由同一分诊路决定，适配器不直接派活。
pub async fn report_diagnostic(
    events: Option<&Arc<dyn EventStore>>,
    diagnostic: &WikiDiagnostic,
) -> Option<String> {
    let events = events?;
    let event_id = events.next_event_id();
    let row = IntentRow::new(
        "wiki-maintainer",
        "wiki-maintainer",
        "",
        diagnostic.text(),
        None,
    );
    events
        .append(cog_core::intent_received_event(&row, &event_id))
        .await
        .ok()?;
    Some(event_id)
}

/// A contradiction found between a new source and an existing page.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ContradictionReport {
    pub existing_page_id: String,
    pub existing_claim: String,
    pub new_source_path: String,
    pub new_claim: String,
    pub severity: ContradictionSeverity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContradictionSeverity {
    Low,
    Medium,
    High,
    Critical,
}

/// A page whose content may be outdated.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OutdatedPage {
    pub page_id: String,
    pub last_updated: chrono::DateTime<chrono::Utc>,
    pub reason: String,
}

/// A missing cross-reference between two pages.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MissingCrossRef {
    pub from_page: String,
    pub to_page: String,
    pub suggested_link_text: String,
}

/// A detected gap in wiki coverage.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DataGap {
    pub topic: String,
    pub missing_entity: String,
    pub suggestion: String,
}

/// The health report a lint sweep produces from the wiki pages it already has.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LintReport {
    pub checked_at: chrono::DateTime<chrono::Utc>,
    pub orphan_pages: Vec<String>,
    pub outdated_pages: Vec<OutdatedPage>,
    pub missing_cross_references: Vec<MissingCrossRef>,
    pub data_gaps: Vec<DataGap>,
}

/// Turn a lint report into one diagnostic per finding, each a separate arrival
/// candidate with its own category.
pub fn diagnostics_from_lint_report(report: &LintReport) -> Vec<WikiDiagnostic> {
    let mut out = Vec::new();
    for page in &report.outdated_pages {
        out.push(WikiDiagnostic {
            kind: WikiDiagnosticKind::OutdatedPage,
            page: page.page_id.clone(),
            detail: format!(
                "last_updated={} : {}",
                page.last_updated.to_rfc3339(),
                page.reason
            ),
        });
    }
    for cross in &report.missing_cross_references {
        out.push(WikiDiagnostic {
            kind: WikiDiagnosticKind::MissingCrossRef,
            page: cross.from_page.clone(),
            detail: format!(
                "missing link to {}: {}",
                cross.to_page, cross.suggested_link_text
            ),
        });
    }
    for gap in &report.data_gaps {
        out.push(WikiDiagnostic {
            kind: WikiDiagnosticKind::DataGap,
            page: gap.topic.clone(),
            detail: format!("missing {}: {}", gap.missing_entity, gap.suggestion),
        });
    }
    for orphan in &report.orphan_pages {
        out.push(WikiDiagnostic {
            kind: WikiDiagnosticKind::LintReport,
            page: orphan.clone(),
            detail: "page has no inbound links".to_string(),
        });
    }
    out
}

/// Write every diagnostic a lint sweep produced as an arrival fact.
pub async fn report_lint_report(
    events: Option<&Arc<dyn EventStore>>,
    report: &LintReport,
) -> Vec<String> {
    let mut ids = Vec::new();
    for diagnostic in diagnostics_from_lint_report(report) {
        if let Some(id) = report_diagnostic(events, &diagnostic).await {
            ids.push(id);
        }
    }
    ids
}

/// Write a detected contradiction as an arrival fact.
pub async fn report_contradiction(
    events: Option<&Arc<dyn EventStore>>,
    report: &ContradictionReport,
) -> Option<String> {
    let diagnostic = WikiDiagnostic {
        kind: WikiDiagnosticKind::ContradictionReport,
        page: report.existing_page_id.clone(),
        detail: format!(
            "new source {} says {:?} against existing claim {:?} ({:?})",
            report.new_source_path, report.new_claim, report.existing_claim, report.severity
        ),
    };
    report_diagnostic(events, &diagnostic).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Rec(Mutex<Vec<cog_core::FactEvent>>);

    #[async_trait::async_trait]
    impl EventStore for Rec {
        fn writer(&self) -> &str {
            "test"
        }
        fn next_event_id(&self) -> String {
            format!("01WIKIM{:020}", self.0.lock().unwrap().len())
        }
        async fn append(&self, event: cog_core::FactEvent) -> cog_core::SFResult<()> {
            self.0.lock().unwrap().push(event);
            Ok(())
        }
    }

    fn sample_lint_report() -> LintReport {
        LintReport {
            checked_at: chrono::Utc::now(),
            orphan_pages: vec!["entities/orphan".into()],
            outdated_pages: vec![OutdatedPage {
                page_id: "entities/alpha".into(),
                last_updated: chrono::Utc::now(),
                reason: "older than the checked window".into(),
            }],
            missing_cross_references: vec![MissingCrossRef {
                from_page: "entities/alpha".into(),
                to_page: "entities/beta".into(),
                suggested_link_text: "beta".into(),
            }],
            data_gaps: vec![DataGap {
                topic: "entities/gamma".into(),
                missing_entity: "owner".into(),
                suggestion: "add the owner field".into(),
            }],
        }
    }

    #[tokio::test]
    async fn a_lint_sweep_files_one_arrival_for_each_diagnostic_category() {
        let rec = Arc::new(Rec(Mutex::new(Vec::new())));
        let sink: Arc<dyn EventStore> = rec.clone();
        let ids = report_lint_report(Some(&sink), &sample_lint_report()).await;
        assert_eq!(ids.len(), 4);
        let rows = rec.0.lock().unwrap();
        let mut kinds = Vec::new();
        for row in rows.iter() {
            if let cog_core::EventPayload::IntentRecorded(recorded) = &row.payload {
                assert_eq!(recorded.source, "wiki-maintainer");
                for kind in ["OutdatedPage", "MissingCrossRef", "DataGap", "LintReport"] {
                    if recorded.text.contains(kind) {
                        kinds.push(kind.to_string());
                    }
                }
            }
        }
        kinds.sort();
        assert_eq!(
            kinds,
            vec![
                "DataGap".to_string(),
                "LintReport".to_string(),
                "MissingCrossRef".to_string(),
                "OutdatedPage".to_string()
            ]
        );
    }

    #[tokio::test]
    async fn a_maintainer_diagnostic_is_an_arrival_with_its_category() {
        let rec = Arc::new(Rec(Mutex::new(Vec::new())));
        let sink: Arc<dyn EventStore> = rec.clone();
        let diagnostic = WikiDiagnostic {
            kind: WikiDiagnosticKind::OutdatedPage,
            page: "entities/alpha".into(),
            detail: "last checked 45 days ago".into(),
        };
        let id = report_diagnostic(Some(&sink), &diagnostic)
            .await
            .expect("arrival lands");
        let rows = rec.0.lock().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].event_id.as_deref(), Some(id.as_str()));
        match &rows[0].payload {
            cog_core::EventPayload::IntentRecorded(row) => {
                assert_eq!(row.source, "wiki-maintainer");
                assert!(cog_core::is_registered_intent_source(&row.source));
                assert!(row.text.contains("OutdatedPage"));
                assert!(row.text.contains("entities/alpha"));
            }
            other => panic!("{}", other.kind()),
        }
    }
}
