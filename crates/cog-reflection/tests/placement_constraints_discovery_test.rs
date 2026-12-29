use std::collections::{BTreeMap, BTreeSet};

use cog_reflection::placement::{discover_placement, HostFacts, PeerRequirement, UnitFacts};

fn host(id: &str) -> HostFacts {
    HostFacts {
        id: id.into(),
        capacity: BTreeMap::from([("cpu".to_string(), Some(8))]),
        pinned_peak: BTreeMap::from([("cpu".to_string(), Some(0))]),
        ..Default::default()
    }
}

#[test]
fn constraints_are_discovered_from_devices_volumes_labels_and_measured_paths() {
    let mut first = host("h-1");
    first.devices.insert("gpu-a".into());
    first.local_volumes.insert("vol-9".into());
    first.labels.insert("zone".into(), "z-1".into());
    let second = host("h-2");

    let unit = UnitFacts {
        id: "w-1".into(),
        replicas: 2,
        demand: BTreeMap::from([("cpu".to_string(), 1)]),
        required_devices: BTreeSet::from(["gpu-a".into()]),
        required_volumes: BTreeSet::from(["vol-9".into()]),
        required_labels: BTreeMap::from([("zone".to_string(), "z-1".into())]),
        required_peer: Some(PeerRequirement {
            peer_host: "h-2".into(),
            max_round_trip_units: 5,
        }),
        loss_by_host: BTreeMap::new(),
        ..Default::default()
    };
    let mut paths = BTreeMap::new();
    paths.insert(("h-1".into(), "h-2".into()), Some(3));
    let problem = discover_placement(
        &[second.clone(), first.clone()],
        std::slice::from_ref(&unit),
        &paths,
    );
    assert_eq!(problem.hosts[0].id, "h-1", "hosts are sorted by stable id");
    assert_eq!(
        problem.units[0].feasible_hosts,
        BTreeSet::from(["h-1".to_string()])
    );

    paths.insert(("h-1".into(), "h-2".into()), Some(9));
    let problem = discover_placement(
        &[second.clone(), first.clone()],
        std::slice::from_ref(&unit),
        &paths,
    );
    assert!(
        problem.units[0].feasible_hosts.is_empty(),
        "path above measured threshold"
    );

    paths.insert(("h-1".into(), "h-2".into()), None);
    let problem = discover_placement(&[second, first], &[unit], &paths);
    assert!(
        problem.units[0].feasible_hosts.is_empty(),
        "absent path is not treated as satisfying the requirement"
    );
}
