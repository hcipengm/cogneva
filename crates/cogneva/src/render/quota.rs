//! The namespace's ResourceQuota, derived from the renderer's own emitted
//! workloads (A45).
//!
//! A hand-written quota is a second source for what the workloads already
//! declare: it drifts the first time a workload grows, and admission then
//! refuses the next roll while the old pods keep serving. The arithmetic is the
//! projector's law: every emitted workload's replicas times its per-pod
//! footprint (requests and limits, init containers as the max), the worst-case
//! rolling overlap (maxSurge of every Deployment), the deployer's judgment Job
//! (its size from the evolution ConfigMap when that object is present, the
//! admission default layer otherwise), and the pods count at rest plus overlap.
//! Storage is the cluster's measured disk capacity when given, and the declared
//! claims times the headroom factor when the reading is absent.

use super::Inputs;
#[cfg(test)]
use super::Profile;
use serde_json::{json, Value};

const QUOTA_NAME: &str = cog_core::topology::QUOTA;
// cap: fixed — the runtime-pods annotation seeds the runtime loop raises from readings; zero before the first measurement.
// keep: 删掉后读侧拿不到这两格的初值；由「运行期 Pod 的额度读数由循环写回」兜住
const RUNTIME_PODS_SEED_CPU: &str = "0";
// cap: fixed — the memory half of the same seed; the loop raises both from readings.
// keep: 删掉后读侧拿不到这两格的初值；由「运行期 Pod 的额度读数由循环写回」兜住
const RUNTIME_PODS_SEED_MEMORY: &str = "0Gi";
// cap: fixed — the topology/hpa structural floor: a request-face Deployment advertises min(ready nodes, 2) replicas.
// keep: 删掉后额度只按渲染种子（1 副本）算，第二副在准入处被拒；由「HPA 的下限由就绪节点导出」兜住
const REQUEST_FACE_FLOOR_REPLICAS: usize = 2;
// cap: fixed — the storage headroom factor used only when the cluster disk reading is absent: the declared sum is kept at five quarters.
// keep: 删掉后量不到盘时额度会按声明和零余量发；由「量不到盘时只按渲染集体量留五分之一余量」兜住
const STORAGE_HEADROOM_NUMERATOR: u64 = 5;
// cap: fixed — the denominator half of the same five-quarters factor.
// keep: 删掉后余量比例没有单一来源；由「量不到盘时只按渲染集体量留五分之一余量」兜住
const STORAGE_HEADROOM_DENOMINATOR: u64 = 4;
// cap: fixed — binary unit definition (GiB prefix), not a dial.
// keep: 删掉后字节到 GiB 的换算没有单一来源；由「GiB 是二进制单位定义」兜住
const GIB: u128 = 1 << 30;
const TOPOLOGY_REPLICA_ANNOTATION: &str = "cogneva.io/replica-policy";
const EVOLUTION_CONFIG: &str = cog_core::topology::EVOLUTION_CONFIG_CONFIGMAP;
const JOB_CPU_LIMIT_KEY: &str = cog_core::env::ROLLOUT_JOB_CPU_LIMIT;
const JOB_MEMORY_LIMIT_KEY: &str = cog_core::env::ROLLOUT_JOB_MEMORY_LIMIT;
const JOB_CPU_REQUEST_KEY: &str = cog_core::env::ROLLOUT_JOB_CPU_REQUEST;
const JOB_MEMORY_REQUEST_KEY: &str = cog_core::env::ROLLOUT_JOB_MEMORY_REQUEST;

fn scaled_u64(value: f64, scale: f64) -> Option<u64> {
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let scaled = (value * scale).round();
    (scaled.is_finite() && scaled < u64::MAX as f64).then_some(scaled as u64)
}

fn parse_cpu_milli(text: &str) -> Option<u64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(m) = t.strip_suffix('m') {
        return m.trim().parse::<u64>().ok();
    }
    t.parse::<f64>()
        .ok()
        .and_then(|cores| scaled_u64(cores, 1000.0))
}

fn parse_memory_bytes(text: &str) -> Option<u64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    const SUFFIX: &[(&str, u64)] = &[
        ("Pi", 1 << 50),
        ("Ei", 1 << 60),
        ("Ti", 1 << 40),
        ("Gi", 1 << 30),
        ("Mi", 1 << 20),
        ("Ki", 1 << 10),
        ("T", 1_000_000_000_000),
        ("G", 1_000_000_000),
        ("M", 1_000_000),
        ("K", 1_000),
    ];
    for (suffix, scale) in SUFFIX {
        if let Some(n) = t.strip_suffix(suffix) {
            return n
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(|v| scaled_u64(v, *scale as f64));
        }
    }
    t.parse::<u64>().ok()
}

