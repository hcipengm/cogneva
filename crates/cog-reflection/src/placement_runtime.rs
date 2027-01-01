//! Runtime observation, deterministic solve and durable state for layered placement.
//!
//! Each round turns the cluster snapshot into measured readings, derives the
//! observation window from persisted event times, asks the placement solver
//! for a binding, and persists either the newly proven binding or an explicit
//! unresolved result that keeps the previous proven binding untouched. The
//! runtime then writes the solver's node bindings and replica counts back to
//! the workload objects; it never invents a resource declaration.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use cog_core::contract::observability::{DimensionSpec, Observable, RawMetric, TraceFragment};
use cog_core::{SFResult, ShutdownSignal};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tracing::{debug, info, warn};

use crate::placement::{
    derive_observation_window, discover_placement, solve, HostFacts, Layer, ObservationWindow,
    PlacementError, PlacementSolution, Reading, ReadingKind, UnitFacts,
};
use crate::workload_resources::QueueReading;

pub const LOOP: &str = "placement_runtime";
pub const STATE_FILE: &str = "placement/state.json";
const STATE_PATH_ENV: &str = "COGNEVA_PLACEMENT_STATE";
const INTERVAL_ENV: &str = "COGNEVA_PLACEMENT_INTERVAL_SECS";
// cap: fixed — one minute is the interval of the observation loops this runtime
// shares; the window/freshness used by the model are derived from stored event times.
const DEFAULT_INTERVAL_SECS: u64 = 60;

pub const SOLVED_METRIC: &str = "cogneva_placement_solved";
pub const BINDINGS_METRIC: &str = "cogneva_placement_bindings";
pub const READINGS_METRIC: &str = "cogneva_placement_readings";
pub const UNRESOLVED_METRIC: &str = "cogneva_placement_unresolved";
pub const UNIT_REPLICAS_METRIC: &str = "cogneva_placement_unit_replicas";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RuntimeStatus {
    Unresolved { reason: String },
    Solved { at: u64 },
}

impl Default for RuntimeStatus {
    fn default() -> Self {
        Self::Unresolved {
            reason: "not_yet_observed".into(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CgroupCpuSample {
    #[serde(default)]
    pub usage_seconds: f64,
    #[serde(default)]
    pub observed_at: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlacementRuntimeState {
    #[serde(default)]
    pub event_times: Vec<u64>,
    #[serde(default)]
    pub readings: Vec<Reading>,
    #[serde(default)]
    pub last_proven: Option<PlacementSolution>,
    #[serde(default)]
    pub status: RuntimeStatus,
    #[serde(default)]
    pub last_unresolved_at: Option<u64>,
    /// Last cumulative CPU reading per pod UID from host-ledger cgroups, so a
    /// later round derives a rate over the actually elapsed interval.
    #[serde(default)]
    pub cgroup_cpu_samples: BTreeMap<String, CgroupCpuSample>,
}

impl PlacementRuntimeState {
    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                warn!(path = %path.display(), error = %e, "placement runtime: unreadable state; starting empty");
                Self::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => {
                warn!(path = %path.display(), error = %e, "placement runtime: state read failed; starting empty");
                Self::default()
            }
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let text = serde_json::to_string(self).map_err(std::io::Error::other)?;
        cog_core::atomic_write::write_bytes(
            path,
            text.as_bytes(),
            cog_core::atomic_write::Durability::SurvivesPowerLoss,
        )
        .map_err(|e| std::io::Error::other(e.to_string()))
    }
}

pub fn state_path() -> PathBuf {
    std::env::var(STATE_PATH_ENV)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| cog_core::paths::data_path(STATE_FILE))
}

#[derive(Debug, Clone)]
pub struct CollectedFacts {
    pub hosts: Vec<HostFacts>,
    pub units: Vec<UnitFacts>,
    pub paths: BTreeMap<(String, String), Option<u64>>,
    pub readings: Vec<MeasuredReading>,
    pub unmeasured_reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MeasuredReading {
    pub layer: Layer,
    pub entity: String,
    pub dimension: String,
    pub kind: ReadingKind,
    pub value: Option<u64>,
    pub source: String,
}

fn parse_cpu(raw: &str) -> Option<u64> {
    crate::capacity_vector::parse_cpu_millicores(raw)
}

fn parse_mem(raw: &str) -> Option<u64> {
    crate::capacity_vector::parse_bytes(raw)
}

fn node_is_ready(node: &Value) -> bool {
    node.pointer("/status/conditions")
        .and_then(Value::as_array)
        .is_some_and(|conditions| {
            conditions.iter().any(|c| {
                c.get("type").and_then(Value::as_str) == Some("Ready")
                    && c.get("status").and_then(Value::as_str) == Some("True")
            })
        })
}

/// A PVC records the node the scheduler selected for its local volume; that is
/// the node fact the placement model pins the claim to. Reading it from the
/// claim keeps placement inside the ServiceAccount's granted object set.
fn pvc_claim_node(pvc: &Value) -> Option<(String, String)> {
    let claim = pvc.pointer("/metadata/name").and_then(Value::as_str)?;
    let node = pvc
        .pointer("/metadata/annotations/volume.kubernetes.io~1selected-node")
        .and_then(Value::as_str)?;
    Some((claim.to_string(), node.to_string()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PodDemandSample {
    cpu: Option<u64>,
    memory: Option<u64>,
    source: String,
}

fn usage_by_pod(usage: Option<&Value>) -> BTreeMap<String, PodDemandSample> {
    let mut out = BTreeMap::new();
    let Some(items) = usage.and_then(|u| u.get("items")).and_then(Value::as_array) else {
        return out;
    };
    for item in items {
        let Some(name) = item.pointer("/metadata/name").and_then(Value::as_str) else {
            continue;
        };
        let mut cpu = None;
        let mut memory = None;
        for container in item
            .get("containers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(v) = container
                .pointer("/usage/cpu")
                .and_then(Value::as_str)
                .and_then(parse_cpu)
            {
                cpu = Some(cpu.unwrap_or(0u64).saturating_add(v));
            }
            if let Some(v) = container
                .pointer("/usage/memory")
                .and_then(Value::as_str)
                .and_then(parse_mem)
            {
                memory = Some(memory.unwrap_or(0u64).saturating_add(v));
            }
        }
        out.insert(
            name.to_string(),
            PodDemandSample {
                cpu,
                memory,
                source: item
                    .get("source")
                    .and_then(Value::as_str)
                    .unwrap_or("metrics-server")
                    .to_string(),
            },
        );
    }
    out
}

fn pod_is_running(pod: &Value) -> bool {
    pod.pointer("/status/phase")
        .and_then(Value::as_str)
        .is_none_or(|phase| phase == "Running")
}

fn usage_item_names(usage: Option<&Value>) -> BTreeSet<String> {
    usage_by_pod(usage)
        .into_iter()
        .filter(|(_, sample)| sample.cpu.is_some() && sample.memory.is_some())
        .map(|(name, _)| name)
        .collect()
}

fn missing_running_pods_by_node(
    pods: &Value,
    usage_names: &BTreeSet<String>,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for pod in pods
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if !pod_is_running(pod) {
            continue;
        }
        let Some(name) = pod.pointer("/metadata/name").and_then(Value::as_str) else {
            continue;
        };
        let Some(node) = pod.pointer("/spec/nodeName").and_then(Value::as_str) else {
            continue;
        };
        if usage_names.contains(name) {
            continue;
        }
        out.entry(node.to_string())
            .or_default()
            .insert(name.to_string());
    }
    out
}

use cog_core::contract::observability::{
    POD_CGROUP_CPU_SECONDS_TOTAL_METRIC, POD_CGROUP_MEMORY_BYTES_METRIC,
};

fn host_ledger_targets(endpoints: &Value) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for subset in endpoints
        .get("subsets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let port = subset
            .get("ports")
            .and_then(Value::as_array)
            .and_then(|ports| {
                ports
                    .iter()
                    .find(|p| p.get("name").and_then(Value::as_str) == Some("http"))
                    .or_else(|| ports.first())
                    .and_then(|p| p.get("port").and_then(Value::as_u64))
            });
        let Some(port) = port.and_then(|value| u16::try_from(value).ok()) else {
            continue;
        };
        for address in subset
            .get("addresses")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let (Some(ip), Some(node)) = (
                address
                    .get("ip")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|ip| !ip.is_empty()),
                address.get("nodeName").and_then(Value::as_str),
            ) else {
                continue;
            };
            out.entry(node.to_string())
                .or_insert_with(|| crate::capacity_vector::host_port(ip, port));
        }
    }
    out
}

fn parse_pod_cgroup_metric(text: &str, metric: &str) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(rest) = line.strip_prefix(metric) else {
            continue;
        };
        if !rest.starts_with('{') {
            continue;
        }
        let Some(close) = rest.find('}') else {
            continue;
        };
        let labels = &rest[1..close];
        let Some(uid) = labels.split(',').find_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            (key.trim() == "uid").then(|| value.trim().trim_matches('"').to_string())
        }) else {
            continue;
        };
        let Some(value) = rest[close + 1..]
            .split_whitespace()
            .next()
            .and_then(|raw| raw.parse::<f64>().ok())
        else {
            continue;
        };
        out.insert(uid, value);
    }
    out
}

