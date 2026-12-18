//! Renderer-owned fixed policy and canonical delivery inputs.
//!
//! The renderer is the single source for what a delivery declares. A caller
//! (bootstrap on a node, the deploy script, a test) supplies only what it
//! measured or fixed content assets; everything that is a policy value or the
//! canonical per-workload declaration lives here, once.
//!
//! Two passes build a delivery:
//!
//! 1. [`DeliveryReadings::raw_inputs`] renders without the admission layer
//!    (`raw = true`) using the canonical workload declarations. The output's
//!    workload shapes give the capacity law its slot denominator and the PVC
//!    layer its largest claim.
//! 2. [`DeliveryReadings::governed_inputs`] takes those rendered documents and
//!    fills the LimitRange layer from the cluster's measured allocatable
//!    capacity (equal share across coexisting slots). A capacity reading of
//!    zero is refused: an absent measurement is not a guessed number.
//!
//! The policy constants below match the projector's fixed policy values; the
//! projector consumes the same numbers when it publishes a reading.

use super::configmaps::ConfigInputs;
use super::{
    ContainerResources, Inputs, LargestLimitSource, LimitRangeInputs, Profile, RenderError,
    TopologyReadings,
};
use serde_json::Value;
use std::collections::BTreeMap;

/// Admission floor CPU: the resource loop's quantization grid.
// cap: fixed — the admission floor is the resource loop's CPU grid (10m).
pub const MIN_CPU: &str = super::AUX_CPU_REQUEST_SEED;
/// Admission floor memory: the resource loop's memory quantization grid.
// cap: fixed — the admission floor is the resource loop's memory quantization grid.
pub const MIN_MEMORY: &str = "16Mi";
/// Smallest PVC admitted: the volume loop's whole-GiB quantization grid.
// cap: fixed — the smallest PVC admitted is the volume loop's whole-GiB quantization grid.
pub const PVC_MIN_STORAGE: &str = "1Gi";

// cap: fixed — one gibibyte in bytes, a unit definition.
const GIB: u64 = 1 << 30;
// cap: fixed — one mebibyte in bytes, a unit definition.
const MIB: u64 = 1 << 20;

/// Pod termination grace period, the one enforced shutdown bound.
// cap: fixed — the kubelet termination grace convention the delivery declares; budget and margin are derived from it.
pub const SHUTDOWN_GRACE_SECONDS: u64 = 45;
/// Teardown margin held back from the grace period before the drain budget.
// cap: fixed — the named teardown margin convention held back before the drain budget.
pub const SHUTDOWN_TEARDOWN_MARGIN_MS: u64 = 15_000;
/// Drain budget passed to the process: the grace period minus the teardown margin.
// cap: fixed — derived from SHUTDOWN_GRACE_SECONDS and SHUTDOWN_TEARDOWN_MARGIN_MS, not a dial.
pub const SHUTDOWN_BUDGET_MS: u64 = SHUTDOWN_GRACE_SECONDS * 1000 - SHUTDOWN_TEARDOWN_MARGIN_MS;

/// The in-cluster registry image reference a node pulls for the given tag.
pub fn local_registry_image(tag: &str) -> String {
    format!(
        "localhost:{}/cogneva:{tag}",
        super::configmaps::REGISTRY_NODE_PORT
    )
}

/// The cluster's civil timezone, written into every container and the database.
pub const CLUSTER_TIMEZONE: &str = "Asia/Shanghai";

/// Fixed LimitRange policy before any reading is applied. The equal-share
/// default layer is replaced by the governed pass; the fields here are the
/// convention floor (min) and the PVC floor.
pub fn limit_range_policy() -> LimitRangeInputs {
    LimitRangeInputs {
        default_cpu: String::new(),
        default_memory: String::new(),
        request_cpu: String::new(),
        request_memory: String::new(),
        min_cpu: MIN_CPU.to_string(),
        min_memory: MIN_MEMORY.to_string(),
        pvc_default_storage: PVC_MIN_STORAGE.to_string(),
        pvc_max_storage: PVC_MIN_STORAGE.to_string(),
        pvc_min_storage: PVC_MIN_STORAGE.to_string(),
        largest_cpu_milli: None,
        largest_memory_bytes: None,
        largest_source: LargestLimitSource::Unmeasured,
    }
}

