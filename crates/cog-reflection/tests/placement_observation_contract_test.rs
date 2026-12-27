use cog_reflection::placement::{
    derive_observation_window, Layer, Reading, ReadingKind, ReadingSet,
};

#[test]
fn capacity_belongs_only_to_cluster_and_node_layers() {
    assert!(Reading::measured(
        Layer::Node,
        "h-a",
        "mem",
        ReadingKind::Capacity,
        100,
        "node-status",
        10,
        15,
        100
    )
    .is_ok());
    assert!(Reading::measured(
        Layer::Pod,
        "p-a",
        "mem",
        ReadingKind::Capacity,
        100,
        "status",
        10,
        15,
        100
    )
    .is_err());
}

#[test]
fn absent_is_not_zero_and_does_not_participate() {
    let set = ReadingSet {
        readings: vec![
            Reading::absent(
                Layer::Node,
                "h-a",
                "mem",
                ReadingKind::Demand,
                "probe",
                10,
                15,
                100,
            )
            .unwrap(),
            Reading::measured(
                Layer::Node,
                "h-a",
                "cpu",
                ReadingKind::Demand,
                4,
                "probe",
                10,
                15,
                100,
            )
            .unwrap(),
        ],
    };
    assert_eq!(
        set.latest(Layer::Node, "h-a", ReadingKind::Demand, "mem", 101),
        None
    );
    assert_eq!(
        set.latest(Layer::Node, "h-a", ReadingKind::Demand, "cpu", 101),
        Some(4)
    );
    assert_eq!(
        set.latest(Layer::Node, "h-a", ReadingKind::Demand, "cpu", 116),
        None,
        "stale readings are absent, not zero"
    );
    assert_eq!(
        set.latest(Layer::Node, "h-a", ReadingKind::Demand, "absent-dim", 101),
        None
    );
}

#[test]
fn window_freshness_and_margin_follow_measured_event_cadence() {
    let one = derive_observation_window(&[1_000, 1_010, 1_025]).unwrap();
    assert_eq!(one.window_secs, 15);
    assert_eq!(one.margin, 5);
    assert_eq!(one.freshness_secs, 20);

    let two = derive_observation_window(&[1_000, 1_007, 1_010]).unwrap();
    assert_eq!(two.window_secs, 7);
    assert_eq!(two.margin, 4);
    assert_eq!(two.freshness_secs, 11);
    assert_ne!(one, two);
    assert!(derive_observation_window(&[1_000]).is_none());
}
