//! What each site can take, what is already asked of it, and what it is using.
//!
//! The platform already knows how to turn one workload's readings into a target
//! size (`workload_resources`) and how to keep one volume's declaration above
//! its measured peak (`volume_capacity`). Neither answers the question a
//! placement decision needs: across the whole cluster, which site still has
//! room? That answer is a reading, not a controller -- the scheduler still
//! places pods, and the replica laws still decide how many there are. What is
//! missing is a surface that publishes capacity, allocation and demand per
//! site, in one shape, so a placement decision can be derived instead of
//! guessed.
//!
//! Three rules shape the model:
//!
//! - **A site is a label, not a node name.** Everything aggregates by
//!   `cogneva.site`; a site with two ready nodes has the sum of both, and a
//!   site whose nodes are all unready simply does not appear.
//! - **No reading is not zero.** A field that no source answered is `None` and
//!   publishes no series. Zero in a capacity division reads as "this site has
//!   no room", which is a conclusion nobody measured; absent reads as "nobody
//!   measured this", which is what happened.
//! - **Requests are not usage.** Allocation is the sum of `resources.requests`
//!   the scheduler actually charged; demand is metrics-server's observed
//!   working set for the same pods. Publishing one number for both would hide
//!   the difference between a site that is full and a site that is busy.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::Duration;

use cog_core::observability::{DimensionSpec, Observable, RawMetric, TraceFragment};
use cog_core::SFResult;
use serde_json::Value;

/// This loop's name in the liveness census.
pub const LOOP: &str = "capacity_vector";
const INTERVAL_ENV: &str = "COGNEVA_CAPACITY_VECTOR_INTERVAL_SECS";
/// A minute is the cadence the other readings loops use: capacity changes at
/// the speed of a scheduling decision, not at the speed of a scrape, and the
/// vector is published from a snapshot rather than accumulated, so a slower
/// tick loses no event.
// cap: fixed — 一分钟一拍与其余读数回路同一采样约定；容量按调度决策的速度变，不按抓取的频率变。
const DEFAULT_INTERVAL_SECS: u64 = 60;

/// The label that names a site. Placement decisions are made per site, never
/// per hostname: a hostname changes when a machine is replaced, a site does not.
pub const NODE_SITE_LABEL: &str = crate::workload_resources::NODE_SITE_KEY;

pub const CAPACITY_CPU_MILLICORES: &str = "cogneva_site_capacity_cpu_millicores";
pub const CAPACITY_MEMORY_BYTES: &str = "cogneva_site_capacity_memory_bytes";
pub const ALLOCATED_CPU_MILLICORES: &str = "cogneva_site_allocated_cpu_millicores";
pub const ALLOCATED_MEMORY_BYTES: &str = "cogneva_site_allocated_memory_bytes";
pub const DEMAND_CPU_MILLICORES: &str = "cogneva_site_demand_cpu_millicores";
pub const DEMAND_MEMORY_BYTES: &str = "cogneva_site_demand_memory_bytes";
/// Ephemeral-storage capacity, the same figure the scheduler admits against.
pub const CAPACITY_STORAGE_BYTES: &str = "cogneva_site_capacity_storage_bytes";

/// 未调度 Pod 按调度器给出的原因分桶的计数。
///
/// 一个 Pending 的 Pod 没有 site（`spec.nodeName` 为空），所以它不进任何站点的容量
/// 向量；但它的 requests 仍然占着 namespace 配额，而「为什么没调度上」只有调度器的
/// `PodScheduled` 条件说得出来（资源不够 / 亲和性 / 门控）。没有这条读数，那部分
/// 配额消耗与它背后的原因在读数面上都不存在。
pub const PENDING_METRIC: &str = "cogneva_pods_pending";

/// Where a dimension's numbers came from. Kept in the model so a reader can say
/// *why* a field is empty without guessing from its absence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    NodeStatus,
    MetricsServer,
    Unmeasured,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::NodeStatus => "node-status",
            Source::MetricsServer => "metrics-server",
            Source::Unmeasured => "unmeasured",
        }
    }
}

