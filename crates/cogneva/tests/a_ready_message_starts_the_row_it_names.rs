//! A ready task starts from `Pending` directly. The old queue hand-off state is
//! gone; a terminal row still refuses so a late message cannot restart it.
//!
//! The control comes from `common::orchestrator` rather than being built here:
//! a fixture that constructs its own describes a different object the moment
//! the shared one gains a piece, and both stay green while they disagree.

use crate::common;

use cog_core::{Task, TaskStatus, TaskType};
use common::orchestrator::control;

#[tokio::test]
async fn admitting_a_row_the_sweep_handed_back_to_pending() {
    let control = control("ws-readmit");
    control
        .submit_goal(
            "goal-readmit",
            vec![Task::new(
                "task-a",
                TaskType::DagNode,
                serde_json::json!({}),
            )],
        )
        .await
        .unwrap();

    // 新任务以 Pending 入图，直接由执行器起跑。
    assert_eq!(
        control.get_task("task-a").await.unwrap().status,
        TaskStatus::Pending
    );
    control.start_task("task-a").await.unwrap();
    assert_eq!(
        control.get_task("task-a").await.unwrap().status,
        TaskStatus::Running,
        "被这条消息点名的 Pending 行，就该照这条消息起"
    );
}

#[tokio::test]
async fn a_finished_row_is_not_started_again_by_a_late_message() {
    let control = control("ws-readmit-done");
    control
        .submit_goal(
            "goal-readmit-done",
            vec![Task::new(
                "task-a",
                TaskType::DagNode,
                serde_json::json!({}),
            )],
        )
        .await
        .unwrap();
    control.start_task("task-a").await.unwrap();
    control
        .complete_task("task-a", serde_json::json!({}))
        .await
        .unwrap();

    assert!(
        control.start_task("task-a").await.is_err(),
        "跑完的行不许因为一条旧消息再起一次"
    );
    assert_eq!(
        control.get_task("task-a").await.unwrap().status,
        TaskStatus::Completed,
        "被拒之后行要留在原状态，不能因为拒了反而被动过"
    );
}
