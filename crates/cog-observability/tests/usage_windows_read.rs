//! Hourly usage reads from the event stream, against a live PostgreSQL.
//!
//! Ignored by default; needs a throwaway database via COGNEVA_TEST_DATABASE_URL.

mod common;

use chrono::{Duration, TimeZone, Utc};
use cog_observability::usage_store::LlmUsageStore;
use sqlx::PgPool;

use cog_test_support::database_url;

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn closed_hour_windows_are_read_from_llm_call_events() {
    let url = database_url();
    let pool = PgPool::connect(&url).await.expect("connect");
    let store = LlmUsageStore::connect(&url).await.expect("store");
    let runner = cog_test_support::SchemaTextRunner::new(pool.clone());
    store.init_schema(&runner).await.expect("schema");
    cog_test_support::event_stream(&pool).await;

    let tag = uuid::Uuid::new_v4();
    let actor = format!("window-read:{tag}");
    let upstream = format!("window-upstream:{tag}");
    let base = Utc.with_ymd_and_hms(2026, 2, 3, 1, 0, 0).unwrap();
    let record = common::call_record(&upstream, &actor, "ok", None, Some("task-1"), 100);
    // One event in the preceding partial hour, two in closed windows, one in
    // the trailing partial hour.
    for (index, offset) in [30i64, 90, 150, 195].into_iter().enumerate() {
        common::append_call(
            &pool,
            &record,
            &format!("window-row-{tag}-{index}"),
            base + Duration::minutes(offset),
        )
        .await;
    }

    let since = base + Duration::minutes(30);
    let until = base + Duration::minutes(200);
    let first_window = base + Duration::hours(1);
    let last_end = base + Duration::hours(3);

    let rolled = store
        .usage_by_actor_rolled(since, until)
        .await
        .expect("rolled read");
    assert_eq!(rolled.covered_since, Some(first_window));
    assert_eq!(rolled.covered_until, Some(last_end));
    let mine = rolled
        .rows
        .iter()
        .find(|r| r.actor == actor && r.upstream == upstream)
        .expect("the closed-window rows include this actor");
    assert_eq!(mine.calls, 2, "only the two closed-window events count");
    assert_eq!(mine.tokens_input, 200);

    let series = store.usage_series(since, until).await.expect("series read");
    assert_eq!(series.covered_since, Some(first_window));
    assert_eq!(series.covered_until, Some(last_end));
    assert!(series
        .rows
        .iter()
        .all(|r| r.window_start >= first_window && r.window_end <= last_end));
    let calls: i64 = series
        .rows
        .iter()
        .filter(|r| r.actor == actor && r.upstream == upstream)
        .map(|r| r.calls)
        .sum();
    assert_eq!(
        calls, 2,
        "the same closed windows are visible in the series"
    );

    let timeline = store
        .usage_windows(since, until)
        .await
        .expect("windows read");
    assert_eq!(timeline.covered_since, Some(first_window));
    assert_eq!(timeline.covered_until, Some(last_end));
    assert_eq!(timeline.rows.len(), 2, "one row per covered hour");
    assert_eq!(timeline.rows[0].window_start, first_window);
    assert_eq!(
        timeline.rows[1].window_start,
        first_window + Duration::hours(1)
    );
    assert_eq!(
        timeline.rows.iter().map(|row| row.calls).sum::<i64>(),
        2,
        "the same closed-window calls are summed into the timeline"
    );
    assert_eq!(
        timeline
            .rows
            .iter()
            .map(|row| row.tokens_input)
            .sum::<i64>(),
        200
    );
    assert!(timeline.rows.iter().all(|row| {
        row.top_actors
            .iter()
            .any(|top| top.actor == actor && top.tokens == 100)
    }));

    // No whole hour fits in this range: the reads report no coverage.
    let tiny = store
        .usage_by_actor_rolled(base + Duration::minutes(10), base + Duration::minutes(20))
        .await
        .expect("tiny read");
    assert!(tiny.covered_since.is_none() && tiny.covered_until.is_none());
    let tiny_series = store
        .usage_series(base + Duration::minutes(10), base + Duration::minutes(20))
        .await
        .expect("tiny series read");
    assert!(tiny_series.covered_since.is_none() && tiny_series.covered_until.is_none());
    let tiny_windows = store
        .usage_windows(base + Duration::minutes(10), base + Duration::minutes(20))
        .await
        .expect("tiny windows read");
    assert!(tiny_windows.covered_since.is_none() && tiny_windows.covered_until.is_none());
    assert!(tiny_windows.rows.is_empty());

    // A sub-second start is not an hour boundary: no partial hour may slip in.
    let subsecond = store
        .usage_by_actor_rolled(
            base,
            base + Duration::hours(1) + Duration::milliseconds(500),
        )
        .await
        .expect("subsecond read");
    assert_eq!(subsecond.covered_until, Some(base + Duration::hours(1)));
}
