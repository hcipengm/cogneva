//! The wide ledger read's one materialized cache is derived from the event
//! stream, records where it was rebuilt from plus a per-task watermark, and
//! can be rebuilt to the same rows.
//!
//! Ignored by default; needs COGNEVA_TEST_DATABASE_URL pointing at a throwaway
//! database.

use cog_core::{StateBackend, TaskStatus};
use cog_storage::PostgresStateBackend;
use sqlx::PgPool;

use cog_test_support::database_url;

mod common;
use common::task_with_status as task;

const WORKSPACE: &str = "ws-ledger-cache";

async fn drift_rows(pool: &PgPool, task_id: &str) -> i64 {
    sqlx::query_scalar(
        r#"
        SELECT count(*)
          FROM task_ledger_cache c
          CROSS JOIN LATERAL task_ledger_cache_row(c.task_id) r
         WHERE c.task_id = $1
           AND to_jsonb(r) IS DISTINCT FROM
               (to_jsonb(c) - 'rebuilt_from' - 'watermark_seq' - 'rebuilt_at')
        "#,
    )
    .bind(task_id)
    .fetch_one(pool)
    .await
    .expect("compare cache row to the stream views")
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn the_ledger_cache_tracks_writes_and_rebuilds_identically() {
    let pool = PgPool::connect(&database_url())
        .await
        .expect("connect to the test database");
    let backend = PostgresStateBackend::new(pool.clone());
    backend.init_schema().await.expect("create the task schema");
    cog_test_support::event_stream(&pool).await;
    cog_test_support::clear_task_ledger_for(&pool, WORKSPACE)
        .await
        .expect("clear this test's workspace");

    backend
        .dag_set_task(WORKSPACE, "cache-1", &task("cache-1", TaskStatus::Pending))
        .await
        .expect("write a task");
    let (rebuilt_from, watermark): (String, i64) = sqlx::query_as(
        "SELECT rebuilt_from, watermark_seq FROM task_ledger_cache WHERE task_id = 'cache-1'",
    )
    .fetch_one(&pool)
    .await
    .expect("the trigger wrote a cache row");
    let max_seq: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(seq), 0) FROM cogneva_event WHERE task_id = 'cache-1'",
    )
    .fetch_one(&pool)
    .await
    .expect("read max event seq");
    assert_eq!(rebuilt_from, "cogneva_event");
    assert_eq!(watermark, max_seq);
    assert_eq!(drift_rows(&pool, "cache-1").await, 0);

    let before: serde_json::Value = sqlx::query_scalar(
        r#"
        SELECT to_jsonb(c) - 'rebuilt_from' - 'watermark_seq' - 'rebuilt_at'
          FROM task_ledger_cache c WHERE task_id = 'cache-1'
        "#,
    )
    .fetch_one(&pool)
    .await
    .expect("snapshot cache row");
    let rebuilt = backend
        .rebuild_task_ledger_cache()
        .await
        .expect("rebuild the cache");
    assert!(rebuilt >= 1);
    let after: serde_json::Value = sqlx::query_scalar(
        r#"
        SELECT to_jsonb(c) - 'rebuilt_from' - 'watermark_seq' - 'rebuilt_at'
          FROM task_ledger_cache c WHERE task_id = 'cache-1'
        "#,
    )
    .fetch_one(&pool)
    .await
    .expect("read rebuilt cache row");
    assert_eq!(
        before, after,
        "a rebuild must reproduce the cache row exactly"
    );
    assert_eq!(drift_rows(&pool, "cache-1").await, 0);

    backend
        .dag_set_task(
            WORKSPACE,
            "cache-1",
            &task("cache-1", TaskStatus::Completed),
        )
        .await
        .expect("move the task");
    let state: String =
        sqlx::query_scalar("SELECT to_state FROM task_ledger_cache WHERE task_id = 'cache-1'")
            .fetch_one(&pool)
            .await
            .expect("read the refreshed cache row");
    assert_eq!(state, "completed");
    let new_watermark: i64 =
        sqlx::query_scalar("SELECT watermark_seq FROM task_ledger_cache WHERE task_id = 'cache-1'")
            .fetch_one(&pool)
            .await
            .expect("read watermark");
    assert!(
        new_watermark > watermark,
        "a later event advances the watermark"
    );
    assert_eq!(drift_rows(&pool, "cache-1").await, 0);

    let plan_rows: Vec<String> =
        sqlx::query_scalar(&format!("EXPLAIN {}", cog_storage::venue_tasks_sql()))
            .bind(WORKSPACE)
            .fetch_all(&pool)
            .await
            .expect("explain the wide ledger read");
    let plan = plan_rows.join("\n");
    assert!(
        plan.contains("task_ledger_cache"),
        "the wide read must answer from the rebuildable cache, not fold the stream per row: {plan}"
    );
    assert!(
        !plan.contains("cogneva_event"),
        "the wide read must not touch the event-stream tables: {plan}"
    );

    let read = backend
        .dag_get_task(WORKSPACE, "cache-1")
        .await
        .expect("read through the cache")
        .expect("task exists");
    assert_eq!(read.status, TaskStatus::Completed);

    cog_test_support::clear_task_ledger_for(&pool, WORKSPACE)
        .await
        .expect("leave the ledger as it was found");
}