fn cpu_str(milli: u64) -> String {
    milli.div_ceil(1000).to_string()
}

fn mem_str(bytes: u128) -> String {
    let gib = bytes.div_ceil(GIB);
    format!("{gib}Gi")
}

fn parse_percent_or_int(raw: &Value, replicas: usize) -> usize {
    match raw {
        Value::Number(n) => n
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .unwrap_or(0),
        Value::String(s) => {
            let t = s.trim();
            if let Some(p) = t.strip_suffix('%') {
                let Some(pct) = p
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite() && *value >= 0.0)
                else {
                    return 0;
                };
                let scaled = (pct * replicas as f64 / 100.0).ceil();
                if !scaled.is_finite() || scaled >= usize::MAX as f64 {
                    usize::MAX
                } else {
                    scaled as usize
                }
            } else {
                t.parse::<usize>().unwrap_or(0)
            }
        }
        _ => 0,
    }
}

fn surge_extra(doc: &Value, replicas: usize) -> usize {
    let spec = match doc.get("spec") {
        Some(s) => s,
        None => return 0,
    };
    let strategy = spec.get("strategy");
    let kind = strategy
        .and_then(|s| s.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("RollingUpdate");
    if kind != "RollingUpdate" {
        return 0;
    }
    match strategy
        .and_then(|s| s.get("rollingUpdate"))
        .and_then(|r| r.get("maxSurge"))
    {
        Some(raw) => parse_percent_or_int(raw, replicas),
        None => parse_percent_or_int(&json!("25%"), replicas),
    }
}

#[derive(Default, Clone, Copy)]
struct Defaults {
    req_cpu_milli: u64,
    req_mem_bytes: u64,
    lim_cpu_milli: u64,
    lim_mem_bytes: u64,
}

fn admission_defaults(docs: &[Value]) -> Defaults {
    for doc in docs {
        if doc.get("kind").and_then(Value::as_str) != Some("LimitRange") {
            continue;
        }
        for entry in doc
            .pointer("/spec/limits")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if entry.get("type").and_then(Value::as_str) != Some("Container") {
                continue;
            }
            let def = entry.get("default");
            let req = entry.get("defaultRequest");
            let pick = |v: Option<&Value>, f: fn(&str) -> Option<u64>| -> u64 {
                v.and_then(Value::as_str).and_then(f).unwrap_or(0)
            };
            return Defaults {
                req_cpu_milli: pick(req.and_then(|r| r.get("cpu")), parse_cpu_milli),
                req_mem_bytes: pick(req.and_then(|r| r.get("memory")), parse_memory_bytes),
                lim_cpu_milli: pick(def.and_then(|r| r.get("cpu")), parse_cpu_milli),
                lim_mem_bytes: pick(def.and_then(|r| r.get("memory")), parse_memory_bytes),
            };
        }
    }
    Defaults::default()
}

struct Footprint {
    req_cpu: u64,
    req_mem: u64,
    lim_cpu: u64,
    lim_mem: u64,
}

fn tally(containers: Option<&Value>, d: Defaults) -> Footprint {
    let mut f = Footprint {
        req_cpu: 0,
        req_mem: 0,
        lim_cpu: 0,
        lim_mem: 0,
    };
    for c in containers.and_then(Value::as_array).into_iter().flatten() {
        let res = c.get("resources");
        let req = res.and_then(|r| r.get("requests"));
        let lim = res.and_then(|r| r.get("limits"));
        let cpu_req = req
            .and_then(|r| r.get("cpu"))
            .and_then(Value::as_str)
            .and_then(parse_cpu_milli);
        let mem_req = req
            .and_then(|r| r.get("memory"))
            .and_then(Value::as_str)
            .and_then(parse_memory_bytes);
        let cpu_lim = lim
            .and_then(|r| r.get("cpu"))
            .and_then(Value::as_str)
            .and_then(parse_cpu_milli);
        let mem_lim = lim
            .and_then(|r| r.get("memory"))
            .and_then(Value::as_str)
            .and_then(parse_memory_bytes);
        f.req_cpu = f.req_cpu.saturating_add(cpu_req.unwrap_or(d.req_cpu_milli));
        f.req_mem = f.req_mem.saturating_add(mem_req.unwrap_or(d.req_mem_bytes));
        f.lim_cpu = f.lim_cpu.saturating_add(cpu_lim.unwrap_or(d.lim_cpu_milli));
        f.lim_mem = f.lim_mem.saturating_add(mem_lim.unwrap_or(d.lim_mem_bytes));
    }
    f
}

