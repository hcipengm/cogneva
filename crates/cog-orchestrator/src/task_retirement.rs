//! Rows left behind by retired work-entry models are moved to a terminal
//! state instead of living on as pending work.
//!
//! The task graph has one live model now: every open row is a task with its
//! own terminal facts (the terminal cell and, for ledger work, an open gap and
//! explicit touches). Older models wrote rows that can never belong to that
//! model: dispatch rows from the change-ledger queue before the ledger became
//! a projection, imported Markdown-ledger rows, project grouping placeholders,
//! face/driver/reading governance rows, old decomposition subtasks, and the
//! direct-answer platform task branch. Their definitions stay in the event
//! stream for offline review; useful facts can be re-filed as structured
//! tasks. A pending row from one of those retired entry points is cancelled
//! with the reason in its gap cell so it stops appearing in every queue count.
//!
//! Live producers keep their own rows: this list is only the retired entry
//! points, never a generic "pending rows with an empty gap" rule, because
//! executor-only tasks (signals, probes, issue/CI fixes, reworks) legitimately
//! carry a terminal cell without the five-cell batch gap.

use cog_core::{Task, TaskStatus};

const RETIRED_CHANGE_LEDGER: &str =
    "legacy change-ledger dispatch task retired: the change ledger is a projection, not a work queue";
const RETIRED_LEDGER_ITEM: &str =
    "legacy ledger_item row retired for offline review: re-file a useful item as a structured task with explicit touches";
const RETIRED_PROJECT_GROUP: &str =
    "legacy ledger project placeholder retired: project grouping is not an executable task";
const RETIRED_GOVERNANCE: &str =
    "legacy governance/face/driver placeholder retired: this entry point is gone; re-file useful facts as structured tasks";
const RETIRED_PLATFORM_AGENT_TASK: &str =
    "legacy platform_agent_task direct-answer branch retired: employee work enters through the five-cell task path";
const RETIRED_IMPORT: &str =
    "historical imported ledger row retired for offline review: re-file a useful item as a structured task with explicit touches";
const RETIRED_CAPABILITY_DISCOVERY: &str =
    "capability_discovery probe retired: the self-discovery probe loop is gone; probes are not a work queue";

fn retired_kind_reason(kind: &str) -> Option<&'static str> {
    match kind {
        "change_ledger" => Some(RETIRED_CHANGE_LEDGER),
        "ledger_item" => Some(RETIRED_LEDGER_ITEM),
        "self_signal_project" | "change_ledger_project" => Some(RETIRED_PROJECT_GROUP),
        "driver" | "reading" | "face" | "face-duty" | "front" | "goal" => Some(RETIRED_GOVERNANCE),
        "platform_agent_task" => Some(RETIRED_PLATFORM_AGENT_TASK),
        "capability_discovery" => Some(RETIRED_CAPABILITY_DISCOVERY),
        _ => None,
    }
}

/// Why a row belongs to a retired model, if it does.
///
/// `imported_from` is a provenance fact independent of the kind: imported
/// Markdown-ledger rows are historical rows in any task type.
pub(crate) fn retirement_reason(task: &Task) -> Option<&'static str> {
    if task.input.get("imported_from").is_some() {
        return Some(RETIRED_IMPORT);
    }
    retired_kind_reason(&task.task_type.kind_key())
}

/// Move a pending or scheduled row from a retired model to its terminal state.
///
/// Returns whether the task changed. A row that is already terminal (completed,
/// failed, cancelled) is not touched, and the task definition stays in the
/// event stream as history.
pub(crate) fn retire_retired_model_task(task: &mut Task) -> bool {
    if !matches!(task.status, TaskStatus::Pending | TaskStatus::Scheduled) {
        return false;
    }
    let Some(reason) = retirement_reason(task) else {
        return false;
    };
    task.status = TaskStatus::Cancelled;
    task.gap = reason.to_string();
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::TaskType;

    fn task(id: &str, kind: &str) -> Task {
        Task::new(
            id,
            TaskType::Custom(kind.into()),
            serde_json::json!({"goal": "g"}),
        )
    }

    #[test]
    fn retired_entry_models_reach_a_terminal_state_with_a_reason() {
        for kind in [
            "change_ledger",
            "ledger_item",
            "self_signal_project",
            "change_ledger_project",
            "platform_agent_task",
            "capability_discovery",
            "driver",
            "reading",
            "face",
            "face-duty",
            "front",
            "goal",
        ] {
            let mut row = task("old", kind);
            row.status = TaskStatus::Pending;
            assert!(retire_retired_model_task(&mut row), "{kind} should retire");
            assert_eq!(row.status, TaskStatus::Cancelled, "{kind}");
            assert!(!row.gap.is_empty(), "{kind} needs a reason in gap");
        }
    }

    #[test]
    fn imported_rows_retire_whatever_their_kind_is() {
        let mut row = task("imported", "work");
        row.input["imported_from"] = serde_json::json!("specs/work-ledger-old.md");
        assert!(retire_retired_model_task(&mut row));
        assert_eq!(row.status, TaskStatus::Cancelled);
        assert!(row.gap.contains("offline review"));
    }

    #[test]
    fn live_producer_rows_are_not_retired_by_kind_or_by_an_empty_gap() {
        for kind in [
            "self_signal",
            "self_audit",
            "platform_issue_fix",
            "platform_ci_fix",
            "platform_pr_intent",
            "change_rework",
            "doc_declaration",
            "principle_violation",
            "unit_work",
            "chat_intents",
            "work",
        ] {
            let mut row = task("live", kind);
            row.add_how_it_ends("the world reaches the terminal condition");
            assert!(
                !retire_retired_model_task(&mut row),
                "{kind} has a live producer and must keep its row"
            );
            assert_eq!(row.status, TaskStatus::Pending);
        }
    }

    #[test]
    fn stage_task_enum_variants_are_not_retired_as_custom_kinds() {
        for kind in [
            cog_core::TaskType::Generator,
            cog_core::TaskType::Reviewer,
            cog_core::TaskType::DagNode,
        ] {
            let task = Task::new("stage", kind, serde_json::json!({}));
            assert!(
                retirement_reason(&task).is_none(),
                "generic stage task variants must stay dispatchable"
            );
        }
    }

    #[test]
    fn terminal_rows_are_left_alone() {
        let mut row = task("done", "change_ledger");
        row.status = TaskStatus::Completed;
        assert!(!retire_retired_model_task(&mut row));
        assert_eq!(row.status, TaskStatus::Completed);
        let mut cancelled = task("gone", "platform_agent_task");
        cancelled.status = TaskStatus::Cancelled;
        assert!(!retire_retired_model_task(&mut cancelled));
    }
}
