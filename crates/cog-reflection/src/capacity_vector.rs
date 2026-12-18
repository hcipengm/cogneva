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

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
/// Node label written by the capacity decision loop; stateless workloads use
/// nodeAffinity NotIn [true], while floor workloads ignore this soft signal.
pub const DRAINED_NODE_LABEL: &str = "cogneva.io/capacity-drained";
const LABEL_STORAGE: &str = "storage";
const LABEL_PEER: &str = "peer";
const LABEL_TASK_CLASS: &str = "task_class";
/// Port used by the cross-site TCP round-trip probe. Kubelet's secure port is
/// present on every node that has joined the cluster, so a peer link can be
/// measured without adding a new DaemonSet or port.
const NETWORK_PROBE_PORT_ENV: &str = "COGNEVA_CAPACITY_VECTOR_PROBE_PORT";
// cap: fixed — kubelet's default secure port is a Kubernetes address convention, not a tunable
pub const DEFAULT_NETWORK_PROBE_PORT: u16 = 10250;
// cap: fixed — repeated probes collapse to one median-ish reading; a single handshake is noise
const NETWORK_PROBE_SAMPLES: usize = 3;
// cap: fixed — one probe waits at most one link-round-trip budget; a stalled peer must not block the vector round
// wall: 等=一次跨站 TCP 探测或本机抓取的 HTTP 往返 / 等不到=该链接本轮未测量（不伪造 0）/ 续跑=下一轮重新探测
const NETWORK_PROBE_TIMEOUT: Duration = Duration::from_millis(800);
// cap: fixed — bounded transfer endpoint served by the per-node host-ledger
// process; the path is that process's HTTP contract, not a tunable.
const BANDWIDTH_PROBE_PATH: &str = "/capacity/bandwidth";
// cap: fixed — node-exporter's host port named by the monitoring DaemonSet's
// hostPort/containerPort; an address convention, not a capacity dial.
const NODE_EXPORTER_PORT: u16 = 9100;
const NODE_FILESYSTEM_SIZE_METRIC: &str = "node_filesystem_size_bytes";
const NODE_FILESYSTEM_AVAIL_METRIC: &str = "node_filesystem_avail_bytes";

pub const CAPACITY_CPU_MILLICORES: &str = "cogneva_site_capacity_cpu_millicores";
pub const CAPACITY_MEMORY_BYTES: &str = "cogneva_site_capacity_memory_bytes";
pub const ALLOCATED_CPU_MILLICORES: &str = "cogneva_site_allocated_cpu_millicores";
pub const ALLOCATED_MEMORY_BYTES: &str = "cogneva_site_allocated_memory_bytes";
pub const DEMAND_CPU_MILLICORES: &str = "cogneva_site_demand_cpu_millicores";
pub const DEMAND_MEMORY_BYTES: &str = "cogneva_site_demand_memory_bytes";
/// Ephemeral-storage capacity, the same figure the scheduler admits against.
pub const CAPACITY_STORAGE_BYTES: &str = "cogneva_site_capacity_storage_bytes";
/// Storage demand observed for the site (ephemeral used or claimed volume usage).
pub const DEMAND_STORAGE_BYTES: &str = "cogneva_site_demand_storage_bytes";
/// Windowed demand, kept apart from the latest sample: HPA and placement read the
/// peak and p95 over the same measured window, not the single scrape that happened
/// to be latest.
pub const DEMAND_CPU_P95_MILLICORES: &str = "cogneva_site_demand_cpu_p95_millicores";
pub const DEMAND_CPU_PEAK_MILLICORES: &str = "cogneva_site_demand_cpu_peak_millicores";
pub const DEMAND_MEMORY_P95_BYTES: &str = "cogneva_site_demand_memory_p95_bytes";
pub const DEMAND_MEMORY_PEAK_BYTES: &str = "cogneva_site_demand_memory_peak_bytes";
/// Per-peer network capacity and demand. Each link is its own series.
pub const CAPACITY_NETWORK_RTT_MILLISECONDS: &str =
    "cogneva_site_capacity_network_rtt_milliseconds";
pub const CAPACITY_NETWORK_BANDWIDTH_BYTES_PER_SECOND: &str =
    "cogneva_site_capacity_network_bandwidth_bytes_per_second";
pub const DEMAND_NETWORK_BYTES_PER_SECOND: &str = "cogneva_site_demand_network_bytes_per_second";
/// Node-exporter counters cannot be attributed to an individual peer site; the
/// site total is published under this peer token instead of being dropped.
pub const NETWORK_DEMAND_TOTAL_PEER: &str = "total";
const NODE_NETWORK_RECEIVE_METRIC: &str = "node_network_receive_bytes_total";
const NODE_NETWORK_TRANSMIT_METRIC: &str = "node_network_transmit_bytes_total";
/// One evaluation tick per site/dimension/source so a missing value can be told
/// from a loop that stopped reading.
pub const EVALUATIONS_METRIC: &str = "cogneva_site_capacity_evaluations_total";
/// How many cages one sandbox replica can carry for a task class, with the bound
/// named in a label so a count of one from memory is distinguishable from one
/// from CPU, IO, space, or an unmeasured dimension.
pub const CAGES_PER_REPLICA_METRIC: &str = "cogneva_cages_per_replica";
/// Demand window matches the workload resource loop's week: placement should
/// react to the same shape of recent demand as requests and HPA bounds.
// cap: fixed — same week-long observation window as workload_resources; a
// placement decision should not mix windows between the two readings.
const DEMAND_WINDOW_SECS: u64 = 7 * 24 * 60 * 60;

/// 未调度 Pod 按调度器给出的原因分桶的计数。
///
/// 一个 Pending 的 Pod 没有 site（`spec.nodeName` 为空），所以它不进任何站点的容量
/// 向量；但它的 requests 仍然占着 namespace 配额，而「为什么没调度上」只有调度器的
/// `PodScheduled` 条件说得出来（资源不够 / 亲和性 / 门控）。没有这条读数，那部分
/// 配额消耗与它背后的原因在读数面上都不存在。
pub const PENDING_METRIC: &str = "cogneva_pods_pending";
/// Whether a site is currently drained by the capacity decision (1 drained,
/// 0 eligible). Absent when the site was not read in the latest round.
pub const DRAINED_SITE_METRIC: &str = "cogneva_site_capacity_drained";

/// Where a dimension's numbers came from. Kept in the model so a reader can say
/// *why* a field is empty without guessing from its absence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    NodeStatus,
    MetricsServer,
    ClaimStore,
    NodeExporter,
    NetworkProbe,
    Unmeasured,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::NodeStatus => "node-status",
            Source::MetricsServer => "metrics-server",
            Source::ClaimStore => "claim-store",
            Source::NodeExporter => "node-exporter",
            Source::NetworkProbe => "network-probe",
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

/// One persistent volume claim's measured capacity and usage.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct VolumeReading {
    pub capacity_bytes: Option<u64>,
    pub used_bytes: Option<u64>,
}

/// The storage dimension for one site.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct StorageCapacity {
    /// `status.allocatable.ephemeral-storage` summed over the site's ready nodes.
    pub ephemeral_capacity_bytes: Option<u64>,
    /// Ephemeral-storage used on the site's nodes when the volume walker or node
    /// exporter answered. Kept separate from declared claim capacity.
    pub ephemeral_used_bytes: Option<u64>,
    /// Claims bound to pods on this site, keyed by claim name.
    pub claims: BTreeMap<String, VolumeReading>,
}

/// One cross-site link as measured from this site to `peer`.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct NetworkCapacity {
    pub rtt_milliseconds: Option<f64>,
    pub bandwidth_bytes_per_second: Option<f64>,
    pub demand_bytes_per_second: Option<f64>,
}

/// Windowed demand for one site. `None` on a percentile means the window held
/// no measured sample, never zero.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DemandWindow {
    pub samples: usize,
    pub cpu_p95_millicores: Option<u64>,
    pub cpu_peak_millicores: Option<u64>,
    pub memory_p95_bytes: Option<u64>,
    pub memory_peak_bytes: Option<u64>,
}

/// A measured sample of one site's demand, kept for the rolling window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DemandSample {
    pub at: u64,
    pub cpu_millicores: Option<u64>,
    pub memory_bytes: Option<u64>,
}

/// One site's published vector.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct CapacityVector {
    pub site: String,
    pub compute: ComputeCapacity,
    pub storage: StorageCapacity,
    /// Per-peer capacity/demand. Empty means the network dimension was not read;
    /// an absent peer is not a zero-latency link.
    pub network: BTreeMap<String, NetworkCapacity>,
    /// Per dimension, where the numbers came from. A dimension with no source
    /// is `Unmeasured` rather than silently zero.
    pub sources: BTreeMap<String, Source>,
}