/// Canonical per-workload declarations. They are the published baseline the
/// adaptive resource loop starts from; a measured live reading overrides them.
pub fn canonical_workload_resources() -> BTreeMap<String, ContainerResources> {
    let mut m = BTreeMap::new();
    let mut add = |name: &str, rc: &str, rm: &str, lc: &str, lm: &str| {
        m.insert(
            name.to_string(),
            ContainerResources {
                requests_cpu: rc.into(),
                requests_memory: rm.into(),
                limits_cpu: lc.into(),
                limits_memory: lm.into(),
            },
        );
    };
    add(
        cog_core::topology::MAIN_DEPLOYMENT,
        "230m",
        "1104Mi",
        "4",
        "12Gi",
    );
    add("cogneva-edge", "500m", "512Mi", "2", "3Gi");
    add(
        cog_core::topology::EVOLUTION,
        "2050m",
        "3408Mi",
        "8",
        "16Gi",
    );
    add(
        cog_core::topology::SECURITY_GATEWAY,
        "10m",
        "32Mi",
        "500m",
        "512Mi",
    );
    add(
        cog_core::topology::SANDBOX_EXECUTOR,
        "50m",
        "144Mi",
        "4",
        "8Gi",
    );
    m
}

/// Measured and fixed inputs a delivery caller hands to the renderer.
#[derive(Debug, Clone)]
pub struct DeliveryReadings {
    pub namespace: String,
    pub profile: Profile,
    pub image: String,
    pub ready_servers: usize,
    pub total_nodes: usize,
    /// Sum of Ready nodes' allocatable ephemeral-storage (bytes), 0 when unmeasured.
    pub cluster_disk_capacity_bytes: u64,
    /// Largest Ready node's allocatable ephemeral-storage (bytes), 0 when unmeasured.
    pub cluster_disk_max_bytes: u64,
    /// Sum of Ready nodes' allocatable CPU (millicores), 0 when unmeasured.
    pub cluster_allocatable_cpu_milli: u64,
    /// Sum of Ready nodes' allocatable memory (bytes), 0 when unmeasured.
    pub cluster_allocatable_memory_bytes: u64,
    /// Measured backup RPO in seconds; 0 keeps the declared fallback schedule.
    pub backup_rpo_seconds: u64,
    pub config: ConfigInputs,
    /// Live workload-resource reading when one exists; absent uses the
    /// canonical declarations.
    pub workload_resources: Option<BTreeMap<String, ContainerResources>>,
    /// Live largest-container-limit reading (cpu milli, memory bytes).
    pub largest_limit: Option<(u64, u64)>,
    pub gateway_max_replicas: u32,
    pub security_gateway_max_replicas: u32,
}

impl DeliveryReadings {
    fn base_inputs(
        &self,
        limit_range: LimitRangeInputs,
        raw: bool,
        largest_source_override: Option<LargestLimitSource>,
    ) -> Result<Inputs, RenderError> {
        if self.image.trim().is_empty() {
            return Err(RenderError::Config(
                "delivery image is empty: the image reference is a reading".into(),
            ));
        }
        let mut lr = limit_range;
        if let Some(source) = largest_source_override {
            lr.largest_source = source;
        }
        Ok(Inputs {
            namespace: self.namespace.clone(),
            profile: self.profile,
            ready_servers: self.ready_servers,
            image: self.image.clone(),
            secrets_create: false,
            gateway_max_replicas: self.gateway_max_replicas.max(1),
            security_gateway_max_replicas: self.security_gateway_max_replicas.max(1),
            limit_range: lr,
            workload_resources: self
                .workload_resources
                .clone()
                .unwrap_or_else(canonical_workload_resources),
            topology: TopologyReadings {
                total_nodes: self.total_nodes,
                cluster_disk_capacity_bytes: self.cluster_disk_capacity_bytes,
                backup_rpo_seconds: self.backup_rpo_seconds,
            },
            config: self.config.clone(),
            raw,
        })
    }

    /// First pass: skips the admission layer so the caller can read the
    /// declared workloads from the output.
    pub fn raw_inputs(&self) -> Result<Inputs, RenderError> {
        self.base_inputs(LimitRangeInputs::default(), true, None)
    }

