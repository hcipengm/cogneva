//! Deterministic triage: turn one arrival into a task through the single path.
//!
//! Adapters translate their input and record the arrival fact; this module owns
//! the deterministic `task` decision, the `intent_triaged` fact, and the causal
//! edge from the new task definition back to the arrival. The triage event is
//! appended with the id the task definition cites, so walking causation from a
//! task reaches `intent_triaged` and then `intent_received`.

use std::sync::Arc;

use chrono::Utc;

use crate::{Deliverable, EventStore, IntentRow, OrchestratorControl, SFResult, Task};

/// Record an arrival and return its event id when a stream is wired.
pub async fn record_arrival(
    events: Option<&Arc<dyn EventStore>>,
    mut row: IntentRow,
) -> Option<String> {
    // 空白原话不是一次到达：写进去只会是一条没人读得懂、也会被批处理反复
    // 捡起的空意图。
    if row.text.trim().is_empty() {
        return None;
    }
    let events = events?;
    if let Some(key) = row.idempotency_key.as_deref() {
        if let Ok(Some(existing)) = events.event_id_for_idempotency(key).await {
            return Some(existing);
        }
    }
    let id = events.next_event_id();
    row.event_id = id.clone();
    events
        .append(crate::intent_received_event(&row, &id))
        .await
        .ok()?;
    Some(id)
}

/// The single write into the task graph: every task definition is submitted
/// through this call after its triage fact has been decided. Adapters do not
/// call the orchestrator themselves.
pub async fn submit_to_graph<O: OrchestratorControl + ?Sized>(
    orchestrator: &O,
    goal: &str,
    tasks: Vec<Task>,
) -> SFResult<Vec<String>> {
    orchestrator.submit_goal_auto(goal, tasks).await
}

/// Submit `task` as the deterministic `task` decision for `arrival`.
///
/// When a stream is wired and an arrival exists, the triage event id is
/// generated first and written into `task.input.intent_id` so the task
/// definition cites the triage fact; after the graph accepts the rows the
/// triage fact is appended with that same id, whose causation is the arrival.
pub async fn submit_triaged_task(
    events: Option<&Arc<dyn EventStore>>,
    orchestrator: &dyn OrchestratorControl,
    arrival: Option<&str>,
    goal: &str,
    task: Task,
    actor: &str,
    reason: &str,
) -> SFResult<Vec<String>> {
    let triage_task_id = task.id.clone();
    submit_triaged_tasks(
        events,
        orchestrator,
        arrival,
        goal,
        vec![task],
        &triage_task_id,
        actor,
        reason,
    )
    .await
}

/// Build the deterministic `task` triage fact at a fresh event id without
/// appending it yet, so a task definition written in between can cite it.
pub fn prepare_triage(
    events: Option<&Arc<dyn EventStore>>,
    arrival: Option<&str>,
    task_id: &str,
    actor: &str,
    reason: &str,
) -> Option<(String, crate::FactEvent)> {
    prepare_triage_with_delivers(
        events,
        arrival,
        task_id,
        actor,
        reason,
        Deliverable::Unstated.as_str(),
    )
}

/// 准备一条带交付物声明的确定性接手事实，事件 id 先铸好交给任务定义引用。
pub fn prepare_triage_with_delivers(
    events: Option<&Arc<dyn EventStore>>,
    arrival: Option<&str>,
    task_id: &str,
    actor: &str,
    reason: &str,
    delivers: &str,
) -> Option<(String, crate::FactEvent)> {
    let events = events?;
    let arrival = arrival?;
    let triage_id = events.next_event_id();
    let mut event = crate::intent_triaged_events_with_delivers(
        std::slice::from_ref(&arrival.to_string()),
        "task",
        reason,
        task_id,
        delivers,
        actor,
        Utc::now(),
    )
    .into_iter()
    .next()?;
    event.event_id = Some(triage_id.clone());
    Some((triage_id, event))
}

/// Append a triage fact prepared earlier, with the id its task already cites.
pub async fn commit_prepared_triage(
    events: Option<&Arc<dyn EventStore>>,
    prepared: Option<crate::FactEvent>,
) {
    if let (Some(events), Some(event)) = (events, prepared) {
        if let Err(error) = events.append(event).await {
            tracing::warn!(error = %error, "triage fact did not land after task submission");
        }
    }
}

