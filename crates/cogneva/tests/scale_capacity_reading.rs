//! The live reading the scale row still owes: how much the executor can carry
//! right now, and whether that covers the work that is holding or waiting.
//!
//! Capacity is the per-replica lane reading multiplied by the replica count
//! the placement solver published. Both are on the metrics face
//! (`cogneva_workload_lane_lanes_per_replica`, `cogneva_placement_unit_replicas`),
//! next to the queue they came from, so a cluster answers this in one scrape.
//! What no fixture can answer is whether a real deployment scales wide enough
//! to cover its queue; this probe asks the live system and fails on shapes
//! that would make the reading lie.
//!
//! Run it by hand against a live cluster:
//!
//! ```text
//! COGNEVA_METRICS_URLS=http://<app-pod>:8080/metrics \
//!   cargo test -p cogneva --test scale_capacity_reading -- --ignored --nocapture
//! ```

use std::collections::BTreeMap;
use std::process::Command;

use cog_reflection::placement_runtime::UNIT_REPLICAS_METRIC;
use cog_reflection::workload_resources::{
    LANE_HOLDING_METRIC, LANE_LANES_PER_REPLICA_METRIC, LANE_SLOTS_METRIC, LANE_WAITING_METRIC,
    REPLICA_LANE_READINGS_METRIC, WORKLOAD_LABEL,
};

/// One sample line: the family, its labels, its value.
struct Sample {
    metric: String,
    labels: BTreeMap<String, String>,
    value: f64,
}

fn urls() -> Vec<String> {
    let raw = std::env::var("COGNEVA_METRICS_URLS").unwrap_or_else(|_| {
        panic!(
            "COGNEVA_METRICS_URLS is unset: give the /metrics URL of the process that runs \
             the workload loop (comma separated for more than one). This probe measures a live \
             deployment; it has nothing to say without one."
        )
    });
    let urls: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(str::to_string)
        .collect();
    assert!(!urls.is_empty(), "COGNEVA_METRICS_URLS names no URL");
    urls
}

fn scrape(url: &str) -> String {
    let output = Command::new("curl")
        .args(["-fsS", "--max-time", "10", url])
        .output()
        .unwrap_or_else(|e| panic!("cannot run curl for {url}: {e}"));
    assert!(
        output.status.success(),
        "curl {url} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Read the exposition into samples, keeping the label text verbatim.
fn parse(text: &str) -> Vec<Sample> {
    let mut out = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let Some((head, value)) = line.rsplit_once(' ') else {
            continue;
        };
        let Ok(value) = value.parse::<f64>() else {
            continue;
        };
        let (metric, labels) = match head.find('{') {
            Some(at) => (head[..at].to_string(), parse_labels(&head[at..])),
            None => (head.to_string(), BTreeMap::new()),
        };
        out.push(Sample {
            metric,
            labels,
            value,
        });
    }
    out
}

/// `{a="1",b="2"}` into its pairs. The values here never carry a comma.
fn parse_labels(text: &str) -> BTreeMap<String, String> {
    let inner = text
        .trim()
        .trim_start_matches('{')
        .trim_end_matches('}')
        .trim();
    inner
        .split(',')
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| {
            (
                name.trim().to_string(),
                value.trim().trim_matches('"').to_string(),
            )
        })
        .collect()
}

/// One metric family, keyed by its workload label.
fn by_workload(samples: &[Sample], metric: &str) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    for sample in samples.iter().filter(|sample| sample.metric == metric) {
        let Some(workload) = sample.labels.get(WORKLOAD_LABEL) else {
            continue;
        };
        out.entry(workload.clone()).or_insert(sample.value);
    }
    out
}

#[test]
#[ignore = "needs a live cluster's /metrics via COGNEVA_METRICS_URLS"]
fn the_platform_carries_at_least_the_work_that_is_holding_or_waiting() {
    let text = urls()
        .iter()
        .map(|url| scrape(url))
        .collect::<Vec<_>>()
        .join("\n");
    let (report, complaints) = judge(&text);
    for line in &report {
        println!("{line}");
    }
    assert!(
        complaints.is_empty(),
        "the live capacity reading does not hold:\n{}",
        complaints.join("\n")
    );
}