fn pod_footprint(workload_spec: &Value, d: Defaults) -> Footprint {
    let pod_spec = workload_spec
        .pointer("/template/spec")
        .cloned()
        .unwrap_or(Value::Null);
    let main = tally(pod_spec.get("containers"), d);
    let init = tally(pod_spec.get("initContainers"), d);
    Footprint {
        req_cpu: main.req_cpu.max(init.req_cpu),
        req_mem: main.req_mem.max(init.req_mem),
        lim_cpu: main.lim_cpu.max(init.lim_cpu),
        lim_mem: main.lim_mem.max(init.lim_mem),
    }
}

struct Row {
    replicas: usize,
    footprint: Footprint,
    surge: usize,
}

fn workload_rows(docs: &[Value], nodes: usize, d: Defaults) -> Vec<Row> {
    let mut rows = Vec::new();
    for doc in docs {
        let kind = doc.get("kind").and_then(Value::as_str).unwrap_or("");
        if !matches!(
            kind,
            "Deployment" | "StatefulSet" | "DaemonSet" | "Job" | "CronJob"
        ) {
            continue;
        }
        let spec = doc.get("spec").cloned().unwrap_or(Value::Null);
        let mut replicas = match kind {
            "DaemonSet" => nodes,
            "Job" => spec.get("parallelism").and_then(Value::as_u64).unwrap_or(1) as usize,
            "CronJob" => spec
                .pointer("/jobTemplate/spec/parallelism")
                .and_then(Value::as_u64)
                .unwrap_or(1) as usize,
            _ => match spec.get("replicas") {
                None => 1,
                Some(Value::Null) => 0,
                Some(v) => v.as_u64().unwrap_or(0) as usize,
            },
        };
        if kind == "Deployment" {
            let policy = doc
                .pointer(&format!(
                    "/metadata/annotations/{}",
                    TOPOLOGY_REPLICA_ANNOTATION.replace('/', "~1")
                ))
                .and_then(Value::as_str)
                .unwrap_or("");
            if matches!(policy, "topology" | "hpa") && nodes > 0 {
                replicas = nodes.min(REQUEST_FACE_FLOOR_REPLICAS);
            }
        }
        let pod_spec = if kind == "CronJob" {
            spec.pointer("/jobTemplate/spec")
                .cloned()
                .unwrap_or(Value::Null)
        } else {
            spec.clone()
        };
        let footprint = pod_footprint(&pod_spec, d);
        let surge = if kind == "Deployment" {
            surge_extra(doc, replicas)
        } else {
            0
        };
        rows.push(Row {
            replicas,
            footprint,
            surge,
        });
    }
    rows
}

struct JobSize {
    req_cpu: u64,
    req_mem: u64,
    lim_cpu: u64,
    lim_mem: u64,
}

fn deployer_job_size(docs: &[Value], d: Defaults) -> JobSize {
    let cm = docs.iter().find(|doc| {
        doc.get("kind").and_then(Value::as_str) == Some("ConfigMap")
            && doc.pointer("/metadata/name").and_then(Value::as_str) == Some(EVOLUTION_CONFIG)
    });
    let pick = |key: &str| -> Option<String> {
        cm.and_then(|c| {
            c.pointer(&format!(
                "/data/{}",
                key.replace('~', "~0").replace('/', "~1")
            ))
        })
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    };
    JobSize {
        lim_cpu: pick(JOB_CPU_LIMIT_KEY)
            .and_then(|v| parse_cpu_milli(&v))
            .unwrap_or(d.lim_cpu_milli),
        lim_mem: pick(JOB_MEMORY_LIMIT_KEY)
            .and_then(|v| parse_memory_bytes(&v))
            .unwrap_or(d.lim_mem_bytes),
        req_cpu: pick(JOB_CPU_REQUEST_KEY)
            .and_then(|v| parse_cpu_milli(&v))
            .unwrap_or(d.req_cpu_milli),
        req_mem: pick(JOB_MEMORY_REQUEST_KEY)
            .and_then(|v| parse_memory_bytes(&v))
            .unwrap_or(d.req_mem_bytes),
    }
}