/// The compute dimension for one site.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ComputeCapacity {
    pub allocatable_cpu_millicores: Option<u64>,
    pub allocatable_memory_bytes: Option<u64>,
    pub requested_cpu_millicores: Option<u64>,
    pub requested_memory_bytes: Option<u64>,
    pub used_cpu_millicores: Option<u64>,
    pub used_memory_bytes: Option<u64>,
}

/// The storage dimension for one site.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct StorageCapacity {
    /// `status.allocatable.ephemeral-storage` summed over the site's ready nodes.
    pub ephemeral_capacity_bytes: Option<u64>,
}

/// One site's published vector.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CapacityVector {
    pub site: String,
    pub compute: ComputeCapacity,
    pub storage: StorageCapacity,
    /// Per dimension, where the numbers came from. A dimension with no source
    /// is `Unmeasured` rather than silently zero.
    pub sources: BTreeMap<String, Source>,
}

impl CapacityVector {
    /// The six compute series this site can publish, labelled by site.
    fn metrics(&self) -> Vec<RawMetric> {
        let mut out = Vec::new();
        let mut push = |name: &str, value: Option<u64>| {
            if let Some(value) = value {
                out.push(
                    RawMetric::new(name, value as f64)
                        .with_label(crate::LABEL_SITE, self.site.clone()),
                );
            }
        };
        push(
            CAPACITY_CPU_MILLICORES,
            self.compute.allocatable_cpu_millicores,
        );
        push(CAPACITY_MEMORY_BYTES, self.compute.allocatable_memory_bytes);
        push(
            ALLOCATED_CPU_MILLICORES,
            self.compute.requested_cpu_millicores,
        );
        push(ALLOCATED_MEMORY_BYTES, self.compute.requested_memory_bytes);
        push(DEMAND_CPU_MILLICORES, self.compute.used_cpu_millicores);
        push(DEMAND_MEMORY_BYTES, self.compute.used_memory_bytes);
        push(
            CAPACITY_STORAGE_BYTES,
            self.storage.ephemeral_capacity_bytes,
        );
        out
    }
}

/// Parse a Kubernetes CPU quantity into millicores.
///
/// Accepts the forms the API server actually emits: `4` (cores), `4000m`
/// (millicores), and the decimal-exponent form (`1e3`). Anything else is
/// `None` -- a quantity this reader cannot parse must read as unmeasured, not
/// as zero, or one malformed field would look like a site with no capacity.
pub fn parse_cpu_millicores(raw: &str) -> Option<u64> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if let Some(millis) = raw.strip_suffix('m') {
        return millis.parse::<u64>().ok();
    }
    if let Some(cores) = raw.strip_suffix('n') {
        let nanos = cores.parse::<u64>().ok()?;
        return Some(nanos / 1_000_000);
    }
    if raw.contains('e') || raw.contains('E') {
        let value = raw.parse::<f64>().ok()?;
        if !value.is_finite() || value < 0.0 {
            return None;
        }
        return Some((value * 1000.0).round() as u64);
    }
    let cores = raw.parse::<f64>().ok()?;
    if !cores.is_finite() || cores < 0.0 {
        return None;
    }
    Some((cores * 1000.0).round() as u64)
}

