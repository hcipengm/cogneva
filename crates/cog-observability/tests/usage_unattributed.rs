//! 归因缺口数的口径，against a live PostgreSQL.
//!
//! What this checks is what the database decides: whether a ledger row that
//! names *something* counts as attributed. Until 2026-10-26 every caller
//! stamped a run id (`ralph-pipeline-<uuid>`) rather than the task the run
//! worked for, so 144,819 rows carrying 1.17e8 tokens named identities that
//! appear nowhere in the task graph. Counting only rows with a null identity
//! made those 27% of the ledger's tokens read as neither a project's cost nor
//! as a gap — they vanished from both numbers, which is the shape of "cost
//! looks lower than it is, so cost performance looks better". They are the
//! second-largest nameless bucket: the rows naming nothing at all carry 3.10e8
//! of the ledger's 4.27e8.
//!
//! It cannot be checked without a server: the answer is a `NOT EXISTS` join
//! against the graph, and a DB-free test would only be restating the query.
//! It is ignored by default and needs `COGNEVA_TEST_DATABASE_URL` pointing at a
//! throwaway database:
//!
//! ```text
//! COGNEVA_TEST_DATABASE_URL=postgres://user:pw@127.0.0.1:5432/throwaway \
//!   cargo test -p cog-observability --test usage_unattributed -- --ignored
//! ```
//!
//! The rows it writes live in 2001 so no concurrent run can land in the window
//! it reads, and are deleted at the end.

mod common;

use chrono::{TimeZone, Utc};
use cog_observability::usage_store::LlmUsageStore;
use sqlx::{Executor, PgPool};

use cog_test_support::{database_url, drop_schema, own_schema, schema_pool};

/// 一行账。身份由调用方给：`None` 是没声明，`Some` 是声明了。
async fn ledger_row(pool: &PgPool, task: Option<&str>, tokens: i64) {
    sqlx::query(
        "INSERT INTO gateway_llm_usage
             (id, ts, upstream, api_style, model, result, tokens_input, tokens_output, task_id)
         VALUES ($1, $2, 'test-upstream', 'openai', 'test-model', 'ok', $3, 0, $4)",
    )
    .bind(uuid::Uuid::new_v4())
    .bind(Utc.with_ymd_and_hms(2001, 1, 1, 0, 0, 0).unwrap())
    .bind(tokens)
    .bind(task)
    .execute(pool)
    .await
    .expect("write a ledger row");
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn a_row_naming_a_run_is_no_more_traceable_than_a_row_naming_nothing() {
    let url = database_url();
    // 这个用例要的是**约束之前写下的行**：没挂任务却花了 token，正是库内不变式
    // （`usage_that_spent_names_its_task`，NOT VALID）为历史保留、为今天禁掉的形状。
    // 所以它自己建一个 schema，并在那里面把约束摘掉再写——摘的是这一格的约束，
    // 不是全库的；别的用例读不到这里。
    let schema = own_schema(&url, "usage_unattributed").await;
    let pool = schema_pool(&url, &schema).await;
    let store = LlmUsageStore::from_pool(pool.clone());
    let schema_runner = cog_test_support::SchemaTextRunner::new(pool.clone());
    store
        .init_schema(&schema_runner)
        .await
        .expect("create the ledger schema");
    // 读数面在事件流上：这一格自己的 schema 里也要有那张表。
    cog_test_support::event_stream(&pool).await;
    // 历史行：摘掉约束才写得进去（见上面那段注释）。
    pool.execute(
        "ALTER TABLE gateway_llm_usage DROP CONSTRAINT IF EXISTS usage_that_spent_names_its_task",
    )
    .await
    .expect("write the era before the invariant");
    let task_attributes = serde_json::json!({
        "rev": 1,
        "workspace_id": "ws-gap",
        "task": {
            "id": "traced-task",
            "task_type": "dag_node",
            "input": null,
            "created_at": Utc::now(),
        }
    })
    .to_string();
    sqlx::query(
        "INSERT INTO cogneva_event \
            (event_id, at, kind, step, payload_version, agent_id, task_id, \
             idempotency_key, workspace, writer, attributes) \
         VALUES ('traced-task-defined', NOW(), 'task.defined', 'defined', 1, 'probe', \
                 'traced-task', 'traced-task:defined:1', 'ws-gap', 'probe', $1)",
    )
    .bind(task_attributes)
    .execute(&pool)
    .await
    .expect("write a task");

    // 三行：没身份的 111、写了运行 id 的 222、写了一件真任务的 444。归因缺口这一读
    // 已经从行切到流上，所以每一行同时写一条 2001 年的调用事实——窗口读的是事实的
    // `at`，拿今天冒充会让它们落在所读窗口之外。
    let at = Utc.with_ymd_and_hms(2001, 1, 1, 0, 0, 0).unwrap();
    for (task, tokens) in [
        (None, 111),
        (Some("ralph-pipeline-7bb0d434"), 222),
        (Some("traced-task"), 444),
    ] {
        ledger_row(&pool, task, tokens).await;
        let record = common::call_record(
            "test-upstream",
            "unattributed-probe",
            "ok",
            None,
            task,
            tokens as u64,
        );
        common::append_call(&pool, &record, &uuid::Uuid::new_v4().to_string(), at).await;
    }

    let since = Utc.with_ymd_and_hms(2001, 1, 1, 0, 0, 0).unwrap();
    let until = Utc.with_ymd_and_hms(2001, 1, 2, 0, 0, 0).unwrap();
    let gap = store
        .unattributed_between(since, until)
        .await
        .expect("read the gap");

    assert_eq!(
        gap, 333,
        "写了一行 id 不等于归到了哪件活：任务图里没有这个 id，它就是没有出处；\
         而指向真任务的那 444 不算缺口"
    );

    sqlx::query("DELETE FROM gateway_llm_usage WHERE ts >= $1 AND ts < $2")
        .bind(since)
        .bind(until)
        .execute(&pool)
        .await
        .expect("leave the ledger as it was found");
    cog_test_support::purge_task(&pool, "traced-task")
        .await
        .expect("leave the graph as it was found");
    drop_schema(&url, &schema).await;
}
