use std::collections::{BTreeMap, BTreeSet};

use cog_reflection::placement::{
    solve, HostObservation, PlacementError, PlacementProblem, UnitObservation,
};

fn problem() -> PlacementProblem {
    PlacementProblem {
        hosts: vec![
            HostObservation {
                id: "h-b".into(),
                capacity: BTreeMap::from([("cpu".into(), Some(2))]),
                pinned_peak: BTreeMap::from([("cpu".into(), Some(0))]),
                exclusive: BTreeSet::new(),
            },
            HostObservation {
                id: "h-a".into(),
                capacity: BTreeMap::from([("cpu".into(), Some(1))]),
                pinned_peak: BTreeMap::from([("cpu".into(), Some(0))]),
                exclusive: BTreeSet::new(),
            },
        ],
        units: vec![UnitObservation {
            id: "w".into(),
            replicas: 3,
            total_demand: None,
            capacity_per_replica: None,
            demand: BTreeMap::from([("cpu".into(), 1)]),
            feasible_hosts: BTreeSet::from(["h-a".into(), "h-b".into()]),
            loss_by_host: BTreeMap::new(),
            pinned_replicas: BTreeMap::new(),
        }],
    }
}

#[test]
fn same_snapshot_gives_byte_identical_output() {
    let first = solve(&problem()).unwrap();
    let second = solve(&problem()).unwrap();
    assert_eq!(first.canonical, second.canonical);
    assert_eq!(first.slots, second.slots);
    assert_eq!(first.count("w", "h-a"), 1);
    assert_eq!(first.count("w", "h-b"), 2);
}

#[test]
fn exact_result_matches_exhaustive_reference() {
    let problem = problem();
    let solution = solve(&problem).unwrap();
    let mut best = None;
    for a in 0..=3u64 {
        let b = 3 - a;
        let ratio = (a.max(b) as f64) / 2.0;
        let candidate = (ratio, a, b);
        if best.is_none_or(|current: (f64, u64, u64)| candidate.0 < current.0) {
            best = Some(candidate);
        }
    }
    let (_, a, b) = best.unwrap();
    assert_eq!(solution.count("w", "h-a"), a);
    assert_eq!(solution.count("w", "h-b"), b);
}

#[test]
fn equal_objective_ties_break_by_stable_host_identity() {
    let mut p = problem();
    p.hosts[0].capacity.insert("cpu".into(), Some(1));
    p.units[0].replicas = 1;
    let solution = solve(&p).unwrap();
    assert_eq!(solution.count("w", "h-a"), 1);
    assert_eq!(solution.count("w", "h-b"), 0);
}

#[test]
fn measured_loss_outranks_balance_and_unmeasured_input_is_refused() {
    let mut p = problem();
    p.hosts[0].capacity.insert("cpu".into(), Some(8));
    p.hosts[1].capacity.insert("cpu".into(), Some(8));
    p.units[0].loss_by_host = BTreeMap::from([("h-b".into(), 0), ("h-a".into(), 10)]);
    let solution = solve(&p).unwrap();
    assert_eq!(solution.count("w", "h-b"), 3);
    assert_eq!(solution.loss_seconds, 0);

    let mut absent = problem();
    absent.units[0].demand.clear();
    assert!(matches!(
        solve(&absent),
        Err(PlacementError::Unmeasured { .. })
    ));
}