/// Parse a Kubernetes memory/storage quantity into bytes.
///
/// Binary suffixes (`Ki`, `Mi`, `Gi`, `Ti`, `Pi`, `Ei`) are powers of 1024;
/// decimal suffixes (`k`, `M`, `G`, `T`, `P`, `E`) are powers of 1000; a bare
/// number is bytes. A trailing `m` is milli-bytes (the scheduler admits it), so
/// it is parsed too rather than dropped. Unparsable input is `None`.
pub fn parse_bytes(raw: &str) -> Option<u64> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let (number, multiplier) = if let Some(v) = raw.strip_suffix("Ki") {
        (v, 1024u128)
    } else if let Some(v) = raw.strip_suffix("Mi") {
        (v, 1024u128.pow(2))
    } else if let Some(v) = raw.strip_suffix("Gi") {
        (v, 1024u128.pow(3))
    } else if let Some(v) = raw.strip_suffix("Ti") {
        (v, 1024u128.pow(4))
    } else if let Some(v) = raw.strip_suffix("Pi") {
        (v, 1024u128.pow(5))
    } else if let Some(v) = raw.strip_suffix("Ei") {
        (v, 1024u128.pow(6))
    } else if let Some(v) = raw.strip_suffix('k') {
        (v, 1000u128)
    } else if let Some(v) = raw.strip_suffix('M') {
        (v, 1000u128.pow(2))
    } else if let Some(v) = raw.strip_suffix('G') {
        (v, 1000u128.pow(3))
    } else if let Some(v) = raw.strip_suffix('T') {
        (v, 1000u128.pow(4))
    } else if let Some(v) = raw.strip_suffix('P') {
        (v, 1000u128.pow(5))
    } else if let Some(v) = raw.strip_suffix('E') {
        (v, 1000u128.pow(6))
    } else if let Some(v) = raw.strip_suffix('m') {
        (v, 1u128)
    } else {
        (raw, 1u128)
    };
    let value = number.parse::<f64>().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let scaled = value * multiplier as f64;
    if scaled < 0.0 || scaled > u64::MAX as f64 {
        return None;
    }
    if raw.ends_with('m') {
        Some((scaled / 1000.0).round() as u64)
    } else {
        Some(scaled.round() as u64)
    }
}

fn site_of(node: &Value) -> Option<String> {
    node.pointer("/metadata/labels")
        .and_then(|labels| labels.get(NODE_SITE_LABEL))
        .and_then(Value::as_str)
        .filter(|site| !site.is_empty())
        .map(str::to_string)
}

fn node_is_ready(node: &Value) -> bool {
    node.pointer("/status/conditions")
        .and_then(Value::as_array)
        .map(|conditions| {
            conditions.iter().any(|condition| {
                condition.get("type").and_then(Value::as_str) == Some("Ready")
                    && condition.get("status").and_then(Value::as_str) == Some("True")
            })
        })
        .unwrap_or(false)
}

/// Add `Some(value)` into `slot`; leave it `None` when there was nothing to add.
fn add(slot: &mut Option<u64>, value: Option<u64>) {
    if let Some(value) = value {
        *slot = Some(slot.unwrap_or(0).saturating_add(value));
    }
}

/// Requests for one pod, summed over its containers that declare them.
fn pod_requests(pod: &Value) -> (Option<u64>, Option<u64>) {
    let mut cpu = None;
    let mut memory = None;
    if let Some(containers) = pod.pointer("/spec/containers").and_then(Value::as_array) {
        for container in containers {
            if let Some(requests) = container.pointer("/resources/requests") {
                if let Some(raw) = requests.get("cpu").and_then(Value::as_str) {
                    add(&mut cpu, parse_cpu_millicores(raw));
                }
                if let Some(raw) = requests.get("memory").and_then(Value::as_str) {
                    add(&mut memory, parse_bytes(raw));
                }
            }
        }
    }
    (cpu, memory)
}

/// One pod's observed usage from the metrics-server list.
fn pod_usage(metrics: &Value) -> (Option<u64>, Option<u64>) {
    let mut cpu = None;
    let mut memory = None;
    if let Some(containers) = metrics.get("containers").and_then(Value::as_array) {
        for container in containers {
            if let Some(usage) = container.get("usage") {
                if let Some(raw) = usage.get("cpu").and_then(Value::as_str) {
                    add(&mut cpu, parse_cpu_millicores(raw));
                }
                if let Some(raw) = usage.get("memory").and_then(Value::as_str) {
                    add(&mut memory, parse_bytes(raw));
                }
            }
        }
    }
    (cpu, memory)
}

