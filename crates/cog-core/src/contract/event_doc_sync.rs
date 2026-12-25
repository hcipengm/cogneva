//! Document-sync facts: a projection, a writeback proposal, a writeback commit,
//! or a conflict between the private document repository and the cluster wiki.
//!
//! The document body itself lives in the private repository (the source of
//! truth) and in the content-addressed wiki object store. This fact carries
//! only the stable path, revisions, content hashes, and object reference, so
//! the event stream records what happened without storing a second copy of the
//! document.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};

/// 写回提案被拒绝时的读数名与原因闭集。
pub const DOC_WRITEBACK_REJECTED_TOTAL: &str = "cogneva_doc_writeback_rejected_total";
pub const LABEL_REASON: &str = "reason";
pub const REJECTION_REASONS: [&str; 5] = ["identity", "permission", "blank", "path", "sealed"];

static REJECTIONS: [AtomicU64; 5] = [
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
];

/// 记一次被拒绝的写回提案：原因取闭集里的一个词。
pub fn record_rejection(reason: &str) {
    if let Some(index) = REJECTION_REASONS.iter().position(|word| *word == reason) {
        REJECTIONS[index].fetch_add(1, Ordering::Relaxed);
    }
}

/// 写回拒绝读数：每条原因都发，零也发。
pub fn rejection_readings() -> Vec<crate::observability::RawMetric> {
    REJECTION_REASONS
        .iter()
        .enumerate()
        .map(|(index, reason)| {
            crate::observability::RawMetric::new(
                DOC_WRITEBACK_REJECTED_TOTAL,
                REJECTIONS[index].load(Ordering::Relaxed) as f64,
            )
            .with_label(LABEL_REASON, *reason)
        })
        .collect()
}

/// Closed set of `DocSyncFact::action` values.
pub const DOC_SYNC_ACTIONS: [&str; 4] = [
    "projected",
    "writeback_proposed",
    "writeback_committed",
    "conflict",
];

/// Closed set of conflict failure reasons.
pub const DOC_SYNC_CONFLICT_REASONS: [&str; 3] =
    ["base_moved", "sha_mismatch", "unverified_bundle"];

/// The host writeback runner updates this file in the runtime process on each
/// pass. Callers reading it get the runner's age; a missing/unreadable file is
/// `None`, never 0.
pub const DESIGN_DOC_WRITEBACK_HEARTBEAT_ENV: &str = "COGNEVA_DESIGN_DOC_WRITEBACK_HEARTBEAT";
pub const DESIGN_DOC_WRITEBACK_HEARTBEAT_DEFAULT: &str =
    "/tmp/cogneva-design-doc-writeback.heartbeat";

pub fn design_doc_writeback_heartbeat_age_seconds(
    now: chrono::DateTime<chrono::Utc>,
) -> Option<i64> {
    let path = std::env::var(DESIGN_DOC_WRITEBACK_HEARTBEAT_ENV)
        .ok()
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| DESIGN_DOC_WRITEBACK_HEARTBEAT_DEFAULT.to_string());
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let at = chrono::DateTime::<chrono::Utc>::from(modified);
    Some((now - at).num_seconds().max(0))
}

/// Where the host writeback runner records its last failed pass. Written by
/// `cogneva wiki record-writeback-failure`, read by the gateway scrape.
pub const DESIGN_DOC_WRITEBACK_FAILURE_ENV: &str = "COGNEVA_DESIGN_DOC_WRITEBACK_FAILURE";
pub const DESIGN_DOC_WRITEBACK_FAILURE_DEFAULT: &str = "/tmp/cogneva-design-doc-writeback.failure";

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct DesignDocWritebackFailure {
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub at: String,
    #[serde(default)]
    pub reason: String,
}

pub fn design_doc_writeback_failure_path() -> String {
    std::env::var(DESIGN_DOC_WRITEBACK_FAILURE_ENV)
        .ok()
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| DESIGN_DOC_WRITEBACK_FAILURE_DEFAULT.to_string())
}