/// Submit a filing that may carry a project anchor alongside the task the
/// triage fact names. Every row gets the triage id as its causation; the
/// triage fact itself points at `triage_task_id`.
#[allow(clippy::too_many_arguments)]
pub async fn submit_triaged_tasks(
    events: Option<&Arc<dyn EventStore>>,
    orchestrator: &dyn OrchestratorControl,
    arrival: Option<&str>,
    goal: &str,
    mut tasks: Vec<Task>,
    triage_task_id: &str,
    actor: &str,
    reason: &str,
) -> SFResult<Vec<String>> {
    if let (Some(events), Some(arrival)) = (events, arrival) {
        if events
            .intent_triage_event_id(arrival)
            .await
            .ok()
            .flatten()
            .is_some()
        {
            // The arrival already has its one triage fact; a repeated structured
            // submission must not file a second task for it.
            return Ok(Vec::new());
        }
    }
    let delivers = tasks
        .iter()
        .find(|task| task.id == triage_task_id)
        .or_else(|| tasks.first())
        .map(|task| task.deliverable().as_str())
        .unwrap_or(Deliverable::Unstated.as_str());
    let prepared =
        prepare_triage_with_delivers(events, arrival, triage_task_id, actor, reason, delivers);
    if let Some((triage_id, _)) = prepared.as_ref() {
        for task in &mut tasks {
            task.input["intent_id"] = serde_json::json!(triage_id);
        }
    } else if let Some(arrival) = arrival {
        for task in &mut tasks {
            task.input["intent_id"] = serde_json::json!(arrival);
        }
    }
    let ids = match submit_to_graph(orchestrator, goal, tasks).await {
        Ok(ids) => ids,
        Err(error) => {
            // A repeated structured submission (same deterministic task id)
            // must still close its new arrival: the task is already on the
            // graph, so this arrival's triage points at it. Leaving the arrival
            // untriaged is how a duplicate write becomes an undispached row.
            let existing = orchestrator
                .get_task_checked(triage_task_id)
                .await
                .ok()
                .flatten();
            if existing.is_none() {
                return Err(error);
            }
            Vec::new()
        }
    };
    commit_prepared_triage(events, prepared.map(|(_, event)| event)).await;
    Ok(ids)
}

/// Submit tasks whose `intent_triaged` fact was already recorded for this
/// arrival. The recorded triage id is written into every task's input so the
/// task definition cites that fact; no second triage event is written.
pub async fn submit_triaged_tasks_prepared(
    orchestrator: &dyn OrchestratorControl,
    goal: &str,
    mut tasks: Vec<Task>,
    triage_id: Option<&str>,
    arrival: Option<&str>,
) -> SFResult<Vec<String>> {
    if let Some(triage_id) = triage_id.filter(|id| !id.trim().is_empty()) {
        for task in &mut tasks {
            task.input["intent_id"] = serde_json::json!(triage_id);
        }
    } else if let Some(arrival) = arrival.filter(|id| !id.trim().is_empty()) {
        for task in &mut tasks {
            task.input["intent_id"] = serde_json::json!(arrival);
        }
    }
    submit_to_graph(orchestrator, goal, tasks).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Recorder {
        rows: Mutex<Vec<crate::FactEvent>>,
    }

    #[async_trait::async_trait]
    impl EventStore for Recorder {
        fn writer(&self) -> &str {
            "test"
        }
        fn next_event_id(&self) -> String {
            format!("01TRIAGE{:019}", self.rows.lock().unwrap().len())
        }
        async fn append(&self, event: crate::FactEvent) -> SFResult<()> {
            self.rows.lock().unwrap().push(event);
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_blank_arrival_is_not_recorded() {
        let rec = Arc::new(Recorder::default());
        let sink: Arc<dyn EventStore> = rec.clone();
        let row = crate::IntentRow::new("chat", "owner", "", "   ", None);
        assert!(record_arrival(Some(&sink), row).await.is_none());
        assert!(rec.rows.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn prepared_triage_keeps_the_id_the_task_cites_and_points_at_the_arrival() {
        let rec = Arc::new(Recorder::default());
        let sink: Arc<dyn EventStore> = rec.clone();
        let (id, event) = prepare_triage(
            Some(&sink),
            Some("01ARRIVAL"),
            "task-1",
            "a2a",
            "explicit task",
        )
        .expect("a prepared triage fact");
        assert!(!id.is_empty());
        assert_eq!(event.event_id.as_deref(), Some(id.as_str()));
        commit_prepared_triage(Some(&sink), Some(event)).await;
        let rows = rec.rows.lock().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].event_id.as_deref(), Some(id.as_str()));
        match &rows[0].payload {
            crate::EventPayload::IntentTriaged(fact) => {
                assert_eq!(fact.task_id, "task-1");
                assert_eq!(fact.delivers, "unstated");
                assert_eq!(fact.causation.as_deref(), Some("01ARRIVAL"));
                assert_eq!(fact.decision, "task");
            }
            other => panic!("{}", other.kind()),
        }
    }
}