/// Read one exposition and judge it: one report line per workload, and every
/// way the numbers do not hold together.
fn judge(text: &str) -> (Vec<String>, Vec<String>) {
    let samples = parse(text);
    let per_replica = by_workload(&samples, LANE_LANES_PER_REPLICA_METRIC);
    let answered = by_workload(&samples, REPLICA_LANE_READINGS_METRIC);
    let holding = by_workload(&samples, LANE_HOLDING_METRIC);
    let waiting = by_workload(&samples, LANE_WAITING_METRIC);
    let slots = by_workload(&samples, LANE_SLOTS_METRIC);
    let replicas = by_workload(&samples, UNIT_REPLICAS_METRIC);

    let mut report = Vec::new();
    let mut complaints = Vec::new();
    if per_replica.is_empty() {
        complaints.push(format!(
            "no {} cell on any scraped process: this round measured nothing. Answered replicas \
             ({:?}) tell the two apart -- 0 there means the loop read no queue yet, absent \
             means the loop has not run. Neither is a capacity of zero.",
            LANE_LANES_PER_REPLICA_METRIC, answered
        ));
        return (report, complaints);
    }
    for (workload, lanes) in &per_replica {
        let answered = answered.get(workload).copied().unwrap_or(0.0);
        let holding = holding.get(workload).copied().unwrap_or(0.0);
        let waiting = waiting.get(workload).copied().unwrap_or(0.0);
        let slots = slots.get(workload).copied().unwrap_or(0.0);
        let target = replicas.get(workload).copied();
        let capacity = target.map(|target| lanes * target);
        report.push(format!(
            "{workload}: capacity={capacity:?} lanes_per_replica={lanes} slots={slots} \
             holding={holding} waiting={waiting} answered={answered} replicas={target:?}"
        ));

        if answered <= 0.0 {
            complaints.push(format!(
                "{workload}: lanes_per_replica {lanes} with no replica answering"
            ));
        }
        if slots <= 0.0 {
            complaints.push(format!(
                "{workload}: lanes_per_replica {lanes} with zero summed slots"
            ));
        }
        match target {
            Some(target) if target > 0.0 => {
                let capacity = lanes * target;
                if capacity < holding + waiting {
                    complaints.push(format!(
                        "{workload}: capacity {capacity} does not cover {holding} holding + \
                         {waiting} waiting -- the solver left work in the queue it was supposed \
                         to place"
                    ));
                }
            }
            Some(_) => complaints.push(format!("{workload}: a solver replica target of zero")),
            None => complaints.push(format!(
                "{workload}: a lane reading without {UNIT_REPLICAS_METRIC} -- capacity was \
                 not published against a solved replica count"
            )),
        }
    }
    (report, complaints)
}

/// Two replicas, four lanes each, covering four jobs.
const HEALTHY: &str = "\
cogneva_placement_unit_replicas{unit=\"StatefulSet/sandbox-executor\",workload=\"sandbox-executor\"} 2
cogneva_workload_replica_lane_readings{workload=\"sandbox-executor\"} 2
cogneva_workload_lane_lanes_per_replica{workload=\"sandbox-executor\"} 4
cogneva_workload_lane_holding{workload=\"sandbox-executor\"} 3
cogneva_workload_lane_waiting{workload=\"sandbox-executor\"} 1
cogneva_workload_lane_slots{workload=\"sandbox-executor\"} 8
";

#[test]
fn the_judgment_names_each_way_the_capacity_would_lie() {
    let (report, complaints) = judge(HEALTHY);
    assert_eq!(complaints, Vec::<String>::new(), "好读数不该被判词点名");
    assert_eq!(report.len(), 1);
    assert!(report[0].contains("capacity=Some(8.0)"), "{}", report[0]);

    let short = HEALTHY
        .replace(
            "lane_holding{workload=\"sandbox-executor\"} 3",
            "lane_holding{workload=\"sandbox-executor\"} 6",
        )
        .replace(
            "lane_waiting{workload=\"sandbox-executor\"} 1",
            "lane_waiting{workload=\"sandbox-executor\"} 4",
        );
    let (_, complaints) = judge(&short);
    assert!(
        complaints.iter().any(|c| c.contains("does not cover")),
        "{complaints:?}"
    );

    let nothing = "cogneva_workload_replica_lane_readings{workload=\"sandbox-executor\"} 0\n";
    let (report, complaints) = judge(nothing);
    assert!(report.is_empty());
    assert!(
        complaints.iter().any(|c| c.contains("measured nothing")),
        "{complaints:?}"
    );

    let no_replicas = HEALTHY
        .lines()
        .filter(|line| !line.starts_with("cogneva_placement_unit_replicas"))
        .collect::<Vec<_>>()
        .join("\n");
    let (_, complaints) = judge(&no_replicas);
    assert!(
        complaints.iter().any(|c| c.contains("without")),
        "{complaints:?}"
    );

    let zero = HEALTHY.replace(
        "workload=\"sandbox-executor\"} 2",
        "workload=\"sandbox-executor\"} 0",
    );
    let (_, complaints) = judge(&zero);
    assert!(
        complaints.iter().any(|c| c.contains("target of zero")),
        "{complaints:?}"
    );
}