/// Last failed host writeback pass, or `None` when no failure was ever recorded.
pub fn read_design_doc_writeback_failure() -> Option<DesignDocWritebackFailure> {
    let text = std::fs::read_to_string(design_doc_writeback_failure_path()).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn design_doc_writeback_failure_age_seconds(
    failure: &DesignDocWritebackFailure,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<i64> {
    let at = chrono::DateTime::parse_from_rfc3339(&failure.at).ok()?;
    Some((now - at.with_timezone(&chrono::Utc)).num_seconds().max(0))
}

/// Prometheus readings for the last failed host writeback pass. Emits only
/// when a failure record exists: absence means no failure was recorded, not a
/// measured zero.
pub fn writeback_failure_readings(
    failure: Option<&DesignDocWritebackFailure>,
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<crate::observability::RawMetric> {
    let Some(failure) = failure else {
        return Vec::new();
    };
    let mut readings = vec![crate::observability::RawMetric::new(
        "cogneva_design_doc_writeback_failures_total",
        failure.count as f64,
    )];
    if let Some(age) = design_doc_writeback_failure_age_seconds(failure, now) {
        readings.push(crate::observability::RawMetric::new(
            "cogneva_design_doc_writeback_last_failure_age_seconds",
            age as f64,
        ));
    }
    readings
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocSyncFact {
    /// One of [`DOC_SYNC_ACTIONS`].
    pub action: String,
    /// Stable repository-relative path (same spelling as `Task.design_docs.doc_path`).
    pub doc_path: String,
    /// Revision projected or committed by a private repository writeback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_rev: Option<String>,
    /// Sha256 of the document bytes at `source_rev`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Baseline revision of a writeback proposal or conflict (CAS).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_rev: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_sha256: Option<String>,
    /// Content hash of the proposed bytes/patch; the bytes live in the wiki
    /// object store under `object_ref`, never in the event payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_ref: Option<String>,
    /// Commit created in the private repository by a committed writeback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Where the projection is written in the cluster wiki.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wiki_path: Option<String>,
    /// Why a projection failed or a conflict was raised; closed set when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Task that triggered this fact, carried on the envelope's `task_id` column.
    /// Not serialized: envelope columns do not repeat inside the payload.
    #[serde(skip, default)]
    pub task_id: Option<String>,
    /// Actor that triggered this fact, carried on the envelope's `agent_id`
    /// column. Not serialized for the same reason.
    #[serde(skip, default)]
    pub agent_id: Option<String>,
}

impl DocSyncFact {
    pub fn is_known_action(&self) -> bool {
        DOC_SYNC_ACTIONS.contains(&self.action.as_str())
    }
}

/// Derived state of one task's design-document reference against the
/// document-sync projection. It is computed when read and never persisted as a
/// mutable copy beside the reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesignDocStatusView {
    /// Closed set: `verified`, `stale`, `unprojected`, `conflict`.
    pub state: String,
    /// Wiki path of the current projection, when one exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wiki_path: Option<String>,
    /// Why the reference cannot satisfy the precondition; absent when verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl DesignDocStatusView {
    pub fn is_verified(&self) -> bool {
        self.state == "verified"
    }
}

/// One projected revision in the audit history of a document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocRevisionView {
    pub doc_path: String,
    pub source_rev: String,
    pub sha256: String,
    pub wiki_path: String,
    pub projected_at: String,
    pub first_event_id: String,
}

/// One pending writeback proposal read from the derived state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocWritebackView {
    pub doc_path: String,
    pub base_rev: String,
    pub base_sha256: String,
    pub proposed_sha256: String,
    pub object_ref: String,
    pub author: String,
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

/// The oldest pending writeback's wait in whole seconds, or `None` when
/// nothing is pending or no timestamp could be read (the two are not zero).
pub fn oldest_writeback_wait_seconds(
    pending: &[DocWritebackView],
    now: chrono::DateTime<chrono::Utc>,
) -> Option<i64> {
    pending
        .iter()
        .filter_map(|view| chrono::DateTime::parse_from_rfc3339(&view.at).ok())
        .map(|at| (now - at.with_timezone(&chrono::Utc)).num_seconds().max(0))
        .max()
}

/// Prometheus readings for the design-document writeback wait lifecycle.
///
/// Pending count is a measured zero when nothing waits; oldest wait and
/// heartbeat age are emitted only when they could be measured, so an absent
/// series means "could not measure", never a fabricated zero.
pub fn writeback_wait_readings(
    pending: &[DocWritebackView],
    now: chrono::DateTime<chrono::Utc>,
    heartbeat_age_seconds: Option<i64>,
) -> Vec<crate::observability::RawMetric> {
    let mut readings = vec![crate::observability::RawMetric::new(
        "cogneva_design_doc_pending_writebacks",
        pending.len() as f64,
    )];
    if let Some(seconds) = oldest_writeback_wait_seconds(pending, now) {
        readings.push(crate::observability::RawMetric::new(
            "cogneva_design_doc_oldest_writeback_wait_seconds",
            seconds as f64,
        ));
    }
    if let Some(age) = heartbeat_age_seconds {
        readings.push(crate::observability::RawMetric::new(
            "cogneva_design_doc_writeback_heartbeat_age_seconds",
            age as f64,
        ));
    }
    readings
}

/// Result of re-folding the doc-sync state from the event stream.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocSyncRebuildReport {
    pub projections: usize,
    pub revisions: usize,
    pub writebacks: usize,
    pub conflicts: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_event_id: Option<String>,
}

/// Read face for design-document reference status, published by the storage
/// layer so task doors and task cards do not each rebuild the fold.
#[async_trait::async_trait]
pub trait DesignDocStatusReader: Send + Sync {
    async fn design_doc_status(
        &self,
        reference: &crate::DesignDocRef,
    ) -> crate::SFResult<DesignDocStatusView>;

    /// Batch read face used by task lists and gates: one fold per request
    /// instead of one full stream scan per document reference.
    async fn design_doc_statuses(
        &self,
        references: &[crate::DesignDocRef],
    ) -> crate::SFResult<Vec<DesignDocStatusView>>;

    /// Every projected revision in event order, for audit reads of old revs.
    async fn design_doc_revisions(&self) -> crate::SFResult<Vec<DocRevisionView>>;

    /// Re-fold the derived doc-sync state from the event stream and report its counts.
    async fn rebuild_projections(&self) -> crate::SFResult<DocSyncRebuildReport>;

    /// Pending writeback proposals that have not reached committed or conflict.
    async fn pending_writebacks(&self) -> crate::SFResult<Vec<DocWritebackView>>;
}

/// Production entry for the bidirectional synchronization protocol. The
/// private repository transport stays behind the implementation; callers pass
/// only stable paths, revisions, hashes, and the proposed bytes.
#[async_trait::async_trait]
pub trait DocSyncService: Send + Sync {
    async fn project_snapshot(
        &self,
        agent_id: Option<&str>,
        task_id: Option<&str>,
    ) -> crate::SFResult<Vec<DocSyncFact>>;

    #[allow(clippy::too_many_arguments)]
    async fn submit_design_writeback(
        &self,
        doc_path: &str,
        content: &str,
        base_rev: &str,
        base_sha256: &str,
        object_ref: &str,
        agent_id: Option<&str>,
        task_id: Option<&str>,
    ) -> crate::SFResult<Vec<DocSyncFact>>;

    #[allow(clippy::too_many_arguments)]
    async fn submit_principle_writeback(
        &self,
        doc_path: &str,
        sealed_envelope: &[u8],
        base_rev: &str,
        base_sha256: &str,
        object_ref: &str,
        agent_id: Option<&str>,
        task_id: Option<&str>,
    ) -> crate::SFResult<Vec<DocSyncFact>>;
}

#[cfg(test)]
mod wait_reading_tests {
    use super::*;

    fn view(at: &str) -> DocWritebackView {
        DocWritebackView {
            doc_path: "specs/x.md".into(),
            base_rev: "a".into(),
            base_sha256: "b".into(),
            proposed_sha256: "c".into(),
            object_ref: "d".into(),
            author: "agent:1".into(),
            at: at.into(),
            task_id: Some("t1".into()),
        }
    }

    #[test]
    fn failure_readings_are_absent_without_a_record_and_keep_count_without_a_time() {
        let now = "2026-12-24T00:10:00Z".parse().unwrap();
        assert!(writeback_failure_readings(None, now).is_empty());
        let failure = DesignDocWritebackFailure {
            count: 3,
            at: "2026-12-24T00:00:00Z".into(),
            reason: "kubectl exec failed".into(),
        };
        let readings = writeback_failure_readings(Some(&failure), now);
        let value = |name: &str| {
            readings
                .iter()
                .find(|metric| metric.name == name)
                .map(|metric| metric.value)
        };
        assert_eq!(
            value("cogneva_design_doc_writeback_failures_total"),
            Some(3.0)
        );
        assert_eq!(
            value("cogneva_design_doc_writeback_last_failure_age_seconds"),
            Some(600.0)
        );

        let unreadable_time = DesignDocWritebackFailure {
            at: "not-a-time".into(),
            ..failure
        };
        let readings = writeback_failure_readings(Some(&unreadable_time), now);
        assert_eq!(
            readings
                .iter()
                .find(|metric| metric.name == "cogneva_design_doc_writeback_failures_total")
                .map(|metric| metric.value),
            Some(3.0)
        );
        assert!(
            readings.iter().all(
                |metric| metric.name != "cogneva_design_doc_writeback_last_failure_age_seconds"
            ),
            "an unreadable timestamp must not be turned into zero age"
        );
    }

    #[test]
    fn writeback_readings_separate_measured_zero_from_unread() {
        let pending = vec![view("2026-12-24T00:00:00Z")];
        let now = "2026-12-24T00:10:00Z".parse().unwrap();
        let measured = writeback_wait_readings(&pending, now, Some(5));
        let value = |name: &str| {
            measured
                .iter()
                .find(|metric| metric.name == name)
                .map(|metric| metric.value)
        };
        assert_eq!(value("cogneva_design_doc_pending_writebacks"), Some(1.0));
        assert_eq!(
            value("cogneva_design_doc_oldest_writeback_wait_seconds"),
            Some(600.0)
        );
        assert_eq!(
            value("cogneva_design_doc_writeback_heartbeat_age_seconds"),
            Some(5.0)
        );

        let empty = writeback_wait_readings(&[], now, None);
        let value = |name: &str| {
            empty
                .iter()
                .find(|metric| metric.name == name)
                .map(|metric| metric.value)
        };
        assert_eq!(value("cogneva_design_doc_pending_writebacks"), Some(0.0));
        assert_eq!(
            value("cogneva_design_doc_oldest_writeback_wait_seconds"),
            None
        );
        assert_eq!(
            value("cogneva_design_doc_writeback_heartbeat_age_seconds"),
            None
        );
    }

    #[test]
    fn the_oldest_pending_writeback_is_measured_and_nothing_reads_as_none() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-22T12:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert_eq!(oldest_writeback_wait_seconds(&[], now), None);
        let pending = vec![
            view("2026-12-22T11:50:00Z"),
            view("2026-12-22T11:55:00Z"),
            view("not-a-time"),
        ];
        assert_eq!(oldest_writeback_wait_seconds(&pending, now), Some(600));
        assert_eq!(
            oldest_writeback_wait_seconds(&[view("not-a-time")], now),
            None
        );
    }
}