impl CapacityVector {
    /// The site's compute, storage and per-peer network series.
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
        if let Some(capacity) = self.storage.ephemeral_capacity_bytes {
            out.push(
                RawMetric::new(CAPACITY_STORAGE_BYTES, capacity as f64)
                    .with_label(crate::LABEL_SITE, self.site.clone())
                    .with_label(LABEL_STORAGE, "ephemeral".to_string()),
            );
        }
        if let Some(used) = self.storage.ephemeral_used_bytes {
            out.push(
                RawMetric::new(DEMAND_STORAGE_BYTES, used as f64)
                    .with_label(crate::LABEL_SITE, self.site.clone())
                    .with_label(LABEL_STORAGE, "ephemeral".to_string()),
            );
        }
        let claim_capacity: Option<u64> = if self.storage.claims.is_empty() {
            None
        } else {
            self.storage.claims.values().try_fold(0u64, |sum, reading| {
                reading
                    .capacity_bytes
                    .map(|value| sum.saturating_add(value))
            })
        };
        if let Some(capacity) = claim_capacity {
            out.push(
                RawMetric::new(CAPACITY_STORAGE_BYTES, capacity as f64)
                    .with_label(crate::LABEL_SITE, self.site.clone())
                    .with_label(LABEL_STORAGE, "claim".to_string()),
            );
        }
        let claim_used: Option<u64> = if self.storage.claims.is_empty() {
            None
        } else {
            self.storage.claims.values().try_fold(0u64, |sum, reading| {
                reading.used_bytes.map(|value| sum.saturating_add(value))
            })
        };
        if let Some(used) = claim_used {
            out.push(
                RawMetric::new(DEMAND_STORAGE_BYTES, used as f64)
                    .with_label(crate::LABEL_SITE, self.site.clone())
                    .with_label(LABEL_STORAGE, "claim".to_string()),
            );
        }
        for (peer, link) in &self.network {
            let mut push_link = |name: &str, value: Option<f64>, source: Source| {
                if let Some(value) = value {
                    out.push(
                        RawMetric::new(name, value)
                            .with_label(crate::LABEL_SITE, self.site.clone())
                            .with_label(LABEL_PEER, peer.clone())
                            .with_label(crate::LABEL_SOURCE, source.as_str().to_string()),
                    );
                }
            };
            push_link(
                CAPACITY_NETWORK_RTT_MILLISECONDS,
                link.rtt_milliseconds,
                Source::NetworkProbe,
            );
            push_link(
                CAPACITY_NETWORK_BANDWIDTH_BYTES_PER_SECOND,
                link.bandwidth_bytes_per_second,
                Source::NetworkProbe,
            );
            push_link(
                DEMAND_NETWORK_BYTES_PER_SECOND,
                link.demand_bytes_per_second,
                Source::NodeExporter,
            );
        }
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
    let cores = raw.parse::<f64>().ok()?;
    if !cores.is_finite() || cores < 0.0 {
        return None;
    }
    let millicores = (cores * 1000.0).round();
    (millicores.is_finite() && millicores < u64::MAX as f64).then_some(millicores as u64)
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
    let effective = if raw.ends_with('m') {
        value / 1000.0
    } else {
        value
    };
    let scaled = (effective * multiplier as f64).round();
    (scaled.is_finite() && scaled < u64::MAX as f64).then_some(scaled as u64)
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
fn pod_requests(pod: &Value) -> (Option<u64>, Option<u64>, bool) {
    let mut cpu = None;
    let mut memory = None;
    let mut unreadable = false;
    match pod.pointer("/spec/containers") {
        Some(Value::Array(containers)) => {
            for container in containers {
                if let Some(requests) = container.pointer("/resources/requests") {
                    if !requests.is_object() {
                        unreadable = true;
                        continue;
                    }
                    if let Some(value) = requests.get("cpu") {
                        let parsed = value.as_str().and_then(parse_cpu_millicores);
                        if parsed.is_none() {
                            unreadable = true;
                        }
                        add(&mut cpu, parsed);
                    }
                    if let Some(value) = requests.get("memory") {
                        let parsed = value.as_str().and_then(parse_bytes);
                        if parsed.is_none() {
                            unreadable = true;
                        }
                        add(&mut memory, parsed);
                    }
                }
            }
        }
        Some(_) => unreadable = true,
        None => {}
    }
    (cpu, memory, unreadable)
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
/// Optional inputs the apiserver lists do not carry on their own.
#[derive(Debug, Default)]
pub struct VectorInputs<'a> {
    /// `kubectl get pvc -n <namespace> -o json`.
    pub pvcs: Option<&'a Value>,
    /// Volume usage walked by the claim-store, keyed by claim name.
    pub claim_used_bytes: Option<&'a BTreeMap<String, u64>>,
    /// Ephemeral usage per node (node-exporter / kubelet), keyed by node name.
    pub ephemeral_used_bytes: Option<&'a BTreeMap<String, u64>>,
    /// Active probe results, keyed by site and then peer.
    pub network: Option<&'a BTreeMap<String, BTreeMap<String, NetworkCapacity>>>,
}

pub fn capacity_vectors(nodes: &Value, pods: &Value, usage: Option<&Value>) -> Vec<CapacityVector> {
    capacity_vectors_with_inputs(nodes, pods, usage, VectorInputs::default())
}

/// Aggregate nodes, pods, metrics and the optional storage/network readings.
pub fn capacity_vectors_with_inputs(
    nodes: &Value,
    pods: &Value,
    usage: Option<&Value>,
    inputs: VectorInputs<'_>,
) -> Vec<CapacityVector> {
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
            if let Some(used) = inputs
                .ephemeral_used_bytes
                .and_then(|by_node| by_node.get(name))
            {
                add(&mut vector.storage.ephemeral_used_bytes, Some(*used));
                vector
                    .sources
                    .insert("storage-usage".into(), Source::NodeExporter);
            }
            vector.sources.insert("compute".into(), Source::NodeStatus);
        }
    }

    // Usage is keyed by pod name in the metrics list; the pod list is what
    // says which node (and therefore which site) the name belongs to.
    let mut usage_by_pod: HashMap<String, (Option<u64>, Option<u64>)> = HashMap::new();
    let mut sites_with_unread_usage: BTreeSet<String> = BTreeSet::new();
    let mut sites_with_unread_allocation: BTreeSet<String> = BTreeSet::new();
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
        let (cpu, memory, requests_unreadable) = pod_requests(&pod);
        add(&mut vector.compute.requested_cpu_millicores, cpu);
        add(&mut vector.compute.requested_memory_bytes, memory);
        if requests_unreadable {
            sites_with_unread_allocation.insert(site.clone());
        }
        if !cpu.is_none() || !memory.is_none() {
            vector
                .sources
                .entry("allocation".into())
                .or_insert(Source::NodeStatus);
        }
        let pod_name = pod.pointer("/metadata/name").and_then(Value::as_str);
        let usage_reading = pod_name.and_then(|name| usage_by_pod.get(name));
        if let Some((Some(used_cpu), Some(used_memory))) = usage_reading {
            add(&mut vector.compute.used_cpu_millicores, Some(*used_cpu));
            add(&mut vector.compute.used_memory_bytes, Some(*used_memory));
            vector
                .sources
                .entry("demand".into())
                .or_insert(Source::MetricsServer);
        } else if usage.is_some() {
            sites_with_unread_usage.insert(site.clone());
        }
    }

    // Claims belong to the site of the pod that mounts them. The claim's
    // declared size is capacity; usage comes from the claim-store walk when it
    // answered, and is never invented from a limit or from another workload.
    let mut claim_site: HashMap<String, String> = HashMap::new();
    if let Some(items) = pods.get("items").and_then(Value::as_array).cloned() {
        for pod in items {
            let node_name = pod
                .pointer("/spec/nodeName")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let Some(site) = site_of_node_name.get(node_name) else {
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
                    claim_site.insert(claim.to_string(), site.clone());
                }
            }
        }
    }
    if let Some(pvcs) = inputs.pvcs {
        for pvc in pvcs
            .get("items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(name) = pvc.pointer("/metadata/name").and_then(Value::as_str) else {
                continue;
            };
            let Some(site) = claim_site.get(name) else {
                continue;
            };
            let Some(vector) = by_site.get_mut(site) else {
                continue;
            };
            let capacity = pvc
                .pointer("/spec/resources/requests/storage")
                .and_then(Value::as_str)
                .and_then(parse_bytes)
                .or_else(|| {
                    pvc.pointer("/status/capacity/storage")
                        .and_then(Value::as_str)
                        .and_then(parse_bytes)
                });
            let used = inputs
                .claim_used_bytes
                .and_then(|used| used.get(name))
                .copied();
            if capacity.is_some() || used.is_some() {
                vector.storage.claims.insert(
                    name.to_string(),
                    VolumeReading {
                        capacity_bytes: capacity,
                        used_bytes: used,
                    },
                );
                vector
                    .sources
                    .insert("storage-claims".into(), Source::ClaimStore);
            }
        }
    }
    if let Some(network) = inputs.network {
        for vector in by_site.values_mut() {
            if let Some(peers) = network.get(&vector.site) {
                vector.network = peers.clone();
                if !peers.is_empty() {
                    vector
                        .sources
                        .insert("network".into(), Source::NetworkProbe);
                }
            }
        }
    }
    for vector in by_site.values_mut() {
        if vector.storage.ephemeral_capacity_bytes.is_some() {
            vector
                .sources
                .entry("storage".into())
                .or_insert(Source::NodeStatus);
        } else {
            vector
                .sources
                .entry("storage".into())
                .or_insert(Source::Unmeasured);
        }
        vector
            .sources
            .entry("network".into())
            .or_insert(Source::Unmeasured);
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
        if pods_read && !sites_with_unread_allocation.contains(&vector.site) {
            vector.compute.requested_cpu_millicores.get_or_insert(0);
            vector.compute.requested_memory_bytes.get_or_insert(0);
            vector
                .sources
                .entry("allocation".into())
                .or_insert(Source::NodeStatus);
        }
        if sites_with_unread_allocation.contains(&vector.site) {
            vector.compute.requested_cpu_millicores = None;
            vector.compute.requested_memory_bytes = None;
            vector
                .sources
                .insert("allocation".into(), Source::Unmeasured);
        }
        if usage_read && !sites_with_unread_usage.contains(&vector.site) {
            vector.compute.used_cpu_millicores.get_or_insert(0);
            vector.compute.used_memory_bytes.get_or_insert(0);
            vector
                .sources
                .entry("demand".into())
                .or_insert(Source::MetricsServer);
        }
        if sites_with_unread_usage.contains(&vector.site) {
            vector.compute.used_cpu_millicores = None;
            vector.compute.used_memory_bytes = None;
            vector.sources.insert("demand".into(), Source::Unmeasured);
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

/// Bounded-probe throughput: bytes carried over a positive measured window.
pub fn network_bandwidth_bytes_per_second(bytes: u64, elapsed_seconds: f64) -> Option<f64> {
    if !elapsed_seconds.is_finite() || elapsed_seconds <= 0.0 {
        return None;
    }
    let rate = bytes as f64 / elapsed_seconds;
    rate.is_finite().then_some(rate)
}

/// Turn two node network-counter readings into a bytes-per-second rate. A
/// clock that did not move or a counter that went backwards has no answer;
/// equal counters are a measured zero, not absence.
pub fn network_demand_rate(
    previous_bytes: u64,
    current_bytes: u64,
    elapsed_seconds: f64,
) -> Option<f64> {
    if !elapsed_seconds.is_finite() || elapsed_seconds <= 0.0 || current_bytes < previous_bytes {
        return None;
    }
    let rate = (current_bytes - previous_bytes) as f64 / elapsed_seconds;
    rate.is_finite().then_some(rate)
}

/// Node label updates for one capacity vector round: sites with no measured
/// room for a single new request get `true`; eligible measured/unmeasured
/// sites get `false` so a previously drained site recovers when room returns.
pub fn drain_sites(vectors: &[CapacityVector]) -> BTreeMap<String, bool> {
    let decision = placement_sites(
        vectors,
        PlacementDemand {
            cpu_millicores: 1,
            memory_bytes: 1,
            storage_bytes: 1,
        },
        None,
    );
    vectors
        .iter()
        .filter(|vector| {
            decision.drained.contains(&vector.site) || decision.eligible.contains(&vector.site)
        })
        .map(|vector| (vector.site.clone(), decision.drained.contains(&vector.site)))
        .collect()
}

pub fn drain_label_updates(
    nodes: &Value,
    vectors: &[CapacityVector],
) -> Vec<(String, &'static str)> {
    let decision = placement_sites(
        vectors,
        PlacementDemand {
            cpu_millicores: 1,
            memory_bytes: 1,
            storage_bytes: 1,
        },
        None,
    );
    let mut out = Vec::new();
    for node in nodes
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(name), Some(site)) = (
            node.pointer("/metadata/name").and_then(Value::as_str),
            site_of(node),
        ) else {
            continue;
        };
        if !node_is_ready(node) {
            continue;
        }
        let desired = if decision.drained.contains(&site) {
            Some("true")
        } else if decision.eligible.contains(&site) {
            Some("false")
        } else {
            None
        };
        let Some(desired) = desired else {
            continue;
        };
        let already = node
            .pointer("/metadata/labels")
            .and_then(|labels| labels.get(DRAINED_NODE_LABEL))
            .and_then(Value::as_str);
        if already == Some(desired) {
            continue;
        }
        out.push((name.to_string(), desired));
    }
    out
}

/// Summarise a rolling site demand window into p95 and peak. No sample means
/// every field stays `None`; zero is a measured value, not an empty window.
pub fn demand_window(samples: &[DemandSample]) -> DemandWindow {
    let mut cpu: Vec<u64> = samples.iter().filter_map(|s| s.cpu_millicores).collect();
    let mut memory: Vec<u64> = samples.iter().filter_map(|s| s.memory_bytes).collect();
    cpu.sort_unstable();
    memory.sort_unstable();
    DemandWindow {
        samples: samples.len(),
        cpu_p95_millicores: crate::workload_resources::percentile(&cpu, 95),
        cpu_peak_millicores: cpu.last().copied(),
        memory_p95_bytes: crate::workload_resources::percentile(&memory, 95),
        memory_peak_bytes: memory.last().copied(),
    }
}

/// What a queued task asks of one site, so placement can be compared against
/// the measured vector without inventing any figure for an unread dimension.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlacementDemand {
    pub cpu_millicores: u64,
    pub memory_bytes: u64,
    pub storage_bytes: u64,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PlacementDecision {
    pub eligible: std::collections::BTreeSet<String>,
    pub drained: std::collections::BTreeSet<String>,
    /// Per site, dimensions that had no reading and therefore took no part in
    /// the capacity comparison.
    pub unmeasured_dimensions: BTreeMap<String, std::collections::BTreeSet<String>>,
}

/// Rank sites using only measured dimensions. There is no Pod controller here:
/// the result is a placement reading and, for non-floor sites, the input to a
/// node label; the standard scheduler still owns the actual placement.
///
/// A floor site is always eligible and never drained. A measured dimension with
/// no room drains a non-floor site; an unmeasured dimension is recorded and
/// does not pretend the site is full or empty.
pub fn placement_sites(
    vectors: &[CapacityVector],
    demand: PlacementDemand,
    floor_site: Option<&str>,
) -> PlacementDecision {
    let mut decision = PlacementDecision::default();
    for vector in vectors {
        let is_floor = floor_site == Some(vector.site.as_str());
        let mut unmeasured = std::collections::BTreeSet::new();
        let mut insufficient = false;

        match (
            vector.compute.allocatable_cpu_millicores,
            vector.compute.requested_cpu_millicores,
            vector.compute.used_cpu_millicores,
        ) {
            (Some(capacity), Some(requested), Some(used)) => {
                let room = capacity.saturating_sub(requested).saturating_sub(used);
                insufficient |= room < demand.cpu_millicores;
            }
            _ => {
                unmeasured.insert("compute".to_string());
            }
        }

        match (
            vector.compute.allocatable_memory_bytes,
            vector.compute.requested_memory_bytes,
            vector.compute.used_memory_bytes,
        ) {
            (Some(capacity), Some(requested), Some(used)) => {
                let room = capacity.saturating_sub(requested).saturating_sub(used);
                insufficient |= room < demand.memory_bytes;
            }
            _ => {
                unmeasured.insert("memory".to_string());
            }
        }

        let ephemeral_room = vector
            .storage
            .ephemeral_capacity_bytes
            .zip(vector.storage.ephemeral_used_bytes)
            .map(|(capacity, used)| capacity.saturating_sub(used));
        let claim_room = if !vector.storage.claims.is_empty() {
            let capacity = vector
                .storage
                .claims
                .values()
                .try_fold(0u64, |sum, reading| {
                    reading
                        .capacity_bytes
                        .map(|value| sum.saturating_add(value))
                });
            let used = vector
                .storage
                .claims
                .values()
                .try_fold(0u64, |sum, reading| {
                    reading.used_bytes.map(|value| sum.saturating_add(value))
                });
            capacity
                .zip(used)
                .map(|(capacity, used)| capacity.saturating_sub(used))
        } else {
            None
        };
        match (ephemeral_room, claim_room) {
            (Some(ephemeral), Some(claim)) => {
                insufficient |= ephemeral < demand.storage_bytes || claim < demand.storage_bytes;
            }
            (Some(room), None) | (None, Some(room)) => {
                insufficient |= room < demand.storage_bytes;
            }
            (None, None) => {
                unmeasured.insert("storage".to_string());
            }
        }

        if !unmeasured.is_empty() {
            decision
                .unmeasured_dimensions
                .insert(vector.site.clone(), unmeasured);
        }
        // Network capacity is measured per peer; a link with measured demand at
        // or above measured bandwidth is saturated. A site whose links have no
        // bandwidth reading records network as unmeasured rather than assuming
        // there is room or none.
        let bandwidth_measured = vector
            .network
            .values()
            .any(|link| link.bandwidth_bytes_per_second.is_some());
        if !bandwidth_measured {
            decision
                .unmeasured_dimensions
                .entry(vector.site.clone())
                .or_default()
                .insert("network".to_string());
        }
        for link in vector.network.values() {
            match (
                link.bandwidth_bytes_per_second,
                link.demand_bytes_per_second,
            ) {
                (Some(bandwidth), Some(demand)) if bandwidth > 0.0 => {
                    insufficient |= demand >= bandwidth;
                }
                (Some(bandwidth), _) if bandwidth <= 0.0 => insufficient = true,
                _ => {}
            }
        }
        if is_floor {
            decision.eligible.insert(vector.site.clone());
        } else if insufficient {
            decision.drained.insert(vector.site.clone());
        } else {
            decision.eligible.insert(vector.site.clone());
        }
    }
    decision
}

/// Ordered sites a queued task may be dispatched to. If the task's data lives
/// at a site, that site is the only candidate when it is eligible: moving data
/// across sites is not something the scheduler can undo. Otherwise candidates
/// are the eligible sites in stable name order, so a queue can still back off
/// to another measured site when the local one is drained.
pub fn dispatch_sites(decision: &PlacementDecision, data_site: Option<&str>) -> Vec<String> {
    if let Some(site) = data_site {
        return decision
            .eligible
            .contains(site)
            .then(|| vec![site.to_string()])
            .unwrap_or_default();
    }
    decision.eligible.iter().cloned().collect()
}