/// The quota for this delivery, or `None` where the profile turns resource
/// governance off (the standard profile carries neither the LimitRange nor the
/// quota).
pub fn render(inputs: &Inputs, docs: &[Value]) -> Option<Value> {
    if !inputs.profile.resources_governed() {
        return None;
    }
    let nodes = inputs.topology.total_nodes;
    let defaults = admission_defaults(docs);
    let rows = workload_rows(docs, nodes, defaults);
    if rows.is_empty() {
        return None;
    }
    let mut lim_cpu: u64 = 0;
    let mut lim_mem: u128 = 0;
    let mut req_cpu: u64 = 0;
    let mut req_mem: u128 = 0;
    let mut overlap_lim_cpu: u64 = 0;
    let mut overlap_lim_mem: u128 = 0;
    let mut overlap_req_cpu: u64 = 0;
    let mut overlap_req_mem: u128 = 0;
    let mut pods_at_rest: usize = 0;
    let mut surge_total: usize = 0;
    for r in &rows {
        let reps = r.replicas as u64;
        lim_cpu = lim_cpu.saturating_add(reps.saturating_mul(r.footprint.lim_cpu));
        lim_mem =
            lim_mem.saturating_add((reps as u128).saturating_mul(r.footprint.lim_mem as u128));
        req_cpu = req_cpu.saturating_add(reps.saturating_mul(r.footprint.req_cpu));
        req_mem =
            req_mem.saturating_add((reps as u128).saturating_mul(r.footprint.req_mem as u128));
        let s = r.surge as u64;
        overlap_lim_cpu = overlap_lim_cpu.saturating_add(s.saturating_mul(r.footprint.lim_cpu));
        overlap_lim_mem =
            overlap_lim_mem.saturating_add((s as u128).saturating_mul(r.footprint.lim_mem as u128));
        overlap_req_cpu = overlap_req_cpu.saturating_add(s.saturating_mul(r.footprint.req_cpu));
        overlap_req_mem =
            overlap_req_mem.saturating_add((s as u128).saturating_mul(r.footprint.req_mem as u128));
        pods_at_rest = pods_at_rest.saturating_add(r.replicas);
        surge_total = surge_total.saturating_add(r.surge);
    }
    let job = deployer_job_size(docs, defaults);
    let requests_storage = if inputs.topology.cluster_disk_capacity_bytes > 0 {
        mem_str(inputs.topology.cluster_disk_capacity_bytes as u128)
    } else {
        // Storage reading absent: the declared claim sum with the headroom factor.
        let mut storage: u128 = 0;
        let default_storage =
            parse_memory_bytes(&inputs.limit_range.pvc_default_storage).unwrap_or(0) as u128;
        for doc in docs {
            match doc.get("kind").and_then(Value::as_str) {
                Some("PersistentVolumeClaim") => {
                    let raw = doc
                        .pointer("/spec/resources/requests/storage")
                        .and_then(Value::as_str)
                        .and_then(parse_memory_bytes);
                    storage = storage.saturating_add(raw.unwrap_or(0) as u128);
                    if raw.is_none() {
                        storage = storage.saturating_add(default_storage);
                    }
                }
                Some("StatefulSet") => {
                    for tpl in doc
                        .pointer("/spec/volumeClaimTemplates")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        let raw = tpl
                            .pointer("/spec/resources/requests/storage")
                            .and_then(Value::as_str)
                            .and_then(parse_memory_bytes);
                        storage = storage.saturating_add(raw.unwrap_or(0) as u128);
                        if raw.is_none() {
                            storage = storage.saturating_add(default_storage);
                        }
                    }
                }
                _ => {}
            }
        }
        let with_headroom = storage.saturating_mul(STORAGE_HEADROOM_NUMERATOR as u128)
            / STORAGE_HEADROOM_DENOMINATOR as u128;
        mem_str(with_headroom)
    };
    Some(json!({
        "apiVersion": "v1",
        "kind": "ResourceQuota",
        "metadata": {
            "name": QUOTA_NAME,
            "namespace": inputs.namespace,
            "annotations": {
                "cogneva.io/runtime-pods-limits-cpu": RUNTIME_PODS_SEED_CPU,
                "cogneva.io/runtime-pods-limits-memory": RUNTIME_PODS_SEED_MEMORY,
            },
            "labels": super::configmaps::helm_labels("resource-governance"),
        },
        "spec": {"hard": {
            "requests.cpu": cpu_str(
                req_cpu.saturating_add(job.req_cpu).saturating_add(overlap_req_cpu),
            ),
            "requests.memory": mem_str(
                req_mem
                    .saturating_add(job.req_mem as u128)
                    .saturating_add(overlap_req_mem),
            ),
            "limits.cpu": cpu_str(
                lim_cpu.saturating_add(job.lim_cpu).saturating_add(overlap_lim_cpu),
            ),
            "limits.memory": mem_str(
                lim_mem
                    .saturating_add(job.lim_mem as u128)
                    .saturating_add(overlap_lim_mem),
            ),
            "pods": pods_at_rest.saturating_add(surge_total).to_string(),
            "requests.storage": requests_storage,
        }},
    }))
}