/// Aggregate nodes, pods and metrics into one vector per site.
///
/// `nodes` and `pods` are the apiserver's list objects; `usage` is the
/// metrics-server pod list, or `None` when it could not be read. Only ready
/// nodes contribute capacity, and only pods scheduled on those nodes contribute
/// allocation/demand: a pod on a NotReady node is not room the scheduler can
/// use, and counting it would overstate what the site is carrying.
pub fn capacity_vectors(nodes: &Value, pods: &Value, usage: Option<&Value>) -> Vec<CapacityVector> {
    let mut by_site: BTreeMap<String, CapacityVector> = BTreeMap::new();
    let mut site_of_node_name: HashMap<String, String> = HashMap::new();

    for node in nodes
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let (Some(name), Some(site)) = (
            node.pointer("/metadata/name").and_then(Value::as_str),
            site_of(&node),
        ) else {
            // A node without a site label is not placed yet; inventing a site
            // for it would make an unlabelled machine look like a placement
            // choice.
            continue;
        };
        if !node_is_ready(&node) {
            continue;
        }
        site_of_node_name.insert(name.to_string(), site.clone());
        let vector = by_site
            .entry(site.clone())
            .or_insert_with(|| CapacityVector {
                site,
                ..CapacityVector::default()
            });
        let allocatable = node.pointer("/status/allocatable");
        if let Some(allocatable) = allocatable {
            add(
                &mut vector.compute.allocatable_cpu_millicores,
                allocatable
                    .get("cpu")
                    .and_then(Value::as_str)
                    .and_then(parse_cpu_millicores),
            );
            add(
                &mut vector.compute.allocatable_memory_bytes,
                allocatable
                    .get("memory")
                    .and_then(Value::as_str)
                    .and_then(parse_bytes),
            );
            add(
                &mut vector.storage.ephemeral_capacity_bytes,
                allocatable
                    .get("ephemeral-storage")
                    .and_then(Value::as_str)
                    .and_then(parse_bytes),
            );
            vector.sources.insert("compute".into(), Source::NodeStatus);
        }
    }

    // Usage is keyed by pod name in the metrics list; the pod list is what
    // says which node (and therefore which site) the name belongs to.
    let mut usage_by_pod: HashMap<String, (Option<u64>, Option<u64>)> = HashMap::new();
    if let Some(usage) = usage {
        for item in usage
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            if let Some(name) = item.pointer("/metadata/name").and_then(Value::as_str) {
                usage_by_pod.insert(name.to_string(), pod_usage(&item));
            }
        }
    }

    for pod in pods
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let phase = pod
            .pointer("/status/phase")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if phase == "Succeeded" || phase == "Failed" {
            continue;
        }
        let node_name = pod
            .pointer("/spec/nodeName")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some(site) = site_of_node_name.get(node_name) else {
            // Not scheduled on a ready, labelled node; it contributes no
            // charge to any site's vector.
            continue;
        };
        let Some(vector) = by_site.get_mut(site) else {
            continue;
        };
        let (cpu, memory) = pod_requests(&pod);
        add(&mut vector.compute.requested_cpu_millicores, cpu);
        add(&mut vector.compute.requested_memory_bytes, memory);
        if !cpu.is_none() || !memory.is_none() {
            vector
                .sources
                .entry("allocation".into())
                .or_insert(Source::NodeStatus);
        }
        if let Some(name) = pod.pointer("/metadata/name").and_then(Value::as_str) {
            if let Some((used_cpu, used_memory)) = usage_by_pod.get(name) {
                add(&mut vector.compute.used_cpu_millicores, *used_cpu);
                add(&mut vector.compute.used_memory_bytes, *used_memory);
                vector
                    .sources
                    .entry("demand".into())
                    .or_insert(Source::MetricsServer);
            }
        }
    }

    // An empty answer is still an answer: a site with no pods was measured at
    // zero allocation, and a site whose pods all report no usage was measured
    // at zero demand. Only a source that could not be read at all stays absent.
    // Without this, "nothing runs here" and "nobody looked" publish the same
    // (nothing), and a placement decision cannot tell an idle site from an
    // unmeasured one.
    let pods_read = pods.get("items").and_then(Value::as_array).is_some();
    let usage_read = usage.is_some();
    for vector in by_site.values_mut() {
        if pods_read {
            vector.compute.requested_cpu_millicores.get_or_insert(0);
            vector.compute.requested_memory_bytes.get_or_insert(0);
            vector
                .sources
                .entry("allocation".into())
                .or_insert(Source::NodeStatus);
        }
        if usage_read {
            vector.compute.used_cpu_millicores.get_or_insert(0);
            vector.compute.used_memory_bytes.get_or_insert(0);
            vector
                .sources
                .entry("demand".into())
                .or_insert(Source::MetricsServer);
        }
        vector
            .sources
            .entry("compute".into())
            .or_insert(Source::Unmeasured);
        vector
            .sources
            .entry("allocation".into())
            .or_insert(Source::Unmeasured);
        vector
            .sources
            .entry("demand".into())
            .or_insert(Source::Unmeasured);
    }

    by_site.into_values().collect()
}