    /// Final pass: derives the equal-share default layer and the PVC ceiling
    /// from the raw pass's documents and the measured capacity.
    pub fn governed_inputs(&self, raw_docs: &[Value]) -> Result<Inputs, RenderError> {
        if self.cluster_allocatable_cpu_milli == 0 || self.cluster_allocatable_memory_bytes == 0 {
            return Err(RenderError::Stateful(
                "capacity law: allocatable CPU/memory reading missing (zero); refusing to invent a default"
                    .into(),
            ));
        }
        let slots = pod_slots(raw_docs, self.total_nodes);
        if slots == 0 {
            return Err(RenderError::Stateful(
                "capacity law: rendered set has no coexisting container slots".into(),
            ));
        }
        let cpu_share = (self.cluster_allocatable_cpu_milli / slots as u64).max(1);
        let mem_share_mib = (self.cluster_allocatable_memory_bytes / slots as u64 / MIB).max(1);
        let default_cpu = format!("{cpu_share}m");
        let default_memory = format!("{mem_share_mib}Mi");

        let pvc_min_bytes = parse_memory_bytes(PVC_MIN_STORAGE).unwrap_or(GIB);
        let largest_pvc = largest_pvc_bytes(raw_docs).max(pvc_min_bytes);
        let pvc_ceiling_basis = if self.cluster_disk_max_bytes > 0 {
            self.cluster_disk_max_bytes.max(largest_pvc)
        } else {
            largest_pvc
        };
        let pvc_gib = pvc_ceiling_basis.div_ceil(GIB).max(1);

        let mut lr = limit_range_policy();
        lr.default_cpu = default_cpu.clone();
        lr.default_memory = default_memory.clone();
        lr.request_cpu = default_cpu;
        lr.request_memory = default_memory;
        lr.pvc_default_storage = PVC_MIN_STORAGE.to_string();
        lr.pvc_min_storage = PVC_MIN_STORAGE.to_string();
        lr.pvc_max_storage = format!("{pvc_gib}Gi");
        let source = if let Some((cpu, mem)) = self.largest_limit {
            lr.largest_cpu_milli = Some(cpu);
            lr.largest_memory_bytes = Some(mem);
            Some(LargestLimitSource::Live)
        } else {
            None
        };
        self.base_inputs(lr, false, source)
    }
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
            let value = n.trim().parse::<f64>().ok()?;
            if !value.is_finite() || value < 0.0 {
                return None;
            }
            let bytes = (value * *scale as f64).round();
            return (bytes.is_finite() && bytes < u64::MAX as f64).then_some(bytes as u64);
        }
    }
    t.parse::<u64>().ok()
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
    let Some(spec) = doc.get("spec") else {
        return 0;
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
        None => parse_percent_or_int(&Value::String("25%".into()), replicas),
    }
}

fn pod_slots(docs: &[Value], nodes: usize) -> usize {
    let mut slots = 0usize;
    for doc in docs {
        let kind = doc.get("kind").and_then(Value::as_str).unwrap_or("");
        if !matches!(
            kind,
            "Deployment" | "StatefulSet" | "DaemonSet" | "Job" | "CronJob"
        ) {
            continue;
        }
        let spec = doc.get("spec").unwrap_or(&Value::Null);
        let (replicas, pod_spec) = match kind {
            "Deployment" | "StatefulSet" => (
                spec.get("replicas")
                    .and_then(Value::as_u64)
                    .map(|r| r as usize)
                    .unwrap_or(1),
                spec.get("template").and_then(|t| t.get("spec")),
            ),
            "DaemonSet" => (nodes, spec.get("template").and_then(|t| t.get("spec"))),
            "Job" => (
                spec.get("parallelism")
                    .and_then(Value::as_u64)
                    .map(|r| r as usize)
                    .unwrap_or(1),
                spec.get("template").and_then(|t| t.get("spec")),
            ),
            "CronJob" => {
                let job_spec = spec
                    .get("jobTemplate")
                    .and_then(|j| j.get("spec"))
                    .unwrap_or(&Value::Null);
                (
                    job_spec
                        .get("parallelism")
                        .and_then(Value::as_u64)
                        .map(|r| r as usize)
                        .unwrap_or(1),
                    job_spec.get("template").and_then(|t| t.get("spec")),
                )
            }
            _ => continue,
        };
        let Some(pod) = pod_spec else { continue };
        let containers = pod
            .get("containers")
            .and_then(Value::as_array)
            .map(|v| v.len())
            .unwrap_or(0);
        let inits = pod
            .get("initContainers")
            .and_then(Value::as_array)
            .map(|v| v.len())
            .unwrap_or(0);
        let per_pod = containers.max(inits).max(1);
        slots = slots.saturating_add(
            replicas
                .saturating_add(surge_extra(doc, replicas))
                .saturating_mul(per_pod),
        );
    }
    slots
}