fn cgroup_cpu_millicores(
    previous: Option<&CgroupCpuSample>,
    current: f64,
    now: u64,
) -> Option<u64> {
    let previous = previous?;
    let elapsed = now.saturating_sub(previous.observed_at);
    if elapsed == 0 || current < previous.usage_seconds {
        return None;
    }
    let delta = current - previous.usage_seconds;
    Some((delta / elapsed as f64 * 1000.0).round().max(0.0) as u64)
}

async fn usage_with_host_ledger_fallback(
    pods: &Value,
    usage: Option<Value>,
    endpoints: Option<&Value>,
    cpu_samples: &mut BTreeMap<String, CgroupCpuSample>,
    now: u64,
) -> Option<Value> {
    let usage_names = usage_item_names(usage.as_ref());
    let missing = missing_running_pods_by_node(pods, &usage_names);
    if missing.is_empty() {
        return usage;
    }
    let mut items = usage
        .as_ref()
        .and_then(|u| u.get("items"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let targets = endpoints.map(host_ledger_targets).unwrap_or_default();
    let mut uid_by_name = BTreeMap::new();
    let mut name_by_uid = BTreeMap::new();
    for pod in pods
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if !pod_is_running(pod) {
            continue;
        }
        let (Some(name), Some(uid)) = (
            pod.pointer("/metadata/name").and_then(Value::as_str),
            pod.pointer("/metadata/uid").and_then(Value::as_str),
        ) else {
            continue;
        };
        uid_by_name.insert(name.to_string(), uid.to_string());
        name_by_uid.insert(uid.to_string(), name.to_string());
    }
    let mut seen_uids = BTreeSet::new();
    for (node, wanted) in missing {
        let Some(target) = targets.get(&node) else {
            warn!(node = %node, "placement runtime: no host-ledger endpoint for node");
            continue;
        };
        let Some(text) = crate::capacity_vector::fetch_http_text(
            target,
            cog_core::contract::observability::METRICS_PATH,
        )
        .await
        else {
            warn!(node = %node, "placement runtime: host-ledger metrics unreadable");
            continue;
        };
        let memory = parse_pod_cgroup_metric(&text, POD_CGROUP_MEMORY_BYTES_METRIC);
        let cpu = parse_pod_cgroup_metric(&text, POD_CGROUP_CPU_SECONDS_TOTAL_METRIC);
        for name in wanted {
            let Some(uid) = uid_by_name.get(&name) else {
                continue;
            };
            seen_uids.insert(uid.clone());
            let memory_bytes = memory.get(uid).map(|value| value.max(0.0) as u64);
            let cpu_millicores = cpu.get(uid).copied().and_then(|current| {
                let rate = cgroup_cpu_millicores(cpu_samples.get(uid), current, now);
                cpu_samples.insert(
                    uid.clone(),
                    CgroupCpuSample {
                        usage_seconds: current,
                        observed_at: now,
                    },
                );
                rate
            });
            if memory_bytes.is_none() && cpu_millicores.is_none() {
                continue;
            }
            let mut pod_usage = serde_json::Map::new();
            if let Some(cpu) = cpu_millicores {
                pod_usage.insert("cpu".into(), Value::String(format!("{cpu}m")));
            }
            if let Some(memory) = memory_bytes {
                pod_usage.insert("memory".into(), Value::String(memory.to_string()));
            }
            let pod_name = name_by_uid
                .get(uid)
                .cloned()
                .unwrap_or_else(|| name.clone());
            items.push(serde_json::json!({
                "metadata": {"name": pod_name},
                "containers": [{"usage": pod_usage}],
                "source": "host-ledger-cgroup",
            }));
        }
    }
    // Keep only samples from pods still observed in this round so deleted pods
    // cannot accumulate in the durable state forever.
    cpu_samples.retain(|uid, _| seen_uids.contains(uid));
    Some(serde_json::json!({"items": items}))
}

fn owner_maps(replicasets: &Value) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for item in replicasets
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = item.pointer("/metadata/name").and_then(Value::as_str);
        let owner = item
            .pointer("/metadata/ownerReferences/0/name")
            .and_then(Value::as_str);
        if let (Some(name), Some(owner)) = (name, owner) {
            out.insert(name.to_string(), owner.to_string());
        }
    }
    out
}

fn pod_owner(pod: &Value, replicasets: &BTreeMap<String, String>) -> Option<String> {
    let owner = pod.pointer("/metadata/ownerReferences/0")?;
    match owner.get("kind")?.as_str()? {
        "ReplicaSet" => replicasets.get(owner.get("name")?.as_str()?).cloned(),
        "StatefulSet" | "DaemonSet" => Some(owner.get("name")?.as_str()?.to_string()),
        _ => None,
    }
}

fn pod_ordinal(pod: &Value) -> Option<u32> {
    if let Some(index) = pod
        .pointer("/metadata/labels/apps.kubernetes.io~1pod-index")
        .and_then(Value::as_str)
        .and_then(|raw| raw.parse::<u32>().ok())
    {
        return Some(index);
    }
    pod.pointer("/metadata/labels/statefulset.kubernetes.io~1pod-name")
        .and_then(Value::as_str)
        .and_then(|name| name.rsplit_once('-'))
        .and_then(|(_, suffix)| suffix.parse::<u32>().ok())
}

fn unique_constraint_host(
    hosts: &[HostFacts],
    volumes: &BTreeSet<String>,
    labels: &BTreeMap<String, String>,
) -> Option<String> {
    let mut matched = hosts.iter().filter(|host| {
        volumes
            .iter()
            .all(|volume| host.local_volumes.contains(volume))
            && labels
                .iter()
                .all(|(key, wanted)| host.labels.get(key) == Some(wanted))
    });
    let first = matched.next()?.id.clone();
    matched.next().is_none().then_some(first)
}