/// 未调度 Pod（`phase=Pending` 且没有 `spec.nodeName`）的等待原因计数。
///
/// 原因取 `status.conditions[]` 里 `PodScheduled=False` 的 `reason`（调度器写的
/// `Unschedulable` 等）；没有这一条时记 `Unknown`——「读不到原因」和「原因是别的」
/// 是两件事，不许压成同一个桶。
pub fn pending_reasons(pods: &Value) -> BTreeMap<String, u64> {
    let mut out: BTreeMap<String, u64> = BTreeMap::new();
    for pod in pods
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let phase = pod
            .pointer("/status/phase")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if phase != "Pending" {
            continue;
        }
        if pod
            .pointer("/spec/nodeName")
            .and_then(Value::as_str)
            .is_some_and(|name| !name.is_empty())
        {
            continue;
        }
        let reason = pod
            .pointer("/status/conditions")
            .and_then(Value::as_array)
            .and_then(|conditions| {
                conditions
                    .iter()
                    .find(|c| c.get("type").and_then(Value::as_str) == Some("PodScheduled"))
            })
            .and_then(|condition| condition.get("reason").and_then(Value::as_str))
            .unwrap_or("Unknown");
        *out.entry(reason.to_string()).or_insert(0) += 1;
    }
    out
}

/// The latest vector set, in a shape a scrape can read.
#[derive(Debug, Default)]
pub struct CapacityVectorReadings {
    last: Mutex<Vec<CapacityVector>>,
    /// 未调度 Pod 的原因计数，与站点向量一并发布（命名空间级的读数，不属于任何站点）。
    pending: Mutex<BTreeMap<String, u64>>,
}

