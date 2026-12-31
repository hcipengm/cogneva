use std::collections::{BTreeMap, BTreeSet};

use cog_reflection::placement::{
    discover_placement, plan_reflow, solve, HostFacts, Hysteresis, PlacementError,
    PlacementProblem, UnitFacts,
};

fn host(id: &str, cpu: u64) -> HostFacts {
    HostFacts {
        id: id.into(),
        capacity: BTreeMap::from([("cpu".to_string(), Some(cpu))]),
        pinned_peak: BTreeMap::from([("cpu".to_string(), Some(0))]),
        ..Default::default()
    }
}

fn problem(hosts: &[HostFacts], replicas: u64) -> PlacementProblem {
    let units = vec![UnitFacts {
        id: "w".into(),
        replicas,
        demand: BTreeMap::from([("cpu".to_string(), 1)]),
        ..Default::default()
    }];
    discover_placement(hosts, &units, &BTreeMap::new())
}

#[test]
fn same_solver_scales_up_and_down_and_allows_zero() {
    let hosts = vec![host("h-a", 8), host("h-b", 8)];
    let two = solve(&problem(&hosts, 2)).unwrap();
    assert_eq!(two.count("w", "h-a"), 1);
    assert_eq!(two.count("w", "h-b"), 1);

    let four = solve(&problem(&hosts, 4)).unwrap();
    assert_eq!(four.count("w", "h-a"), 2);
    assert_eq!(four.count("w", "h-b"), 2);

    let one = solve(&problem(&hosts, 1)).unwrap();
    assert_eq!(one.slots.len(), 1);

    let zero = solve(&problem(&hosts, 0)).unwrap();
    assert!(zero.slots.is_empty(), "no permanent floor");
}

#[test]
fn host_exit_moves_assignments_and_rejoin_restores_balance() {
    let both = vec![host("h-a", 4), host("h-b", 4)];
    let initial = solve(&problem(&both, 4)).unwrap();
    assert_eq!(initial.count("w", "h-a"), 2);

    let only_a = vec![host("h-a", 4)];
    let exited = solve(&problem(&only_a, 4)).unwrap();
    assert_eq!(exited.count("w", "h-a"), 4);
    assert_eq!(exited.count("w", "h-b"), 0);

    let returned = solve(&problem(&both, 4)).unwrap();
    assert_eq!(returned.count("w", "h-a"), 2);
    assert_eq!(returned.count("w", "h-b"), 2);
}

#[test]
fn hysteresis_derives_from_measured_fluctuation_and_gates_migrations() {
    let hosts = vec![host("h-a", 4), host("h-b", 4)];
    let prev = solve(&problem(&hosts, 2)).unwrap();
    let next = solve(&problem(&hosts, 4)).unwrap();
    assert_ne!(prev.canonical, next.canonical);

    let quiet = Hysteresis::derive(&[10, 25, 10], &[100, 110, 125]).unwrap();
    let noisy = Hysteresis::derive(&[10, 60, 10], &[100, 110, 125]).unwrap();
    assert!(quiet.noise_band < noisy.noise_band);
    assert_eq!(quiet.confirm_samples, 2);

    assert!(!plan_reflow(&prev, &next, &[11, 11], &quiet));
    assert!(plan_reflow(&prev, &next, &[20, 20], &quiet));
    assert!(!plan_reflow(&prev, &next, &[20, 20], &noisy));
    assert!(!plan_reflow(&prev, &prev, &[100, 100], &quiet));
}

#[test]
fn local_volume_constraint_keeps_work_on_its_host() {
    let mut a = host("h-a", 4);
    a.local_volumes.insert("vol".into());
    let b = host("h-b", 4);
    let mut unit = UnitFacts {
        id: "w".into(),
        replicas: 2,
        demand: BTreeMap::from([("cpu".to_string(), 1)]),
        ..Default::default()
    };
    unit.required_volumes = BTreeSet::from(["vol".into()]);
    let problem = discover_placement(&[a, b], &[unit.clone()], &BTreeMap::new());
    let solution = solve(&problem).unwrap();
    assert_eq!(solution.count("w", "h-a"), 2);

    let only_b = discover_placement(&[host("h-b", 4)], &[unit], &BTreeMap::new());
    assert!(solve(&only_b).is_err());
}

#[test]
fn replica_count_is_derived_from_measured_demand_and_per_replica_capacity() {
    let hosts = vec![host("h-a", 8), host("h-b", 8)];
    let mut unit = UnitFacts {
        id: "w".into(),
        demand: BTreeMap::from([("cpu".to_string(), 1)]),
        total_demand: Some(1_000),
        capacity_per_replica: Some(8),
        ..Default::default()
    };
    let one = solve(&discover_placement(
        &hosts,
        &[unit.clone()],
        &BTreeMap::new(),
    ))
    .unwrap();
    assert_eq!(one.unit_replicas[0].replicas, 125);
    assert_eq!(one.slots.len(), 125);

    unit.total_demand = Some(4_000);
    let more = solve(&discover_placement(
        &hosts,
        &[unit.clone()],
        &BTreeMap::new(),
    ))
    .unwrap();
    assert_eq!(
        more.unit_replicas[0].replicas, 500,
        "demand doubles the count"
    );

    unit.total_demand = Some(0);
    let zero = solve(&discover_placement(
        &hosts,
        &[unit.clone()],
        &BTreeMap::new(),
    ))
    .unwrap();
    assert_eq!(
        zero.unit_replicas[0].replicas, 0,
        "measured zero scales to zero"
    );
    assert!(zero.slots.is_empty());

    unit.total_demand = Some(1_000);
    unit.capacity_per_replica = Some(16);
    let wider = solve(&discover_placement(
        &hosts,
        &[unit.clone()],
        &BTreeMap::new(),
    ))
    .unwrap();
    assert_eq!(
        wider.unit_replicas[0].replicas, 63,
        "capacity changes the divisor"
    );

    unit.capacity_per_replica = None;
    assert!(matches!(
        solve(&discover_placement(&hosts, &[unit], &BTreeMap::new())),
        Err(PlacementError::Unmeasured { .. })
    ));
}