/// Smallest remaining fraction across the site's measured dimensions. A site
/// with no measured dimension has no score and stays eligible but ranks after
/// measured sites when there is no data-location constraint.
fn placement_room_score(vector: &CapacityVector) -> Option<f64> {
    let mut scores: Vec<f64> = Vec::new();
    if let (Some(capacity), Some(requested), Some(used)) = (
        vector.compute.allocatable_cpu_millicores,
        vector.compute.requested_cpu_millicores,
        vector.compute.used_cpu_millicores,
    ) {
        if capacity > 0 {
            let room = capacity.saturating_sub(requested).saturating_sub(used);
            scores.push(room as f64 / capacity as f64);
        }
    }
    if let (Some(capacity), Some(requested), Some(used)) = (
        vector.compute.allocatable_memory_bytes,
        vector.compute.requested_memory_bytes,
        vector.compute.used_memory_bytes,
    ) {
        if capacity > 0 {
            let room = capacity.saturating_sub(requested).saturating_sub(used);
            scores.push(room as f64 / capacity as f64);
        }
    }
    if let Some((capacity, used)) = vector
        .storage
        .ephemeral_capacity_bytes
        .zip(vector.storage.ephemeral_used_bytes)
    {
        if capacity > 0 {
            scores.push(capacity.saturating_sub(used) as f64 / capacity as f64);
        }
    }
    if !vector.storage.claims.is_empty() {
        let capacity = vector
            .storage
            .claims
            .values()
            .try_fold(0u64, |sum, reading| {
                reading
                    .capacity_bytes
                    .map(|value| sum.saturating_add(value))
            });
        let used = vector
            .storage
            .claims
            .values()
            .try_fold(0u64, |sum, reading| {
                reading.used_bytes.map(|value| sum.saturating_add(value))
            });
        if let Some((capacity, used)) = capacity.zip(used) {
            if capacity > 0 {
                scores.push(capacity.saturating_sub(used) as f64 / capacity as f64);
            }
        }
    }
    for link in vector.network.values() {
        if let (Some(bandwidth), Some(demand)) = (
            link.bandwidth_bytes_per_second,
            link.demand_bytes_per_second,
        ) {
            if bandwidth > 0.0 {
                scores.push((bandwidth - demand).max(0.0) / bandwidth);
            }
        }
    }
    scores.into_iter().reduce(f64::min)
}

/// The measured inputs one sandbox cage-size formula consumes. Each field is
/// optional because each is a reading; `None` means that bound was not
/// measured, not that the site has no capacity.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct CageInputs {
    pub cpu_allocatable_millicores: Option<u64>,
    /// Utilization at which latency begins to rise, in percent.
    pub util_knee_percent: Option<u64>,
    pub cpu_per_cage_millicores: Option<u64>,
    pub memory_limit_bytes: Option<u64>,
    pub reserved_bytes: Option<u64>,
    pub rss_per_cage_bytes: Option<u64>,
    pub io_knee: Option<f64>,
    pub io_per_cage: Option<f64>,
    pub free_space_bytes: Option<u64>,
    pub per_cage_size_bytes: Option<u64>,
}

/// How many cages one replica can carry, and which measured bound decided it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CageCapacity {
    pub cages: u64,
    /// `cpu`, `memory`, `io`, `space`, or `unmeasured` when only the structural
    /// floor of one cage exists.
    pub bound: &'static str,
    pub cpu: Option<u64>,
    pub memory: Option<u64>,
    pub io: Option<u64>,
    pub space: Option<u64>,
}

/// Derive cages per replica from the tightest measured bound. The floor is one
/// cage: a replica that can carry no cage serves nothing, and a missing reading
/// is never allowed to lower or raise the bound. Doubling any per-cage cost
/// halves the candidate for that bound, which is the proof the formula moves
/// with its inputs rather than caching a constant.
pub fn cages_per_replica(inputs: &CageInputs) -> CageCapacity {
    let cpu = match (
        inputs.cpu_allocatable_millicores,
        inputs.util_knee_percent,
        inputs.cpu_per_cage_millicores,
    ) {
        (Some(capacity), Some(knee), Some(per)) if per > 0 => {
            let numerator = (capacity as u128).checked_mul(knee as u128);
            let denominator = 100u64.checked_mul(per);
            numerator
                .zip(denominator)
                .and_then(|(top, bottom)| top.checked_div(bottom as u128))
                .and_then(|value| u64::try_from(value).ok())
        }
        _ => None,
    };
    let memory = match (
        inputs.memory_limit_bytes,
        inputs.reserved_bytes,
        inputs.rss_per_cage_bytes,
    ) {
        (Some(limit), Some(reserved), Some(per)) if per > 0 => {
            Some(limit.saturating_sub(reserved) / per)
        }
        _ => None,
    };
    let io = match (inputs.io_knee, inputs.io_per_cage) {
        (Some(knee), Some(per))
            if knee.is_finite() && knee >= 0.0 && per.is_finite() && per > 0.0 =>
        {
            let quotient = (knee / per).floor();
            (quotient.is_finite() && quotient <= u64::MAX as f64).then_some(quotient as u64)
        }
        _ => None,
    };
    let space = match (inputs.free_space_bytes, inputs.per_cage_size_bytes) {
        (Some(free), Some(per)) if per > 0 => Some(free / per),
        _ => None,
    };
    let candidates = [
        ("cpu", cpu),
        ("memory", memory),
        ("io", io),
        ("space", space),
    ];
    let mut best: Option<(&'static str, u64)> = None;
    for (bound, value) in candidates {
        if let Some(value) = value {
            if best.is_none_or(|(_, current)| value < current) {
                best = Some((bound, value));
            }
        }
    }
    let (bound, raw) = best.unwrap_or(("unmeasured", 1));
    CageCapacity {
        cages: raw.max(1),
        bound,
        cpu,
        memory,
        io,
        space,
    }
}

/// How many eval cages a site replica can carry from its measured compute and
/// storage readings, using the platform eval-case resource limits as the
/// per-cage cost. Missing readings stay unmeasured rather than becoming zero.
// cap: fixed — binary unit conversion: the eval-case Job contract declares its
// per-cage memory and disk limits in MiB, and capacity is read in bytes.
const BYTES_PER_MEBIBYTE: u64 = 1024 * 1024;

pub fn site_cage_capacity(vector: &CapacityVector) -> CageCapacity {
    let limits = cog_core::contract::eval_case_job::default_limits();
    let per_cage_memory = (limits.max_memory_mb as u64).saturating_mul(BYTES_PER_MEBIBYTE);
    let per_cage_disk = (limits.max_disk_mb as u64).saturating_mul(BYTES_PER_MEBIBYTE);
    let ephemeral_free = vector
        .storage
        .ephemeral_capacity_bytes
        .zip(vector.storage.ephemeral_used_bytes)
        .map(|(capacity, used)| capacity.saturating_sub(used));
    let claim_free = if vector.storage.claims.is_empty() {
        None
    } else {
        let capacity = vector
            .storage
            .claims
            .values()
            .try_fold(0u64, |sum, reading| {
                reading
                    .capacity_bytes
                    .map(|value| sum.saturating_add(value))
            });
        let used = vector
            .storage
            .claims
            .values()
            .try_fold(0u64, |sum, reading| {
                reading.used_bytes.map(|value| sum.saturating_add(value))
            });
        capacity
            .zip(used)
            .map(|(capacity, used)| capacity.saturating_sub(used))
    };
    let free_space = match (ephemeral_free, claim_free) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (value, None) | (None, value) => value,
    };
    cages_per_replica(&CageInputs {
        cpu_allocatable_millicores: vector.compute.allocatable_cpu_millicores,
        util_knee_percent: None,
        cpu_per_cage_millicores: Some(limits.max_cpu_millicores as u64),
        memory_limit_bytes: vector.compute.allocatable_memory_bytes,
        reserved_bytes: vector.compute.requested_memory_bytes,
        rss_per_cage_bytes: Some(per_cage_memory),
        io_knee: None,
        io_per_cage: None,
        free_space_bytes: free_space,
        per_cage_size_bytes: Some(per_cage_disk),
    })
}

/// One reachable address per ready, site-labelled node, used only as a probe
/// endpoint for that site's cross-site link measurement.
fn site_probe_addresses(nodes: &Value) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for node in nodes
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(site) = site_of(node) else {
            continue;
        };
        if !node_is_ready(node) {
            continue;
        }
        let address = node
            .pointer("/status/addresses")
            .and_then(Value::as_array)
            .and_then(|addresses| {
                addresses.iter().find_map(|entry| {
                    (entry.get("type").and_then(Value::as_str) == Some("InternalIP"))
                        .then(|| {
                            entry
                                .get("address")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|address| !address.is_empty())
                        })
                        .flatten()
                })
            });
        if let Some(address) = address {
            out.entry(site).or_insert_with(|| address.to_string());
        }
    }
    out
}

fn host_port(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

async fn tcp_round_trip_milliseconds(address: &str, port: u16, samples: usize) -> Option<f64> {
    let target = host_port(address, port);
    let mut values = Vec::new();
    for _ in 0..samples.max(1) {
        let started = Instant::now();
        // roundtrip: 一次跨站 TCP 建连探测
        match tokio::time::timeout(
            NETWORK_PROBE_TIMEOUT,
            tokio::net::TcpStream::connect(&target),
        )
        .await
        {
            Ok(Ok(_stream)) => values.push(started.elapsed().as_secs_f64() * 1000.0),
            // A failed or timed-out probe is "this link was not measured", not
            // a zero-latency link and not a failure of the whole vector round.
            _ => return None,
        }
    }
    values.sort_by(|a, b| a.total_cmp(b));
    values.get(values.len() / 2).copied()
}

/// Bounded-transfer endpoints for the host-ledger process on each site's
/// ready node. The endpoint list is read from the same namespace as the
/// DaemonSet; a site with no endpoint keeps RTT-only behavior rather than
/// inventing bandwidth.
fn bandwidth_probe_targets(nodes: &Value, endpoints: Option<&Value>) -> BTreeMap<String, String> {
    let mut node_site = HashMap::new();
    for node in nodes
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(name), Some(site)) = (
            node.pointer("/metadata/name").and_then(Value::as_str),
            site_of(node),
        ) else {
            continue;
        };
        if node_is_ready(node) {
            node_site.insert(name.to_string(), site);
        }
    }
    let mut out = BTreeMap::new();
    let Some(endpoints) = endpoints else {
        return out;
    };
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
            let Some(site) = node_site.get(node) else {
                continue;
            };
            out.entry(site.to_string())
                .or_insert_with(|| host_port(ip, port));
        }
    }
    out
}

fn header_boundary(bytes: &[u8]) -> Option<usize> {
    bytes.windows(4).position(|window| window == b"\r\n\r\n")
}

// cap: fixed — one read chunk and the header ceiling for the bounded loopback
// probe transfer; a larger header is refused as malformed rather than buffered.
const PROBE_HTTP_BUFFER_BYTES: usize = 64 * 1024;

/// Measure one bounded HTTP transfer from `target`. The clock starts at the
/// first body byte so handshake/RTT does not masquerade as throughput, and any
/// timeout or malformed answer is an unmeasured link rather than a zero.
async fn transfer_bandwidth_bytes_per_second(target: &str, path: &str) -> Option<f64> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let exchange = async {
        // roundtrip: 一次带宽探针的 TCP 建连
        let mut stream = tokio::time::timeout(
            NETWORK_PROBE_TIMEOUT,
            tokio::net::TcpStream::connect(target),
        )
        .await
        .ok()?
        .ok()?;
        let _ = stream.set_nodelay(true);
        let request = format!("GET {path} HTTP/1.1\r\nHost: {target}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.ok()?;
        let mut buffer = vec![0u8; PROBE_HTTP_BUFFER_BYTES];
        let mut headers = Vec::new();
        let mut header_end: Option<usize> = None;
        let mut total = 0usize;
        let mut started: Option<Instant> = None;
        loop {
            let read = stream.read(&mut buffer).await.ok()?;
            if read == 0 {
                break;
            }
            if header_end.is_none() {
                headers.extend_from_slice(&buffer[..read]);
                if headers.len() > PROBE_HTTP_BUFFER_BYTES {
                    return None;
                }
                if let Some(pos) = header_boundary(&headers) {
                    let line = headers.get(..pos).unwrap_or_default();
                    if !(line.starts_with(b"HTTP/1.1 200") || line.starts_with(b"HTTP/1.0 200")) {
                        return None;
                    }
                    let body_start = pos + 4;
                    let body_in_chunk = headers.len().saturating_sub(body_start);
                    if body_in_chunk > 0 {
                        started = Some(Instant::now());
                        total += body_in_chunk;
                    }
                    header_end = Some(body_start);
                    headers.clear();
                }
            } else {
                if started.is_none() {
                    started = Some(Instant::now());
                }
                total += read;
            }
        }
        let started = started?;
        if total == 0 {
            return None;
        }
        network_bandwidth_bytes_per_second(total as u64, started.elapsed().as_secs_f64())
    };
    // roundtrip: 一次有界带宽探测 HTTP 往返
    tokio::time::timeout(NETWORK_PROBE_TIMEOUT, exchange)
        .await
        .ok()
        .flatten()
}

fn claim_used_bytes_from_exposition(text: &str) -> BTreeMap<String, u64> {
    let metric = cog_core::claim_footprint::USED_METRIC;
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(split) = line.find(|c: char| c.is_ascii_whitespace()) else {
            continue;
        };
        let (head, values) = line.split_at(split);
        let Some(metric_head) = head.strip_prefix(metric) else {
            continue;
        };
        let Some(labels) = metric_head
            .strip_prefix('{')
            .and_then(|s| s.strip_suffix('}'))
        else {
            continue;
        };
        let Some(claim) = labels.split(',').find_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            (key.trim() == cog_core::claim_footprint::CLAIM_LABEL)
                .then(|| value.trim().trim_matches('"').to_string())
        }) else {
            continue;
        };
        let Some(bytes) = values
            .split_whitespace()
            .next()
            .and_then(|value| value.parse::<u64>().ok())
        else {
            continue;
        };
        out.insert(claim, bytes);
    }
    out
}

/// Fetch one small HTTP text body from a per-node reader's scrape endpoint.
/// A failed or malformed answer is an unmeasured source, never a zero.
async fn fetch_http_text(target: &str, path: &str) -> Option<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let exchange = async {
        // roundtrip: 一次节点抓取端点的 TCP 建连
        let mut stream = tokio::time::timeout(
            NETWORK_PROBE_TIMEOUT,
            tokio::net::TcpStream::connect(target),
        )
        .await
        .ok()?
        .ok()?;
        let request = format!("GET {path} HTTP/1.1\r\nHost: {target}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.ok()?;
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.ok()?;
        let boundary = header_boundary(&response)?;
        let headers = response.get(..boundary).unwrap_or_default();
        if !(headers.starts_with(b"HTTP/1.1 200") || headers.starts_with(b"HTTP/1.0 200")) {
            return None;
        }
        String::from_utf8(response.get(boundary + 4..)?.to_vec()).ok()
    };
    // roundtrip: 一次节点抓取端点的 HTTP 往返
    tokio::time::timeout(NETWORK_PROBE_TIMEOUT, exchange)
        .await
        .ok()
        .flatten()
}

