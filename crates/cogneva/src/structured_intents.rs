//! Deterministic structured entries for the ledger's own producers.
//!
//! Document declarations and debt rows are already decided work: no model call
//! is spent classifying them. They still enter through the same arrival and
//! triage facts as every other source, with an external identity so a replay
//! does not file the same entry twice.

use std::sync::Arc;

use cog_core::{EventStore, IntentRow, OrchestratorControl, SFResult, Task};

pub const DOC_DECLARATION_SOURCE: &str = cog_core::SOURCE_DOC_DECLARATION;
pub const DEBT_SOURCE: &str = cog_core::SOURCE_DEBT;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuredOutcome {
    pub arrival_id: Option<String>,
    pub task_ids: Vec<String>,
    /// The external identity already had an arrival; nothing new was filed.
    pub duplicate: bool,
}

/// File one deterministic structured task through the single arrival and
/// triage path. The arrival's idempotency key is `source:external_id`; an
/// existing arrival returns `duplicate = true` without appending or submitting
/// a second copy.
#[allow(clippy::too_many_arguments)]
pub async fn file_structured_entry(
    events: Option<&Arc<dyn EventStore>>,
    orchestrator: &dyn OrchestratorControl,
    source: &str,
    actor: &str,
    external_id: &str,
    text: &str,
    task: Task,
    reason: &str,
) -> SFResult<StructuredOutcome> {
    if !cog_core::is_registered_intent_source(source) {
        return Err(cog_core::SFError::Validation(format!(
            "structured entry source {source:?} is not registered"
        )));
    }
    if external_id.trim().is_empty() {
        return Err(cog_core::SFError::Validation(
            "structured entry needs a non-empty external identity".into(),
        ));
    }
    if text.trim().is_empty() {
        return Err(cog_core::SFError::Validation(
            "structured entry needs non-empty text".into(),
        ));
    }
    let key = format!("{source}:{}", external_id.trim());
    let mut arrival_id = None;
    if let Some(events) = events {
        if let Some(existing) = events.event_id_for_idempotency(&key).await? {
            return Ok(StructuredOutcome {
                arrival_id: Some(existing),
                task_ids: Vec::new(),
                duplicate: true,
            });
        }
        let event_id = events.next_event_id();
        let mut row = IntentRow::new(source, actor, "", text.to_string(), None);
        row.idempotency_key = Some(key);
        row.event_id = event_id.clone();
        events
            .append(cog_core::intent_received_event(&row, &event_id))
            .await?;
        arrival_id = Some(event_id);
    }
    let task_ids = cog_core::submit_triaged_task(
        events,
        orchestrator,
        arrival_id.as_deref(),
        text,
        task,
        actor,
        reason,
    )
    .await?;
    Ok(StructuredOutcome {
        arrival_id,
        task_ids,
        duplicate: false,
    })
}

/// File one deterministic structured task directly into a task backend when
/// only the event stream and state backend are available (the host CLI path).
#[allow(clippy::too_many_arguments)]
pub async fn file_structured_entry_to_backend(
    events: &Arc<dyn EventStore>,
    backend: &dyn cog_core::StateBackend,
    workspace: &str,
    source: &str,
    actor: &str,
    external_id: &str,
    text: &str,
    mut task: Task,
    reason: &str,
) -> SFResult<StructuredOutcome> {
    if !cog_core::is_registered_intent_source(source) {
        return Err(cog_core::SFError::Validation(format!(
            "structured entry source {source:?} is not registered"
        )));
    }
    if external_id.trim().is_empty() {
        return Err(cog_core::SFError::Validation(
            "structured entry needs a non-empty external identity".into(),
        ));
    }
    if text.trim().is_empty() {
        return Err(cog_core::SFError::Validation(
            "structured entry needs non-empty text".into(),
        ));
    }
    let key = format!("{source}:{}", external_id.trim());
    if let Some(existing) = events.event_id_for_idempotency(&key).await? {
        return Ok(StructuredOutcome {
            arrival_id: Some(existing),
            task_ids: Vec::new(),
            duplicate: true,
        });
    }
    let event_id = events.next_event_id();
    let mut row = IntentRow::new(source, actor, "", text.to_string(), None);
    row.idempotency_key = Some(key);
    row.event_id = event_id.clone();
    events
        .append(cog_core::intent_received_event(&row, &event_id))
        .await?;
    let prepared = cog_core::prepare_triage_with_delivers(
        Some(events),
        Some(&event_id),
        &task.id,
        actor,
        reason,
        task.deliverable().as_str(),
    );
    if let Some((triage_id, _)) = prepared.as_ref() {
        task.input["intent_id"] = serde_json::json!(triage_id);
    }
    backend.dag_set_task(workspace, &task.id, &task).await?;
    cog_core::commit_prepared_triage(Some(events), prepared.map(|(_, event)| event)).await;
    Ok(StructuredOutcome {
        arrival_id: Some(event_id),
        task_ids: vec![task.id],
        duplicate: false,
    })
}

/// File a newly read declaration row as a deterministic task.
#[allow(clippy::too_many_arguments)]
pub async fn file_doc_declaration(
    events: Option<&Arc<dyn EventStore>>,
    orchestrator: &dyn OrchestratorControl,
    external_id: &str,
    text: &str,
    task: Task,
) -> SFResult<StructuredOutcome> {
    file_structured_entry(
        events,
        orchestrator,
        DOC_DECLARATION_SOURCE,
        "ledger-declare",
        external_id,
        text,
        task,
        "document declaration triaged as a task",
    )
    .await
}

