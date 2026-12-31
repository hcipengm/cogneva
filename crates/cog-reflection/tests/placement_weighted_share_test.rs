use std::collections::{BTreeMap, BTreeSet};

use cog_reflection::placement::{
    discover_placement, solve, HostFacts, PlacementProblem, UnitFacts, UnitObservation,
};

fn host(id: &str, capacity: &[(&str, u64)], pinned: &[(&str, u64)]) -> HostFacts {
    HostFacts {
        id: id.into(),
        capacity: capacity
            .iter()
            .map(|(d, v)| ((*d).to_string(), Some(*v)))
            .collect(),
        pinned_peak: pinned
            .iter()
            .map(|(d, v)| ((*d).to_string(), Some(*v)))
            .collect(),
        ..Default::default()
    }
}

#[test]
fn more_capacity_takes_more_replicas_proportionally() {
    let hosts = vec![
        host("h-a", &[("cpu", 4)], &[("cpu", 0)]),
        host("h-b", &[("cpu", 2)], &[("cpu", 0)]),
    ];
    let units = vec![UnitFacts {
        id: "w".into(),
        replicas: 6,
        demand: BTreeMap::from([("cpu".to_string(), 1)]),
        ..Default::default()
    }];
    let problem = discover_placement(&hosts, &units, &BTreeMap::new());
    let solution = solve(&problem).unwrap();
    assert_eq!(solution.count("w", "h-a"), 4);
    assert_eq!(solution.count("w", "h-b"), 2);
}

#[test]
fn pinned_measured_peak_is_subtracted_without_a_commitment_term() {
    let hosts = vec![
        host("h-a", &[("cpu", 4)], &[("cpu", 0)]),
        host("h-b", &[("cpu", 2)], &[("cpu", 1)]),
    ];
    let units = vec![UnitFacts {
        id: "w".into(),
        replicas: 5,
        demand: BTreeMap::from([("cpu".to_string(), 1)]),
        ..Default::default()
    }];
    let problem = discover_placement(&hosts, &units, &BTreeMap::new());
    let solution = solve(&problem).unwrap();
    assert_eq!(solution.count("w", "h-a"), 4);
    assert_eq!(solution.count("w", "h-b"), 1);
}

#[test]
fn dominant_dimension_changes_with_measured_demand() {
    let hosts = vec![
        host(
            "h-a",
            &[("cpu", 4), ("mem", 300)],
            &[("cpu", 0), ("mem", 0)],
        ),
        host(
            "h-b",
            &[("cpu", 2), ("mem", 600)],
            &[("cpu", 0), ("mem", 0)],
        ),
    ];
    let make = |mem: u64| PlacementProblem {
        hosts: discover_placement(&hosts, &[], &BTreeMap::new()).hosts,
        units: vec![UnitObservation {
            id: "w".into(),
            replicas: 6,
            total_demand: None,
            capacity_per_replica: None,
            demand: BTreeMap::from([("cpu".to_string(), 1), ("mem".to_string(), mem)]),
            feasible_hosts: BTreeSet::from(["h-a".to_string(), "h-b".to_string()]),
            loss_by_host: BTreeMap::new(),
            pinned_replicas: BTreeMap::new(),
        }],
    };
    let cpu_dominant = solve(&make(100)).unwrap();
    assert_eq!(cpu_dominant.count("w", "h-a"), 4);
    assert_eq!(cpu_dominant.count("w", "h-b"), 2);

    let mem_dominant = solve(&make(300)).unwrap();
    assert_eq!(mem_dominant.count("w", "h-a"), 2);
    assert_eq!(mem_dominant.count("w", "h-b"), 4);
}

#[test]
fn hard_constraint_takes_the_only_feasible_host_first() {
    let hosts = [
        host("h-a", &[("cpu", 4)], &[("cpu", 0)]),
        host("h-b", &[("cpu", 2)], &[("cpu", 0)]),
    ];
    let units = vec![UnitFacts {
        id: "w".into(),
        replicas: 2,
        demand: BTreeMap::from([("cpu".to_string(), 1)]),
        required_labels: BTreeMap::from([("only".to_string(), "b".to_string())]),
        ..Default::default()
    }];
    let mut b = hosts[1].clone();
    b.labels.insert("only".into(), "b".into());
    let problem = discover_placement(&[hosts[0].clone(), b], &units, &BTreeMap::new());
    let solution = solve(&problem).unwrap();
    assert_eq!(solution.count("w", "h-b"), 2);
    assert_eq!(solution.count("w", "h-a"), 0);
}
