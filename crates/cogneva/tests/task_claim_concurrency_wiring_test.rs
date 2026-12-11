//! The in-flight execution bound's deployment face: the process reads a name,
//! and the deployment must leave that name **absent** so the window derives it.
//!
//! The failure this test first caught was the opposite: the bound was a constant
//! `4` in `task_executor_router` and the deployment had no way to move it. The
//! chart then shipped the name with `0`, the sentinel that also means "derive".
//! That reads as an entry while changing nothing — a second spelling of the same
//! absence, and the one that will be edited next time somebody reads the chart
//! and believes the deployment chooses the bound.
//!
//! The contract now is one-sided: the name is written into the ConfigMap only
//! for a pinned positive bound (an override, which this deployment does not
//! use). Absence is the normal shape, and the reading keeps `source` so a pinned
//! number and a derived one never look the same on the page.
//!
//! The static `deploy/k3s/` manifest is the parity baseline and the GitOps pull
//! target; it goes through no helm. It must agree with the chart about the
//! absence, or the same deployment behaves differently depending on how it was
//! delivered.

use crate::common;

use common::routes::read_repo;

const CHART_CONFIGMAP: &str = "deploy/helm/cogneva/templates/configmap.yaml";
const K3S_CONFIGMAP: &str = "deploy/k3s/configmap.yaml";

fn written(template: &str, name: &str) -> Option<String> {
    template
        .lines()
        .find(|line| line.trim_start().starts_with(&format!("{name}:")))
        .map(|line| line.to_string())
}

/// The chart must not write the name: absence is what asks for the derived bound.
#[test]
fn the_chart_leaves_the_claim_bound_to_its_reading() {
    let template = read_repo(CHART_CONFIGMAP);
    for name in [
        cog_orchestrator::task_executor_router::CLAIM_CONCURRENCY_ENV,
        cog_orchestrator::task_executor_router::LOCAL_CLAIM_CONCURRENCY_ENV,
    ] {
        if let Some(line) = written(&template, name) {
            // A positive pin is still expressible; it just has to be a real
            // override rather than the `0`/empty sentinel spelled out again.
            let pinned = cog_orchestrator::task_executor_router::claim_concurrency_override(
                line.rsplit(':')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .trim_matches('"'),
            );
            assert!(
                matches!(pinned, Ok(Some(n)) if n > 0),
                "{name} 写进 ConfigMap 时只能是正数覆盖位；这一行是 {line:?}，\
                 而 0/空串只是把「缺席」换了一个写法"
            );
        }
    }
}

/// The static path must agree with the chart — same absence, same behaviour.
#[test]
fn the_k3s_static_configmap_agrees_about_the_absence() {
    let template = read_repo(K3S_CONFIGMAP);
    for name in [
        cog_orchestrator::task_executor_router::CLAIM_CONCURRENCY_ENV,
        cog_orchestrator::task_executor_router::LOCAL_CLAIM_CONCURRENCY_ENV,
    ] {
        if let Some(line) = written(&template, name) {
            let pinned = cog_orchestrator::task_executor_router::claim_concurrency_override(
                line.rsplit(':')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .trim_matches('"'),
            );
            assert!(
                matches!(pinned, Ok(Some(n)) if n > 0),
                "deploy/k3s/configmap.yaml 里的 {name} 不是正数覆盖位：{line:?}——\
                 静态清单与 chart 在这里必须同形"
            );
        }
    }
}
