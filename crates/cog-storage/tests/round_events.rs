//! 定批的写入与读取，对着真 PostgreSQL 问三件事。
//!
//! - **多任务/批次可并行开放**：每条 `round_opened` 只按自己的身份配对关闭。
//! - **批次是钉住的那一份**：读回来的清单与写进去的逐条相同，不随后来的账本变化。
//! - **重放不写第二条**：同一轮开工两次，流里仍是一条——幂等键是这一轮的身份。
//!
//! 第三件事是这一族存在的前提：平台的进化循环会重试一次开工，而重试写第二条会让
//! 「这一轮开了哪些条」有两个答案。
//!
//! 默认忽略，要 `COGNEVA_TEST_DATABASE_URL`：
//!
//! ```text
//! COGNEVA_TEST_DATABASE_URL=postgres://user:pw@127.0.0.1:5432/throwaway \
//!   cargo test -p cog-storage --test round_events -- --ignored
//! ```

mod common;

use chrono::Utc;
use sqlx::PgPool;

use cog_core::{RoundEvents, RoundOpened};
use cog_storage::RoundEventStore;

/// 这一份用例自己的 schema，跑完丢掉。
struct Scratch {
    pool: PgPool,
    schema: String,
}

impl Scratch {
    async fn new(case: &str) -> Self {
        let schema = cog_test_support::own_schema(
            &cog_test_support::database_url(),
            &format!("probe_round_{case}"),
        )
        .await;
        let pool =
            cog_test_support::schema_pool_with(&cog_test_support::database_url(), &schema, 2).await;
        // 事件表的整条迁移链：手搭一份「最小列集」会在下一次信封 / 分区迁移之后
        // 悄悄与真表分叉（2026-12-09 就是如此——旧列还在、新列没有，写入口直接报
        // 缺列）。用迁移本身建表，夹具与真表同源。
        common::apply_migration_files(
            &pool,
            &[
                "117_event_stream.up.sql",
                "119_event_payload_is_json.up.sql",
                "124_event_payload_query_columns.up.sql",
                "128_event_round_batch_is_text.up.sql",
                "129_event_envelope_position.up.sql",
                "130_event_session_id.up.sql",
                "143_event_attribute_columns.up.sql",
                "150_envelope_terminal_shape.up.sql",
                "151_event_stream_partitioned.up.sql",
            ],
        )
        .await;
        Self { pool, schema }
    }

    async fn store(&self) -> RoundEventStore {
        RoundEventStore::new(self.pool.clone(), "probe")
    }

    async fn done(self) {
        cog_test_support::drop_schema(&cog_test_support::database_url(), &self.schema).await;
    }
}

fn round(id: &str, batch: &[&str]) -> RoundOpened {
    RoundOpened {
        round: id.to_string(),
        ledger_rev: "rev-1".into(),
        code_rev: "rev-1".into(),
        batch: batch.iter().map(|s| s.to_string()).collect(),
        actor: "probe-actor".into(),
        at: Utc::now(),
    }
}

#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn the_open_round_is_every_round_with_no_close() {
    let scratch = Scratch::new("open").await;
    let store = scratch.store().await;

    store
        .open(&round("r1", &["S1", "S2"]))
        .await
        .expect("open r1");
    let open = store
        .open_rounds()
        .await
        .expect("reading open rounds must not fail");
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].round, "r1");
    assert_eq!(open[0].batch, vec!["S1".to_string(), "S2".to_string()]);

    store.close("r1", "probe").await.expect("close r1");
    store.close("r1", "probe").await.expect("replay the close");
    let closes: i64 =
        sqlx::query_scalar("SELECT count(*) FROM cogneva_event WHERE kind = 'round_closed'")
            .fetch_one(&scratch.pool)
            .await
            .expect("count the closes");
    assert_eq!(closes, 1, "关同一轮两次写了两条：幂等键没起作用");
    assert!(store.open_rounds().await.expect("read").is_empty());
    scratch.done().await;
}

/// 重放不写第二条：幂等键是这一轮的身份。
#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn replaying_an_open_writes_one_event() {
    let scratch = Scratch::new("replay").await;
    let store = scratch.store().await;

    store.open(&round("r1", &["S1"])).await.expect("first open");
    store.open(&round("r1", &["S1"])).await.expect("replay");
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM cogneva_event")
        .fetch_one(&scratch.pool)
        .await
        .expect("count");
    assert_eq!(rows, 1, "同一次开工写了两条");
    scratch.done().await;
}

/// 不同轮可以并行开放；关闭只影响指定的那一轮。
#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn rounds_are_independent_and_close_by_identity() {
    let scratch = Scratch::new("pair").await;
    let store = scratch.store().await;

    store.open(&round("r1", &["S1"])).await.expect("open r1");
    store
        .open(&round("r2", &["S2", "S3"]))
        .await
        .expect("open r2 beside r1");
    let open = store.open_rounds().await.expect("read");
    assert_eq!(
        open.iter()
            .map(|round| round.round.as_str())
            .collect::<Vec<_>>(),
        vec!["r1", "r2"]
    );
    // Replaying the same open is idempotent, not a second open.
    store.open(&round("r1", &["S1"])).await.expect("replay r1");
    store.close("r1", "probe").await.expect("close r1");
    let open = store.open_rounds().await.expect("read");
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].round, "r2", "closing r1 must leave r2 open");
    assert_eq!(open[0].batch, vec!["S2".to_string(), "S3".to_string()]);
    scratch.done().await;
}

/// 并发开工两个不同轮次都成功，身份键保证各自只有一条事件。
#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn concurrent_opens_both_open_without_round_busy() {
    let scratch = Scratch::new("race").await;
    let store = scratch.store().await;

    let first_round = round("r1", &["S1"]);
    let second_round = round("r2", &["S2"]);
    let (first, second) = tokio::join!(store.open(&first_round), store.open(&second_round));
    let outcomes = [first, second];
    let opened = outcomes.iter().filter(|outcome| outcome.is_ok()).count();
    assert_eq!(opened, 2, "两个不同轮次都应开放：{outcomes:?}");

    let rows: i64 =
        sqlx::query_scalar("SELECT count(*) FROM cogneva_event WHERE kind = 'round_opened'")
            .fetch_one(&scratch.pool)
            .await
            .expect("count the opens");
    assert_eq!(rows, 2, "两个开放轮应各有一条 round_opened");
    assert_eq!(store.open_rounds().await.expect("read").len(), 2);
    scratch.done().await;
}
