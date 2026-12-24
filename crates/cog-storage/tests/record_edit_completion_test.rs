//! 编辑改完验证的收口唯一写者：一张任务、一次事务写完新的三格、结论与完成转移。
//!
//! 需要 `COGNEVA_TEST_DATABASE_URL`，默认忽略：
//!
//! ```text
//! COGNEVA_TEST_DATABASE_URL=postgres://user:pw@127.0.0.1:5432/probe \
//!   cargo test -p cog-storage --test record_edit_completion_test -- --ignored
//! ```

use cog_core::{StateBackend, Task, TaskStatus, TaskType};
use cog_storage::PostgresStateBackend;
use sqlx::PgPool;

use cog_test_support::{database_url, own_schema, schema_pool};

mod common;

const WORKSPACE: &str = "ws-completion";

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn a_verified_edit_completion_writes_definition_verdict_and_transition_together() {
    let url = database_url();
    let schema = own_schema(&url, "edit_completion").await;
    let pool: PgPool = schema_pool(&url, &schema).await;
    cog_test_support::event_stream(&pool).await;
    common::apply_migration_files(&pool, &[]).await;
    let backend = PostgresStateBackend::new(pool.clone());
    backend.init_schema().await.expect("create the task schema");

    let mut task = Task::new("done-task", TaskType::DagNode, serde_json::json!({})).with_cells(
        "到终态",
        "缺的是：接线",
        "缺的是：接线",
    );
    task.status = TaskStatus::Running;
    backend
        .dag_set_task(WORKSPACE, "done-task", &task)
        .await
        .expect("write the running task");

    let verdict = serde_json::json!({
        "kind": "completion_review",
        "ok": true,
        "reason": "terminal holds after edit"
    });
    backend
        .record_edit_completion(
            WORKSPACE,
            "done-task",
            "到终态",
            "",
            true,
            &verdict,
            "evaluator",
        )
        .await
        .expect("record the completion");

    let read = backend
        .dag_get_task(WORKSPACE, "done-task")
        .await
        .expect("read the task")
        .expect("task exists");
    assert_eq!(read.status, TaskStatus::Completed);
    assert_eq!(read.now, "到终态");
    assert!(read.gap.is_empty());
    assert_eq!(
        read.result
            .as_ref()
            .and_then(|result| result.get("completion_review")),
        Some(&verdict)
    );

    let (kind, step, attributes): (String, String, String) = sqlx::query_as(
        "SELECT kind, step, attributes FROM cogneva_event \
          WHERE task_id = 'done-task' AND kind = 'task.transitioned' \
          ORDER BY seq DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .expect("the completion transition event exists");
    assert_eq!(kind, "task.transitioned");
    assert_eq!(step, "completed");
    assert!(
        attributes.contains("\"cause\":\"edit_completion\""),
        "{attributes}"
    );
    assert!(attributes.contains("\"to\":\"completed\""), "{attributes}");
    assert!(
        attributes.contains("completion_review") || attributes.contains("terminal_sha256"),
        "the transition detail carries the verdict evidence: {attributes}"
    );

    let verdict_attributes: String = sqlx::query_scalar(
        "SELECT attributes FROM cogneva_event \
          WHERE task_id = 'done-task' AND kind = 'task.completion_reviewed' \
          ORDER BY seq DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .expect("the completion review fact exists");
    let fact: serde_json::Value = serde_json::from_str(&verdict_attributes).expect("json");
    assert_eq!(fact["ok"], true);
    assert_eq!(fact["verdict"], verdict);
    assert_eq!(fact["terminal_sha256"].as_str().map(str::len), Some(64));
    let cached = backend
        .latest_completion_review(WORKSPACE, "done-task")
        .await
        .expect("completion review fact is readable");
    assert_eq!(cached, Some(verdict));
}