/// Build measured host/unit facts and same-round readings from the live snapshot.
pub fn collect_facts(
    nodes: &Value,
    pods: &Value,
    replicasets: &Value,
    workloads: &Value,
    pvcs: &Value,
    usage: Option<&Value>,
    lanes: &BTreeMap<String, QueueReading>,
) -> CollectedFacts {
    let mut claim_host = BTreeMap::new();
    for pvc in pvcs
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some((claim, host)) = pvc_claim_node(pvc) {
            claim_host.insert(claim, host);
        }
    }
    let mut host_paths: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for pod in pods
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if !pod_is_running(pod) {
            continue;
        }
        let Some(node) = pod.pointer("/spec/nodeName").and_then(Value::as_str) else {
            continue;
        };
        for volume in pod
            .pointer("/spec/volumes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(claim) = volume
                .pointer("/persistentVolumeClaim/claimName")
                .and_then(Value::as_str)
            {
                claim_host
                    .entry(claim.to_string())
                    .or_insert_with(|| node.to_string());
            }
            if let Some(path) = volume.pointer("/hostPath/path").and_then(Value::as_str) {
                host_paths
                    .entry(node.to_string())
                    .or_default()
                    .insert(format!("hostPath:{path}"));
            }
        }
    }
    let mut readings = Vec::new();
    let mut hosts = Vec::new();
    let mut host_ids = BTreeSet::new();
    for node in nodes
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if !node_is_ready(node) {
            continue;
        }
        let Some(id) = node.pointer("/metadata/name").and_then(Value::as_str) else {
            continue;
        };
        host_ids.insert(id.to_string());
        let alloc = node.pointer("/status/allocatable");
        let cpu = alloc
            .and_then(|a| a.get("cpu"))
            .and_then(Value::as_str)
            .and_then(parse_cpu);
        let memory = alloc
            .and_then(|a| a.get("memory"))
            .and_then(Value::as_str)
            .and_then(parse_mem);
        readings.push(MeasuredReading {
            layer: Layer::Node,
            entity: id.to_string(),
            dimension: "cpu_millicores".into(),
            kind: ReadingKind::Capacity,
            value: cpu,
            source: "node-status".into(),
        });
        readings.push(MeasuredReading {
            layer: Layer::Node,
            entity: id.to_string(),
            dimension: "memory_bytes".into(),
            kind: ReadingKind::Capacity,
            value: memory,
            source: "node-status".into(),
        });
        let labels: BTreeMap<String, String> = node
            .pointer("/metadata/labels")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        let taints: BTreeSet<String> = node
            .pointer("/spec/taints")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|t| t.get("key").and_then(Value::as_str).map(str::to_string))
            .collect();
        let mut local_volumes: BTreeSet<String> = claim_host
            .iter()
            .filter(|(_, bound)| *bound == id)
            .map(|(claim, _)| claim.clone())
            .collect();
        if let Some(paths) = host_paths.get(id) {
            local_volumes.extend(paths.iter().cloned());
        }
        hosts.push(HostFacts {
            id: id.to_string(),
            capacity: BTreeMap::from([
                ("cpu_millicores".into(), cpu),
                ("memory_bytes".into(), memory),
            ]),
            pinned_peak: BTreeMap::new(),
            exclusive: BTreeSet::from(["memory_bytes".to_string()]),
            devices: BTreeSet::new(),
            local_volumes,
            labels,
            taints,
        });
    }

    let usage_map = usage_by_pod(usage);
    let rs_map = owner_maps(replicasets);
    let mut pod_usage: BTreeMap<String, (Option<u64>, Option<u64>)> = BTreeMap::new();
    let mut pod_node = BTreeMap::new();
    let mut pod_owner_name = BTreeMap::new();
    let mut pod_demands: BTreeMap<String, (Option<u64>, Option<u64>)> = BTreeMap::new();
    let mut workload_missing: BTreeMap<String, bool> = BTreeMap::new();
    let mut workload_claims: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut workload_replica_pins: BTreeMap<String, BTreeMap<u32, String>> = BTreeMap::new();
    for pod in pods
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if !pod_is_running(pod) {
            continue;
        }
        let Some(name) = pod.pointer("/metadata/name").and_then(Value::as_str) else {
            continue;
        };
        let node = pod
            .pointer("/spec/nodeName")
            .and_then(Value::as_str)
            .map(str::to_string);
        if let Some(node) = node.as_ref() {
            pod_node.insert(name.to_string(), node.clone());
        }
        let owner = pod_owner(pod, &rs_map);
        if let Some(owner) = owner.as_ref() {
            pod_owner_name.insert(name.to_string(), owner.clone());
            let entry = pod_demands.entry(owner.clone()).or_insert((None, None));
            let missing = workload_missing.entry(owner.clone()).or_insert(false);
            let mut has_local_volume = false;
            for volume in pod
                .pointer("/spec/volumes")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(claim) = volume
                    .pointer("/persistentVolumeClaim/claimName")
                    .and_then(Value::as_str)
                {
                    has_local_volume = true;
                    workload_claims
                        .entry(owner.clone())
                        .or_default()
                        .insert(claim.to_string());
                }
                if volume
                    .pointer("/hostPath/path")
                    .and_then(Value::as_str)
                    .is_some()
                {
                    has_local_volume = true;
                }
            }
            if has_local_volume {
                if let (Some(ordinal), Some(node)) = (pod_ordinal(pod), node.as_ref()) {
                    workload_replica_pins
                        .entry(owner.clone())
                        .or_default()
                        .insert(ordinal, node.clone());
                }
            }
            match usage_map.get(name) {
                Some(sample) => {
                    if let Some(cpu) = sample.cpu {
                        entry.0 = Some(entry.0.unwrap_or(0u64).max(cpu));
                    } else {
                        *missing = true;
                    }
                    if let Some(memory) = sample.memory {
                        entry.1 = Some(entry.1.unwrap_or(0u64).max(memory));
                    } else {
                        *missing = true;
                    }
                }
                None => *missing = true,
            }
        }
        match usage_map.get(name) {
            Some(sample) => {
                pod_usage.insert(name.to_string(), (sample.cpu, sample.memory));
                readings.push(MeasuredReading {
                    layer: Layer::Pod,
                    entity: name.to_string(),
                    dimension: "cpu_millicores".into(),
                    kind: ReadingKind::Demand,
                    value: sample.cpu,
                    source: sample.source.clone(),
                });
                readings.push(MeasuredReading {
                    layer: Layer::Pod,
                    entity: name.to_string(),
                    dimension: "memory_bytes".into(),
                    kind: ReadingKind::Demand,
                    value: sample.memory,
                    source: sample.source.clone(),
                });
            }
            None => {
                readings.push(MeasuredReading {
                    layer: Layer::Pod,
                    entity: name.to_string(),
                    dimension: "cpu_millicores".into(),
                    kind: ReadingKind::Demand,
                    value: None,
                    source: "unmeasured".into(),
                });
                readings.push(MeasuredReading {
                    layer: Layer::Pod,
                    entity: name.to_string(),
                    dimension: "memory_bytes".into(),
                    kind: ReadingKind::Demand,
                    value: None,
                    source: "unmeasured".into(),
                });
            }
        }
    }

    // Immovable pods (local-volume claims, hostPath mounts, DaemonSet pods)
    // contribute their measured peak to the host's pinned peak so
    // A = allocatable - pinned.
    let mut pinned_sums: BTreeMap<String, (Option<u64>, Option<u64>)> = BTreeMap::new();
    for pod in pods
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if !pod_is_running(pod) {
            continue;
        }
        let Some(name) = pod.pointer("/metadata/name").and_then(Value::as_str) else {
            continue;
        };
        let Some(node) = pod_node.get(name) else {
            continue;
        };
        if !host_ids.contains(node) {
            continue;
        }
        let claims: Vec<String> = pod
            .pointer("/spec/volumes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| {
                v.pointer("/persistentVolumeClaim/claimName")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .filter(|c| claim_host.contains_key(c))
            .collect();
        let has_host_path = pod
            .pointer("/spec/volumes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .any(|v| {
                v.pointer("/hostPath/path")
                    .and_then(Value::as_str)
                    .is_some()
            });
        let is_daemonset = pod
            .pointer("/metadata/ownerReferences/0/kind")
            .and_then(Value::as_str)
            == Some("DaemonSet");
        if claims.is_empty() && !has_host_path && !is_daemonset {
            continue;
        }
        let entry = pinned_sums.entry(node.clone()).or_insert((None, None));
        match usage_map.get(name) {
            Some(sample) if sample.cpu.is_some() && sample.memory.is_some() => {
                entry.0 = Some(
                    entry
                        .0
                        .unwrap_or(0u64)
                        .saturating_add(sample.cpu.unwrap_or(0)),
                );
                entry.1 = Some(
                    entry
                        .1
                        .unwrap_or(0u64)
                        .saturating_add(sample.memory.unwrap_or(0)),
                );
            }
            _ => {
                entry.0 = None;
                entry.1 = None;
            }
        }
    }
    for host in hosts.iter_mut() {
        let (cpu, memory) = pinned_sums
            .get(&host.id)
            .copied()
            .unwrap_or((Some(0), Some(0)));
        if cpu.is_none() || memory.is_none() {
            host.pinned_peak = BTreeMap::from([
                ("cpu_millicores".into(), None),
                ("memory_bytes".into(), None),
            ]);
        } else {
            host.pinned_peak = BTreeMap::from([
                ("cpu_millicores".into(), cpu),
                ("memory_bytes".into(), memory),
            ]);
        }
    }

    let mut units = Vec::new();
    for workload in workloads
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let kind = workload.get("kind").and_then(Value::as_str).unwrap_or("");
        if !matches!(kind, "Deployment" | "StatefulSet") {
            continue;
        }
        let Some(name) = workload.pointer("/metadata/name").and_then(Value::as_str) else {
            continue;
        };
        let Some(replicas) = workload.pointer("/spec/replicas").and_then(Value::as_u64) else {
            continue;
        };
        let pod_spec = workload.pointer(cog_core::contract::env_supersede::POD_TEMPLATE);
        let required_labels: BTreeMap<String, String> = pod_spec
            .and_then(|p| p.get("nodeSelector"))
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        let mut required_volumes = BTreeSet::new();
        for volume in pod_spec
            .and_then(|p| p.get("volumes"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(claim) = volume
                .pointer("/persistentVolumeClaim/claimName")
                .and_then(Value::as_str)
            {
                if claim_host.contains_key(claim) {
                    required_volumes.insert(claim.to_string());
                }
            }
            if let Some(path) = volume.pointer("/hostPath/path").and_then(Value::as_str) {
                required_volumes.insert(format!("hostPath:{path}"));
            }
        }
        if replicas <= 1 {
            if let Some(claims) = workload_claims.get(name) {
                for claim in claims {
                    if claim_host.contains_key(claim) {
                        required_volumes.insert(claim.clone());
                    }
                }
            }
        }
        let id = format!("{kind}/{name}");
        let measured_lane = lanes
            .get(name)
            .filter(|lane| lane.answered > 0)
            .and_then(|lane| {
                let per_replica = lane.lanes_per_replica.filter(|lanes| *lanes > 0)? as u64;
                let total = lane.holding.saturating_add(lane.waiting) as u64;
                // A zero reading from running replicas cannot be used to scale
                // to zero while demand is only sourced from those same pods:
                // the next round would have no replica left to report demand.
                // Hold the current count until an independent queue reading
                // exists for zero-replica decisions.
                (total > 0).then_some((total, per_replica))
            });
        let (total_demand, capacity_per_replica) = match measured_lane {
            Some((total, per_replica)) => (Some(total), Some(per_replica)),
            None => (None, None),
        };
        let (cpu, memory) = pod_demands.get(name).copied().unwrap_or((None, None));
        let missing = workload_missing.get(name).copied().unwrap_or(false);
        if cpu.is_none() || memory.is_none() || missing {
            if replicas > 0 {
                for dimension in ["cpu_millicores", "memory_bytes"] {
                    readings.push(MeasuredReading {
                        layer: Layer::Pod,
                        entity: id.clone(),
                        dimension: dimension.into(),
                        kind: ReadingKind::Demand,
                        value: None,
                        source: "unmeasured".into(),
                    });
                }
            }
            continue;
        }
        let mut pinned_replicas = BTreeMap::new();
        if !required_volumes.is_empty() {
            if let Some(host) = unique_constraint_host(&hosts, &required_volumes, &required_labels)
            {
                for replica in 0..replicas as u32 {
                    pinned_replicas.insert(replica, host.clone());
                }
            }
        }
        if let Some(pod_pins) = workload_replica_pins.get(name) {
            for (replica, host) in pod_pins {
                if u64::from(*replica) < replicas {
                    pinned_replicas.insert(*replica, host.clone());
                }
            }
        }
        units.push(UnitFacts {
            id,
            replicas,
            total_demand,
            capacity_per_replica,
            demand: BTreeMap::from([
                ("cpu_millicores".into(), cpu.unwrap_or(0)),
                ("memory_bytes".into(), memory.unwrap_or(0)),
            ]),
            required_devices: BTreeSet::new(),
            required_volumes,
            required_labels,
            required_peer: None,
            loss_by_host: BTreeMap::new(),
            pinned_replicas,
        });
    }

    CollectedFacts {
        hosts,
        units,
        paths: BTreeMap::new(),
        readings,
        unmeasured_reason: None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReconcileOutcome {
    Solved { bindings: usize },
    Unresolved { reason: String },
}

fn readings_with_window(
    measured: &[MeasuredReading],
    window: &ObservationWindow,
    now: u64,
) -> Vec<Reading> {
    measured
        .iter()
        .filter_map(|r| match r.value {
            Some(value) => Reading::measured(
                r.layer,
                r.entity.clone(),
                r.dimension.clone(),
                r.kind,
                value,
                r.source.clone(),
                window.window_secs,
                window.freshness_secs,
                now,
            )
            .ok(),
            None => Reading::absent(
                r.layer,
                r.entity.clone(),
                r.dimension.clone(),
                r.kind,
                r.source.clone(),
                window.window_secs,
                window.freshness_secs,
                now,
            )
            .ok(),
        })
        .collect()
}

/// One reconcile step: derive the window from event times, solve, and persist
/// either the proven binding or the explicit unresolved reason.
pub fn reconcile(
    state: &mut PlacementRuntimeState,
    path: &Path,
    facts: &CollectedFacts,
    now: u64,
) -> ReconcileOutcome {
    state.event_times.push(now);
    let Some(window) = derive_observation_window(&state.event_times) else {
        state.status = RuntimeStatus::Unresolved {
            reason: "observation_window_unmeasured".into(),
        };
        state.last_unresolved_at = Some(now);
        if let Err(e) = state.save(path) {
            warn!(error = %e, "placement runtime: unresolved state save failed");
        }
        return ReconcileOutcome::Unresolved {
            reason: "observation_window_unmeasured".into(),
        };
    };
    state.readings = readings_with_window(&facts.readings, &window, now);
    // Keep one prior gap beyond the measured window so the next window can still
    // be derived when the event rhythm changes.
    let cutoff = now.saturating_sub(window.window_secs.saturating_mul(2));
    state.event_times.retain(|t| *t >= cutoff);

    let outcome = if let Some(reason) = facts.unmeasured_reason.clone() {
        Err(PlacementError::Unmeasured { unit: reason })
    } else if facts.units.is_empty() {
        Err(PlacementError::InvalidInput("no measured units".into()))
    } else {
        let problem = discover_placement(&facts.hosts, &facts.units, &facts.paths);
        solve(&problem)
    };

    match outcome {
        Ok(solution) => {
            let bindings = solution.slots.len();
            state.last_proven = Some(solution);
            state.status = RuntimeStatus::Solved { at: now };
            state.last_unresolved_at = None;
            if let Err(e) = state.save(path) {
                warn!(error = %e, "placement runtime: solved state save failed");
            }
            debug!(bindings, "placement runtime: solved");
            ReconcileOutcome::Solved { bindings }
        }
        Err(error) => {
            let reason = error.to_string();
            state.status = RuntimeStatus::Unresolved {
                reason: reason.clone(),
            };
            state.last_unresolved_at = Some(now);
            if let Err(e) = state.save(path) {
                warn!(error = %e, "placement runtime: unresolved state save failed");
            }
            ReconcileOutcome::Unresolved { reason }
        }
    }
}

#[derive(Debug, Default)]
pub struct PlacementRuntimeReadings {
    metrics: Mutex<Vec<RawMetric>>,
}

impl PlacementRuntimeReadings {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn publish(&self, state: &PlacementRuntimeState) {
        let solved = matches!(state.status, RuntimeStatus::Solved { .. });
        let bindings = state
            .last_proven
            .as_ref()
            .map(|s| s.slots.len() as f64)
            .unwrap_or(0.0);
        let unresolved = state.last_unresolved_at.map(|_| 1.0).unwrap_or(0.0);
        let mut metrics = self.metrics.lock().unwrap_or_else(|e| e.into_inner());
        metrics.clear();
        metrics.push(RawMetric::new(
            SOLVED_METRIC,
            if solved { 1.0 } else { 0.0 },
        ));
        metrics.push(RawMetric::new(BINDINGS_METRIC, bindings));
        metrics.push(RawMetric::new(READINGS_METRIC, state.readings.len() as f64));
        metrics.push(RawMetric::new(UNRESOLVED_METRIC, unresolved));
        if let Some(solution) = state.last_proven.as_ref() {
            for allocation in &solution.unit_replicas {
                let workload = allocation
                    .unit_id
                    .split_once('/')
                    .map(|(_, name)| name)
                    .unwrap_or(&allocation.unit_id);
                metrics.push(
                    RawMetric::new(UNIT_REPLICAS_METRIC, allocation.replicas as f64)
                        .with_label(cog_core::retention::UNIT_LABEL, allocation.unit_id.clone())
                        .with_label(
                            crate::workload_resources::WORKLOAD_LABEL,
                            workload.to_string(),
                        ),
                );
            }
        }
    }
}

#[async_trait]
impl Observable for PlacementRuntimeReadings {
    async fn collect_metrics(&self, _dimension: &str) -> SFResult<Vec<RawMetric>> {
        let metrics = self.metrics.lock().unwrap_or_else(|e| e.into_inner());
        Ok(metrics.clone())
    }

    async fn collect_trace(&self, _task_id: &str) -> SFResult<Vec<TraceFragment>> {
        Ok(Vec::new())
    }

    fn available_dimensions(&self) -> Vec<DimensionSpec> {
        Vec::new()
    }
}

async fn kubectl(args: &[&str]) -> Result<String, String> {
    let cmdline = format!("kubectl {args:?}");
    let mut cmd = tokio::process::Command::new("kubectl");
    cmd.args(args).kill_on_drop(true);
    let outcome = cog_core::progress::run_child_watched_with_pid(cmd, &cmdline, |_pid| {})
        .await
        .map_err(|e| format!("{cmdline} could not run: {e}"))?;
    let cog_core::progress::ChildOutcome::Exited(out) = outcome;
    if !out.status.success() {
        return Err(format!(
            "kubectl {args:?} exited {}: {}",
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

async fn fetch_json(args: &[&str]) -> Result<Value, String> {
    serde_json::from_str(&kubectl(args).await?).map_err(|e| format!("{args:?}: {e}"))
}

/// Units whose solved assignment is exactly one pod on one host. Multi-replica
/// and StatefulSet bindings live in per-replica claims or per-ordinal
/// admission, never in a shared pod-template selector.
pub fn single_replica_assignments(solution: &PlacementSolution) -> Vec<(String, String)> {
    let mut by_unit: BTreeMap<&str, Vec<&crate::placement::PlacementSlot>> = BTreeMap::new();
    for slot in &solution.slots {
        by_unit.entry(slot.unit_id.as_str()).or_default().push(slot);
    }
    by_unit
        .into_iter()
        .filter_map(|(unit, slots)| {
            (slots.len() == 1).then(|| (unit.to_string(), slots[0].host_id.clone()))
        })
        .collect()
}

pub fn unit_target(unit_id: &str) -> Option<(&str, &str)> {
    let (kind, name) = unit_id.split_once('/')?;
    matches!(kind, "Deployment").then_some((kind, name))
}

pub fn replica_target(unit_id: &str) -> Option<(&str, &str)> {
    let (kind, name) = unit_id.split_once('/')?;
    matches!(kind, "Deployment" | "StatefulSet").then_some((kind, name))
}

pub fn binding_patch(host: &str) -> Value {
    serde_json::json!({
        "spec": {
            "template": {
                "spec": {
                    "nodeSelector": {
                        "kubernetes.io/hostname": host
                    }
                }
            }
        }
    })
}

fn workload_already_bound(workloads: &Value, kind: &str, name: &str, host: &str) -> bool {
    workloads
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|item| {
            item.get("kind").and_then(Value::as_str) == Some(kind)
                && item.pointer("/metadata/name").and_then(Value::as_str) == Some(name)
        })
        .is_some_and(|item| {
            item.pointer("/spec/template/spec/nodeSelector/kubernetes.io~1hostname")
                .and_then(Value::as_str)
                == Some(host)
        })
}

fn workload_host_binding(workloads: &Value, kind: &str, name: &str) -> Option<String> {
    workloads
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|item| {
            item.get("kind").and_then(Value::as_str) == Some(kind)
                && item.pointer("/metadata/name").and_then(Value::as_str) == Some(name)
        })
        .and_then(|item| {
            item.pointer("/spec/template/spec/nodeSelector")
                .and_then(Value::as_object)
                .and_then(|selector| selector.get("kubernetes.io/hostname"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
}

/// Deployments whose template still carries a solver-owned host binding even
/// though the current solution is no longer exactly one pod on one host. Units
/// absent from the solution are left alone: they were not measured this round,
/// and "not measured" is not a reason to remove a binding that was proven.
pub(crate) fn stale_template_bindings(
    workloads: &Value,
    solution: &PlacementSolution,
) -> Vec<String> {
    let desired: BTreeSet<String> = single_replica_assignments(solution)
        .into_iter()
        .map(|(unit, _)| unit)
        .collect();
    let mut no_template_binding: BTreeSet<String> = BTreeSet::new();
    for allocation in &solution.unit_replicas {
        if allocation.replicas != 1 {
            no_template_binding.insert(allocation.unit_id.clone());
        }
    }
    let mut slot_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for slot in &solution.slots {
        *slot_counts.entry(slot.unit_id.as_str()).or_default() += 1;
    }
    for (unit, count) in slot_counts {
        if count != 1 {
            no_template_binding.insert(unit.to_string());
        }
    }
    let mut stale = Vec::new();
    for item in workloads
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if item.get("kind").and_then(Value::as_str) != Some("Deployment") {
            continue;
        }
        let Some(name) = item.pointer("/metadata/name").and_then(Value::as_str) else {
            continue;
        };
        let unit = format!("Deployment/{name}");
        if desired.contains(&unit) || !no_template_binding.contains(&unit) {
            continue;
        }
        if workload_host_binding(workloads, "Deployment", name).is_some() {
            stale.push(name.to_string());
        }
    }
    stale
}

fn workload_replicas(workloads: &Value, kind: &str, name: &str) -> Option<u64> {
    workloads
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|item| {
            item.get("kind").and_then(Value::as_str) == Some(kind)
                && item.pointer("/metadata/name").and_then(Value::as_str) == Some(name)
        })
        .and_then(|item| item.pointer("/spec/replicas").and_then(Value::as_u64))
}

pub fn replica_patch(replicas: u64) -> Value {
    serde_json::json!({ "spec": { "replicas": replicas } })
}

async fn apply_unit_replicas(ns: &str, workloads: &Value, solution: &PlacementSolution) -> usize {
    let mut changed = 0usize;
    for allocation in &solution.unit_replicas {
        let Some((kind, name)) = replica_target(&allocation.unit_id) else {
            continue;
        };
        if workload_replicas(workloads, kind, name) == Some(allocation.replicas) {
            continue;
        }
        let resource = match kind {
            "Deployment" => "deployment",
            "StatefulSet" => "statefulset",
            _ => continue,
        };
        if crate::mainline_deployer::workload_kind_of_resource(resource).is_none() {
            continue;
        }
        let body = replica_patch(allocation.replicas).to_string();
        match kubectl(&[
            "patch",
            resource,
            name,
            "-n",
            ns,
            "--type",
            "strategic",
            "-p",
            &body,
        ])
        .await
        {
            Ok(_) => {
                changed += 1;
                info!(
                    kind,
                    name,
                    replicas = allocation.replicas,
                    "placement runtime: applied solved replica count"
                );
            }
            Err(error) => warn!(
                kind,
                name,
                replicas = allocation.replicas,
                %error,
                "placement runtime: replica patch failed"
            ),
        }
    }
    changed
}

async fn apply_single_replica_bindings(
    ns: &str,
    workloads: &Value,
    solution: &PlacementSolution,
) -> usize {
    let mut changed = 0usize;
    for (unit_id, host) in single_replica_assignments(solution) {
        let Some((kind, name)) = unit_target(&unit_id) else {
            continue;
        };
        if workload_already_bound(workloads, kind, name, &host) {
            continue;
        }
        let resource = match kind {
            "Deployment" => "deployment",
            _ => continue,
        };
        if crate::mainline_deployer::workload_kind_of_resource(resource).is_none() {
            continue;
        }
        let body = binding_patch(&host).to_string();
        match kubectl(&[
            "patch",
            resource,
            name,
            "-n",
            ns,
            "--type",
            "strategic",
            "-p",
            &body,
        ])
        .await
        {
            Ok(_) => {
                changed += 1;
                info!(kind, name, %host, "placement runtime: bound single-replica workload");
            }
            Err(error) => {
                warn!(kind, name, %host, %error, "placement runtime: binding patch failed")
            }
        }
    }
    changed
}

async fn clear_stale_template_bindings(
    ns: &str,
    workloads: &Value,
    solution: &PlacementSolution,
) -> usize {
    let mut changed = 0usize;
    for name in stale_template_bindings(workloads, solution) {
        let body = serde_json::json!([{
            "op": "remove",
            "path": "/spec/template/spec/nodeSelector/kubernetes.io~1hostname"
        }])
        .to_string();
        match kubectl(&[
            "patch",
            "deployment",
            &name,
            "-n",
            ns,
            "--type=json",
            "-p",
            &body,
        ])
        .await
        {
            Ok(_) => {
                changed += 1;
                info!(
                    name,
                    "placement runtime: cleared a template binding that no longer applies"
                );
            }
            Err(error) => warn!(
                name,
                %error,
                "placement runtime: stale template binding cleanup failed"
            ),
        }
    }
    changed
}

async fn round(
    state: &mut PlacementRuntimeState,
    path: &Path,
    readings: &PlacementRuntimeReadings,
    workload_resources: &crate::workload_resources::WorkloadResourcesReadings,
) -> Result<ReconcileOutcome, String> {
    let ns = cog_core::topology::namespace();
    let nodes = fetch_json(&["get", "nodes", "-o", "json"]).await?;
    let pods = fetch_json(&["get", "pods", "-n", ns.as_str(), "-o", "json"]).await?;
    let replicasets = fetch_json(&["get", "replicasets", "-n", ns.as_str(), "-o", "json"]).await?;
    let workloads = fetch_json(&[
        "get",
        "deployments,statefulsets",
        "-n",
        ns.as_str(),
        "-o",
        "json",
    ])
    .await?;
    let pvcs = fetch_json(&["get", "pvc", "-n", ns.as_str(), "-o", "json"]).await?;
    let usage = match kubectl(&["get", "--raw", "/apis/metrics.k8s.io/v1beta1/pods"]).await {
        Ok(body) => serde_json::from_str::<Value>(&body).ok(),
        Err(e) => {
            warn!(error = %e, "placement runtime: metrics-server demand unreadable");
            None
        }
    };
    let endpoints = match fetch_json(&[
        "get",
        "endpoints",
        "cogneva-host-ledger",
        "-n",
        ns.as_str(),
        "-o",
        "json",
    ])
    .await
    {
        Ok(endpoints) => Some(endpoints),
        Err(error) => {
            warn!(%error, "placement runtime: host-ledger endpoints unreadable");
            None
        }
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let usage = usage_with_host_ledger_fallback(
        &pods,
        usage,
        endpoints.as_ref(),
        &mut state.cgroup_cpu_samples,
        now,
    )
    .await;
    let facts = collect_facts(
        &nodes,
        &pods,
        &replicasets,
        &workloads,
        &pvcs,
        usage.as_ref(),
        &workload_resources.lane_readings(),
    );
    let outcome = reconcile(state, path, &facts, now);
    if matches!(outcome, ReconcileOutcome::Solved { .. }) {
        if let Some(solution) = state.last_proven.clone() {
            let changed_replicas = apply_unit_replicas(ns.as_str(), &workloads, &solution).await;
            let changed = apply_single_replica_bindings(ns.as_str(), &workloads, &solution).await;
            let changed_cleanup =
                clear_stale_template_bindings(ns.as_str(), &workloads, &solution).await;
            if changed > 0 || changed_cleanup > 0 || changed_replicas > 0 {
                if let Err(error) = state.save(path) {
                    warn!(%error, "placement runtime: bound state save failed");
                }
            }
        }
    }
    readings.publish(state);
    Ok(outcome)
}

pub fn spawn_placement_runtime_loop(
    readings: std::sync::Arc<PlacementRuntimeReadings>,
    workload_resources: std::sync::Arc<crate::workload_resources::WorkloadResourcesReadings>,
    shutdown: ShutdownSignal,
) -> Option<tokio::task::JoinHandle<()>> {
    let interval = std::env::var(INTERVAL_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(DEFAULT_INTERVAL_SECS);
    let path = state_path();
    Some(cog_core::loop_health::spawn(
        LOOP,
        cog_core::loop_health::Cadence::Periodic(Duration::from_secs(interval)),
        shutdown.clone(),
        move |beat| {
            let shutdown = shutdown.clone();
            let readings = readings.clone();
            let workload_resources = workload_resources.clone();
            let path = path.clone();
            async move {
                let mut state = PlacementRuntimeState::load(&path);
                let mut ticker = tokio::time::interval(Duration::from_secs(interval));
                loop {
                    beat.beat();
                    tokio::select! {
                        // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
                        _ = ticker.tick() => {}
                        _ = shutdown.wait() => break,
                    }
                    match round(&mut state, &path, &readings, &workload_resources).await {
                        Ok(ReconcileOutcome::Solved { bindings }) => {
                            info!(bindings, "placement runtime: round solved")
                        }
                        Ok(ReconcileOutcome::Unresolved { reason }) => {
                            warn!(%reason, "placement runtime: round unresolved")
                        }
                        Err(error) => {
                            warn!(%error, "placement runtime: snapshot read failed; keeping the last proven binding")
                        }
                    }
                }
            }
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn nodes() -> Value {
        json!({"items": [
            {"metadata": {"name": "h-a", "labels": {"cogneva.site": "server"}},
             "status": {"conditions": [{"type": "Ready", "status": "True"}],
                        "allocatable": {"cpu": "4", "memory": "8Gi"}}},
            {"metadata": {"name": "h-b", "labels": {"cogneva.site": "server"}},
             "status": {"conditions": [{"type": "Ready", "status": "True"}],
                        "allocatable": {"cpu": "8", "memory": "16Gi"}}}
        ]})
    }

    fn workloads() -> Value {
        json!({"items": [
            {"kind": "Deployment", "metadata": {"name": "gw"},
             "spec": {"replicas": 2, "template": {"spec": {
                 "nodeSelector": {"cogneva.site": "server"},
                 "volumes": [], "containers": [{"name": "app"}]
             }}}}
        ]})
    }

    fn pods() -> Value {
        json!({"items": [
            {"metadata": {"name": "gw-1", "ownerReferences": [{"kind": "ReplicaSet", "name": "gw-a"}]},
             "spec": {"nodeName": "h-a", "containers": [{"name": "app"}]},
             "status": {"phase": "Running"}},
            {"metadata": {"name": "gw-2", "ownerReferences": [{"kind": "ReplicaSet", "name": "gw-a"}]},
             "spec": {"nodeName": "h-b", "containers": [{"name": "app"}]},
             "status": {"phase": "Running"}}
        ]})
    }

    fn replicasets() -> Value {
        json!({"items": [{"metadata": {"name": "gw-a", "ownerReferences": [{"kind": "Deployment", "name": "gw"}]}}]})
    }

    fn usage() -> Value {
        json!({"items": [
            {"metadata": {"name": "gw-1"}, "containers": [{"usage": {"cpu": "100m", "memory": "100Mi"}}]},
            {"metadata": {"name": "gw-2"}, "containers": [{"usage": {"cpu": "200m", "memory": "200Mi"}}]}
        ]})
    }

    #[test]
    fn facts_preserve_capacity_and_measured_demand_without_declarations() {
        let facts = collect_facts(
            &nodes(),
            &pods(),
            &replicasets(),
            &workloads(),
            &json!({"items": []}),
            Some(&usage()),
            &BTreeMap::new(),
        );
        assert_eq!(facts.hosts.len(), 2);
        assert_eq!(facts.hosts[0].capacity["cpu_millicores"], Some(4000));
        assert_eq!(
            facts.hosts[1].capacity["memory_bytes"],
            Some(16 * 1024 * 1024 * 1024)
        );
        assert_eq!(facts.units.len(), 1);
        assert_eq!(facts.units[0].id, "Deployment/gw");
        assert_eq!(facts.units[0].replicas, 2);
        assert_eq!(facts.units[0].total_demand, None);
        assert_eq!(facts.units[0].capacity_per_replica, None);
        assert_eq!(facts.units[0].demand.get("cpu_millicores"), Some(&200));
        assert_eq!(facts.units[0].demand["memory_bytes"], 200 * 1024 * 1024);
        assert!(facts
            .readings
            .iter()
            .any(|r| r.kind == ReadingKind::Capacity && r.value == Some(4000)));
    }

    #[test]
    fn lane_reading_becomes_solver_demand_and_capacity() {
        let lanes = BTreeMap::from([(
            "gw".to_string(),
            QueueReading {
                answered: 2,
                holding: 3,
                waiting: 1,
                slots: 8,
                lanes_per_replica: Some(4),
            },
        )]);
        let facts = collect_facts(
            &nodes(),
            &pods(),
            &replicasets(),
            &workloads(),
            &json!({"items": []}),
            Some(&usage()),
            &lanes,
        );
        assert_eq!(facts.units[0].total_demand, Some(4));
        assert_eq!(facts.units[0].capacity_per_replica, Some(4));
    }

    #[test]
    fn an_unanswered_lane_does_not_become_zero_demand() {
        let lanes = BTreeMap::from([(
            "gw".to_string(),
            QueueReading {
                answered: 0,
                holding: 0,
                waiting: 0,
                slots: 0,
                lanes_per_replica: None,
            },
        )]);
        let facts = collect_facts(
            &nodes(),
            &pods(),
            &replicasets(),
            &workloads(),
            &json!({"items": []}),
            Some(&usage()),
            &lanes,
        );
        assert_eq!(facts.units[0].total_demand, None);
        assert_eq!(facts.units[0].capacity_per_replica, None);
    }

    #[test]
    fn first_round_is_unresolved_then_window_and_solution_are_persisted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let facts = collect_facts(
            &nodes(),
            &pods(),
            &replicasets(),
            &workloads(),
            &json!({"items": []}),
            Some(&usage()),
            &BTreeMap::new(),
        );
        let mut state = PlacementRuntimeState::default();
        assert!(matches!(
            reconcile(&mut state, &path, &facts, 100),
            ReconcileOutcome::Unresolved { .. }
        ));
        assert!(state.last_proven.is_none());
        assert!(matches!(
            reconcile(&mut state, &path, &facts, 110),
            ReconcileOutcome::Solved { bindings: 2 }
        ));
        let loaded = PlacementRuntimeState::load(&path);
        assert!(loaded.last_proven.is_some());
        assert_eq!(
            loaded
                .readings
                .iter()
                .filter(|r| r.layer == Layer::Node)
                .count(),
            4
        );
        assert!(matches!(loaded.status, RuntimeStatus::Solved { .. }));
    }

    #[test]
    fn unmeasured_round_keeps_the_previous_proven_binding() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let good = collect_facts(
            &nodes(),
            &pods(),
            &replicasets(),
            &workloads(),
            &json!({"items": []}),
            Some(&usage()),
            &BTreeMap::new(),
        );
        let mut state = PlacementRuntimeState::default();
        reconcile(&mut state, &path, &good, 100);
        reconcile(&mut state, &path, &good, 110);
        let before = state.last_proven.clone().unwrap();
        let bad = collect_facts(
            &nodes(),
            &pods(),
            &replicasets(),
            &workloads(),
            &json!({"items": []}),
            None,
            &BTreeMap::new(),
        );
        let outcome = reconcile(&mut state, &path, &bad, 120);
        assert!(matches!(outcome, ReconcileOutcome::Unresolved { .. }));
        assert_eq!(state.last_proven.as_ref(), Some(&before));
        assert!(matches!(state.status, RuntimeStatus::Unresolved { .. }));
    }

    #[test]
    fn only_single_replica_solutions_become_template_bindings() {
        let solution = PlacementSolution {
            unit_replicas: Vec::new(),
            slots: vec![
                crate::placement::PlacementSlot {
                    unit_id: "Deployment/one".into(),
                    replica: 0,
                    host_id: "h-a".into(),
                },
                crate::placement::PlacementSlot {
                    unit_id: "Deployment/two".into(),
                    replica: 0,
                    host_id: "h-a".into(),
                },
                crate::placement::PlacementSlot {
                    unit_id: "Deployment/two".into(),
                    replica: 1,
                    host_id: "h-b".into(),
                },
                crate::placement::PlacementSlot {
                    unit_id: "Deployment/same-host".into(),
                    replica: 0,
                    host_id: "h-a".into(),
                },
                crate::placement::PlacementSlot {
                    unit_id: "Deployment/same-host".into(),
                    replica: 1,
                    host_id: "h-a".into(),
                },
            ],
            counts: Vec::new(),
            loss_seconds: 0,
            balance: Vec::new(),
            canonical: String::new(),
        };
        assert_eq!(
            single_replica_assignments(&solution),
            vec![("Deployment/one".to_string(), "h-a".to_string())]
        );
        assert_eq!(unit_target("Deployment/one"), Some(("Deployment", "one")));
        assert_eq!(unit_target("StatefulSet/db"), None);
        assert_eq!(unit_target("DaemonSet/x"), None);
        assert_eq!(
            binding_patch("h-a")["spec"]["template"]["spec"]["nodeSelector"]
                ["kubernetes.io/hostname"],
            json!("h-a")
        );
        let workloads = json!({"items": [{
            "kind": "Deployment",
            "metadata": {"name": "one"},
            "spec": {"template": {"spec": {"nodeSelector": {"kubernetes.io/hostname": "h-a"}}}}
        }]});
        assert!(workload_already_bound(
            &workloads,
            "Deployment",
            "one",
            "h-a"
        ));
        assert!(!workload_already_bound(
            &workloads,
            "Deployment",
            "one",
            "h-b"
        ));
    }

    #[test]
    fn stale_template_bindings_are_only_cleared_for_units_no_longer_single_replica() {
        let solution = PlacementSolution {
            unit_replicas: vec![
                crate::placement::UnitAllocation {
                    unit_id: "Deployment/one".into(),
                    replicas: 1,
                },
                crate::placement::UnitAllocation {
                    unit_id: "Deployment/two".into(),
                    replicas: 2,
                },
                crate::placement::UnitAllocation {
                    unit_id: "Deployment/zero".into(),
                    replicas: 0,
                },
            ],
            slots: vec![
                crate::placement::PlacementSlot {
                    unit_id: "Deployment/one".into(),
                    replica: 0,
                    host_id: "h-a".into(),
                },
                crate::placement::PlacementSlot {
                    unit_id: "Deployment/two".into(),
                    replica: 0,
                    host_id: "h-a".into(),
                },
                crate::placement::PlacementSlot {
                    unit_id: "Deployment/two".into(),
                    replica: 1,
                    host_id: "h-a".into(),
                },
            ],
            counts: Vec::new(),
            loss_seconds: 0,
            balance: Vec::new(),
            canonical: String::new(),
        };
        let workloads = json!({"items": [
            {"kind": "Deployment", "metadata": {"name": "one"},
             "spec": {"template": {"spec": {"nodeSelector": {"kubernetes.io/hostname": "h-a"}}}}},
            {"kind": "Deployment", "metadata": {"name": "two"},
             "spec": {"template": {"spec": {"nodeSelector": {"kubernetes.io/hostname": "h-a"}}}}},
            {"kind": "Deployment", "metadata": {"name": "zero"},
             "spec": {"template": {"spec": {"nodeSelector": {"kubernetes.io/hostname": "h-a"}}}}},
            {"kind": "Deployment", "metadata": {"name": "unmeasured"},
             "spec": {"template": {"spec": {"nodeSelector": {"kubernetes.io/hostname": "h-a"}}}}}
        ]});
        assert_eq!(
            stale_template_bindings(&workloads, &solution),
            vec!["two".to_string(), "zero".to_string()]
        );
    }

    #[test]
    fn local_volume_constraint_pins_a_unit_to_its_bound_host() {
        let pvcs = json!({"items": [{
            "metadata": {
                "name": "data",
                "annotations": {"volume.kubernetes.io/selected-node": "h-b"}
            }
        }]});
        let mut workloads = workloads();
        workloads["items"][0]["spec"]["template"]["spec"]["volumes"] =
            json!([{"name": "data", "persistentVolumeClaim": {"claimName": "data"}}]);
        let facts = collect_facts(
            &nodes(),
            &pods(),
            &replicasets(),
            &workloads,
            &pvcs,
            Some(&usage()),
            &BTreeMap::new(),
        );
        let problem = discover_placement(&facts.hosts, &facts.units, &facts.paths);
        assert_eq!(
            problem.units[0].feasible_hosts,
            BTreeSet::from(["h-b".to_string()])
        );
    }

    #[test]
    fn host_ledger_cgroup_metrics_fill_demand_missing_from_metrics_server() {
        let metrics =
            "cogneva_pod_cgroup_memory_working_set_bytes{node=\"h-b\",uid=\"u2\"} 734003200\n\
cogneva_pod_cgroup_cpu_seconds_total{node=\"h-b\",uid=\"u2\"} 12.5\n";
        let memory = parse_pod_cgroup_metric(metrics, POD_CGROUP_MEMORY_BYTES_METRIC);
        let cpu = parse_pod_cgroup_metric(metrics, POD_CGROUP_CPU_SECONDS_TOTAL_METRIC);
        assert_eq!(memory.get("u2"), Some(&734_003_200.0));
        assert_eq!(cpu.get("u2"), Some(&12.5));
        let previous = CgroupCpuSample {
            usage_seconds: 10.0,
            observed_at: 100,
        };
        assert_eq!(cgroup_cpu_millicores(Some(&previous), 12.5, 110), Some(250));
        assert_eq!(cgroup_cpu_millicores(None, 12.5, 110), None);

        let mut items = vec![json!({
            "metadata": {"name": "gw-1"},
            "containers": [{"usage": {"cpu": "100m", "memory": "100Mi"}}]
        })];
        items.push(json!({
            "metadata": {"name": "gw-2"},
            "containers": [{"usage": {"cpu": "250m", "memory": "700Mi"}}],
            "source": "host-ledger-cgroup"
        }));
        let facts = collect_facts(
            &nodes(),
            &pods(),
            &replicasets(),
            &workloads(),
            &json!({"items": []}),
            Some(&json!({"items": items})),
            &BTreeMap::new(),
        );
        assert_eq!(facts.units.len(), 1);
        assert_eq!(facts.units[0].demand["cpu_millicores"], 250);
        assert_eq!(facts.units[0].demand["memory_bytes"], 700 * 1024 * 1024);
        assert!(facts
            .readings
            .iter()
            .any(|r| r.entity == "gw-2" && r.source == "host-ledger-cgroup"));
    }

    #[test]
    fn host_path_mounts_pin_a_unit_to_the_host_that_has_the_path() {
        let mut pods = pods();
        pods["items"][0]["spec"]["volumes"] =
            json!([{"name": "only-a", "hostPath": {"path": "/var/lib/only-a"}}]);
        let mut workloads = workloads();
        workloads["items"][0]["spec"]["template"]["spec"]["volumes"] =
            json!([{"name": "only-a", "hostPath": {"path": "/var/lib/only-a"}}]);
        let facts = collect_facts(
            &nodes(),
            &pods,
            &replicasets(),
            &workloads,
            &json!({"items": []}),
            Some(&usage()),
            &BTreeMap::new(),
        );
        let problem = discover_placement(&facts.hosts, &facts.units, &facts.paths);
        assert_eq!(
            problem.units[0].feasible_hosts,
            BTreeSet::from(["h-a".to_string()])
        );
    }

    #[test]
    fn daemonset_pods_are_subtracted_from_contributable_capacity() {
        let mut pods = pods();
        pods["items"].as_array_mut().unwrap().push(json!({
            "metadata": {
                "name": "ds-1",
                "ownerReferences": [{"kind": "DaemonSet", "name": "ds"}]
            },
            "spec": {"nodeName": "h-a", "containers": [{"name": "agent"}]},
            "status": {"phase": "Running"}
        }));
        let mut usage = usage();
        usage["items"].as_array_mut().unwrap().push(json!({
            "metadata": {"name": "ds-1"},
            "containers": [{"usage": {"cpu": "500m", "memory": "1024Mi"}}]
        }));
        let facts = collect_facts(
            &nodes(),
            &pods,
            &replicasets(),
            &workloads(),
            &json!({"items": []}),
            Some(&usage),
            &BTreeMap::new(),
        );
        let pinned = &facts.hosts[0].pinned_peak;
        assert_eq!(pinned["cpu_millicores"], Some(500));
        assert_eq!(pinned["memory_bytes"], Some(1024 * 1024 * 1024));
        assert_eq!(facts.hosts[1].pinned_peak["cpu_millicores"], Some(0));
    }
    #[test]
    fn missing_workload_demand_is_published_absent_without_blocking_measured_units() {
        let mut pods = pods();
        pods["items"].as_array_mut().unwrap().push(json!({
            "metadata": {
                "name": "other-1",
                "ownerReferences": [{"kind": "StatefulSet", "name": "other"}]
            },
            "spec": {"nodeName": "h-b", "containers": [{"name": "app"}]},
            "status": {"phase": "Running"}
        }));
        let mut workloads = workloads();
        workloads["items"].as_array_mut().unwrap().push(json!({
            "kind": "StatefulSet",
            "metadata": {"name": "other"},
            "spec": {"replicas": 1, "template": {"spec": {
                "nodeSelector": {"cogneva.site": "server"},
                "volumes": [], "containers": [{"name": "app"}]
            }}}
        }));
        let facts = collect_facts(
            &nodes(),
            &pods,
            &replicasets(),
            &workloads,
            &json!({"items": []}),
            Some(&usage()),
            &BTreeMap::new(),
        );
        assert_eq!(facts.units.len(), 1);
        assert_eq!(facts.units[0].id, "Deployment/gw");
        assert!(facts
            .readings
            .iter()
            .any(|r| r.entity == "StatefulSet/other"
                && r.value.is_none()
                && r.source == "unmeasured"));
    }
    #[test]
    fn statefulset_replica_claims_pin_each_replica_and_are_not_charged_twice() {
        let workloads = json!({"items": [{
            "kind": "StatefulSet",
            "metadata": {"name": "db"},
            "spec": {"replicas": 2, "template": {"spec": {
                "nodeSelector": {"cogneva.site": "server"},
                "volumes": [], "containers": [{"name": "db"}]
            }}}
        }]});
        let pods = json!({"items": [
            {"metadata": {
                "name": "db-0",
                "labels": {"apps.kubernetes.io/pod-index": "0"},
                "ownerReferences": [{"kind": "StatefulSet", "name": "db"}]
             },
             "spec": {"nodeName": "h-a", "volumes": [
                 {"name": "data", "persistentVolumeClaim": {"claimName": "data-db-0"}}
             ]},
             "status": {"phase": "Running"}},
            {"metadata": {
                "name": "db-1",
                "labels": {"apps.kubernetes.io/pod-index": "1"},
                "ownerReferences": [{"kind": "StatefulSet", "name": "db"}]
             },
             "spec": {"nodeName": "h-b", "volumes": [
                 {"name": "data", "persistentVolumeClaim": {"claimName": "data-db-1"}}
             ]},
             "status": {"phase": "Running"}}
        ]});
        let pvcs = json!({"items": [
            {"metadata": {"name": "data-db-0",
                "annotations": {"volume.kubernetes.io/selected-node": "h-a"}}},
            {"metadata": {"name": "data-db-1",
                "annotations": {"volume.kubernetes.io/selected-node": "h-b"}}}
        ]});
        let usage = json!({"items": [
            {"metadata": {"name": "db-0"}, "containers": [
                {"usage": {"cpu": "100m", "memory": "1Gi"}}]},
            {"metadata": {"name": "db-1"}, "containers": [
                {"usage": {"cpu": "100m", "memory": "1Gi"}}]}
        ]});
        let facts = collect_facts(
            &nodes(),
            &pods,
            &json!({"items": []}),
            &workloads,
            &pvcs,
            Some(&usage),
            &BTreeMap::new(),
        );
        assert_eq!(
            facts.units[0].pinned_replicas,
            BTreeMap::from([(0, "h-a".to_string()), (1, "h-b".to_string())])
        );
        let problem = discover_placement(&facts.hosts, &facts.units, &facts.paths);
        let solution = solve(&problem).unwrap();
        assert_eq!(solution.count("StatefulSet/db", "h-a"), 1);
        assert_eq!(solution.count("StatefulSet/db", "h-b"), 1);
        assert!(solution.balance.iter().all(|(_, _, load, _)| *load == 0));
    }
}
