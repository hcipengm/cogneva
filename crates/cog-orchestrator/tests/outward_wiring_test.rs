//! The outward loop exists in code, and the deployment can turn it on.
//!
//! Two halves have to agree for this capability to be real: the process reads
//! one environment variable, and the chart is the only thing that can set it.
//! If either half drifts, nothing fails — the loop simply never starts, which
//! reads exactly like a deployment that chose not to run it. That is the same
//! silence a switch with no reader produces, so the agreement is asserted here
//! instead of being described in two files that each look correct alone.
//!
//! The other half of the claim is the default: the shipped configuration names
//! no queries, so a deployment that has not asked for this makes no outbound
//! call. Turning it on is a decision with a cost — every result becomes work —
//! and it has to be taken deliberately, by setting a value.

// Where the repository root is, and how a file is read, are each published
// once for the whole tree; this test takes those two rather than a copy of each.
#[path = "../../cogneva/tests/common/fsio.rs"]
mod fsio;
#[path = "../../cogneva/tests/common/root.rs"]
mod root;

use root::repo_root;

/// One file, by its path from the repository root.
fn text(relative: &str) -> String {
    fsio::read(&repo_root().join(relative))
}

/// Read the rendered delivery trees and collect every value set for an env name.
fn rendered_env_values(var: &str) -> Vec<(String, String)> {
    let root = repo_root().join("deploy/rendered");
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let lines: Vec<&str> = text.lines().collect();
            let needle = format!("- name: {var}");
            for (i, line) in lines.iter().enumerate() {
                if line.trim() != needle {
                    continue;
                }
                for follower in lines.iter().skip(i + 1).take(3) {
                    if let Some(rest) = follower.trim().strip_prefix("value:") {
                        let raw = rest.trim();
                        let value = serde_yaml::from_str::<serde_yaml::Value>(raw)
                            .ok()
                            .and_then(|v| v.as_str().map(str::to_string))
                            .unwrap_or_else(|| raw.trim_matches('"').to_string());
                        out.push((path.display().to_string(), value));
                    }
                    if follower.trim_start().starts_with("- name:") {
                        break;
                    }
                }
            }
        }
    }
    out
}

/// The rendered delivery sets the variable the loop reads, and the single-node
/// profile turns it on with real queries while the default stays off.
#[test]
fn the_deployment_sets_the_variable_the_loop_reads() {
    let var = cog_orchestrator::outward::QUERIES_ENV;
    let values = rendered_env_values(var);
    assert!(
        !values.is_empty(),
        "the outward loop reads {var}, and no rendered delivery sets it"
    );
    let mut single_queries: Option<serde_json::Value> = None;
    for (path, value) in &values {
        if value.trim().is_empty() {
            continue;
        }
        let parsed: serde_json::Value = serde_json::from_str(value)
            .unwrap_or_else(|e| panic!("{path}: {var} is not JSON: {e}"));
        let items = parsed
            .as_array()
            .unwrap_or_else(|| panic!("{path}: {var} is not a JSON list"));
        if path.contains("k3s-single") {
            single_queries = Some(parsed.clone());
            for item in items {
                assert!(
                    item.get("query")
                        .and_then(|q| q.as_str())
                        .is_some_and(|q| !q.is_empty()),
                    "{path}: outward query entry has no query subject: {item}"
                );
            }
        } else {
            panic!("{path}: profile outside k3s-single turns on {var} = {value}");
        }
    }
    let queries = single_queries.unwrap_or_else(|| {
        panic!("k3s-single renders no {var}: the loop this platform runs is dark there")
    });
    assert!(
        queries.as_array().is_some_and(|a| !a.is_empty()),
        "k3s-single names {var} but the list is empty"
    );
}

/// The loop is registered where the other resident loops are, next to the
/// publishing of its own readings.
#[test]
fn the_plugin_registers_the_loop_and_publishes_its_readings() {
    let plugin = text("crates/cog-orchestrator/src/plugin.rs");
    assert!(
        plugin.contains("spawn_outward_loop("),
        "nothing starts the outward loop, so the module is a library no process calls"
    );
    assert!(
        plugin.contains("consume_service::<dyn cog_core::EventStore>()"),
        "the loop is started without the intent desk: what it finds reaches the goal \
         path but not the one entry the rest of the platform reads"
    );
    assert!(
        plugin.contains("OutwardCensus::new()"),
        "the readings are never published: the configuration cell is what tells \
         'not configured' apart from 'configured and found nothing'"
    );
    assert!(
        plugin.contains("record_config("),
        "the configuration decision is not recorded, so a deployment that turned this \
         on and a deployment that did not are the same absence at the scrape"
    );
}
