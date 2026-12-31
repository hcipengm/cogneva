use std::collections::{BTreeMap, BTreeSet};

use cog_reflection::placement::{
    materialize_bindings, solve, AdmissionOutcome, HostObservation, NodeAdmission,
    PlacementProblem, UnitObservation,
};

fn problem() -> PlacementProblem {
    PlacementProblem {
        hosts: vec![
            HostObservation {
                id: "h-a".into(),
                capacity: BTreeMap::from([("mem".into(), Some(8))]),
                pinned_peak: BTreeMap::from([("mem".into(), Some(0))]),
                exclusive: BTreeSet::from(["mem".into()]),
            },
            HostObservation {
                id: "h-b".into(),
                capacity: BTreeMap::from([("mem".into(), Some(4))]),
                pinned_peak: BTreeMap::from([("mem".into(), Some(0))]),
                exclusive: BTreeSet::from(["mem".into()]),
            },
        ],
        units: vec![UnitObservation {
            id: "w".into(),
            replicas: 3,
            total_demand: None,
            capacity_per_replica: None,
            demand: BTreeMap::from([("mem".into(), 2)]),
            feasible_hosts: BTreeSet::from(["h-a".into(), "h-b".into()]),
            loss_by_host: BTreeMap::new(),
            pinned_replicas: BTreeMap::new(),
        }],
    }
}

#[test]
fn bindings_materialize_from_solver_and_keep_stable_order() {
    let solution = solve(&problem()).unwrap();
    let bindings = materialize_bindings(&solution);
    assert_eq!(bindings.len(), 3);
    assert_eq!(bindings[0].host_id, "h-a");
    assert_eq!(bindings[0].replica, 0);
    let again = materialize_bindings(&solve(&problem()).unwrap());
    assert_eq!(bindings, again);
}

#[test]
fn node_local_admission_grants_renews_queues_and_releases() {
    let mut admission = NodeAdmission::new(
        "h-a",
        BTreeMap::from([("mem".into(), Some(8))]),
        BTreeMap::from([("mem".into(), Some(0))]),
    );
    let two = BTreeMap::from([("mem".to_string(), 2)]);
    let six = BTreeMap::from([("mem".to_string(), 6)]);
    let seven = BTreeMap::from([("mem".to_string(), 7)]);
    assert_eq!(
        admission.acquire("pod-a", &two, 100, 10),
        AdmissionOutcome::Granted { expires_at: 110 }
    );
    assert!(matches!(
        admission.acquire("pod-b", &seven, 100, 10),
        AdmissionOutcome::Queued { .. }
    ));
    assert!(admission.renew("pod-a", 105, 10));
    assert_eq!(
        admission.acquire("pod-c", &six, 106, 10),
        AdmissionOutcome::Granted { expires_at: 116 }
    );
    assert!(admission.release("pod-a"));
    assert!(matches!(
        admission.acquire("pod-d", &two, 107, 10),
        AdmissionOutcome::Granted { .. }
    ));
    assert_eq!(
        admission.acquire("pod-e", &BTreeMap::from([("disk".to_string(), 1)]), 107, 10),
        AdmissionOutcome::Unmeasured {
            dimension: "disk".into()
        }
    );
}

#[test]
fn process_spawn_enters_the_same_node_local_ledger() {
    let mut admission = NodeAdmission::new(
        "h-a",
        BTreeMap::from([("mem".into(), Some(4))]),
        BTreeMap::from([("mem".into(), Some(0))]),
    );
    let demand = BTreeMap::from([("mem".to_string(), 4)]);
    assert!(matches!(
        admission.acquire_process("build-1", &demand, 1, 30),
        AdmissionOutcome::Granted { .. }
    ));
    assert!(matches!(
        admission.acquire_process("build-2", &demand, 1, 30),
        AdmissionOutcome::Queued { .. }
    ));
}