fn largest_pvc_bytes(docs: &[Value]) -> u64 {
    let mut largest = 0u64;
    let mut consider = |raw: Option<&str>| {
        if let Some(bytes) = raw.and_then(parse_memory_bytes) {
            largest = largest.max(bytes);
        }
    };
    for doc in docs {
        match doc.get("kind").and_then(Value::as_str) {
            Some("PersistentVolumeClaim") => {
                consider(
                    doc.pointer("/spec/resources/requests/storage")
                        .and_then(Value::as_str),
                );
            }
            Some("StatefulSet") => {
                for tpl in doc
                    .pointer("/spec/volumeClaimTemplates")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    consider(
                        tpl.pointer("/spec/resources/requests/storage")
                            .and_then(Value::as_str),
                    );
                }
            }
            _ => {}
        }
    }
    largest
}

/// Convenience alias for callers that expect an `Inputs` constructor.
pub fn delivery_inputs(readings: &DeliveryReadings) -> Result<Inputs, RenderError> {
    // Default entry point when the caller has not rendered the raw pass yet is
    // not enough for the governed layer; expose raw here and require
    // `governed_inputs` with the raw documents.
    readings.raw_inputs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surge_parsing_rejects_non_finite_and_saturates_huge_percentages() {
        assert_eq!(parse_percent_or_int(&Value::String("25%".into()), 4), 1);
        assert_eq!(parse_percent_or_int(&Value::String("NaN%".into()), 4), 0);
        assert_eq!(parse_percent_or_int(&Value::String("-5%".into()), 4), 0);
        assert_eq!(
            parse_percent_or_int(&Value::String("1e300%".into()), 4),
            usize::MAX
        );
        assert_eq!(
            parse_percent_or_int(&Value::from(u64::MAX), 4),
            usize::try_from(u64::MAX).unwrap_or(0)
        );
        let slots = pod_slots(
            &[serde_json::json!({
                "kind": "Deployment",
                "spec": {
                    "replicas": 2,
                    "strategy": {"type": "RollingUpdate", "rollingUpdate": {"maxSurge": "1e300%"}},
                    "template": {"spec": {"containers": [{}]}}
                }
            })],
            1,
        );
        assert_eq!(slots, usize::MAX);
    }

    fn readings() -> DeliveryReadings {
        DeliveryReadings {
            namespace: "cogneva".into(),
            profile: Profile::Single,
            image: "registry.example.invalid/cogneva:main-abc".into(),
            ready_servers: 1,
            total_nodes: 1,
            cluster_disk_capacity_bytes: 100 * GIB,
            cluster_disk_max_bytes: 100 * GIB,
            cluster_allocatable_cpu_milli: 4000,
            cluster_allocatable_memory_bytes: 8 * GIB,
            backup_rpo_seconds: 0,
            config: super::super::fixture_config(),
            workload_resources: None,
            largest_limit: None,
            gateway_max_replicas: 1,
            security_gateway_max_replicas: 1,
        }
    }

    #[test]
    fn the_raw_pass_uses_the_canonical_declarations_and_skips_the_admission_layer() {
        let inputs = readings().raw_inputs().unwrap();
        assert!(inputs.raw);
        assert_eq!(inputs.workload_resources.len(), 5);
        let docs = super::super::render(&inputs).unwrap();
        assert!(docs
            .iter()
            .all(|d| d.get("kind").and_then(Value::as_str) != Some("LimitRange")));
    }

    #[test]
    fn the_governed_pass_derives_the_default_layer_from_measured_capacity() {
        let r = readings();
        let raw = super::super::render(&r.raw_inputs().unwrap()).unwrap();
        let governed = r.governed_inputs(&raw).unwrap();
        assert!(!governed.raw);
        let slots = pod_slots(&raw, r.total_nodes);
        assert!(slots > 0, "rendered set must have slots");
        assert_eq!(
            governed.limit_range.default_cpu,
            format!(
                "{}m",
                (r.cluster_allocatable_cpu_milli / slots as u64).max(1)
            )
        );
        assert_eq!(
            governed.limit_range.default_memory,
            format!(
                "{}Mi",
                (r.cluster_allocatable_memory_bytes / slots as u64 / MIB).max(1)
            )
        );
        assert_eq!(governed.limit_range.pvc_max_storage, "100Gi");
        assert_eq!(
            governed.limit_range.largest_source,
            LargestLimitSource::Unmeasured
        );
    }

    #[test]
    fn changing_the_capacity_reading_moves_the_derived_default_layer() {
        let mut r = readings();
        let raw = super::super::render(&r.raw_inputs().unwrap()).unwrap();
        let a = r.governed_inputs(&raw).unwrap().limit_range.default_cpu;
        r.cluster_allocatable_cpu_milli *= 2;
        let b = r.governed_inputs(&raw).unwrap().limit_range.default_cpu;
        assert_ne!(
            a, b,
            "capacity is an input: changing it must move the bound"
        );
    }

    #[test]
    fn an_absent_capacity_reading_is_refused_not_guessed() {
        let mut r = readings();
        r.cluster_allocatable_cpu_milli = 0;
        let raw = super::super::render(&r.raw_inputs().unwrap()).unwrap();
        let err = r.governed_inputs(&raw).unwrap_err().to_string();
        assert!(err.contains("capacity law"), "{err}");
    }

    #[test]
    fn all_profiles_render_end_to_end_from_the_repo_assets() {
        let cogneva_json = include_str!("../../../../config/cogneva.json").to_string();
        let mut prompts = BTreeMap::new();
        prompts.insert(
            "default.yaml".into(),
            include_str!("../../../../prompts/default.yaml").to_string(),
        );
        prompts.insert(
            "system_prompts.yaml".into(),
            include_str!("../../../../prompts/system_prompts.yaml").to_string(),
        );
        let db_bootstrap = serde_json::json!({
            "db-role-bootstrap.sh": crate::render::db_role_bootstrap::SCRIPT
        })
        .to_string();
        let registry_sites = crate::render::asset_defaults::registry_sites_json().to_string();
        for (profile, name, evolution_config) in [
            (
                Profile::Single,
                "single",
                crate::render::asset_defaults::evolution_config_json("single")
                    .expect("single evolution config"),
            ),
            (
                Profile::Multi,
                "multi",
                crate::render::asset_defaults::evolution_config_json("multi")
                    .expect("multi evolution config"),
            ),
            (
                Profile::Standard,
                "standard",
                crate::render::asset_defaults::evolution_config_json("standard")
                    .expect("standard evolution config"),
            ),
        ] {
            let r = DeliveryReadings {
                namespace: "cogneva".into(),
                profile,
                image: "registry.example.invalid/cogneva:main-abc".into(),
                ready_servers: if profile == Profile::Multi { 3 } else { 1 },
                total_nodes: if profile == Profile::Multi { 6 } else { 1 },
                cluster_disk_capacity_bytes: 500 * GIB,
                cluster_disk_max_bytes: 100 * GIB,
                cluster_allocatable_cpu_milli: 24_000,
                cluster_allocatable_memory_bytes: 48 * GIB,
                backup_rpo_seconds: 0,
                config: ConfigInputs {
                    cogneva_json: cogneva_json.clone(),
                    prompts: prompts.clone(),
                    evolution_config: evolution_config.to_string(),
                    db_role_bootstrap: db_bootstrap.clone(),
                    registry_sites: registry_sites.clone(),
                },
                workload_resources: None,
                largest_limit: None,
                gateway_max_replicas: 2,
                security_gateway_max_replicas: 1,
            };
            let raw = super::super::render(&r.raw_inputs().unwrap()).unwrap();
            let governed = r.governed_inputs(&raw).unwrap();
            let docs = super::super::render(&governed).unwrap();
            if profile == Profile::Standard {
                assert!(
                    !docs.iter().any(|d| d["kind"] == "LimitRange"),
                    "{name}: standard profile must not carry the admission layer"
                );
            } else {
                assert!(
                    docs.iter().any(|d| d["kind"] == "LimitRange"),
                    "{name}: no LimitRange emitted"
                );
                assert!(
                    docs.iter().any(|d| d["kind"] == "ResourceQuota"),
                    "{name}: no ResourceQuota emitted"
                );
            }
            if profile == Profile::Multi {
                assert!(
                    docs.iter()
                        .any(|d| d["metadata"]["name"] == "cogneva-registry-sites"),
                    "multi: missing registry-sites ConfigMap"
                );
            }
            let yaml = super::super::render_yaml(&governed).unwrap();
            assert!(
                yaml.len() > 1000,
                "{name}: rendered yaml is suspiciously small"
            );
        }
    }

    #[test]
    fn a_live_largest_limit_reading_is_marked_live() {
        let mut r = readings();
        r.largest_limit = Some((6000, 20 * GIB));
        let raw = super::super::render(&r.raw_inputs().unwrap()).unwrap();
        let g = r.governed_inputs(&raw).unwrap();
        assert_eq!(g.limit_range.largest_source, LargestLimitSource::Live);
        assert_eq!(g.limit_range.largest_cpu_milli, Some(6000));
    }
}
