//! The batch reads answer what the per-name reads answer, against a live
//! PostgreSQL.
//!
//! `/metrics` used to ask the store one question per series name. On a
//! deployment with a couple of hundred families that is a couple of hundred
//! round trips against the same database the application is using, and the
//! scrape's latency followed the database's instead of the exposition's. The
//! batch methods ask each kind once; this test is the contract that they are
//! not a cheaper approximation of the per-name answers.
//!
//! What it guards is the override, not the default: the default implementation
//! composes the per-name reads and would trivially agree with them. The
//! Postgres override answers with its own statements, whose grouping (by name,
//! then by label set) is exactly where a batch read can go wrong — two names
//! whose rows meet in one statement are where a mis-grouped answer becomes
//! visible. Two names, two label sets each, one histogram name, and one gauge
//! name exercise those boundaries.
//!
//! Ignored by default and needs `COGNEVA_TEST_DATABASE_URL` pointing at a
//! throwaway database:
//!
//! ```text
//! COGNEVA_TEST_DATABASE_URL=postgres://user:pw@127.0.0.1:5432/probe \
//!   cargo test -p cog-storage --test the_whole_exposition_reads_in_one_pass -- --ignored
//! ```
//!
//! Everything happens inside a schema of this run's own
//! ([`cog_test_support::own_schema`]), dropped at the end.

use std::collections::HashMap;

use cog_core::{MetricName, MetricSample, MetricType, MetricsBackend};
use cog_storage::PostgresMetricsBackend;

use cog_test_support::{database_url, drop_schema, own_schema, schema_pool};

fn labels(series: &str) -> HashMap<String, String> {
    HashMap::from([("series".to_string(), series.to_string())])
}

/// Every `(series, value)` pair of a sample set, for comparing two reads.
fn by_series(samples: &[MetricSample]) -> Vec<(String, f64)> {
    let mut out: Vec<(String, f64)> = samples
        .iter()
        .map(|sample| (sample.labels["series"].clone(), sample.value))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[tokio::test]
#[ignore = "needs COGNEVA_TEST_DATABASE_URL"]
async fn the_whole_exposition_reads_in_one_pass() {
    let url = database_url();
    let schema = own_schema(&url, "whole_exposition").await;
    let pool = schema_pool(&url, &schema).await;
    let backend = PostgresMetricsBackend::new(pool.clone());
    backend.init_schema().await.unwrap();

    // Two counter names, two label sets each, so a grouping that keys on the
    // label set alone (or on the name alone) shows up as a wrong answer.
    for (name, base) in [
        ("probe_counter_a_total", 1.0),
        ("probe_counter_b_total", 100.0),
    ] {
        for (series, delta) in [("0", 2.0), ("1", 7.0)] {
            backend
                .record_counter(
                    MetricName::for_tests_only(name),
                    base + delta,
                    labels(series),
                )
                .await
                .unwrap();
        }
    }
    // Gauges: the newest sample per label set, not the last write per name.
    for (name, first, second) in [("probe_gauge_a", 5.0, 9.0), ("probe_gauge_b", 50.0, 90.0)] {
        for (series, value) in [("0", first), ("1", second)] {
            backend
                .record_gauge(MetricName::for_tests_only(name), value, labels(series))
                .await
                .unwrap();
        }
    }
    // One histogram, two label sets.
    for (series, observations) in [("0", 3), ("1", 4)] {
        for _ in 0..observations {
            backend
                .record_histogram(
                    MetricName::for_tests_only("probe_latency_ms"),
                    10.0,
                    labels(series),
                )
                .await
                .unwrap();
        }
    }

    // The batch reads, and the per-name reads they replace, over the same
    // store. `flush_pending` runs inside each read, so the writes above are
    // visible to both.
    let counters_all = backend.counter_totals_all().await.unwrap();
    let mut counters_all = counters_all;
    counters_all.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        counters_all
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>(),
        vec![
            "probe_counter_a_total".to_string(),
            "probe_counter_b_total".to_string()
        ],
        "each name must come back once, grouped apart"
    );
    for (name, samples) in &counters_all {
        let base = if name == "probe_counter_a_total" {
            1.0
        } else {
            100.0
        };
        assert_eq!(
            by_series(samples),
            vec![("0".to_string(), base + 2.0), ("1".to_string(), base + 7.0)],
            "{name} must carry both label sets with their own totals"
        );
        let per_name = backend.query_counter_totals(name).await.unwrap();
        assert_eq!(
            by_series(samples),
            by_series(&per_name),
            "the batch answer for {name} must equal the per-name answer"
        );
    }

    let gauges_all = backend.gauge_latest_all().await.unwrap();
    let mut gauges_all = gauges_all;
    gauges_all.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        gauges_all
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>(),
        vec!["probe_gauge_a".to_string(), "probe_gauge_b".to_string()]
    );
    for (name, samples) in &gauges_all {
        assert_eq!(
            samples.len(),
            2,
            "{name} must answer one newest sample per label set"
        );
        assert_eq!(
            by_series(samples),
            by_series(&backend.query_gauge_latest(name).await.unwrap()),
            "the batch answer for {name} must equal the per-name answer"
        );
    }

    let histograms_all = backend.histogram_totals_all().await.unwrap();
    assert_eq!(histograms_all.len(), 1);
    let (name, totals) = &histograms_all[0];
    assert_eq!(name, "probe_latency_ms");
    let mut counts: Vec<(String, u64)> = totals
        .iter()
        .map(|totals| (totals.labels["series"].clone(), totals.count))
        .collect();
    counts.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        counts,
        vec![("0".to_string(), 3), ("1".to_string(), 4)],
        "each label set's observation count must land in its own series"
    );
    let per_name = backend.query_histogram_totals(name).await.unwrap();
    let mut per_name_counts: Vec<(String, u64)> = per_name
        .iter()
        .map(|totals| (totals.labels["series"].clone(), totals.count))
        .collect();
    per_name_counts.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(counts, per_name_counts, "batch and per-name must agree");

    // The names the per-name listing would answer are exactly the names the
    // batch carries: a batch that dropped one would still pass a comparison of
    // the groups it did return.
    let counter_names = backend
        .list_metric_names(MetricType::Counter)
        .await
        .unwrap();
    let batch_names: Vec<String> = counters_all.into_iter().map(|(name, _)| name).collect();
    assert_eq!(batch_names, counter_names);

    drop(backend);
    drop(pool);
    drop_schema(&url, &schema).await;
}
