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

use common::routes::{read, read_repo, rendered_root, walk};
use common::yaml::docs;

const K3S_CONFIGMAP: &str = "deploy/k3s/configmap.yaml";

fn written(template: &str, name: &str) -> Option<String> {
    template
        .lines()
        .find(|line| line.trim_start().starts_with(&format!("{name}:")))
        .map(|line| line.to_string())
}

/// The rendered ConfigMaps must not write the name: absence is what asks for the derived bound.
#[test]
fn the_rendered_config_leaves_the_claim_bound_to_its_reading() {
    let root = rendered_root();
    let mut dirs: Vec<_> = std::fs::read_dir(&root)
        .unwrap_or_else(|e| panic!("{}: {e}", root.display()))
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    let mut checked_profiles = 0usize;
    for dir in dirs {
        checked_profiles += 1;
        let mut files = Vec::new();
        walk(&dir, &["yaml", "yml"], &mut files);
        files.sort();
        let mut saw_configmap = false;
        for path in files {
            let text = read(&path);
            for doc in docs(&text, &path.display().to_string()) {
                if doc["kind"].as_str() != Some("ConfigMap")
                    || doc["metadata"]["name"].as_str() != Some(cog_core::topology::ENV_CONFIGMAP)
                {
                    continue;
                }
                saw_configmap = true;
                for name in [
                    cog_orchestrator::task_executor_router::CLAIM_CONCURRENCY_ENV,
                    cog_orchestrator::task_executor_router::LOCAL_CLAIM_CONCURRENCY_ENV,
                ] {
                    if let Some(value) = doc["data"][name].as_str() {
                        let pinned =
                            cog_orchestrator::task_executor_router::claim_concurrency_override(
                                value,
                            );
                        assert!(
                            matches!(pinned, Ok(Some(n)) if n > 0),
                            "{} 把 {name}={value:?} 写进了 ConfigMap：只有正数覆盖位才该出现，\
                             0/空串只是把「缺席」换了一个写法",
                            path.display()
                        );
                    }
                }
            }
        }
        assert!(
            saw_configmap,
            "{} 没有渲染出 {} ConfigMap：判据没有题目",
            dir.display(),
            cog_core::topology::ENV_CONFIGMAP
        );
    }
    assert!(
        checked_profiles >= 3,
        "只检查了 {checked_profiles} 个渲染 profile"
    );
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