async fn read_claim_usage(endpoints: Option<&Value>) -> BTreeMap<String, u64> {
    let Some(endpoints) = endpoints else {
        return BTreeMap::new();
    };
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
                    .and_then(|value| u16::try_from(value).ok())
            });
        let Some(port) = port else {
            continue;
        };
        for address in subset
            .get("addresses")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(ip) = address.get("ip").and_then(Value::as_str) else {
                continue;
            };
            let target = host_port(ip, port);
            if let Some(text) =
                fetch_http_text(&target, cog_core::contract::observability::METRICS_PATH).await
            {
                for (claim, bytes) in claim_used_bytes_from_exposition(&text) {
                    out.entry(claim).or_insert(bytes);
                }
            }
        }
    }
    out
}

fn root_filesystem_used_bytes(text: &str) -> Option<u64> {
    // Keep size and avail paired by their exact label set: node-exporter may
    // expose more than one root filesystem (e.g. host ext4 plus a container
    // overlay), and taking the last value of each metric independently can mix
    // one filesystem's size with another's availability.
    let mut rows: BTreeMap<String, (u8, Option<f64>, Option<f64>)> = BTreeMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(split) = line.find(|c: char| c.is_ascii_whitespace()) else {
            continue;
        };
        let (head, rest) = line.split_at(split);
        let (name, labels) = match head.split_once('{') {
            Some((name, labels)) => (name, labels.strip_suffix('}').unwrap_or(labels)),
            None => (head, ""),
        };
        if name != NODE_FILESYSTEM_SIZE_METRIC && name != NODE_FILESYSTEM_AVAIL_METRIC {
            continue;
        }
        let Some(value) = rest
            .split_whitespace()
            .next()
            .and_then(|raw| raw.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value >= 0.0)
        else {
            continue;
        };
        let pairs: Vec<&str> = labels.split(',').map(str::trim).collect();
        let root = pairs.iter().any(|pair| *pair == "mountpoint=\"/\"");
        if !root {
            continue;
        }
        let priority = if pairs
            .iter()
            .any(|pair| matches!(*pair, "fstype=\"ext4\"" | "fstype=\"xfs\""))
        {
            2
        } else if pairs.iter().any(|pair| *pair == "fstype=\"overlay\"") {
            1
        } else {
            continue;
        };
        let row = rows
            .entry(labels.to_string())
            .or_insert((priority, None, None));
        if name == NODE_FILESYSTEM_SIZE_METRIC {
            row.1 = Some(value);
        } else {
            row.2 = Some(value);
        }
    }
    rows.values()
        .filter_map(|(priority, size, avail)| match (size, avail) {
            (Some(size), Some(avail))
                if size >= avail && *size < u64::MAX as f64 && *avail < u64::MAX as f64 =>
            {
                let used = (*size - *avail).round();
                (used.is_finite() && used < u64::MAX as f64).then_some((
                    *priority,
                    *size as u64,
                    used as u64,
                ))
            }
            _ => None,
        })
        .max_by_key(|(priority, size, _)| (*priority, *size))
        .map(|(_, _, used)| used)
}

fn node_exporter_targets(nodes: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for node in nodes
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(name), Some(_site)) = (
            node.pointer("/metadata/name").and_then(Value::as_str),
            site_of(node),
        ) else {
            continue;
        };
        if !node_is_ready(node) {
            continue;
        }
        let ip = node
            .pointer("/status/addresses")
            .and_then(Value::as_array)
            .and_then(|addresses| {
                addresses.iter().find_map(|entry| {
                    (entry.get("type").and_then(Value::as_str) == Some("InternalIP"))
                        .then(|| {
                            entry
                                .get("address")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|address| !address.is_empty())
                        })
                        .flatten()
                })
            });
        if let Some(ip) = ip {
            out.push((name.to_string(), host_port(ip, NODE_EXPORTER_PORT)));
        }
    }
    out
}

fn node_network_bytes_total(text: &str) -> Option<u64> {
    let mut total = 0.0;
    let mut seen = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(split) = line.find(|c: char| c.is_ascii_whitespace()) else {
            continue;
        };
        let (head, rest) = line.split_at(split);
        let (name, labels) = match head.split_once('{') {
            Some((name, labels)) => (name, labels.strip_suffix('}').unwrap_or(labels)),
            None => (head, ""),
        };
        if name != NODE_NETWORK_RECEIVE_METRIC && name != NODE_NETWORK_TRANSMIT_METRIC {
            continue;
        }
        let loopback = labels.split(',').any(|pair| {
            pair.trim()
                .strip_prefix("device=")
                .is_some_and(|value| value.trim_matches('"') == "lo")
        });
        if loopback {
            continue;
        }
        let Some(value) = rest
            .split_whitespace()
            .next()
            .and_then(|raw| raw.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value >= 0.0)
        else {
            continue;
        };
        seen = true;
        total += value;
    }
    let rounded = total.round();
    (seen && rounded.is_finite() && rounded < u64::MAX as f64).then_some(rounded as u64)
}

#[derive(Default)]
struct NodeExporterUsage {
    ephemeral_used: BTreeMap<String, u64>,
    network_bytes: BTreeMap<String, u64>,
}

async fn read_node_exporter_usage(nodes: &Value) -> NodeExporterUsage {
    let mut out = NodeExporterUsage::default();
    for (node, target) in node_exporter_targets(nodes) {
        if let Some(text) =
            fetch_http_text(&target, cog_core::contract::observability::METRICS_PATH).await
        {
            if let Some(used) = root_filesystem_used_bytes(&text) {
                out.ephemeral_used.insert(node.clone(), used);
            }
            if let Some(bytes) = node_network_bytes_total(&text) {
                out.network_bytes.insert(node, bytes);
            }
        }
    }
    out
}

/// Probe every ordered cross-site link once per round. RTT and bounded
/// transfer bandwidth are measured separately; when either does not answer it
/// stays absent and no invented zero is published for that dimension.
async fn probe_site_network(
    nodes: &Value,
    endpoints: Option<&Value>,
    port: u16,
) -> BTreeMap<String, BTreeMap<String, NetworkCapacity>> {
    let addresses = site_probe_addresses(nodes);
    let bandwidth_targets = bandwidth_probe_targets(nodes, endpoints);
    let mut out: BTreeMap<String, BTreeMap<String, NetworkCapacity>> = BTreeMap::new();
    for site in addresses.keys() {
        for (peer, peer_address) in &addresses {
            if site == peer {
                continue;
            }
            let rtt = tcp_round_trip_milliseconds(peer_address, port, NETWORK_PROBE_SAMPLES).await;
            let bandwidth = match bandwidth_targets.get(peer) {
                Some(target) => {
                    transfer_bandwidth_bytes_per_second(target, BANDWIDTH_PROBE_PATH).await
                }
                None => None,
            };
            if rtt.is_none() && bandwidth.is_none() {
                continue;
            }
            out.entry(site.clone()).or_default().insert(
                peer.clone(),
                NetworkCapacity {
                    rtt_milliseconds: rtt,
                    bandwidth_bytes_per_second: bandwidth,
                    demand_bytes_per_second: None,
                },
            );
        }
    }
    out
}

fn network_probe_port() -> u16 {
    std::env::var(NETWORK_PROBE_PORT_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<u16>().ok())
        .filter(|port| *port > 0)
        .unwrap_or(DEFAULT_NETWORK_PROBE_PORT)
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
            .and_then(|condition| {
                condition
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|reason| !reason.is_empty())
            })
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
    /// Per-site rolling demand window. The latest sample alone cannot answer
    /// whether a spike is still recent; p95 and peak stay available here.
    windows: Mutex<BTreeMap<String, VecDeque<DemandSample>>>,
    /// Per site and task class cage capacity, published when measured.
    cages: Mutex<BTreeMap<(String, String), CageCapacity>>,
    /// Latest site drain decisions, keyed by site.
    drained: Mutex<BTreeMap<String, bool>>,
    /// Previous node-exporter network counters per site: (rx+tx bytes, observed_at).
    network_counters: Mutex<BTreeMap<String, (u64, u64)>>,
}

impl CapacityVectorReadings {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&self, vectors: Vec<CapacityVector>) {
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = vectors;
    }

    /// Record a vector set and append its demand samples to each site's window.
    pub fn record_at(&self, vectors: Vec<CapacityVector>, now: u64) {
        let mut windows = self.windows.lock().unwrap_or_else(|e| e.into_inner());
        let oldest = now.saturating_sub(DEMAND_WINDOW_SECS);
        let current_sites: BTreeSet<&str> =
            vectors.iter().map(|vector| vector.site.as_str()).collect();
        windows.retain(|site, bucket| {
            if !current_sites.contains(site.as_str()) {
                return false;
            }
            while bucket.front().is_some_and(|sample| sample.at < oldest) {
                bucket.pop_front();
            }
            true
        });
        for vector in &vectors {
            if vector.compute.used_cpu_millicores.is_none()
                && vector.compute.used_memory_bytes.is_none()
            {
                continue;
            }
            let bucket = windows.entry(vector.site.clone()).or_default();
            bucket.push_back(DemandSample {
                at: now,
                cpu_millicores: vector.compute.used_cpu_millicores,
                memory_bytes: vector.compute.used_memory_bytes,
            });
        }
        self.record(vectors);
    }

    pub fn record_pending(&self, pending: BTreeMap<String, u64>) {
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = pending;
    }

    /// Publish a measured capacity bandwidth for one peer link on `site`.
    pub fn record_network_bandwidth(&self, site: &str, peer: &str, bytes_per_second: f64) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(vector) = last.iter_mut().find(|v| v.site == site) {
            if bytes_per_second.is_finite() && bytes_per_second > 0.0 {
                let link = vector.network.entry(peer.to_string()).or_default();
                link.bandwidth_bytes_per_second = Some(bytes_per_second);
                vector
                    .sources
                    .insert("network".into(), Source::NetworkProbe);
            } else if let Some(link) = vector.network.get_mut(peer) {
                link.bandwidth_bytes_per_second = None;
            }
        }
    }

    /// Publish a measured network demand rate for one peer link on `site`.
    /// Updates only a site already present in the latest vector set; an unknown
    /// site has no capacity vector to attach demand to.
    pub fn record_network_demand(&self, site: &str, peer: &str, bytes_per_second: f64) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(vector) = last.iter_mut().find(|v| v.site == site) {
            if !bytes_per_second.is_finite() || bytes_per_second < 0.0 {
                if let Some(link) = vector.network.get_mut(peer) {
                    link.demand_bytes_per_second = None;
                }
                return;
            }
            let link = vector.network.entry(peer.to_string()).or_default();
            link.demand_bytes_per_second = Some(bytes_per_second);
            vector
                .sources
                .insert("network-demand".into(), Source::NodeExporter);
        }
    }

    /// Turn per-site node-exporter network byte counters into the site-total
    /// demand rate over the observed interval. The first observation establishes
    /// the baseline and publishes no rate; a backwards counter is not measured.
    pub fn record_network_counters(&self, observed_at: u64, site_totals: BTreeMap<String, u64>) {
        let mut previous = self
            .network_counters
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let current_sites: BTreeSet<&str> =
            last.iter().map(|vector| vector.site.as_str()).collect();
        previous.retain(|site, _| {
            current_sites.contains(site.as_str()) && site_totals.contains_key(site)
        });
        for (site, current) in site_totals {
            let Some(vector) = last.iter_mut().find(|vector| vector.site == site) else {
                continue;
            };
            let prior = previous.insert(site.clone(), (current, observed_at));
            let Some((before, before_at)) = prior else {
                if let Some(link) = vector.network.get_mut(NETWORK_DEMAND_TOTAL_PEER) {
                    link.demand_bytes_per_second = None;
                }
                continue;
            };
            let elapsed = observed_at.saturating_sub(before_at) as f64;
            let Some(rate) = network_demand_rate(before, current, elapsed) else {
                // A reset or zero-length interval is an unmeasured rate, not
                // the previous rate still being true now: clear the stale
                // demand instead of publishing it as current.
                if let Some(link) = vector.network.get_mut(NETWORK_DEMAND_TOTAL_PEER) {
                    link.demand_bytes_per_second = None;
                }
                continue;
            };
            let link = vector
                .network
                .entry(NETWORK_DEMAND_TOTAL_PEER.to_string())
                .or_default();
            link.demand_bytes_per_second = Some(rate);
            vector
                .sources
                .insert("network-demand".into(), Source::NodeExporter);
        }
    }

    pub fn record_drained_sites(&self, drained: BTreeMap<String, bool>) {
        *self.drained.lock().unwrap_or_else(|e| e.into_inner()) = drained;
    }

    pub fn record_cages(&self, site: &str, task_class: &str, capacity: CageCapacity) {
        self.cages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((site.to_string(), task_class.to_string()), capacity);
    }

    /// Replace the whole cage-capacity snapshot for this round so a site that
    /// disappeared stops publishing a stale cage count.
    pub fn replace_cages(&self, cages: BTreeMap<(String, String), CageCapacity>) {
        *self.cages.lock().unwrap_or_else(|e| e.into_inner()) = cages;
    }

    pub fn last(&self) -> Vec<CapacityVector> {
        self.last.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Sites a queued task may be dispatched to, local-data site first. This is
    /// the read-only side of placement: the standard scheduler still places
    /// pods; queue consumers use this order to keep work on its data's site.
    pub fn dispatch_order(&self, demand: PlacementDemand, data_site: Option<&str>) -> Vec<String> {
        let vectors = self.last();
        let decision = placement_sites(&vectors, demand, None);
        let mut sites = dispatch_sites(&decision, data_site);
        if data_site.is_none() {
            sites.sort_by(|a, b| {
                let score = |site: &str| {
                    vectors
                        .iter()
                        .find(|vector| vector.site == site)
                        .and_then(placement_room_score)
                };
                match (score(a), score(b)) {
                    (Some(left), Some(right)) => right.total_cmp(&left),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => a.cmp(b),
                }
            });
        }
        sites
    }

    pub fn window_for(&self, site: &str) -> DemandWindow {
        let windows = self.windows.lock().unwrap_or_else(|e| e.into_inner());
        let samples: Vec<DemandSample> = windows
            .get(site)
            .map(|bucket| bucket.iter().copied().collect())
            .unwrap_or_default();
        demand_window(&samples)
    }
}

