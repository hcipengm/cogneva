//! 定批的写入与读取，对着真 PostgreSQL 问三件事。
//!
//! - **一轮只有一条开着的**：最后一条没有配对 `round_closed` 的 `round_opened` 就是它。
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

use cog_core::contract::outcome::FailureCause;
use cog_core::{RoundEvents, RoundOpened, SFError};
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
async fn the_open_round_is_the_one_with_no_close() {
    let scratch = Scratch::new("open").await;
    let store = scratch.store().await;

    store
        .open(&round("r1", &["S1", "S2"]))
        .await
        .expect("open r1");
    let current = store
        .current()
        .await
        .expect("reading the open round must not fail")
        .expect("r1 is open");
    assert_eq!(current.round, "r1");
    assert_eq!(current.batch, vec!["S1".to_string(), "S2".to_string()]);

    store.close("r1", "probe").await.expect("close r1");
    store.close("r1", "probe").await.expect("replay the close");
    let closes: i64 =
        sqlx::query_scalar("SELECT count(*) FROM cogneva_event WHERE kind = 'round_closed'")
            .fetch_one(&scratch.pool)
            .await
            .expect("count the closes");
    assert_eq!(closes, 1, "关同一轮两次写了两条：幂等键没起作用");
    assert!(
        store.current().await.expect("read").is_none(),
        "关掉之后就没有开着的一轮了"
    );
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

/// 同时只能有一条开着的一轮：旧的一轮不关，新的一轮开不出来；关掉之后才能开。
#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn only_one_round_is_open_at_a_time() {
    let scratch = Scratch::new("pair").await;
    let store = scratch.store().await;

    store.open(&round("r1", &["S1"])).await.expect("open r1");
    let refused = store.open(&round("r2", &["S2", "S3"])).await;
    assert!(
        matches!(
            &refused,
            Err(SFError::Environment {
                cause: FailureCause::RoundBusy,
                ..
            })
        ),
        "r1 is still open, so r2 must not be accepted: {refused:?}"
    );
    let wrong_close = store.close("r2", "probe").await;
    assert!(
        matches!(&wrong_close, Err(SFError::Validation(_))),
        "closing r2 must not close the open r1: {wrong_close:?}"
    );
    assert_eq!(
        store
            .current()
            .await
            .expect("read")
            .expect("r1 is still open")
            .round,
        "r1"
    );
    // Replaying the same open is idempotent, not a second open.
    store.open(&round("r1", &["S1"])).await.expect("replay r1");
    store.close("r1", "probe").await.expect("close r1");
    store
        .open(&round("r2", &["S2", "S3"]))
        .await
        .expect("open r2 after close");

    let current = store.current().await.expect("read").expect("r2 is open");
    assert_eq!(current.round, "r2", "关掉 r1 之后当前那一轮该是 r2");
    assert_eq!(current.batch, vec!["S2".to_string(), "S3".to_string()]);
    scratch.done().await;
}

/// 并发开工也只有一个能拿到这一轮：事务锁把「读到没有」与「写入一条」
/// 围成一个判断，另一个拿到明确的 RoundBusy。
#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn concurrent_opens_leave_one_open_round_and_one_busy() {
    let scratch = Scratch::new("race").await;
    let store = scratch.store().await;

    let first_round = round("r1", &["S1"]);
    let second_round = round("r2", &["S2"]);
    let (first, second) = tokio::join!(store.open(&first_round), store.open(&second_round));
    let outcomes = [first, second];
    let opened = outcomes.iter().filter(|outcome| outcome.is_ok()).count();
    let busy = outcomes
        .iter()
        .filter(|outcome| {
            matches!(
                outcome,
                Err(SFError::Environment {
                    cause: FailureCause::RoundBusy,
                    ..
                })
            )
        })
        .count();
    assert_eq!(opened, 1, "两个并发 open 只该开出一个：{outcomes:?}");
    assert_eq!(
        busy, 1,
        "另一个并发 open 必须明确报 RoundBusy：{outcomes:?}"
    );

    let rows: i64 =
        sqlx::query_scalar("SELECT count(*) FROM cogneva_event WHERE kind = 'round_opened'")
            .fetch_one(&scratch.pool)
            .await
            .expect("count the opens");
    assert_eq!(rows, 1, "并发开出了两条 round_opened");
    assert!(store.current().await.expect("read").is_some());
    scratch.done().await;
}
