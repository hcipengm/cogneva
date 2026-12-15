//! A release build finishes in the evolution process; the output face runs in
//! another process. The shared metrics store is what makes that ending visible
//! there after the writer process is gone.

use std::sync::Arc;
use std::time::Duration;

use cog_core::types::task::EvolutionIntent;
use cog_reflection::evolution_build_readings::{
    build_outcomes_from_metrics, BuildEnding, EvolutionBuildReadings,
};
use cog_test_support::MemoryMetricsBackend;

#[tokio::test]
async fn a_build_that_finished_in_another_process_is_visible() {
    let backend = Arc::new(MemoryMetricsBackend::new());
    let writer = EvolutionBuildReadings::new().with_metrics_backend(backend.clone());
    writer.record(
        "chg-1",
        Some(EvolutionIntent::SelfEvolution),
        BuildEnding::Built(Duration::from_secs(7)),
        None,
    );

    // A fresh reader stands for the other process: its local window is empty,
    // so anything it sees came through the shared store.
    let _reader = EvolutionBuildReadings::new();
    let mut seen = None;
    for _ in 0..200 {
        let totals = build_outcomes_from_metrics(backend.as_ref())
            .await
            .expect("the shared outcome counter reads");
        if totals.total > 0 {
            seen = Some(totals);
            break;
        }
        tokio::task::yield_now().await;
    }
    let totals = seen.expect("the build outcome published from another process is visible");
    assert_eq!(totals.built, 1, "{totals:?}");
    assert_eq!(totals.total, 1, "{totals:?}");
}