impl CapacityVectorReadings {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&self, vectors: Vec<CapacityVector>) {
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = vectors;
    }

    pub fn record_pending(&self, pending: BTreeMap<String, u64>) {
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = pending;
    }

    pub fn last(&self) -> Vec<CapacityVector> {
        self.last.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

#[async_trait::async_trait]
impl Observable for CapacityVectorReadings {
    async fn collect_metrics(&self, _dimension: &str) -> SFResult<Vec<RawMetric>> {
        let mut out: Vec<RawMetric> = self
            .last()
            .iter()
            .flat_map(CapacityVector::metrics)
            .collect();
        for (reason, count) in self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
        {
            out.push(
                RawMetric::new(PENDING_METRIC, *count as f64)
                    .with_label(crate::LABEL_REASON, reason.clone()),
            );
        }
        Ok(out)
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
    let (outcome, stall) = cog_core::progress::run_child_watched_with_pid_decided(
        cmd,
        &cmdline,
        |_pid| {},
        std::sync::Arc::new(|stall| cog_core::progress::action_for(&stall.cause)),
    )
    .await
    .map_err(|e| format!("{cmdline} could not run: {e}"))?;
    let cog_core::progress::ChildOutcome::Exited(out) = outcome;
    if let Some(stall) = stall {
        if out.status.code().is_none() {
            return Err(format!(
                "{cmdline} 停住了：{:?} 没有输出、也没有消耗 CPU，比这份部署见过的\
                 任何一次「还在干活」的两次推进之间的最长间隔都长（{:?}）；已收掉",
                stall.silent, stall.window
            ));
        }
    }
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "kubectl {args:?} exited {}: {}",
            out.status.code().unwrap_or(-1),
            stderr.trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

async fn fetch_json(args: &[&str]) -> Result<Value, String> {
    let body = kubectl(args).await?;
    serde_json::from_str(&body).map_err(|e| format!("{args:?}: {e}"))
}

/// One round: read the three sources and publish the vectors.
///
/// Usage is optional on purpose. metrics-server is the only source of observed
/// demand; when it cannot be read, capacity and allocation are still true
/// readings and demand stays absent. Failing the whole round would throw away
/// the two dimensions that did answer.
async fn round(readings: &CapacityVectorReadings) -> Result<usize, String> {
    let nodes = fetch_json(&["get", "nodes", "-o", "json"]).await?;
    let namespace = cog_core::topology::namespace();
    let pods = fetch_json(&["get", "pods", "-n", namespace.as_str(), "-o", "json"]).await?;
    let usage = kubectl(&["get", "--raw", "/apis/metrics.k8s.io/v1beta1/pods"])
        .await
        .ok()
        .and_then(|body| serde_json::from_str::<Value>(&body).ok());
    let pending = pending_reasons(&pods);
    let vectors = capacity_vectors(&nodes, &pods, usage.as_ref());
    let sites = vectors.len();
    readings.record(vectors);
    readings.record_pending(pending);
    Ok(sites)
}

/// Publish, once a minute, what each site can take and what it is carrying.
///
/// Armed only by the process that already holds the kubectl role (the same one
/// that runs the workload-resources loop). A process without that role would
/// read nothing and publish an empty vector set, which a reader cannot tell
/// apart from "every site disappeared".
pub fn spawn_capacity_vector_loop(
    readings: std::sync::Arc<CapacityVectorReadings>,
    shutdown: cog_core::ShutdownSignal,
) -> Option<tokio::task::JoinHandle<()>> {
    let interval = std::env::var(INTERVAL_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_INTERVAL_SECS)
        .max(15);
    Some(cog_core::loop_health::spawn(
        LOOP,
        cog_core::loop_health::Cadence::Periodic(Duration::from_secs(interval)),
        shutdown.clone(),
        move |beat| {
            let shutdown = shutdown.clone();
            let readings = readings.clone();
            async move {
                let mut ticker = tokio::time::interval(Duration::from_secs(interval));
                loop {
                    beat.beat();
                    tokio::select! {
                        // select-sleep: pace — 取消的是等待本身，一拍做的事在循环体里；等不到就再等下一拍，直到 shutdown。
                        _ = ticker.tick() => {}
                        _ = shutdown.wait() => break,
                    }
                    match round(&readings).await {
                        Ok(sites) => tracing::info!(sites, "capacity vector: round complete"),
                        Err(error) => {
                            tracing::warn!(%error, "capacity vector: round read nothing usable")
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

    fn named<'a>(metrics: &'a [RawMetric], name: &str, site: &str) -> Option<&'a RawMetric> {
        metrics
            .iter()
            .find(|m| m.name == name && m.labels.get("site").map(String::as_str) == Some(site))
    }

    /// 未调度的 Pod 按调度器原因分桶；已调度的 Pending 与 Running 不进这一读。
    #[test]
    fn pending_pods_are_counted_by_the_scheduler_reason() {
        let pods = json!({"items": [
            {"metadata": {"name": "a"}, "spec": {}, "status": {
                "phase": "Pending",
                "conditions": [{"type": "PodScheduled", "status": "False", "reason": "Unschedulable"}]
            }},
            {"metadata": {"name": "b"}, "spec": {}, "status": {
                "phase": "Pending",
                "conditions": [{"type": "PodScheduled", "status": "False", "reason": "Unschedulable"}]
            }},
            {"metadata": {"name": "c"}, "spec": {"nodeName": "node-a"}, "status": {"phase": "Pending"}},
            {"metadata": {"name": "d"}, "spec": {"nodeName": "node-a"}, "status": {"phase": "Running"}},
            {"metadata": {"name": "e"}, "spec": {}, "status": {"phase": "Pending"}}
        ]});
        let pending = pending_reasons(&pods);
        assert_eq!(pending.get("Unschedulable"), Some(&2));
        assert_eq!(
            pending.get("Unknown"),
            Some(&1),
            "没有 PodScheduled 条件的未调度 Pod 记 Unknown，不并进别的原因"
        );
        assert_eq!(pending.len(), 2, "已调度或已运行的 Pod 不进这一读");
    }

    #[test]
    fn cpu_quantities_keep_the_forms_the_api_emits() {
        assert_eq!(parse_cpu_millicores("4"), Some(4000));
        assert_eq!(parse_cpu_millicores("250m"), Some(250));
        assert_eq!(parse_cpu_millicores("1e3"), Some(1_000_000));
        assert_eq!(parse_cpu_millicores("1n"), Some(0));
        assert_eq!(parse_cpu_millicores("bogus"), None);
    }

    #[test]
    fn byte_quantities_distinguish_binary_from_decimal_suffixes() {
        assert_eq!(parse_bytes("16Gi"), Some(16 * 1024 * 1024 * 1024));
        assert_eq!(parse_bytes("64Mi"), Some(64 * 1024 * 1024));
        assert_eq!(parse_bytes("1G"), Some(1_000_000_000));
        assert_eq!(parse_bytes("1e9"), Some(1_000_000_000));
        assert_eq!(parse_bytes("100m"), Some(0));
        assert_eq!(parse_bytes("nonsense"), None);
    }

    fn nodes() -> Value {
        json!({"items": [
            {"metadata": {"name": "host-a", "labels": {"cogneva.site": "server"}},
             "status": {"conditions": [{"type": "Ready", "status": "True"}],
                        "allocatable": {"cpu": "8", "memory": "16Gi", "ephemeral-storage": "100Gi"}}},
            {"metadata": {"name": "host-b", "labels": {"cogneva.site": "server"}},
             "status": {"conditions": [{"type": "Ready", "status": "True"}],
                        "allocatable": {"cpu": "4", "memory": "8Gi", "ephemeral-storage": "50Gi"}}},
            {"metadata": {"name": "worker", "labels": {"cogneva.site": "worker"}},
             "status": {"conditions": [{"type": "Ready", "status": "False"}],
                        "allocatable": {"cpu": "8", "memory": "16Gi"}}},
            {"metadata": {"name": "unlabelled", "labels": {}},
             "status": {"conditions": [{"type": "Ready", "status": "True"}],
                        "allocatable": {"cpu": "8", "memory": "16Gi"}}}
        ]})
    }

    fn pods() -> Value {
        json!({"items": [
            {"metadata": {"name": "a"}, "spec": {"nodeName": "host-a",
             "containers": [{"resources": {"requests": {"cpu": "1", "memory": "2Gi"}}}]},
             "status": {"phase": "Running"}},
            {"metadata": {"name": "b"}, "spec": {"nodeName": "host-b",
             "containers": [{"resources": {"requests": {"cpu": "500m", "memory": "1Gi"}}}]},
             "status": {"phase": "Running"}},
            // Scheduled on the NotReady worker: not room the scheduler can use.
            {"metadata": {"name": "c"}, "spec": {"nodeName": "worker",
             "containers": [{"resources": {"requests": {"cpu": "8", "memory": "16Gi"}}}]},
             "status": {"phase": "Running"}},
            // Finished pods keep their requests but no longer consume anything.
            {"metadata": {"name": "d"}, "spec": {"nodeName": "host-a",
             "containers": [{"resources": {"requests": {"cpu": "2"}}}]},
             "status": {"phase": "Succeeded"}}
        ]})
    }

    #[test]
    fn capacity_sums_ready_nodes_by_site_label_not_by_name() {
        let vectors = capacity_vectors(&nodes(), &json!({"items": []}), None);
        assert_eq!(vectors.len(), 1, "only the site with ready, labelled nodes");
        let server = &vectors[0];
        assert_eq!(server.site, "server");
        assert_eq!(server.compute.allocatable_cpu_millicores, Some(12_000));
        assert_eq!(
            server.compute.allocatable_memory_bytes,
            Some(16 * 1024u64.pow(3) + 8 * 1024u64.pow(3))
        );
        assert_eq!(
            server.storage.ephemeral_capacity_bytes,
            Some(150 * 1024u64.pow(3))
        );
        assert_eq!(server.sources.get("compute"), Some(&Source::NodeStatus));
    }

    #[test]
    fn a_not_ready_site_takes_no_allocation_and_no_capacity() {
        let vectors = capacity_vectors(&nodes(), &pods(), None);
        assert!(vectors.iter().all(|v| v.site != "worker"));
        let server = &vectors[0];
        assert_eq!(server.compute.requested_cpu_millicores, Some(1500));
        assert_eq!(
            server.compute.requested_memory_bytes,
            Some(3 * 1024u64.pow(3))
        );
    }

    #[test]
    fn a_site_with_no_pods_has_a_measured_zero_not_an_absence() {
        let vectors = capacity_vectors(&nodes(), &json!({"items": []}), None);
        let server = &vectors[0];
        assert_eq!(server.compute.requested_cpu_millicores, Some(0));
        assert_eq!(server.compute.requested_memory_bytes, Some(0));
        assert_eq!(server.sources.get("allocation"), Some(&Source::NodeStatus));
        assert_eq!(
            server.compute.used_cpu_millicores, None,
            "usage was not read, so demand stays unmeasured"
        );
        assert_eq!(server.sources.get("demand"), Some(&Source::Unmeasured));
    }

    #[tokio::test]
    async fn missing_usage_is_absent_not_zero() {
        let vectors = capacity_vectors(&nodes(), &pods(), None);
        let server = &vectors[0];
        assert_eq!(server.compute.used_cpu_millicores, None);
        assert_eq!(server.compute.used_memory_bytes, None);
        assert_eq!(server.sources.get("demand"), Some(&Source::Unmeasured));

        let readings = CapacityVectorReadings::new();
        readings.record(vectors);
        let metrics = readings.collect_metrics("").await.expect("collect_metrics");
        assert!(
            named(&metrics, DEMAND_CPU_MILLICORES, "server").is_none(),
            "no demand series when nothing measured demand"
        );
        assert_eq!(
            named(&metrics, ALLOCATED_CPU_MILLICORES, "server")
                .expect("allocation series")
                .value,
            1500.0
        );
    }

    #[test]
    fn demand_is_attributed_to_the_site_its_pod_runs_on() {
        let usage = json!({"items": [
            {"metadata": {"name": "a"}, "containers": [{"usage": {"cpu": "800m", "memory": "3Gi"}}]},
            {"metadata": {"name": "b"}, "containers": [{"usage": {"cpu": "200m", "memory": "500Mi"}}]},
            {"metadata": {"name": "c"}, "containers": [{"usage": {"cpu": "7", "memory": "15Gi"}}]}
        ]});
        let vectors = capacity_vectors(&nodes(), &pods(), Some(&usage));
        let server = &vectors[0];
        assert_eq!(server.compute.used_cpu_millicores, Some(1000));
        assert_eq!(
            server.compute.used_memory_bytes,
            Some(3 * 1024u64.pow(3) + 500 * 1024u64.pow(2))
        );
        assert_eq!(server.sources.get("demand"), Some(&Source::MetricsServer));
    }
}
