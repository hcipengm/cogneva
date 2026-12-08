//! 分区的边界不改变「一条事实一行、一次重试不写第二遍」。
//!
//! 时间分区之后，两个全局唯一键（`event_id` 与 `(writer, idempotency_key)`）不能
//! 留在分区表上；它们住在 `cogneva_event_identity`，写入口先占槽、再写事实。这条
//! 用例扮的就是跨月重放：同一条事实的 `at` 落在另一个月（另一张分区），身份仍是
//! 那一条；另一条事实顶着同一把幂等键也要被挡下。
//!
//! 默认忽略，需要 `COGNEVA_TEST_DATABASE_URL` 指向一次性的库。

mod common;

use chrono::{TimeZone, Utc};
use cog_core::EventLog;
use cog_storage::postgres::event_log::EventLogStore;

use cog_test_support::database_url;

fn envelope(event_id: &str, at: chrono::DateTime<Utc>, key: &str) -> cog_core::EnvelopeFields {
    cog_core::EnvelopeFields {
        event_id: event_id.to_string(),
        at,
        kind: "intent_received".to_string(),
        step: "received".to_string(),
        payload_version: 1,
        agent_id: "probe-agent".to_string(),
        task_id: None,
        causation_id: None,
        idempotency_key: key.to_string(),
        session: None,
        workspace: None,
        writer: "partition-probe".to_string(),
        attributes: "{}".to_string(),
    }
}

#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn a_replay_across_month_partitions_writes_nothing_twice() {
    let url = database_url();
    common::migrate_once(&url, 97_151).await;
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to the throwaway database");
    let store = EventLogStore::new(pool.clone(), "partition-probe");

    // 上一次失败的跑法可能把探针行留在 DEFAULT 里：建分区时它会撞「DEFAULT 里已有
    // 越界行」。先清掉这一支自己上次留下的行，再建分区。
    sqlx::raw_sql(
        "DELETE FROM cogneva_event WHERE writer = 'partition-probe'; \
         DELETE FROM cogneva_event_identity WHERE writer = 'partition-probe'",
    )
    .execute(&pool)
    .await
    .expect("a clean slate for this run");

    // 空库上迁移只建得出 DEFAULT：真实的部署在迁移那一刻就有这几个月的数据。
    // 这里把要用的两个月显式建出来，否则两条事实都落进 DEFAULT——分区这条路
    // 就没被走到，断言也就证明不了「跨分区仍然去重」。
    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS cogneva_event_2026_11 \
             PARTITION OF cogneva_event FOR VALUES FROM ('2026-11-01 00:00:00+00') \
             TO ('2026-12-01 00:00:00+00'); \
         CREATE TABLE IF NOT EXISTS cogneva_event_2026_12 \
             PARTITION OF cogneva_event FOR VALUES FROM ('2026-12-01 00:00:00+00') \
             TO ('2027-01-01 00:00:00+00')",
    )
    .execute(&pool)
    .await
    .expect("the two month partitions");

    let suffix = uuid::Uuid::new_v4().to_string();
    let first_id = format!("partition-probe-a-{suffix}");
    let second_id = format!("partition-probe-b-{suffix}");
    let replay_id = format!("partition-probe-replay-{suffix}");
    let collision_id = format!("partition-probe-collision-{suffix}");
    let key_a = format!("probe-key-a-{suffix}");
    let key_b = format!("probe-key-b-{suffix}");

    let november = Utc.with_ymd_and_hms(2026, 11, 15, 12, 0, 0).unwrap();
    let december = Utc.with_ymd_and_hms(2026, 12, 15, 12, 0, 0).unwrap();

    store
        .append(envelope(&first_id, november, &key_a))
        .await
        .expect("the November fact");
    store
        .append(envelope(&second_id, december, &key_b))
        .await
        .expect("the December fact");

    // 同一条事实被重放：同一把幂等键，`at` 却落在另一张分区上。身份表在写之前
    // 就挡住了它；挡住的是这个 `event_id`，不是碰巧同一个月。
    store
        .append(envelope(&replay_id, december, &key_a))
        .await
        .expect("a replay is not an error");
    // 另一条事实顶着同一把键：同样不写第二遍。
    store
        .append(envelope(&collision_id, november, &key_a))
        .await
        .expect("a key collision is not an error");

    let rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cogneva_event WHERE writer = 'partition-probe' \
         AND event_id = ANY($1)",
    )
    .bind(vec![
        first_id.clone(),
        second_id.clone(),
        replay_id.clone(),
        collision_id.clone(),
    ])
    .fetch_one(&pool)
    .await
    .expect("count the facts");
    assert_eq!(rows, 2, "a replay or a key collision wrote a second fact");

    let months: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT tableoid::regclass::text FROM cogneva_event \
         WHERE writer = 'partition-probe' AND event_id = ANY($1) ORDER BY 1",
    )
    .bind(vec![first_id.clone(), second_id.clone()])
    .fetch_all(&pool)
    .await
    .expect("which partitions took the rows");
    assert_eq!(
        months.len(),
        2,
        "the two facts did not land in two partitions: {months:?}"
    );

    let identity: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM cogneva_event_identity WHERE writer = 'partition-probe' \
         AND event_id = ANY($1)",
    )
    .bind(vec![
        first_id.clone(),
        second_id.clone(),
        replay_id.clone(),
        collision_id.clone(),
    ])
    .fetch_one(&pool)
    .await
    .expect("count the identity rows");
    assert_eq!(identity, 2, "the identity table kept a replay's slot");

    // 这一跑自己的行不留：库里其他用例读同一张表。
    sqlx::query("DELETE FROM cogneva_event WHERE writer = 'partition-probe'")
        .execute(&pool)
        .await
        .expect("drop this run's facts");
    sqlx::query("DELETE FROM cogneva_event_identity WHERE writer = 'partition-probe'")
        .execute(&pool)
        .await
        .expect("drop this run's identities");
}
