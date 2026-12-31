//! `failure_payer` is a transition fact, not a definition cell.
//!
//! The Task snapshot inside `task.defined` must not carry a copy: if it did,
//! the same question ("who pays for this failure?") would have two answers that
//! can drift. The field stays on the read model and comes back from the latest
//! `task.transitioned` payload.
//!
//! Ignored by default; needs COGNEVA_TEST_DATABASE_URL pointing at a throwaway
//! database.

use cog_core::contract::llm::UpstreamFailure;
use cog_core::contract::outcome::FailureCause;
use cog_core::{StateBackend, Task, TaskStatus, TaskType};
use cog_storage::PostgresStateBackend;
use sqlx::PgPool;

use cog_test_support::database_url;

const WORKSPACE: &str = "ws-failure-payer";

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn failure_payer_lives_only_in_the_transition_payload() {
    let pool = PgPool::connect(&database_url())
        .await
        .expect("connect to the test database");
    let backend = PostgresStateBackend::new(pool.clone());
    backend.init_schema().await.expect("create the task schema");
    cog_test_support::event_stream(&pool).await;
    cog_test_support::clear_task_ledger_for(&pool, WORKSPACE)
        .await
        .expect("clear this test's workspace");

    let payer = FailureCause::Upstream(UpstreamFailure::Auth);
    let mut task = Task::new("payer-1", TaskType::DagNode, serde_json::json!({}));
    task.status = TaskStatus::Failed;
    task.error = Some("upstream refused".into());
    task.error_cause = Some(UpstreamFailure::Auth);
    task.failure_payer = Some(payer);
    task.result = Some(serde_json::json!({"partial": true}));
    task.retry_count = 3;
    task.retry_not_before = Some(chrono::Utc::now());
    task.started_at = Some(chrono::Utc::now());
    task.lease_owner = Some("worker-1".into());
    task.lease_expires_at = Some(chrono::Utc::now());
    backend
        .dag_set_task(WORKSPACE, "payer-1", &task)
        .await
        .expect("write a failed task");

    let rows: Vec<(String, serde_json::Value)> = sqlx::query_as(
        "SELECT kind, attributes::jsonb FROM cogneva_event \
          WHERE task_id = 'payer-1' AND kind IN ('task.defined', 'task.transitioned') \
          ORDER BY seq",
    )
    .fetch_all(&pool)
    .await
    .expect("read the task facts");
    let defined = rows
        .iter()
        .find(|(kind, _)| kind == "task.defined")
        .map(|(_, body)| body)
        .expect("a task.defined fact");
    let transitioned = rows
        .iter()
        .find(|(kind, _)| kind == "task.transitioned")
        .map(|(_, body)| body)
        .expect("a task.transitioned fact");

    assert!(
        defined
            .get("task")
            .and_then(|task| task.get("failure_payer"))
            .is_none(),
        "task.defined must not carry failure_payer: {defined}"
    );
    let snapshot = defined.get("task").expect("task.defined carries a task");
    assert_eq!(
        snapshot.get("status").and_then(|v| v.as_str()),
        Some("pending"),
        "task.defined must not carry a stale running/failed status: {defined}"
    );
    for field in [
        "result",
        "error",
        "error_cause",
        "retry_not_before",
        "started_at",
        "lease_owner",
        "lease_expires_at",
    ] {
        assert!(
            snapshot.get(field).is_none(),
            "task.defined must not carry {field}: {defined}"
        );
    }
    assert_eq!(
        snapshot.get("retry_count").and_then(|v| v.as_u64()),
        Some(0),
        "task.defined must not carry a retry count: {defined}"
    );
    assert_eq!(
        transitioned.get("failure_payer").and_then(|v| v.as_str()),
        Some(payer.name()),
        "task.transitioned is the only carrier of failure_payer: {transitioned}"
    );

    let read = backend
        .dag_get_task(WORKSPACE, "payer-1")
        .await
        .expect("read the task")
        .expect("the task is there");
    assert_eq!(
        read.failure_payer,
        Some(payer),
        "the read model takes failure_payer from the transition, not the definition"
    );

    cog_test_support::clear_task_ledger_for(&pool, WORKSPACE)
        .await
        .expect("leave the ledger as it was found");
}
