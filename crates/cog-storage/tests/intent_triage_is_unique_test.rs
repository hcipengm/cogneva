//! One arrival has one `intent_triaged` fact, across writers and processes.
//!
//! The fact table is partitioned, so uniqueness is claimed in
//! `cogneva_intent_triage` by arrival event id. A second writer (different
//! writer name, different idempotency key) must not be able to add a second
//! triage for the same arrival.
//!
//! Ignored by default; needs `COGNEVA_TEST_DATABASE_URL`.

mod common;

use chrono::Utc;
use cog_core::{EventPayload, FactEvent, IntentTriagedFact};
use cog_storage::postgres::event_log::EventLogStore;

use cog_test_support::database_url;

fn triage(event_id: &str, arrival: &str, task_id: &str) -> FactEvent {
    let mut event = FactEvent::new(EventPayload::IntentTriaged(IntentTriagedFact {
        decision: "task".into(),
        reason: "probe".into(),
        delivers: "unstated".into(),
        task_id: task_id.into(),
        causation: Some(arrival.into()),
        actor: "probe".into(),
    }));
    event.event_id = Some(event_id.into());
    event.at = Some(Utc::now());
    event
}

#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn a_second_writer_cannot_add_a_second_triage_for_the_same_arrival() {
    let url = database_url();
    common::migrate_once(&url, 97_171).await;
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to the throwaway database");
    let suffix = uuid::Uuid::new_v4().to_string();
    let arrival = format!("intent-arrival-{suffix}");
    let first_id = format!("triage-first-{suffix}");
    let second_id = format!("triage-second-{suffix}");
    let writer_a: std::sync::Arc<dyn cog_core::EventStore> =
        std::sync::Arc::new(EventLogStore::new(pool.clone(), "probe-a"));
    let writer_b: std::sync::Arc<dyn cog_core::EventStore> =
        std::sync::Arc::new(EventLogStore::new(pool.clone(), "probe-b"));

    writer_a
        .append(triage(&first_id, &arrival, "work-a"))
        .await
        .expect("first triage");
    writer_b
        .append(triage(&second_id, &arrival, "work-b"))
        .await
        .expect("duplicate append is dropped without error");
    assert_eq!(
        writer_b.intent_triage_event_id(&arrival).await.unwrap(),
        Some(first_id.clone()),
        "the existing triage id is what a reader looking for one answer gets"
    );
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*)::BIGINT FROM cogneva_event \
          WHERE kind = 'intent_triaged' AND causation_id = $1",
    )
    .bind(&arrival)
    .fetch_one(&pool)
    .await
    .expect("count triage facts");
    assert_eq!(count, 1, "one arrival, one intent_triaged fact");
    sqlx::query("DELETE FROM cogneva_event WHERE causation_id = $1")
        .bind(&arrival)
        .execute(&pool)
        .await
        .ok();
    sqlx::query("DELETE FROM cogneva_intent_triage WHERE arrival_event_id = $1")
        .bind(&arrival)
        .execute(&pool)
        .await
        .ok();
}