#[async_trait::async_trait]
impl Observable for CapacityVectorReadings {
    async fn collect_metrics(&self, _dimension: &str) -> SFResult<Vec<RawMetric>> {
        let vectors = self.last();
        let mut out: Vec<RawMetric> = vectors.iter().flat_map(CapacityVector::metrics).collect();
        let windows = self.windows.lock().unwrap_or_else(|e| e.into_inner());
        for vector in &vectors {
            let window = windows.get(&vector.site).cloned().unwrap_or_default();
            let mut samples = Vec::with_capacity(window.len());
            let (front, back) = window.as_slices();
            samples.extend_from_slice(front);
            samples.extend_from_slice(back);
            let summary = demand_window(&samples);
            let mut push = |name: &str, value: Option<u64>| {
                if let Some(value) = value {
                    out.push(
                        RawMetric::new(name, value as f64)
                            .with_label(crate::LABEL_SITE, vector.site.clone()),
                    );
                }
            };
            push(DEMAND_CPU_P95_MILLICORES, summary.cpu_p95_millicores);
            push(DEMAND_CPU_PEAK_MILLICORES, summary.cpu_peak_millicores);
            push(DEMAND_MEMORY_P95_BYTES, summary.memory_p95_bytes);
            push(DEMAND_MEMORY_PEAK_BYTES, summary.memory_peak_bytes);
        }
        for ((site, task_class), capacity) in
            self.cages.lock().unwrap_or_else(|e| e.into_inner()).iter()
        {
            out.push(
                RawMetric::new(CAGES_PER_REPLICA_METRIC, capacity.cages as f64)
                    .with_label(crate::LABEL_SITE, site.clone())
                    .with_label(LABEL_TASK_CLASS, task_class.clone())
                    .with_label(
                        crate::volume_capacity::BOUND_LABEL,
                        capacity.bound.to_string(),
                    ),
            );
        }
        for vector in &vectors {
            for (dimension, source) in &vector.sources {
                out.push(
                    RawMetric::new(EVALUATIONS_METRIC, 1.0)
                        .with_label(crate::LABEL_SITE, vector.site.clone())
                        .with_label(crate::LABEL_DIMENSION, dimension.clone())
                        .with_label(crate::LABEL_SOURCE, source.as_str().to_string()),
                );
            }
        }
        for (site, is_drained) in self
            .drained
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
        {
            out.push(
                RawMetric::new(DRAINED_SITE_METRIC, if *is_drained { 1.0 } else { 0.0 })
                    .with_label(crate::LABEL_SITE, site.clone()),
            );
        }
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
    let usage = match kubectl(&["get", "--raw", "/apis/metrics.k8s.io/v1beta1/pods"]).await {
        Ok(body) => match serde_json::from_str::<Value>(&body) {
            Ok(value) => Some(value),
            Err(error) => {
                tracing::warn!(%error, "capacity vector: metrics-server answer is not JSON");
                None
            }
        },
        Err(error) => {
            tracing::warn!(%error, "capacity vector: metrics-server demand unreadable");
            None
        }
    };
    let pvcs = match fetch_json(&["get", "pvc", "-n", namespace.as_str(), "-o", "json"]).await {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::warn!(%error, "capacity vector: pvc list unreadable");
            None
        }
    };
    let endpoints = match fetch_json(&[
        "get",
        "endpoints",
        "cogneva-host-ledger",
        "-n",
        namespace.as_str(),
        "-o",
        "json",
    ])
    .await
    {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::warn!(%error, "capacity vector: host-ledger endpoints unreadable");
            None
        }
    };
    let claim_store_endpoints = match fetch_json(&[
        "get",
        "endpoints",
        "cogneva-claim-store",
        "-n",
        namespace.as_str(),
        "-o",
        "json",
    ])
    .await
    {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::warn!(%error, "capacity vector: claim-store endpoints unreadable");
            None
        }
    };
    let claim_used = read_claim_usage(claim_store_endpoints.as_ref()).await;
    let exporter = read_node_exporter_usage(&nodes).await;
    let pending = pending_reasons(&pods);
    let network = probe_site_network(&nodes, endpoints.as_ref(), network_probe_port()).await;
    let inputs = VectorInputs {
        pvcs: pvcs.as_ref(),
        claim_used_bytes: (!claim_used.is_empty()).then_some(&claim_used),
        ephemeral_used_bytes: (!exporter.ephemeral_used.is_empty())
            .then_some(&exporter.ephemeral_used),
        network: (!network.is_empty()).then_some(&network),
        ..VectorInputs::default()
    };
    let vectors = capacity_vectors_with_inputs(&nodes, &pods, usage.as_ref(), inputs);
    let mut cages = BTreeMap::new();
    for vector in &vectors {
        cages.insert(
            (
                vector.site.clone(),
                cog_core::contract::eval_case_job::EVAL_CASE_COMPONENT.to_string(),
            ),
            site_cage_capacity(vector),
        );
    }
    readings.replace_cages(cages);
    readings.record_drained_sites(drain_sites(&vectors));
    for (node, drained) in drain_label_updates(&nodes, &vectors) {
        let label = format!("{DRAINED_NODE_LABEL}={drained}");
        if let Err(error) = kubectl(&["label", "node", &node, &label, "--overwrite"]).await {
            tracing::warn!(node = %node, error = %error, "capacity vector: drain label patch refused");
        }
    }
    let sites = vectors.len();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    readings.record_at(vectors, now);
    let mut node_sites = HashMap::new();
    for node in nodes
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let (Some(name), Some(site)) = (
            node.pointer("/metadata/name").and_then(Value::as_str),
            site_of(node),
        ) {
            node_sites.insert(name.to_string(), site);
        }
    }
    let mut site_totals: BTreeMap<String, u64> = BTreeMap::new();
    for (node, bytes) in &exporter.network_bytes {
        if let Some(site) = node_sites.get(node) {
            let entry = site_totals.entry(site.clone()).or_insert(0);
            *entry = entry.saturating_add(*bytes);
        }
    }
    readings.record_network_counters(now, site_totals);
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

    #[tokio::test]
    async fn drain_labels_follow_measured_room_and_recover_when_room_returns() {
        let nodes = json!({"items": [
            {"metadata": {"name": "server-a", "labels": {"cogneva.site": "server"}},
             "status": {"conditions": [{"type": "Ready", "status": "True"}],
                        "allocatable": {"cpu": "1", "memory": "1Gi", "ephemeral-storage": "1Gi"}}},
            {"metadata": {"name": "server-down", "labels": {"cogneva.site": "server"}},
             "status": {"conditions": [{"type": "Ready", "status": "False"}]}},
            {"metadata": {"name": "unlabelled", "labels": {}},
             "status": {"conditions": [{"type": "Ready", "status": "True"}]}}
        ]});
        let pods = json!({"items": [
            {"metadata": {"name": "full"}, "spec": {"nodeName": "server-a", "containers": [{
                "resources": {"requests": {"cpu": "1", "memory": "1Gi"}}
            }]}, "status": {"phase": "Running"}}
        ]});
        let usage = json!({"items": [
            {"metadata": {"name": "full"}, "containers": [{"usage": {"cpu": "0", "memory": "0"}}]}
        ]});
        let full = capacity_vectors(&nodes, &pods, Some(&usage));
        assert_eq!(
            drain_label_updates(&nodes, &full),
            vec![("server-a".to_string(), "true")]
        );
        let roomy = capacity_vectors(&nodes, &json!({"items": []}), Some(&usage));
        assert_eq!(
            drain_label_updates(&nodes, &roomy),
            vec![("server-a".to_string(), "false")]
        );
        let mut map = BTreeMap::new();
        map.insert("server".to_string(), true);
        assert_eq!(drain_sites(&full), map);
        let readings = CapacityVectorReadings::new();
        readings.record_drained_sites(map);
        let metrics = readings.collect_metrics("").await.unwrap();
        assert!(metrics.iter().any(|m| {
            m.name == DRAINED_SITE_METRIC
                && m.value == 1.0
                && m.labels.get("site").map(String::as_str) == Some("server")
        }));
    }

    #[test]
    fn drain_label_updates_skip_nodes_already_carrying_the_decision() {
        let nodes = json!({"items": [
            {"metadata": {"name": "server-a", "labels": {
                "cogneva.site": "server", "cogneva.io/capacity-drained": "true"}},
             "status": {"conditions": [{"type": "Ready", "status": "True"}],
                        "allocatable": {"cpu": "1", "memory": "1Gi", "ephemeral-storage": "1Gi"}}}
        ]});
        let pods = json!({"items": [
            {"metadata": {"name": "full"}, "spec": {"nodeName": "server-a", "containers": [{
                "resources": {"requests": {"cpu": "1", "memory": "1Gi"}}
            }]}, "status": {"phase": "Running"}}
        ]});
        let usage = json!({"items": [
            {"metadata": {"name": "full"}, "containers": [{"usage": {"cpu": "0", "memory": "0"}}]}
        ]});
        let full = capacity_vectors(&nodes, &pods, Some(&usage));
        assert!(drain_label_updates(&nodes, &full).is_empty());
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
            {"metadata": {"name": "e"}, "spec": {}, "status": {"phase": "Pending"}},
            {"metadata": {"name": "f"}, "spec": {}, "status": {
                "phase": "Pending",
                "conditions": [{"type": "PodScheduled", "status": "False", "reason": "  "}]
            }}
        ]});
        let pending = pending_reasons(&pods);
        assert_eq!(pending.get("Unschedulable"), Some(&2));
        assert_eq!(
            pending.get("Unknown"),
            Some(&2),
            "没有 PodScheduled 条件或理由为空白的未调度 Pod 记 Unknown，不并进别的原因"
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
        assert_eq!(parse_cpu_millicores("1e300"), None);
        assert_eq!(parse_cpu_millicores("999999999999999999999"), None);
    }

    #[test]
    fn byte_quantities_distinguish_binary_from_decimal_suffixes() {
        assert_eq!(parse_bytes("16Gi"), Some(16 * 1024 * 1024 * 1024));
        assert_eq!(parse_bytes("64Mi"), Some(64 * 1024 * 1024));
        assert_eq!(parse_bytes("1G"), Some(1_000_000_000));
        assert_eq!(parse_bytes("1e9"), Some(1_000_000_000));
        assert_eq!(parse_bytes("100m"), Some(0));
        assert_eq!(parse_bytes("nonsense"), None);
        assert_eq!(parse_bytes("1e300"), None);
        assert_eq!(parse_bytes("18446744073709551616"), None);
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
    fn a_malformed_request_keeps_the_site_allocation_unmeasured() {
        let pods = json!({"items": [
            {"metadata": {"name": "good"}, "spec": {"nodeName": "host-a",
             "containers": [{"resources": {"requests": {"cpu": "1", "memory": "2Gi"}}}]},
             "status": {"phase": "Running"}},
            {"metadata": {"name": "bad"}, "spec": {"nodeName": "host-b",
             "containers": [{"resources": {"requests": {"cpu": "not-a-quantity", "memory": "1Gi"}}}]},
             "status": {"phase": "Running"}}
        ]});
        let vectors = capacity_vectors(&nodes(), &pods, None);
        let server = &vectors[0];
        assert_eq!(server.compute.requested_cpu_millicores, None);
        assert_eq!(server.compute.requested_memory_bytes, None);
        assert_eq!(server.sources.get("allocation"), Some(&Source::Unmeasured));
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

        let empty_usage = json!({"items": []});
        let lagging = capacity_vectors(&nodes(), &pods(), Some(&empty_usage));
        let server = &lagging[0];
        assert_eq!(
            server.compute.used_cpu_millicores, None,
            "a pod with no metrics-server series is unmeasured, not zero usage"
        );
        assert_eq!(server.compute.used_memory_bytes, None);
        assert_eq!(server.sources.get("demand"), Some(&Source::Unmeasured));

        let partial_usage = json!({"items": [
            {"metadata": {"name": "a"}, "containers": [{"usage": {"cpu": "100m", "memory": "1Gi"}}]}
        ]});
        let partial = capacity_vectors(&nodes(), &pods(), Some(&partial_usage));
        let server = &partial[0];
        assert_eq!(
            server.compute.used_cpu_millicores, None,
            "one pod missing a series must not publish an understated site total"
        );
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
        assert!(metrics.iter().any(|m| {
            m.name == EVALUATIONS_METRIC
                && m.labels.get("dimension").map(String::as_str) == Some("network")
                && m.labels.get("source").map(String::as_str) == Some("unmeasured")
        }));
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
    #[test]
    fn windowed_demand_publishes_p95_and_peak_from_the_rolling_window() {
        let samples = vec![
            DemandSample {
                at: 1,
                cpu_millicores: Some(200),
                memory_bytes: Some(100),
            },
            DemandSample {
                at: 2,
                cpu_millicores: Some(400),
                memory_bytes: Some(300),
            },
            DemandSample {
                at: 3,
                cpu_millicores: Some(5000),
                memory_bytes: Some(700),
            },
        ];
        let summary = demand_window(&samples);
        assert_eq!(summary.samples, 3);
        assert_eq!(summary.cpu_p95_millicores, Some(5000));
        assert_eq!(summary.cpu_peak_millicores, Some(5000));
        assert_eq!(summary.memory_p95_bytes, Some(700));
        assert_eq!(summary.memory_peak_bytes, Some(700));
        let empty = demand_window(&[]);
        assert_eq!(empty.samples, 0);
        assert_eq!(
            empty.cpu_p95_millicores, None,
            "no sample is absent, not zero"
        );
        assert_eq!(empty.cpu_peak_millicores, None);
        let zero = demand_window(&[DemandSample {
            at: 1,
            cpu_millicores: Some(0),
            memory_bytes: Some(0),
        }]);
        assert_eq!(
            zero.cpu_p95_millicores,
            Some(0),
            "a measured zero is not an absent window"
        );
        let readings = CapacityVectorReadings::new();
        let sample = |cpu: u64| CapacityVector {
            site: "server".into(),
            compute: ComputeCapacity {
                used_cpu_millicores: Some(cpu),
                ..ComputeCapacity::default()
            },
            ..CapacityVector::default()
        };
        readings.record_at(vec![sample(100)], 10);
        readings.record_at(vec![sample(900)], 10 + DEMAND_WINDOW_SECS + 1);
        let window = readings.window_for("server");
        assert_eq!(window.samples, 1);
        assert_eq!(window.cpu_peak_millicores, Some(900));
        assert_eq!(
            window.memory_peak_bytes, None,
            "an absent memory sample is not a zero peak"
        );
        assert_eq!(readings.window_for("unknown").samples, 0);
        assert_eq!(readings.window_for("unknown").cpu_peak_millicores, None);
        assert_eq!(readings.window_for("unknown").memory_peak_bytes, None);
        assert_eq!(readings.window_for("unknown").cpu_p95_millicores, None);
    }

    #[test]
    fn demand_windows_expire_and_drop_sites_that_are_no_longer_present() {
        let readings = CapacityVectorReadings::new();
        let measured = |site: &str| CapacityVector {
            site: site.into(),
            compute: ComputeCapacity {
                used_cpu_millicores: Some(10),
                used_memory_bytes: Some(20),
                ..ComputeCapacity::default()
            },
            ..CapacityVector::default()
        };
        readings.record_at(vec![measured("server")], 100);
        assert_eq!(readings.window_for("server").samples, 1);
        let later = 100 + DEMAND_WINDOW_SECS + 1;
        readings.record_at(
            vec![CapacityVector {
                site: "server".into(),
                ..CapacityVector::default()
            }],
            later,
        );
        assert_eq!(
            readings.window_for("server").samples,
            0,
            "samples older than the window expire even without a replacement sample"
        );
        readings.record_at(vec![measured("worker")], later + 1);
        assert_eq!(
            readings.window_for("server").samples,
            0,
            "a site absent from the latest vector set loses its stale window"
        );
        assert_eq!(readings.window_for("worker").samples, 1);
    }

    #[tokio::test]
    async fn storage_claims_and_per_peer_network_are_published_separately() {
        let nodes = nodes();
        let pods = json!({"items": [
            {"metadata": {"name": "a"}, "spec": {
                "nodeName": "host-a",
                "containers": [],
                "volumes": [{"persistentVolumeClaim": {"claimName": "data-a"}}]
            }, "status": {"phase": "Running"}}
        ]});
        let pvcs = json!({"items": [
            {"metadata": {"name": "data-a"}, "spec": {"resources": {"requests": {"storage": "10Gi"}}}}
        ]});
        let mut used = BTreeMap::new();
        used.insert("data-a".to_string(), 4 * 1024u64.pow(3));
        let mut link = NetworkCapacity::default();
        link.rtt_milliseconds = Some(17.5);
        link.bandwidth_bytes_per_second = Some(125_000_000.0);
        link.demand_bytes_per_second = Some(2_000_000.0);
        let mut peers = BTreeMap::new();
        peers.insert("worker".to_string(), link);
        let mut network = BTreeMap::new();
        network.insert("server".to_string(), peers);
        let vectors = capacity_vectors_with_inputs(
            &nodes,
            &pods,
            None,
            VectorInputs {
                pvcs: Some(&pvcs),
                claim_used_bytes: Some(&used),
                ephemeral_used_bytes: None,
                network: Some(&network),
            },
        );
        let server = vectors.iter().find(|v| v.site == "server").unwrap();
        let claim = server
            .storage
            .claims
            .get("data-a")
            .expect("claim joined to the site");
        assert_eq!(claim.capacity_bytes, Some(10 * 1024u64.pow(3)));
        assert_eq!(claim.used_bytes, Some(4 * 1024u64.pow(3)));
        assert_eq!(
            server
                .network
                .get("worker")
                .and_then(|n| n.rtt_milliseconds),
            Some(17.5)
        );
        assert_eq!(server.sources.get("network"), Some(&Source::NetworkProbe));
        assert_eq!(
            server.sources.get("storage-claims"),
            Some(&Source::ClaimStore)
        );
        let readings = CapacityVectorReadings::new();
        readings.record(vec![server.clone()]);
        readings.record_network_bandwidth("server", "worker", 1234.5);
        readings.record_network_demand("server", "worker", 56.25);
        let metrics = readings.collect_metrics("").await.unwrap();
        assert!(metrics.iter().any(|m| {
            m.name == CAPACITY_NETWORK_BANDWIDTH_BYTES_PER_SECOND
                && m.value == 1234.5
                && m.labels.get("peer").map(String::as_str) == Some("worker")
        }));
        assert!(metrics.iter().any(|m| {
            m.name == CAPACITY_NETWORK_RTT_MILLISECONDS
                && m.value == 17.5
                && m.labels.get("site").map(String::as_str) == Some("server")
                && m.labels.get("peer").map(String::as_str) == Some("worker")
                && m.labels.get("source").map(String::as_str) == Some("network-probe")
        }));
        assert!(metrics.iter().any(|m| {
            m.name == DEMAND_NETWORK_BYTES_PER_SECOND
                && m.value == 56.25
                && m.labels.get("source").map(String::as_str) == Some("node-exporter")
        }));
        assert!(metrics.iter().any(|m| {
            m.name == DEMAND_STORAGE_BYTES
                && m.labels.get("site").map(String::as_str) == Some("server")
                && m.labels.get("storage").map(String::as_str) == Some("claim")
                && m.value == (4 * 1024u64.pow(3)) as f64
        }));
        assert!(metrics.iter().any(|m| {
            m.name == CAPACITY_STORAGE_BYTES
                && m.labels.get("site").map(String::as_str) == Some("server")
                && m.labels.get("storage").map(String::as_str) == Some("claim")
                && m.value == (10 * 1024u64.pow(3)) as f64
        }));
    }

    #[tokio::test]
    async fn partial_claim_usage_does_not_publish_an_understated_site_sum() {
        let mut claims = BTreeMap::new();
        claims.insert(
            "complete".to_string(),
            VolumeReading {
                capacity_bytes: Some(1000),
                used_bytes: Some(400),
            },
        );
        claims.insert(
            "missing-used".to_string(),
            VolumeReading {
                capacity_bytes: Some(2000),
                used_bytes: None,
            },
        );
        let readings = CapacityVectorReadings::new();
        readings.record(vec![CapacityVector {
            site: "server".into(),
            storage: StorageCapacity {
                claims,
                ..StorageCapacity::default()
            },
            ..CapacityVector::default()
        }]);
        let metrics = readings.collect_metrics("").await.unwrap();
        assert!(metrics.iter().any(|m| {
            m.name == CAPACITY_STORAGE_BYTES
                && m.labels.get("storage").map(String::as_str) == Some("claim")
                && m.value == 3000.0
        }));
        assert!(
            !metrics.iter().any(|m| {
                m.name == DEMAND_STORAGE_BYTES
                    && m.labels.get("storage").map(String::as_str) == Some("claim")
            }),
            "a missing claim reading must not turn into an understated site sum"
        );
    }

    #[test]
    fn placement_keeps_the_floor_and_does_not_drain_an_unmeasured_site() {
        let measured = CapacityVector {
            site: "server".into(),
            compute: ComputeCapacity {
                allocatable_cpu_millicores: Some(1000),
                allocatable_memory_bytes: Some(1000),
                requested_cpu_millicores: Some(100),
                requested_memory_bytes: Some(100),
                used_cpu_millicores: Some(900),
                used_memory_bytes: Some(100),
            },
            storage: StorageCapacity {
                ephemeral_capacity_bytes: Some(100),
                ephemeral_used_bytes: Some(100),
                ..StorageCapacity::default()
            },
            ..CapacityVector::default()
        };
        let unmeasured = CapacityVector {
            site: "worker".into(),
            ..CapacityVector::default()
        };
        let demand = PlacementDemand {
            cpu_millicores: 10,
            memory_bytes: 10,
            storage_bytes: 10,
        };
        let decision = placement_sites(&[measured.clone(), unmeasured.clone()], demand, None);
        assert!(decision.drained.contains("server"));
        assert!(
            decision.eligible.contains("worker"),
            "unmeasured is not drained"
        );
        assert!(decision
            .unmeasured_dimensions
            .get("worker")
            .is_some_and(|d| d.contains("compute")));
        let usage_unread = CapacityVector {
            site: "usage-unread".into(),
            compute: ComputeCapacity {
                allocatable_cpu_millicores: Some(1000),
                allocatable_memory_bytes: Some(1000),
                requested_cpu_millicores: Some(995),
                requested_memory_bytes: Some(995),
                used_cpu_millicores: None,
                used_memory_bytes: None,
            },
            storage: StorageCapacity {
                ephemeral_capacity_bytes: Some(1000),
                ephemeral_used_bytes: Some(0),
                ..StorageCapacity::default()
            },
            ..CapacityVector::default()
        };
        let usage_unread_decision = placement_sites(&[usage_unread], demand, None);
        assert!(
            usage_unread_decision.eligible.contains("usage-unread"),
            "unread usage must not be treated as zero and drain the site"
        );
        assert!(usage_unread_decision
            .unmeasured_dimensions
            .get("usage-unread")
            .is_some_and(|d| d.contains("compute") && d.contains("memory")));
        let floor = placement_sites(&[measured], demand, Some("server"));
        assert!(
            floor.eligible.contains("server"),
            "floor survives a full measured site"
        );
        assert!(floor.drained.is_empty());

        let mut claim_full = CapacityVector {
            site: "claims".into(),
            compute: ComputeCapacity {
                allocatable_cpu_millicores: Some(1000),
                allocatable_memory_bytes: Some(1000),
                requested_cpu_millicores: Some(0),
                requested_memory_bytes: Some(0),
                used_cpu_millicores: Some(0),
                used_memory_bytes: Some(0),
            },
            storage: StorageCapacity {
                ephemeral_capacity_bytes: Some(1000),
                ephemeral_used_bytes: Some(0),
                claims: BTreeMap::new(),
            },
            ..CapacityVector::default()
        };
        claim_full.storage.claims.insert(
            "data".into(),
            VolumeReading {
                capacity_bytes: Some(100),
                used_bytes: Some(100),
            },
        );
        let decision = placement_sites(&[claim_full], demand, None);
        assert!(decision.drained.contains("claims"));
    }

    #[test]
    fn dispatch_order_prefers_the_link_with_more_measured_network_room() {
        let base = CapacityVector {
            site: "server".into(),
            compute: ComputeCapacity {
                allocatable_cpu_millicores: Some(1000),
                allocatable_memory_bytes: Some(1000),
                requested_cpu_millicores: Some(0),
                requested_memory_bytes: Some(0),
                used_cpu_millicores: Some(0),
                used_memory_bytes: Some(0),
            },
            storage: StorageCapacity {
                ephemeral_capacity_bytes: Some(1000),
                ephemeral_used_bytes: Some(0),
                ..StorageCapacity::default()
            },
            ..CapacityVector::default()
        };
        let mut busy = base.clone();
        busy.network.insert(
            "worker".into(),
            NetworkCapacity {
                rtt_milliseconds: Some(1.0),
                bandwidth_bytes_per_second: Some(100.0),
                demand_bytes_per_second: Some(90.0),
            },
        );
        let mut quiet = base;
        quiet.site = "worker".into();
        quiet.network.insert(
            "server".into(),
            NetworkCapacity {
                rtt_milliseconds: Some(1.0),
                bandwidth_bytes_per_second: Some(100.0),
                demand_bytes_per_second: Some(10.0),
            },
        );
        let readings = CapacityVectorReadings::new();
        readings.record(vec![busy, quiet]);
        let demand = PlacementDemand {
            cpu_millicores: 1,
            memory_bytes: 1,
            storage_bytes: 1,
        };
        assert_eq!(
            readings.dispatch_order(demand, None),
            vec!["worker", "server"],
            "the queue must see the link with more measured network room first"
        );
    }

    #[test]
    fn placement_uses_measured_network_and_marks_missing_bandwidth_unmeasured() {
        let base = CapacityVector {
            site: "server".into(),
            compute: ComputeCapacity {
                allocatable_cpu_millicores: Some(1000),
                allocatable_memory_bytes: Some(1000),
                requested_cpu_millicores: Some(0),
                requested_memory_bytes: Some(0),
                used_cpu_millicores: Some(0),
                used_memory_bytes: Some(0),
            },
            storage: StorageCapacity {
                ephemeral_capacity_bytes: Some(1000),
                ephemeral_used_bytes: Some(0),
                ..StorageCapacity::default()
            },
            ..CapacityVector::default()
        };
        let demand = PlacementDemand {
            cpu_millicores: 10,
            memory_bytes: 10,
            storage_bytes: 10,
        };
        let mut saturated = base.clone();
        saturated.network.insert(
            "worker".into(),
            NetworkCapacity {
                rtt_milliseconds: Some(1.0),
                bandwidth_bytes_per_second: Some(100.0),
                demand_bytes_per_second: Some(100.0),
            },
        );
        let mut healthy = base.clone();
        healthy.site = "worker".into();
        healthy.network.insert(
            "server".into(),
            NetworkCapacity {
                rtt_milliseconds: Some(1.0),
                bandwidth_bytes_per_second: Some(100.0),
                demand_bytes_per_second: Some(10.0),
            },
        );
        healthy.network.insert(
            NETWORK_DEMAND_TOTAL_PEER.into(),
            NetworkCapacity {
                rtt_milliseconds: None,
                bandwidth_bytes_per_second: None,
                demand_bytes_per_second: Some(9_999.0),
            },
        );
        let decision = placement_sites(&[saturated.clone(), healthy], demand, None);
        assert!(decision.drained.contains("server"));
        assert!(decision.eligible.contains("worker"));
        assert!(
            !decision
                .unmeasured_dimensions
                .get("server")
                .is_some_and(|dimensions| dimensions.contains("network")),
            "a site with measured bandwidth is not an unmeasured network dimension"
        );
        let floor = placement_sites(&[saturated], demand, Some("server"));
        assert!(floor.eligible.contains("server"));
        assert!(floor.drained.is_empty());

        let mut rtt_only = base;
        rtt_only.site = "quiet".into();
        rtt_only.network.insert(
            "server".into(),
            NetworkCapacity {
                rtt_milliseconds: Some(1.0),
                bandwidth_bytes_per_second: None,
                demand_bytes_per_second: None,
            },
        );
        let decision = placement_sites(&[rtt_only], demand, None);
        assert!(decision.eligible.contains("quiet"));
        assert!(
            decision
                .unmeasured_dimensions
                .get("quiet")
                .is_some_and(|dimensions| dimensions.contains("network")),
            "RTT alone does not measure bandwidth"
        );
    }

    #[tokio::test]
    async fn cages_per_replica_halves_when_per_cage_cost_doubles() {
        let inputs = CageInputs {
            cpu_allocatable_millicores: Some(4000),
            util_knee_percent: Some(70),
            cpu_per_cage_millicores: Some(500),
            memory_limit_bytes: Some(8 * 1024u64.pow(3)),
            reserved_bytes: Some(512 * 1024u64.pow(2)),
            rss_per_cage_bytes: Some(512 * 1024u64.pow(2)),
            io_knee: Some(100.0),
            io_per_cage: Some(50.0),
            free_space_bytes: Some(100 * 1024u64.pow(3)),
            per_cage_size_bytes: Some(10 * 1024u64.pow(3)),
        };
        let first = cages_per_replica(&inputs);
        assert!(first.cages > 1);
        let doubled = CageInputs {
            rss_per_cage_bytes: Some(1024 * 1024u64.pow(2)),
            io_per_cage: Some(100.0),
            ..inputs
        };
        let second = cages_per_replica(&doubled);

        let overflowing = cages_per_replica(&CageInputs {
            cpu_per_cage_millicores: Some(u64::MAX),
            ..inputs
        });
        assert_eq!(
            overflowing.cpu, None,
            "overflowing per-cage cost stays unmeasured"
        );
        let large_capacity = cages_per_replica(&CageInputs {
            cpu_allocatable_millicores: Some(10_000_000_000_000_000_000),
            util_knee_percent: Some(70),
            cpu_per_cage_millicores: Some(1),
            ..inputs
        });
        assert_eq!(
            large_capacity.cpu,
            Some(7_000_000_000_000_000_000),
            "a large numerator must use exact arithmetic rather than saturating before the division"
        );
        let non_finite = cages_per_replica(&CageInputs {
            io_knee: Some(f64::NAN),
            ..inputs
        });
        assert_eq!(
            non_finite.io, None,
            "non-finite IO reading stays unmeasured"
        );
        let unrepresentable_io = cages_per_replica(&CageInputs {
            io_knee: Some(f64::MAX),
            io_per_cage: Some(0.5),
            ..inputs
        });
        assert_eq!(
            unrepresentable_io.io, None,
            "an IO cage count beyond u64 stays unmeasured instead of saturating"
        );
        assert_eq!(second.memory, first.memory.map(|v| v / 2));
        assert_eq!(second.io, first.io.map(|v| v / 2));
        assert!(second.cages <= first.cages);
        let unmeasured = cages_per_replica(&CageInputs::default());
        assert_eq!(unmeasured.cages, 1);
        assert_eq!(unmeasured.bound, "unmeasured");
        let readings = CapacityVectorReadings::new();
        readings.record_cages("server", "build", first);
        let metrics = readings.collect_metrics("").await.unwrap();
        assert!(metrics.iter().any(|m| {
            m.name == CAGES_PER_REPLICA_METRIC
                && m.value == first.cages as f64
                && m.labels.get("site").map(String::as_str) == Some("server")
                && m.labels.get("task_class").map(String::as_str) == Some("build")
        }));
        readings.replace_cages(BTreeMap::new());
        let cleared = readings.collect_metrics("").await.unwrap();
        assert!(
            !cleared.iter().any(|m| m.name == CAGES_PER_REPLICA_METRIC),
            "a site that disappeared from the round must not keep a stale cage count"
        );
    }

    #[test]
    fn site_cage_capacity_moves_with_measured_memory_and_disk() {
        let gib = 1024u64.pow(3);
        let limits = cog_core::contract::eval_case_job::default_limits();
        let per_cage_memory = limits.max_memory_mb as u64 * 1024 * 1024;
        let per_cage_disk = limits.max_disk_mb as u64 * 1024 * 1024;
        let alloc_memory = 16 * gib;
        let ephemeral = 100 * gib;
        let expected_memory_cages = alloc_memory / per_cage_memory;
        let expected_space_cages = ephemeral / per_cage_disk;
        let expected_cages = expected_memory_cages.min(expected_space_cages);
        let mut vector = CapacityVector {
            site: "server".into(),
            compute: ComputeCapacity {
                allocatable_cpu_millicores: Some(8000),
                allocatable_memory_bytes: Some(alloc_memory),
                requested_cpu_millicores: Some(0),
                requested_memory_bytes: Some(0),
                used_cpu_millicores: Some(0),
                used_memory_bytes: Some(0),
            },
            storage: StorageCapacity {
                ephemeral_capacity_bytes: Some(ephemeral),
                ephemeral_used_bytes: Some(0),
                ..StorageCapacity::default()
            },
            ..CapacityVector::default()
        };
        let first = site_cage_capacity(&vector);
        assert_eq!(first.memory, Some(expected_memory_cages));
        assert_eq!(first.cpu, None);
        assert_eq!(first.space, Some(expected_space_cages));
        assert_eq!(first.cages, expected_cages);
        assert_eq!(first.bound, "memory");
        let half_memory = CapacityVector {
            compute: ComputeCapacity {
                allocatable_memory_bytes: Some(alloc_memory / 2),
                ..vector.compute.clone()
            },
            ..vector.clone()
        };
        let smaller = site_cage_capacity(&half_memory);
        assert_eq!(smaller.memory, Some(alloc_memory / 2 / per_cage_memory));
        assert!(smaller.cages < first.cages);
        let mut claim_limited = vector.clone();
        claim_limited.storage.claims.insert(
            "data".into(),
            VolumeReading {
                capacity_bytes: Some(30 * gib),
                used_bytes: Some(29 * gib),
            },
        );
        let tight_disk = site_cage_capacity(&claim_limited);
        assert_eq!(tight_disk.cages, (gib / per_cage_disk).max(1));
        assert_eq!(tight_disk.memory, Some(expected_memory_cages));
        assert_eq!(tight_disk.bound, "space");
        let mut incomplete_claim = claim_limited;
        incomplete_claim.storage.claims.insert(
            "unmeasured".into(),
            VolumeReading {
                capacity_bytes: Some(10 * gib),
                used_bytes: None,
            },
        );
        let unmeasured_claim = site_cage_capacity(&incomplete_claim);
        assert_eq!(
            unmeasured_claim.cages, expected_cages,
            "an incomplete claim reading does not become zero free space"
        );
        assert_eq!(unmeasured_claim.bound, "memory");
        assert_eq!(unmeasured_claim.space, Some(expected_space_cages));
        let empty = site_cage_capacity(&CapacityVector::default());
        assert_eq!(empty.bound, "unmeasured");
        assert_eq!(empty.cages, 1);
        assert_eq!(empty.memory, None);
        assert_eq!(empty.space, None);
        vector.compute.allocatable_memory_bytes = None;
        let unmeasured = site_cage_capacity(&vector);
        assert!(unmeasured.memory.is_none());
        assert_eq!(unmeasured.bound, "space");
    }

    #[test]
    fn claim_usage_is_read_from_the_claim_store_exposition() {
        let text = "# HELP cogneva_data_volume_used_bytes volume usage\n\
            cogneva_data_volume_used_bytes{namespace=\"cogneva\",persistentvolumeclaim=\"app-data\"} 4096\n\
            cogneva_data_volume_used_bytes{namespace=\"cogneva\",persistentvolumeclaim=\"git-mirror\"} 1024\n\
            cogneva_data_volume_used_bytes{namespace=\"cogneva\",persistentvolumeclaim=\"backup\"} NaN\n\
            other_metric{persistentvolumeclaim=\"ignored\"} 7\n";
        let usage = claim_used_bytes_from_exposition(text);
        assert_eq!(usage.get("app-data"), Some(&4096));
        assert_eq!(usage.get("git-mirror"), Some(&1024));
        let tabbed = "cogneva_data_volume_used_bytes{namespace=\"cogneva\",persistentvolumeclaim=\"app-data\"}\t4096\n";
        assert_eq!(
            claim_used_bytes_from_exposition(tabbed).get("app-data"),
            Some(&4096)
        );
        assert_eq!(usage.len(), 2);
        assert!(!usage.contains_key("backup"), "NaN is not a measured usage");
        assert!(!usage.contains_key("ignored"));
    }

    #[test]
    fn ephemeral_usage_is_the_root_filesystem_delta_from_node_exporter() {
        let text = "# root filesystem\n\
            node_filesystem_size_bytes{device=\"/dev/sda1\",fstype=\"ext4\",mountpoint=\"/\"} 1000\n\
            node_filesystem_avail_bytes{device=\"/dev/sda1\",fstype=\"ext4\",mountpoint=\"/\"} 400\n\
            node_filesystem_size_bytes{device=\"overlay\",fstype=\"overlay\",mountpoint=\"/\"} 5000\n\
            node_filesystem_avail_bytes{device=\"overlay\",fstype=\"overlay\",mountpoint=\"/\"} 1000\n\
            node_filesystem_size_bytes{device=\"/dev/sdb\",fstype=\"xfs\",mountpoint=\"/data\"} 9999\n";
        assert_eq!(root_filesystem_used_bytes(text), Some(600));
        let unmatched = "node_filesystem_size_bytes{fstype=\"ext4\",mountpoint=\"/\"} 1000\n\
            node_filesystem_avail_bytes{fstype=\"overlay\",mountpoint=\"/\"} 100\n";
        assert_eq!(
            root_filesystem_used_bytes(unmatched),
            None,
            "size and avail from different label sets must not be mixed"
        );
        assert_eq!(root_filesystem_used_bytes(""), None);
        let impossible = "node_filesystem_size_bytes{fstype=\"ext4\",mountpoint=\"/\"} 100\n\
            node_filesystem_avail_bytes{fstype=\"ext4\",mountpoint=\"/\"} 200\n";
        assert_eq!(
            root_filesystem_used_bytes(impossible),
            None,
            "avail above size is a malformed reading, not a negative usage"
        );
        let empty_fs = "node_filesystem_size_bytes{fstype=\"ext4\",mountpoint=\"/\"} 100\n\
            node_filesystem_avail_bytes{fstype=\"ext4\",mountpoint=\"/\"} 100\n";
        assert_eq!(root_filesystem_used_bytes(empty_fs), Some(0));
        let only_size = "node_filesystem_size_bytes{fstype=\"ext4\",mountpoint=\"/\"} 1000\n";
        assert_eq!(root_filesystem_used_bytes(only_size), None);
        let huge = "node_filesystem_size_bytes{fstype=\"ext4\",mountpoint=\"/\"} 1e30\n\
            node_filesystem_avail_bytes{fstype=\"ext4\",mountpoint=\"/\"} 0\n";
        assert_eq!(root_filesystem_used_bytes(huge), None);
    }

    #[test]
    fn host_port_brackets_ipv6_addresses() {
        assert_eq!(host_port("10.0.0.1", 9100), "10.0.0.1:9100");
        assert_eq!(host_port("fd00::1", 10250), "[fd00::1]:10250");
        assert_eq!(host_port("[fd00::1]", 10250), "[fd00::1]:10250");
    }

    #[test]
    fn node_exporter_targets_cover_only_ready_site_nodes() {
        let nodes = json!({"items": [
            {"metadata": {"name": "server-a", "labels": {"cogneva.site": "server"}},
             "status": {"conditions": [{"type": "Ready", "status": "True"}],
                        "addresses": [{"type": "InternalIP", "address": "10.0.0.1"}]}},
            {"metadata": {"name": "down", "labels": {"cogneva.site": "worker"}},
             "status": {"conditions": [{"type": "Ready", "status": "False"}],
                        "addresses": [{"type": "InternalIP", "address": "10.0.0.9"}]}},
            {"metadata": {"name": "nosite", "labels": {}},
             "status": {"conditions": [{"type": "Ready", "status": "True"}],
                        "addresses": [{"type": "InternalIP", "address": "10.0.0.2"}]}},
            {"metadata": {"name": "blank", "labels": {"cogneva.site": "server"}},
             "status": {"conditions": [{"type": "Ready", "status": "True"}],
                        "addresses": [{"type": "InternalIP", "address": "  "}]}}
        ]});
        let targets = node_exporter_targets(&nodes);
        assert_eq!(
            targets,
            vec![("server-a".to_string(), "10.0.0.1:9100".to_string())]
        );
    }

    #[tokio::test]
    async fn claim_usage_reads_claim_store_endpoint_metrics() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 512];
            let _ = stream.read(&mut request).await;
            let body = "cogneva_data_volume_used_bytes{persistentvolumeclaim=\"app-data\"} 4096\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        });
        let endpoints = json!({"subsets": [{
            "addresses": [{"ip": "127.0.0.1", "nodeName": "host-a"}],
            "ports": [{"name": "http", "port": port}]
        }, {
            "addresses": [{"ip": "127.0.0.1", "nodeName": "host-b"}],
            "ports": [{"name": "http", "port": 1}]
        }]});
        let usage = read_claim_usage(Some(&endpoints)).await;
        server.await.unwrap();
        assert_eq!(usage.get("app-data"), Some(&4096));
        assert!(read_claim_usage(None).await.is_empty());
        assert!(read_claim_usage(Some(&json!({"subsets": []})))
            .await
            .is_empty());
    }

    #[test]
    fn node_network_counters_sum_non_loopback_interfaces() {
        let text = "node_network_receive_bytes_total{device=\"lo\"} 9999\n\
            node_network_receive_bytes_total{device=\"eth0\"} 100\n\
            node_network_transmit_bytes_total{device=\"eth0\"} 250\n\
            node_network_transmit_bytes_total{device=\"lo\"} 8888\n\
            node_network_transmit_bytes_total{device=\"eth1\"} NaN\n";
        assert_eq!(node_network_bytes_total(text), Some(350));
        assert_eq!(node_network_bytes_total("# empty\n"), None);
        assert_eq!(
            node_network_bytes_total("node_network_receive_bytes_total{device=\"lo\"} 5\n"),
            None,
            "loopback-only pages must not publish a measured zero"
        );
        assert_eq!(
            node_network_bytes_total("node_network_receive_bytes_total{device=\"eth0\"} -5\n"),
            None,
            "a negative counter is malformed, not a measured total"
        );
        assert_eq!(
            node_network_bytes_total("node_network_receive_bytes_total{device=\"eth0\"}\t10\n"),
            Some(10),
            "tabs or repeated spaces separate a Prometheus sample"
        );
        assert_eq!(
            node_network_bytes_total("node_network_receive_bytes_total{device=\"eth0\"} 1e30\n"),
            None,
            "an unrepresentable counter total is unmeasured, not saturated"
        );
    }

    #[tokio::test]
    async fn node_network_demand_rate_is_published_from_successive_counters() {
        let readings = CapacityVectorReadings::new();
        readings.record(vec![CapacityVector {
            site: "server".into(),
            ..CapacityVector::default()
        }]);
        let baseline_bytes = 1_000u64;
        let later_bytes = 4_000u64;
        let baseline_at = 10u64;
        let later_at = 70u64;
        let expected_rate = (later_bytes - baseline_bytes) as f64 / (later_at - baseline_at) as f64;
        let mut first = BTreeMap::new();
        first.insert("server".to_string(), baseline_bytes);
        readings.record_network_counters(baseline_at, first);
        let metrics = readings.collect_metrics("").await.unwrap();
        assert!(
            !metrics
                .iter()
                .any(|m| m.name == DEMAND_NETWORK_BYTES_PER_SECOND),
            "one counter sample is a baseline, not a rate"
        );
        assert!(
            readings.last()[0]
                .network
                .get(NETWORK_DEMAND_TOTAL_PEER)
                .is_none(),
            "a baseline observation records no link entry"
        );
        let mut second = BTreeMap::new();
        second.insert("server".to_string(), later_bytes);
        readings.record_network_counters(later_at, second);
        let metrics = readings.collect_metrics("").await.unwrap();
        assert!(metrics.iter().any(|m| {
            m.name == DEMAND_NETWORK_BYTES_PER_SECOND
                && m.value == expected_rate
                && m.labels.get("site").map(String::as_str) == Some("server")
                && m.labels.get("peer").map(String::as_str) == Some("total")
                && m.labels.get("source").map(String::as_str) == Some("node-exporter")
        }));
        assert_eq!(
            metrics
                .iter()
                .filter(|m| m.name == DEMAND_NETWORK_BYTES_PER_SECOND)
                .count(),
            1,
            "one site total should publish exactly one demand series"
        );
        assert_eq!(
            readings.last()[0].sources.get("network-demand"),
            Some(&Source::NodeExporter)
        );
        assert_eq!(
            readings.last()[0]
                .network
                .get(NETWORK_DEMAND_TOTAL_PEER)
                .and_then(|link| link.demand_bytes_per_second),
            Some(expected_rate)
        );
        let mut reset = BTreeMap::new();
        reset.insert("server".to_string(), 3_000);
        readings.record_network_counters(130, reset);
        let metrics = readings.collect_metrics("").await.unwrap();
        assert!(
            !metrics
                .iter()
                .any(|m| m.name == DEMAND_NETWORK_BYTES_PER_SECOND),
            "a counter reset makes demand unmeasured instead of keeping the old rate"
        );
        assert_eq!(
            readings.last()[0]
                .network
                .get(NETWORK_DEMAND_TOTAL_PEER)
                .and_then(|link| link.demand_bytes_per_second),
            None
        );
        let mut absent = BTreeMap::new();
        absent.insert("ghost".to_string(), 500);
        readings.record_network_counters(10, absent.clone());
        readings.record_network_counters(70, absent);
        assert!(readings.last().iter().all(|vector| vector.site != "ghost"));
        let metrics = readings.collect_metrics("").await.unwrap();
        assert!(
            !metrics
                .iter()
                .any(|m| m.labels.get("site").map(String::as_str) == Some("ghost")),
            "a counter for an absent site must not create a ghost series"
        );
        let mut both = readings.last();
        both.push(CapacityVector {
            site: "ghost".into(),
            ..CapacityVector::default()
        });
        readings.record(both);
        let mut ghost_later = BTreeMap::new();
        ghost_later.insert("ghost".to_string(), 900);
        readings.record_network_counters(130, ghost_later);
        assert!(
            readings
                .last()
                .iter()
                .find(|v| v.site == "ghost")
                .unwrap()
                .network
                .is_empty(),
            "an absent site must not have kept a counter baseline"
        );
        let mut same_instant = BTreeMap::new();
        same_instant.insert("server".to_string(), later_bytes + 500);
        readings.record_network_counters(130, same_instant);
        let metrics = readings.collect_metrics("").await.unwrap();
        assert!(
            !metrics
                .iter()
                .any(|m| m.name == DEMAND_NETWORK_BYTES_PER_SECOND),
            "a zero-length interval publishes no demand rate"
        );
        let mut after_instant = BTreeMap::new();
        after_instant.insert("server".to_string(), later_bytes + 600);
        readings.record_network_counters(140, after_instant);
        let metrics = readings.collect_metrics("").await.unwrap();
        assert!(metrics
            .iter()
            .any(|m| { m.name == DEMAND_NETWORK_BYTES_PER_SECOND && m.value == 10.0 }));
    }

    #[tokio::test]
    async fn http_text_reader_distinguishes_ok_from_refused_scrapes() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for response in [
                "HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nmetrics",
                "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            ] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0u8; 512];
                let _ = stream.read(&mut request).await;
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let target = addr.to_string();
        assert_eq!(
            fetch_http_text(&target, cog_core::contract::observability::METRICS_PATH)
                .await
                .as_deref(),
            Some("metrics")
        );
        assert_eq!(
            fetch_http_text(&target, cog_core::contract::observability::METRICS_PATH).await,
            None
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn bandwidth_probe_measures_the_bounded_transfer_response() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request).await;
            let body = vec![b'x'; 256 * 1024];
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).await.unwrap();
            stream.write_all(&body).await.unwrap();
        });
        let rate =
            transfer_bandwidth_bytes_per_second(&addr.to_string(), BANDWIDTH_PROBE_PATH).await;
        server.await.unwrap();
        assert!(
            rate.is_some_and(|value| value > 0.0),
            "bounded transfer must produce a positive rate: {rate:?}"
        );
    }

    #[tokio::test]
    async fn bandwidth_probe_rejects_an_empty_transfer() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request).await;
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
        });
        let rate =
            transfer_bandwidth_bytes_per_second(&addr.to_string(), BANDWIDTH_PROBE_PATH).await;
        server.await.unwrap();
        assert_eq!(
            rate, None,
            "an empty response is unmeasured, not zero bandwidth"
        );
    }

    #[test]
    fn network_demand_rates_are_measured_or_absent() {
        assert_eq!(network_bandwidth_bytes_per_second(1_000, 0.5), Some(2000.0));
        assert_eq!(network_bandwidth_bytes_per_second(1_000, 0.0), None);
        assert_eq!(network_bandwidth_bytes_per_second(1_000, f64::NAN), None);
        assert_eq!(
            network_bandwidth_bytes_per_second(1_000, f64::INFINITY),
            None
        );
        assert_eq!(network_demand_rate(100, 200, 2.0), Some(50.0));
        assert_eq!(network_demand_rate(100, 100, 2.0), Some(0.0));
        assert_eq!(network_demand_rate(200, 100, 2.0), None);
        assert_eq!(network_demand_rate(100, 200, 0.0), None);
        assert_eq!(network_demand_rate(100, 200, f64::NAN), None);
        assert_eq!(network_demand_rate(100, 200, 1e-320), None);
        let readings = CapacityVectorReadings::new();
        readings.record(vec![CapacityVector {
            site: "server".into(),
            ..CapacityVector::default()
        }]);
        readings.record_network_demand("server", "worker", f64::NAN);
        readings.record_network_bandwidth("server", "worker", -1.0);
        readings.record_network_bandwidth("server", "worker", 0.0);
        assert!(readings.last()[0].network.is_empty());
        readings.record(vec![CapacityVector {
            site: "server".into(),
            ..CapacityVector::default()
        }]);
        readings.record_network_bandwidth("server", "worker", 100.0);
        readings.record_network_demand("server", "worker", 10.0);
        readings.record_network_bandwidth("server", "worker", f64::NAN);
        readings.record_network_demand("server", "worker", -1.0);
        let link = &readings.last()[0].network["worker"];
        assert_eq!(link.bandwidth_bytes_per_second, None);
        assert_eq!(link.demand_bytes_per_second, None);
    }

    #[test]
    fn dispatch_prefers_the_data_site_and_falls_back_only_without_local_data() {
        let mut decision = PlacementDecision::default();
        decision.eligible.insert("server".into());
        decision.eligible.insert("worker".into());
        assert_eq!(dispatch_sites(&decision, Some("worker")), vec!["worker"]);
        assert_eq!(
            dispatch_sites(&decision, Some("gone")),
            Vec::<String>::new(),
            "local data cannot be moved to a site that is drained"
        );
        assert_eq!(dispatch_sites(&decision, None), vec!["server", "worker"]);
        let readings = CapacityVectorReadings::new();
        readings.record(vec![CapacityVector {
            site: "server".into(),
            compute: ComputeCapacity {
                allocatable_cpu_millicores: Some(1000),
                allocatable_memory_bytes: Some(1000),
                requested_cpu_millicores: Some(0),
                requested_memory_bytes: Some(0),
                used_cpu_millicores: Some(0),
                used_memory_bytes: Some(0),
            },
            storage: StorageCapacity {
                ephemeral_capacity_bytes: Some(1000),
                ephemeral_used_bytes: Some(0),
                ..StorageCapacity::default()
            },
            ..CapacityVector::default()
        }]);
        let demand = PlacementDemand {
            cpu_millicores: 10,
            memory_bytes: 10,
            storage_bytes: 10,
        };
        assert_eq!(
            readings.dispatch_order(demand, Some("server")),
            vec!["server"]
        );
        readings.record(vec![
            CapacityVector {
                site: "server".into(),
                compute: ComputeCapacity {
                    allocatable_cpu_millicores: Some(100),
                    allocatable_memory_bytes: Some(100),
                    requested_cpu_millicores: Some(100),
                    requested_memory_bytes: Some(100),
                    used_cpu_millicores: Some(0),
                    used_memory_bytes: Some(0),
                },
                storage: StorageCapacity {
                    ephemeral_capacity_bytes: Some(100),
                    ephemeral_used_bytes: Some(100),
                    ..StorageCapacity::default()
                },
                ..CapacityVector::default()
            },
            CapacityVector {
                site: "worker".into(),
                compute: ComputeCapacity {
                    allocatable_cpu_millicores: Some(1000),
                    allocatable_memory_bytes: Some(1000),
                    requested_cpu_millicores: Some(0),
                    requested_memory_bytes: Some(0),
                    used_cpu_millicores: Some(0),
                    used_memory_bytes: Some(0),
                },
                storage: StorageCapacity {
                    ephemeral_capacity_bytes: Some(1000),
                    ephemeral_used_bytes: Some(0),
                    ..StorageCapacity::default()
                },
                ..CapacityVector::default()
            },
        ]);
        assert_eq!(
            readings.dispatch_order(demand, None),
            vec!["worker"],
            "draining the local site moves dispatch to the measured available site"
        );
        assert!(readings.dispatch_order(demand, Some("server")).is_empty());
    }

    #[test]
    fn dispatch_order_prefers_the_site_with_the_most_measured_room() {
        let readings = CapacityVectorReadings::new();
        let vector = |site: &str, allocatable: u64, requested: u64| CapacityVector {
            site: site.into(),
            compute: ComputeCapacity {
                allocatable_cpu_millicores: Some(allocatable),
                allocatable_memory_bytes: Some(allocatable),
                requested_cpu_millicores: Some(requested),
                requested_memory_bytes: Some(requested),
                used_cpu_millicores: Some(0),
                used_memory_bytes: Some(0),
            },
            storage: StorageCapacity {
                ephemeral_capacity_bytes: Some(allocatable),
                ephemeral_used_bytes: Some(requested),
                ..StorageCapacity::default()
            },
            ..CapacityVector::default()
        };
        readings.record(vec![vector("server", 100, 90), vector("worker", 100, 10)]);
        let demand = PlacementDemand {
            cpu_millicores: 1,
            memory_bytes: 1,
            storage_bytes: 1,
        };
        assert_eq!(
            readings.dispatch_order(demand, None),
            vec!["worker", "server"],
            "without a data-site constraint the queue drains the site with more measured room first"
        );
        assert_eq!(
            readings.dispatch_order(demand, Some("server")),
            vec!["server"],
            "a data-site constraint still pins the task to where its data lives"
        );
    }

    #[test]
    fn network_probe_addresses_use_ready_site_nodes_and_ignore_unlabelled() {
        let nodes = json!({"items": [
            {"metadata": {"name": "host-a", "labels": {"cogneva.site": "server"}},
             "status": {"conditions": [{"type": "Ready", "status": "True"}],
                        "addresses": [{"type": "InternalIP", "address": "10.0.0.1"}]}},
            {"metadata": {"name": "worker", "labels": {"cogneva.site": "worker"}},
             "status": {"conditions": [{"type": "Ready", "status": "False"}],
                        "addresses": [{"type": "InternalIP", "address": "10.0.0.9"}]}},
            {"metadata": {"name": "unlabelled", "labels": {}},
             "status": {"conditions": [{"type": "Ready", "status": "True"}],
                        "addresses": [{"type": "InternalIP", "address": "10.0.0.2"}]}}
        ]});
        let addresses = site_probe_addresses(&nodes);
        assert_eq!(
            addresses.get("server").map(String::as_str),
            Some("10.0.0.1")
        );
        assert!(
            addresses.get("worker").is_none(),
            "not-ready worker is not a probe endpoint"
        );
        assert!(
            !addresses.contains_key(""),
            "an unlabelled node never becomes a site"
        );
    }

    #[test]
    fn bandwidth_targets_are_read_from_ready_node_endpoints_not_guessed() {
        let nodes = json!({"items": [
            {"metadata": {"name": "host-a", "labels": {"cogneva.site": "server"}},
             "status": {"conditions": [{"type": "Ready", "status": "True"}]}},
            {"metadata": {"name": "host-b", "labels": {"cogneva.site": "worker"}},
             "status": {"conditions": [{"type": "Ready", "status": "True"}]}}
        ]});
        let endpoints = json!({"subsets": [{
            "addresses": [
                {"ip": "10.42.0.7", "nodeName": "host-a"},
                {"ip": "10.42.1.8", "nodeName": "host-b"}
            ],
            "ports": [{"name": "http", "port": 9100}]
        }]});
        let targets = bandwidth_probe_targets(&nodes, Some(&endpoints));
        assert_eq!(
            targets.get("server").map(String::as_str),
            Some("10.42.0.7:9100")
        );
        assert_eq!(
            targets.get("worker").map(String::as_str),
            Some("10.42.1.8:9100")
        );
        assert!(
            bandwidth_probe_targets(&nodes, None).is_empty(),
            "a missing endpoint list is unmeasured, not an invented address"
        );
    }
}
