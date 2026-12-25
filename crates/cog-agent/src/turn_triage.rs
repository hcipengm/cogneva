//! Turn-end triage for an employee conversation arrival.
//!
//! An inbox `Prompt` already carries the arrival id (`InboxMessage::Prompt { intent }`).
//! When the employee's turn ends, that arrival gets its one `intent_triaged`
//! fact here: a filed `start_task` makes it `task` pointing at that task; a
//! plain reply with no work-like wording makes it `talk`; a work-like message
//! with no filed task is left for `signal_watcher`'s batch to re-read and turn
//! into work. No second arrival or caller-supplied intent id is invented.

use std::sync::Arc;

use chrono::Utc;

/// Whether the wording looks like a request for work. Mirrors the resident
/// conversation path's pre-screen: it only decides whether an unanswered
/// message may be left for the batch planner to classify again.
pub fn may_be_work(text: &str) -> bool {
    const WORK_VERBS: &[&str] = &[
        "改",
        "修",
        "做",
        "建",
        "删",
        "加",
        "查",
        "写",
        "跑",
        "部署",
        "提交",
        "实现",
        "补",
        "清理",
        "迁移",
        "上线",
        "重命名",
        "替换",
        "fix",
        "change",
        "add",
        "build",
        "deploy",
        "implement",
        "remove",
        "update",
        "write",
        "run",
        "ship",
        "migrate",
        "refactor",
    ];
    let lowered = text.to_lowercase();
    WORK_VERBS.iter().any(|verb| lowered.contains(verb))
}

/// Close the conversation arrival with exactly one triage fact when the turn
/// itself provided a verdict. Returns whether a fact was appended.
pub async fn record_turn_triage(
    events: &Arc<dyn cog_core::EventStore>,
    arrival: &str,
    text: &str,
    filed_task_id: Option<&str>,
    actor: &str,
) -> bool {
    let arrival = arrival.trim();
    if arrival.is_empty() {
        return false;
    }
    let filed = filed_task_id.map(str::trim).filter(|id| !id.is_empty());
    let (decision, task_id, reason) = match filed {
        Some(task_id) => (
            "task",
            task_id,
            "employee chat turn filed a task on the graph",
        ),
        None if may_be_work(text) => return false,
        None => (
            "talk",
            "",
            "employee chat turn answered without filing work",
        ),
    };
    let delivers = if decision == "task" {
        cog_core::Deliverable::Unstated.as_str()
    } else {
        ""
    };
    for event in cog_core::intent_triaged_events_with_delivers(
        std::slice::from_ref(&arrival.to_string()),
        decision,
        reason,
        task_id,
        delivers,
        actor,
        Utc::now(),
    ) {
        if let Err(error) = events.append(event).await {
            tracing::warn!(
                arrival,
                task_id,
                error = %error,
                "the turn's intent triage fact did not land; the batch may read it again"
            );
            return false;
        }
    }
    true
}
