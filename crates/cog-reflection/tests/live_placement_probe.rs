use std::time::Instant;

use cog_reflection::placement::{discover_placement, solve};
use cog_reflection::placement_runtime::{collect_facts, single_replica_assignments};

fn load(dir: &str, name: &str) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(format!("{dir}/{name}")).unwrap()).unwrap()
}

#[test]
fn live_snapshot_probe() {
    let dir = std::env::var("LIVE_PLACEMENT_DIR").unwrap_or_else(|_| "/tmp".into());
    let nodes = load(&dir, "live-nodes.json");
    let pods = load(&dir, "pods.json");
    let rs = load(&dir, "live-rs.json");
    let workloads = load(&dir, "workloads.json");
    let pvcs = load(&dir, "pvcs.json");
    let usage = load(&dir, "live-usage.json");
    let facts = collect_facts(&nodes, &pods, &rs, &workloads, &pvcs, Some(&usage));
    println!(
        "hosts={} units={} readings={} unmeasured={:?}",
        facts.hosts.len(),
        facts.units.len(),
        facts.readings.len(),
        facts.unmeasured_reason
    );
    for h in &facts.hosts {
        println!(
            "host {} cap={:?} pinned={:?} vols={}",
            h.id,
            h.capacity,
            h.pinned_peak,
            h.local_volumes.len()
        );
    }
    for u in &facts.units {
        println!(
            "unit {} replicas={} demand={:?} vols={:?} labels={:?}",
            u.id, u.replicas, u.demand, u.required_volumes, u.required_labels
        );
    }
    let problem = discover_placement(&facts.hosts, &facts.units, &facts.paths);
    for u in &problem.units {
        println!("feasible {} -> {:?}", u.id, u.feasible_hosts);
    }
    let start = Instant::now();
    match solve(&problem) {
        Ok(s) => {
            println!(
                "solved in {:?} slots={} balance={:?}",
                start.elapsed(),
                s.slots.len(),
                s.balance
            );
            for slot in &s.slots {
                println!(
                    "slot {} r{} -> {}",
                    slot.unit_id, slot.replica, slot.host_id
                );
            }
            println!("single {:?}", single_replica_assignments(&s));
        }
        Err(e) => println!("solve error in {:?}: {e:?}", start.elapsed()),
    }
}
