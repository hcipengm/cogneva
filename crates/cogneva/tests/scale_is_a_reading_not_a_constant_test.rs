//! principle: feedback_no_hardcoding_config_surface
//!
//! Replica count is derived by the same placement solver as node placement,
//! from measured total demand and measured per-replica capacity. The rendered
//! workloads carry no second replica-control surface and no HPA bounds.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use cog_reflection::placement::{discover_placement, solve, HostFacts, PlacementError, UnitFacts};

use crate::common;

use common::routes::{rendered_root, repo_root};

fn one_host() -> HostFacts {
    HostFacts {
        id: "h-a".into(),
        capacity: BTreeMap::from([("cpu_millicores".into(), Some(100_000))]),
        pinned_peak: BTreeMap::from([("cpu_millicores".into(), Some(0))]),
        exclusive: BTreeSet::new(),
        devices: BTreeSet::new(),
        local_volumes: BTreeSet::new(),
        labels: BTreeMap::new(),
        taints: BTreeSet::new(),
    }
}

fn executor_unit(total: Option<u64>, per_replica: Option<u64>) -> UnitFacts {
    UnitFacts {
        id: "Deployment/executor".into(),
        replicas: 1,
        total_demand: total,
        capacity_per_replica: per_replica,
        demand: BTreeMap::from([("cpu_millicores".into(), 100)]),
        required_devices: BTreeSet::new(),
        required_volumes: BTreeSet::new(),
        required_labels: BTreeMap::new(),
        required_peer: None,
        loss_by_host: BTreeMap::new(),
        pinned_replicas: BTreeMap::new(),
    }
}

fn solved_replicas(total: Option<u64>, per_replica: Option<u64>) -> Result<u64, PlacementError> {
    let problem = discover_placement(
        &[one_host()],
        &[executor_unit(total, per_replica)],
        &BTreeMap::new(),
    );
    solve(&problem).map(|solution| solution.unit_replicas[0].replicas)
}

/// 十千份活、一副 8 条位子：一千二百五十副；需求翻倍，目标翻倍。
#[test]
fn ten_thousand_pieces_of_work_buy_more_replicas_not_a_longer_queue() {
    assert_eq!(solved_replicas(Some(10_000), Some(8)), Ok(1_250));
    assert_eq!(solved_replicas(Some(20_000), Some(8)), Ok(2_500));
}

/// 除数是副本自己量出来的位子数：同一千份活，4 条与 16 条位子给出不同答案。
#[test]
fn the_divisor_is_what_a_replica_measured_not_a_constant_somebody_liked() {
    assert_eq!(solved_replicas(Some(1_000), Some(4)), Ok(250));
    assert_eq!(solved_replicas(Some(1_000), Some(16)), Ok(63));
}

/// 一副副本说不出位子数时，求解器拒绝猜测，不回落默认数。
#[test]
fn a_replica_that_cannot_say_its_slots_leaves_no_target() {
    assert!(matches!(
        solved_replicas(Some(1_000), None),
        Err(PlacementError::Unmeasured { .. })
    ));
    assert!(matches!(
        solved_replicas(Some(1_000), Some(0)),
        Err(PlacementError::Unmeasured { .. })
    ));
}

/// 渲染交付里没有第二套副本控制面，也没有静态副本数。
#[test]
fn rendered_workloads_carry_no_replica_control_annotations_or_seed_count() {
    let mut offenders = Vec::new();
    for file in files_under(&rendered_root()) {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        for needle in [
            "cogneva.io/replica-policy",
            "cogneva.io/site-floor",
            "maxReplicas:",
            "max_replicas:",
        ] {
            if text.contains(needle) {
                offenders.push(format!("{}: {needle}", file.display()));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "rendered deliveries still carry a second replica control surface: {offenders:#?}"
    );

    let sandbox = std::fs::read_to_string(repo_root().join("crates/cogneva/src/render/sandbox.rs"))
        .expect("renderer sandbox source readable");
    assert!(!sandbox.contains("SANDBOX_SEED_REPLICAS"));
    assert!(!sandbox.contains("replica-policy"));
    assert!(!sandbox.contains("site-floor"));
}

/// 渲染交付里没有带固定上下界的 HPA。
#[test]
fn no_rendered_workload_carries_an_hpa_or_a_max_replica_cap() {
    let mut offenders = Vec::new();
    for file in files_under(&rendered_root()) {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            if line.starts_with("maxReplicas:") || line.starts_with("max_replicas:") {
                offenders.push(format!("{}: {}", file.display(), line));
            }
        }
        if text
            .to_ascii_lowercase()
            .contains("kind: horizontalpodautoscaler")
        {
            offenders.push(format!(
                "{} renders a HorizontalPodAutoscaler",
                file.display()
            ));
        }
    }
    assert!(
        offenders.is_empty(),
        "HPA bounds and max-replica caps must be gone from rendered deliveries: {offenders:#?}"
    );
}

fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out
}