#[cfg(test)]
mod tests {
    use super::super::test_fixtures;
    use super::*;
    use crate::render::render;

    #[test]
    fn quota_quantity_parsers_reject_malformed_and_keep_exact_units() {
        assert_eq!(parse_cpu_milli("0.5"), Some(500));
        assert_eq!(parse_cpu_milli("NaN"), None);
        assert_eq!(parse_cpu_milli("-1"), None);
        assert_eq!(parse_cpu_milli("1e300"), None);
        assert_eq!(parse_memory_bytes("1T"), Some(1_000_000_000_000));
        assert_eq!(parse_memory_bytes("-1Gi"), None);
        assert_eq!(parse_memory_bytes("1e300Gi"), None);
        assert_eq!(parse_percent_or_int(&json!("NaN%"), 4), 0);
        assert_eq!(parse_percent_or_int(&json!("1e300%"), 4), usize::MAX);
    }

    fn quota_for(profile: Profile, nodes: usize, disk: u64) -> Value {
        let mut inp = test_fixtures::a();
        inp.profile = profile;
        inp.topology.total_nodes = nodes;
        inp.topology.cluster_disk_capacity_bytes = disk;
        let docs = render(&inp).unwrap();
        docs.iter()
            .find(|d| d["kind"] == "ResourceQuota")
            .cloned()
            .expect("quota emitted")
    }

    #[test]
    fn the_standard_profile_has_no_resource_quota() {
        let mut inp = test_fixtures::a();
        inp.profile = Profile::Standard;
        inp.topology.total_nodes = 6;
        let docs = render(&inp).unwrap();
        assert!(!docs.iter().any(|d| d["kind"] == "ResourceQuota"));
    }

    #[test]
    fn more_nodes_and_larger_readings_move_the_quota() {
        let two = quota_for(Profile::Single, 2, 0);
        let six = quota_for(Profile::Single, 6, 0);
        let pods_two: u64 = two["spec"]["hard"]["pods"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        let pods_six: u64 = six["spec"]["hard"]["pods"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!(
            pods_six > pods_two,
            "DaemonSet replicas follow the node count"
        );
        let limits_two = two["spec"]["hard"]["limits.cpu"].as_str().unwrap();
        let limits_six = six["spec"]["hard"]["limits.cpu"].as_str().unwrap();
        assert_ne!(limits_two, limits_six, "limit sums follow the workloads");

        let small = {
            let mut inp = test_fixtures::a();
            inp.profile = Profile::Single;
            inp.topology.total_nodes = 6;
            inp.workload_resources
                .get_mut("cogneva")
                .unwrap()
                .limits_cpu = "2".into();
            let docs = render(&inp).unwrap();
            docs.iter().find(|d| d["kind"] == "ResourceQuota").unwrap()["spec"]["hard"]
                ["limits.cpu"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let big = quota_for(Profile::Single, 6, 0)["spec"]["hard"]["limits.cpu"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(big.parse::<u32>().unwrap() > small.parse::<u32>().unwrap());
    }

    #[test]
    fn the_disk_reading_sets_storage_and_the_absent_reading_falls_back_to_headroom() {
        let with_disk = quota_for(Profile::Single, 6, 2477916286468);
        assert_eq!(with_disk["spec"]["hard"]["requests.storage"], "2308Gi");
        let without = quota_for(Profile::Single, 6, 0);
        let storage = without["spec"]["hard"]["requests.storage"]
            .as_str()
            .unwrap();
        assert!(storage.ends_with("Gi"));
        assert_ne!(
            storage, "0Gi",
            "absent reading falls back to declared sum times headroom"
        );
    }

    #[test]
    fn the_quota_is_named_and_seeded_like_the_chart() {
        let q = quota_for(Profile::Multi, 6, 0);
        assert_eq!(q["metadata"]["name"], "cogneva-quota");
        assert_eq!(
            q["metadata"]["annotations"]["cogneva.io/runtime-pods-limits-cpu"],
            "0"
        );
        assert_eq!(
            q["metadata"]["annotations"]["cogneva.io/runtime-pods-limits-memory"],
            "0Gi"
        );
    }
}