/// File a newly read debt row as a deterministic task.
#[allow(clippy::too_many_arguments)]
pub async fn file_debt_row(
    events: Option<&Arc<dyn EventStore>>,
    orchestrator: &dyn OrchestratorControl,
    external_id: &str,
    text: &str,
    task: Task,
) -> SFResult<StructuredOutcome> {
    file_structured_entry(
        events,
        orchestrator,
        DEBT_SOURCE,
        "debt-loop",
        external_id,
        text,
        task,
        "debt row triaged as a task",
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::{StateBackend as _, TaskType};
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Rec {
        rows: Mutex<Vec<cog_core::FactEvent>>,
        keys: Mutex<HashMap<String, String>>,
    }

    #[async_trait::async_trait]
    impl EventStore for Rec {
        fn writer(&self) -> &str {
            "test"
        }
        fn next_event_id(&self) -> String {
            format!("01STRUCT{:018}", self.rows.lock().unwrap().len())
        }
        async fn append(&self, event: cog_core::FactEvent) -> SFResult<()> {
            self.rows.lock().unwrap().push(event);
            Ok(())
        }
        async fn event_id_for_idempotency(&self, key: &str) -> SFResult<Option<String>> {
            Ok(self.keys.lock().unwrap().get(key).cloned())
        }
    }

    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn a_declaration_files_one_arrival_and_one_task_triage() {
        let events = Arc::new(Rec::default());
        let sink: Arc<dyn EventStore> = events.clone();
        let graph = cog_test_support::TaskGraphStub::empty();
        let task = Task::new(
            "decl-1",
            TaskType::Custom("declaration".into()),
            serde_json::json!({"goal": "declare"}),
        );
        let outcome = file_doc_declaration(
            Some(&sink),
            &graph,
            "specs/decl.tsv:2",
            "declare row 2",
            task,
        )
        .await
        .expect("declaration files");
        assert!(!outcome.duplicate);
        assert_eq!(outcome.task_ids, vec!["decl-1".to_string()]);
        let rows = events.rows.lock().unwrap();
        assert_eq!(rows.len(), 2, "arrival then triage");
        match &rows[0].payload {
            cog_core::EventPayload::IntentRecorded(row) => {
                assert_eq!(row.source, DOC_DECLARATION_SOURCE);
                assert_eq!(row.text, "declare row 2");
                assert_eq!(
                    row.idempotency_key.as_deref(),
                    Some("doc-declaration:specs/decl.tsv:2")
                );
            }
            other => panic!("{}", other.kind()),
        }
        match &rows[1].payload {
            cog_core::EventPayload::IntentTriaged(fact) => {
                assert_eq!(fact.decision, "task");
                assert_eq!(fact.task_id, "decl-1");
                assert_eq!(fact.causation.as_deref(), outcome.arrival_id.as_deref());
            }
            other => panic!("{}", other.kind()),
        }
    }

    #[tokio::test]
    async fn a_structured_entry_writes_the_task_with_its_triage_causation() {
        let events = Arc::new(Rec::default());
        let sink: Arc<dyn EventStore> = events.clone();
        let backend = cog_test_support::MemoryStateBackend::new();
        let task = Task::new(
            "decl-2",
            TaskType::Custom("declaration".into()),
            serde_json::json!({"goal": "declare row 3"}),
        );
        let outcome = file_structured_entry_to_backend(
            &sink,
            &backend,
            "default",
            DOC_DECLARATION_SOURCE,
            "ledger-declare",
            "specs/decl.tsv:3",
            "declare row 3",
            task,
            "document declaration triaged as a task",
        )
        .await
        .expect("structured entry lands");
        assert_eq!(outcome.task_ids, vec!["decl-2".to_string()]);
        let triage_id = {
            let rows = events.rows.lock().unwrap();
            match &rows[1].payload {
                cog_core::EventPayload::IntentTriaged(fact) => {
                    assert_eq!(fact.task_id, "decl-2");
                    assert_eq!(fact.causation.as_deref(), outcome.arrival_id.as_deref());
                    rows[1].event_id.clone().unwrap_or_default()
                }
                other => panic!("{}", other.kind()),
            }
        };
        let stored = backend
            .dag_get_task("default", "decl-2")
            .await
            .expect("read task")
            .expect("task stored");
        assert_eq!(
            stored.input.get("intent_id").and_then(|v| v.as_str()),
            Some(triage_id.as_str())
        );
    }

    #[tokio::test]
    async fn a_debt_row_and_a_replayed_identity_keep_the_deterministic_source() {
        let events = Arc::new(Rec::default());
        let sink: Arc<dyn EventStore> = events.clone();
        // Simulate the identity slot already holding an arrival.
        events
            .keys
            .lock()
            .unwrap()
            .insert("debt:edge:1".into(), "01OLDARRIVAL".into());
        let graph = cog_test_support::TaskGraphStub::empty();
        let task = Task::new(
            "debt-1",
            TaskType::Custom("change_request".into()),
            serde_json::json!({"goal": "pay debt"}),
        );
        let outcome = file_debt_row(Some(&sink), &graph, "edge:1", "pay debt edge 1", task)
            .await
            .expect("debt entry");
        assert!(outcome.duplicate);
        assert_eq!(outcome.arrival_id.as_deref(), Some("01OLDARRIVAL"));
        assert!(outcome.task_ids.is_empty());
        assert!(events.rows.lock().unwrap().is_empty());
    }
}
