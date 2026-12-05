//! 收件台与 planner 的读者问的是同一条身份：真 PostgreSQL 上问三件事。
//!
//! - **写进去的读得回来**：一句从对话进来的意图落成一行 `intent_received`，原文与
//!   身份逐字相同；
//! - **重投不写第二条**：同一句话再进来一次，流里仍是一行——「收到过没有」由库回答；
//! - **接过手就不在收件台上**：两种成立的读法都要认——任务行带着 `input.intent_id`
//!   （planner 派生出待办时写下的），或者一条 `intent_triaged` 事件（分诊那条路写下的）。
//!   只认其中一种时，另一条路上已经做掉的活会在收件台上永远压着。
//!
//! 第三条是这整条路存在的理由：没有它，planner 的每一次调用都会把同一条意图再分解
//! 一遍，而分解出来的待办会越积越多。两处读的是同一个键（`INTENT_ID_KEY`），所以
//! 这里写的任务行走的是产品自己的任务存储（`dag_set_task`），不是手写的 INSERT——手写
//! 的那一份只能证明这条 SQL 认得自己。
//!
//! 默认忽略，要 `COGNEVA_TEST_DATABASE_URL`。

mod common;

use cog_core::contract::intent_events::{IntentReader, IntentRow};
use cog_storage::postgres::intent_events::IntentEventStore;

const WORKSPACE: &str = "probe-intent-desk";

#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn an_intent_stops_being_undispatched_once_a_task_carries_its_identity() {
    let url = cog_test_support::database_url();
    let schema = cog_test_support::own_schema(&url, "intent_receipt_desk").await;
    let pool = cog_test_support::schema_pool(&url, &schema).await;
    // 任务那一侧的表由产品自己的 DDL 建；事件流那张由迁移建。这里不手抄一份列清单，
    // 手抄的那份只能证明这条 SQL 认得自己。
    let backend = cog_storage::PostgresStateBackend::new(pool.clone());
    backend.init_schema().await.expect("任务那一侧的表建出来");
    common::apply_migration_files(
        &pool,
        &[
            "117_event_stream.up.sql",
            "119_event_payload_is_json.up.sql",
            // 收件台问「这条身份有没有一条任务带着它」；`task_defined.intent_id`
            // 是这一版加上来的生成列（迁移 127），不应用它，那一问不成立。
            "127_intent_columns.up.sql",
            // 写口落 `recorded_at`（迁移 129）：不应用它，每次 append 都撞「列不存在」。
            "129_event_envelope_position.up.sql",
            "130_event_session_id.up.sql",
        ],
    )
    .await;

    let stream: std::sync::Arc<dyn cog_core::EventStore> = std::sync::Arc::new(
        cog_storage::postgres::event_log::EventLogStore::new(pool.clone(), WORKSPACE),
    );
    let desk = IntentEventStore::new(pool.clone());
    let mut row = IntentRow::new("chat", "owner", "", "把编不过的那三个 crate 修好", None);
    row.event_id = "01INTENTRECEIPT000000000001".into();
    // 调用方给的幂等键：重投落在同一行。
    row.idempotency_key = Some("chat:session-7:3f2a".into());
    let arrival = row.event_id.clone();

    stream
        .append(cog_core::intent_received_event(&row, &arrival))
        .await
        .expect("意图落成一行");
    stream
        .append(cog_core::intent_received_event(&row, &arrival))
        .await
        .expect("重投不该报错");

    let open = desk.undispatched(64).await.expect("读收件台");
    assert_eq!(
        open.len(),
        1,
        "同一句意图重投之后收件台上不止一条：{open:?}"
    );
    assert_eq!(open[0].event_id, arrival);
    assert_eq!(open[0].text, row.text, "读回来的原文与写进去的不是同一段");

    // 派活：一条因果指向这条到达的事实把它从收件台拿走。
    for event in cog_core::intent_triaged_events(
        std::slice::from_ref(&arrival),
        "task",
        "派成了活",
        "task-1",
        "conversation",
        chrono::Utc::now(),
    ) {
        stream.append(event).await.expect("接手事件写进去");
    }

    let after = desk.undispatched(64).await.expect("再读一次收件台");
    assert!(
        after.is_empty(),
        "已经有一条接手事实指着 {arrival}，收件台上却还有：{after:?}"
    );

    // 另一条意图不受影响：收件台是按到达事件逐条回答的，不是「有任务就全清」。
    let mut other = IntentRow::new("chat", "owner", "", "再看一眼告警面", None);
    other.event_id = "01INTENTRECEIPT000000000002".into();
    let other_arrival = other.event_id.clone();
    stream
        .append(cog_core::intent_received_event(&other, &other_arrival))
        .await
        .expect("第二条意图");
    let rest = desk.undispatched(64).await.expect("读剩下的");
    assert_eq!(rest.len(), 1, "派出一条任务把别的意图也清掉了：{rest:?}");
    assert_eq!(rest[0].text, other.text);

    for event in cog_core::intent_triaged_events(
        std::slice::from_ref(&other_arrival),
        "talk",
        "只是话",
        "",
        "watcher",
        chrono::Utc::now(),
    ) {
        stream.append(event).await.expect("接手事件写进去");
    }
    let left = desk.undispatched(64).await.expect("再读一次");
    assert!(left.is_empty(), "接过手的意图还压在收件台上：{left:?}");
}
