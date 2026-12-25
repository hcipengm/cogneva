//! Typed Kubernetes object construction: the platform renders its own topology.
//!
//! The chart is not a delivery carrier. Every object a delivery applies is
//! built here from the **minimal input closed set**:
//!
//! - readings: [`Inputs::ready_servers`] (Ready nodes labelled
//!   `cogneva.site=server`), [`Inputs::image`] (the revision tag the registry
//!   serves), [`Inputs::topology`] (node/disk/RPO readings);
//! - the delivery form [`Inputs::namespace`] / [`Inputs::secrets_create`];
//! - named fixed conventions below ([`HA_TARGET`], the pinned upstream images,
//!   the site label and its server value).
//!
//! A value that is none of those does not belong in this file: no override
//! file, no bare literal standing in for a reading. The proof tests below are
//! the contract — change a reading, and the object field changes with it.
//!
//! Ported so far: the stateful pair whose shape A44 fixes (NATS/Qdrant as
//! StatefulSets with `volumeClaimTemplates` on the cluster's default
//! local-path StorageClass, replicas `min(HA_TARGET, ready_servers)`), the
//! request face's autoscaler, the writer registry, and the three per-node
//! readers. The remaining workloads move here workload by workload; the chart
//! files are read-only until their port lands and are deleted as it completes.

pub mod asset_defaults;
pub mod db_role_bootstrap;
pub mod observability;

use serde_json::{json, Value};

use cog_core::contract::observability::METRICS_PATH;
use cog_core::paths::APP_DIR;
use cog_core::topology::{
    CLUSTER_DOMAIN, COMPONENT_REGISTRY, LABEL_COMPONENT, LABEL_NAME, REGISTRY, REGISTRY_ROLE_LABEL,
    WORKLOAD_NAME,
};

/// A label map built from the declared keys. The keys are spelled in
/// `cog_core::topology`; a selector that respells them matches nothing and reads
/// as "the workload is not there".
pub(crate) fn labels(name: &str, component: &str) -> Value {
    let mut m = serde_json::Map::new();
    m.insert(LABEL_NAME.to_string(), json!(name));
    m.insert(LABEL_COMPONENT.to_string(), json!(component));
    Value::Object(m)
}

pub(crate) fn labels_with_managed_by(_name: &str, component: &str) -> Value {
    configmaps::helm_labels(component)
}

/// The declared CPU request seed shared by the auxiliary/helper workloads
/// whose resources the admission default and the workload-resources loop own.
// cap: fixed — the chart's declared seed request, not a tuned dial; the loop raises it from measurements.
pub(crate) const AUX_CPU_REQUEST_SEED: &str = "10m";
// cap: fixed — the matching CPU limit seed for the same tiny helper shape; declared so the
// namespace LimitRange's dynamic default does not charge a multi-core limit per helper Pod.
pub(crate) const AUX_CPU_LIMIT_SEED: &str = "100m";
// cap: fixed — memory half of the same helper request seed.
pub(crate) const AUX_MEMORY_REQUEST_SEED: &str = "16Mi";
// cap: fixed — memory half of the same helper limit seed.
pub(crate) const AUX_MEMORY_LIMIT_SEED: &str = "128Mi";

use std::collections::BTreeMap;
use std::fmt;

pub mod agents;
pub mod app;
pub mod batch;
pub mod configmaps;
pub mod crawl4ai;
pub mod defaults;
pub mod evolution;
pub mod export;
pub mod ingress;
pub mod limitrange;
pub mod meilisearch;
pub mod network_policies;
pub mod node_access;
pub mod patroni;
pub mod profile_shapes;
pub mod pvcs;
pub mod quota;
pub mod rbac;
pub mod redis;
pub mod registry_backup;
pub mod sandbox;
mod workload_shapes;
pub use configmaps::ConfigInputs;
pub mod seaweedfs;
pub mod security_gateway;
pub mod services;
pub mod stateful;
pub mod support;
pub mod web_search;
pub mod webhook;

/// The HA ceiling for stateful members. A fixed bound, not an autoscaler: a
/// replica change on a quorum store is a topology change (join a member, move
/// data), triggered by a node change, never by a per-minute target.
// cap: fixed — the HA ceiling; replicas are min(3, ready servers), a topology change not a dial.
pub const HA_TARGET: usize = 3;

/// Node label written when a node joins; the placement reading asks for its
/// `server` value.
/// Environment key carrying base64 render inputs into backup Jobs.
pub(crate) const RENDER_INPUTS_JSON_ENV: &str = "COGNEVA_RENDER_INPUTS_JSON";
pub const PLACEMENT_LABEL: &str = "cogneva.site";
/// Node label naming one concrete site (for example the worker site or a named
/// remote site). The class label above matches every worker node; stateful
/// local-disk jobs use this one so their hostPath and volume stay on the
/// designated worker site instead of any elastic worker node.
pub const PER_SITE_KEY: &str = "cogneva.io/site";
pub const SITE_SERVER: &str = "server";
pub const SITE_WORKER: &str = "worker";
/// Path of the base configuration file inside the container, built from the
/// declarations in `cog_core::paths` instead of retyping the directory.
pub(crate) fn config_file_path() -> String {
    std::path::Path::new(cog_core::paths::CONFIG_DIR)
        .join(cog_core::paths::CONFIG_FILE_NAME)
        .to_string_lossy()
        .into_owned()
}

/// Path of the evolution bare repo hostPath under the declared data root.
/// The worker site's refreshed bare mirror of the release repository. The
/// evolution standby rebuilds its workspace from this mirror instead of
/// depending on the failed server node's git-remote volume.
pub(crate) fn git_mirror_host_path() -> String {
    std::path::Path::new(cog_core::paths::DATA_DIR)
        .join("git-mirror")
        .to_string_lossy()
        .into_owned()
}

/// Pinned upstream images. Named fixed conventions: the platform chooses the
/// image, the cluster never does; a version bump is a code change with a test.
const NATS_IMAGE: &str = "nats:2.10-alpine";

/// The NATS protocol's ports. Named fixed conventions, not settings: the
/// client port is where every application client connects, the cluster port is
/// the route's own, and the monitor port serves the health endpoint the probes
/// below read. Changing one is a protocol change, not a deployment choice.
// cap: fixed — the NATS client protocol port.
const NATS_CLIENT_PORT: u16 = 4222;
// cap: fixed — the NATS cluster protocol port.
const NATS_CLUSTER_PORT: u16 = 6222;
// cap: fixed — the NATS monitoring protocol port.
const NATS_MONITOR_PORT: u16 = 8222;
const QDRANT_IMAGE: &str = "qdrant/qdrant:v1.13.4";
const POSTGRES_IMAGE: &str = "postgres:16-alpine";
const POSTGRES_EXPORTER_IMAGE: &str = "prometheuscommunity/postgres-exporter:v0.15.0";

/// The database protocol's port and the metrics sidecar's port. Addresses the
/// application, the Service and the scraper all name, so they are one value.
// cap: fixed — the database service port.
const POSTGRES_PORT: u16 = 5432;
// cap: fixed — the exporter sidecar port the scraper names.
const POSTGRES_EXPORTER_PORT: u16 = 9187;

/// The database is a singleton: its topology is one member with its own claim,
/// not a quorum that follows the ready-server reading.
// cap: fixed — a single-server database; no quorum follows the ready-server reading.
const POSTGRES_REPLICAS: usize = 1;
const POSTGRES_STORAGE: &str = "10Gi";
const POSTGRES_USER: &str = "cog_user";
const POSTGRES_DB: &str = "cogneva";

/// Credentials are referenced, never carried. The installer owns the Secret;
/// the renderer only names the object and the key.
const SECRET_NAME: &str = cog_core::topology::SECRET_INTERNAL;
const POSTGRES_PASSWORD_KEY: &str = "pg-password";

/// The cluster's time reference. Logs, filenames and the server's own
/// `timezone` all read this value; the chart carried it as `global.timezone`.
use self::defaults::CLUSTER_TIMEZONE;

/// The server's connection ceiling. The storage layer divides it into each
/// pool's quota, so it is the denominator of an allocation, not a per-pod dial.
// cap: fixed — the ceiling the projector derives from the pool reading; this is that number, not a dial.
// cap: fixed — the chart's session budget for this pool shape; the projector derives it, the renderer reads it here.
const POSTGRES_SESSION_BUDGET: u32 = 213;

/// The volume a stateful member asks for. Directory-backed claims do not
/// enforce `storage`; the declaration is the seed the capacity loop grows
/// from, so it stays a named constant rather than a per-environment value.
const STATEFUL_VOLUME: &str = "10Gi";

/// The request face's CPU utilisation target. A named fixed: it is the
/// threshold the HPA's decision is defined over, not a per-environment
/// setting.
// cap: fixed — the HPA utilisation target this deployment is sized around; a deployment policy, not a measurement.
const CPU_UTILISATION_TARGET: u32 = 70;

/// The store image is a foreign one: the registry itself, not this platform's
/// binary. Pinned as a named fixed like the other upstream images.
const WRITER_REGISTRY_IMAGE: &str = "registry:2";
/// Every node's `registries.yaml` points at this host port; it is part of the
/// registry scheme (A40), not a per-site choice.
// cap: fixed — the writer registry NodePort every node's registries.yaml names (A40).
const WRITER_REGISTRY_NODE_PORT: u16 = 30500;
const REGISTRY_ROOT: &str = cog_core::paths::REGISTRY_ROOT;
// cap: fixed — the registry:2 image's own config path; the GC subcommand reads it.
const REGISTRY_CONFIG_PATH: &str = "/etc/docker/registry/config.yml";
// cap: fixed — the registry startup budget, five seconds per attempt.
const REGISTRY_STARTUP_PERIOD_SECS: u32 = 5;
// cap: fixed — the registry startup attempt budget.
const REGISTRY_STARTUP_ATTEMPTS: u32 = 60;
// cap: fixed — one registry startup probe answer window.
const REGISTRY_STARTUP_ANSWER_SECS: u32 = 5;
// cap: fixed — the registry liveness probe period.
const REGISTRY_LIVENESS_PERIOD_SECS: u32 = 20;
// cap: fixed — the registry liveness probe answer window.
const REGISTRY_LIVENESS_ANSWER_SECS: u32 = 10;
// cap: fixed — liveness misses before the registry restarts.
const REGISTRY_LIVENESS_MISSES: u32 = 6;
// cap: fixed — the registry readiness probe period.
const REGISTRY_READINESS_PERIOD_SECS: u32 = 10;
// cap: fixed — the registry readiness probe answer window.
const REGISTRY_READINESS_ANSWER_SECS: u32 = 10;
// cap: fixed — readiness misses before taking the registry out of endpoints.
const REGISTRY_READINESS_MISSES: u32 = 6;
// cap: fixed — the writer registry claim's declared starting size in the chart convention.
const REGISTRY_STORAGE: &str = "12Gi";

/// Deliberately small profile enum: the shape differences are exactly these
/// three, and which one applies is a reading of the environment
/// (node set + distribution), never a value in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Profile {
    Single,
    Multi,
    Standard,
}

impl Profile {
    /// Every deployment profile, in delivery order.
    pub const ALL: [Profile; 3] = [Profile::Single, Profile::Multi, Profile::Standard];

    /// The directory name a profile's rendered tree carries.
    pub fn dir_name(self) -> &'static str {
        match self {
            Profile::Single => "k3s-single",
            Profile::Multi => "k3s-multi",
            Profile::Standard => "k8s-standard",
        }
    }

    /// Whether this profile installs the admission layer (LimitRange/ResourceQuota).
    pub fn resources_governed(self) -> bool {
        !matches!(self, Profile::Standard)
    }
}

/// A value the renderer refuses to turn into an object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderError {
    /// A multi-site delivery has no ready-server reading. Rendering one member
    /// would shrink a quorum store on a failed measurement, so the delivery
    /// holds instead.
    UnmeasuredServers,
    /// The typed backend shape rejected an input (a service without a port,
    /// a missing headless service, and so on).
    Stateful(String),
    /// The export face could not serialise the object set.
    Export(String),
    /// The config/content face rejected a missing or malformed input.
    Config(String),
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnmeasuredServers => {
                write!(f, "multi-site delivery has no measured ready servers")
            }
            Self::Stateful(reason) => write!(f, "stateful shape rejected: {reason}"),
            Self::Export(reason) => write!(f, "export rejected: {reason}"),
            Self::Config(reason) => write!(f, "config rejected: {reason}"),
        }
    }
}

impl std::error::Error for RenderError {}

/// Where the largest-limit reading came from: a published reading, a live
/// cluster read, or "not measured" (no numeric annotation is written then).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum LargestLimitSource {
    Published,
    Live,
    #[default]
    Unmeasured,
}

impl LargestLimitSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Published => "published",
            Self::Live => "live",
            Self::Unmeasured => "unmeasured",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "published" => Some(Self::Published),
            "live" => Some(Self::Live),
            "unmeasured" | "" => Some(Self::Unmeasured),
            _ => None,
        }
    }
}

/// The LimitRange inputs: the equal-share default layer (a capacity-law
/// reading), the min layer (a convention value the operator states), and the
/// largest-limit reading the ceiling must admit.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct LimitRangeInputs {
    pub default_cpu: String,
    pub default_memory: String,
    pub request_cpu: String,
    pub request_memory: String,
    pub min_cpu: String,
    pub min_memory: String,
    pub pvc_default_storage: String,
    pub pvc_max_storage: String,
    pub pvc_min_storage: String,
    pub largest_cpu_milli: Option<u64>,
    pub largest_memory_bytes: Option<u64>,
    pub largest_source: LargestLimitSource,
}

/// One workload's live declaration reading: the requests/limits the renderer
/// writes into its container (same source as the LimitRange reading).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ContainerResources {
    pub requests_cpu: String,
    pub requests_memory: String,
    pub limits_cpu: String,
    pub limits_memory: String,
}

/// Topology and disk readings the delivery takes from the cluster (not from the
/// rendered set): total nodes for per-node DaemonSets, and the cluster's
/// allocatable disk for the storage quota.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct TopologyReadings {
    pub total_nodes: usize,
    pub cluster_disk_capacity_bytes: u64,
    /// Measured recovery-point objective in seconds. Zero means no reading was
    /// supplied, in which case the renderer keeps the declared backup schedule.
    pub backup_rpo_seconds: u64,
}

/// The closed set the renderer may read.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Inputs {
    pub namespace: String,
    pub profile: Profile,
    /// Ready nodes labelled `cogneva.site=server`, measured by the caller.
    pub ready_servers: usize,
    /// The revision tag the registry serves for this delivery.
    pub image: String,
    /// Whether the Secrets are created by the delivery (helm path) or by the
    /// installer (apply path).
    pub secrets_create: bool,
    /// The request face's replica ceiling, derived by the caller from the
    /// capacity reading (demand measured against the site's allocatable
    /// capacity). A reading, never a chosen number.
    pub gateway_max_replicas: u32,
    /// The security gateway's ceiling, from the same capacity reading.
    pub security_gateway_max_replicas: u32,
    /// The admission layer this delivery emits (A45: the renderer owns it).
    pub limit_range: LimitRangeInputs,
    /// Per-workload live declaration readings; the renderer writes these into
    /// the containers (no frozen resources in the embedded shapes).
    pub workload_resources: std::collections::BTreeMap<String, ContainerResources>,
    /// Cluster readings: node count and allocatable disk.
    pub topology: TopologyReadings,
    /// Content assets supplied by the delivery caller (ConfigMaps).
    pub config: ConfigInputs,
    /// Raw mode: skip the admission layer (LimitRange and its derived quota) so
    /// the projection pass can read workload declarations before the readings
    /// that the final pass needs are known.
    pub raw: bool,
}

/// Stateful members: one per ready server up to the HA target. A single-node
/// profile is one member regardless of the reading; a multi-site cluster with
/// one server is one member until a second server is Ready. A multi-site
/// cluster with no reading is refused: zero is what a failed measurement looks
/// like, and turning it into one would shrink a quorum store.
pub fn stateful_replicas(inputs: &Inputs) -> Result<usize, RenderError> {
    match inputs.profile {
        Profile::Single | Profile::Standard => Ok(1),
        Profile::Multi if inputs.ready_servers == 0 => Err(RenderError::UnmeasuredServers),
        Profile::Multi => Ok(inputs.ready_servers.min(HA_TARGET)),
    }
}

/// The member host name a StatefulSet gives pod `i` of `set` under `service`.
fn member_host(set: &str, service: &str, namespace: &str, i: usize) -> String {
    format!("{set}-{i}.{service}.{namespace}.{CLUSTER_DOMAIN}")
}

const NATS_RESOURCES: &str = r#"
requests: { cpu: 10m, memory: 16Mi }
limits: { cpu: 500m, memory: 1Gi }
"#;

const QDRANT_RESOURCES: &str = r#"
requests: { cpu: 10m, memory: 128Mi }
limits: { cpu: "2", memory: 4Gi }
"#;

const POSTGRES_RESOURCES: &str = r#"
requests: { cpu: 500m, memory: 512Mi }
limits: { cpu: 2000m, memory: 2Gi }
"#;

fn resources(yaml: &str) -> serde_yaml::Value {
    serde_yaml::from_str(yaml).expect("fixed resource convention")
}

fn env(name: &str, value: &str) -> stateful::EnvVar {
    stateful::EnvVar {
        name: name.into(),
        value: value.into(),
        field_path: None,
        secret_key_ref: None,
    }
}

fn field_env(name: &str) -> stateful::EnvVar {
    stateful::EnvVar {
        name: name.into(),
        value: String::new(),
        field_path: Some("metadata.name".into()),
        secret_key_ref: None,
    }
}

fn secret_env(name: &str, secret: &str, key: &str) -> stateful::EnvVar {
    stateful::EnvVar {
        name: name.into(),
        value: String::new(),
        field_path: None,
        secret_key_ref: Some(stateful::SecretKeyRef {
            name: secret.into(),
            key: key.into(),
        }),
    }
}

fn nats_backend(inputs: &Inputs, replicas: usize) -> stateful::BackendSpec {
    let set = "nats-cluster";
    let service = "nats-headless";
    let routes: Vec<String> = (0..replicas)
        .map(|i| {
            format!(
                "nats://{}:{NATS_CLUSTER_PORT}",
                member_host(set, service, &inputs.namespace, i)
            )
        })
        .collect();
    let command = format!(
        "exec nats-server --jetstream --store_dir=/data --http_port={NATS_MONITOR_PORT} \
         --server_name=$POD_NAME --cluster_name=cogneva \
         --cluster=nats://0.0.0.0:{NATS_CLUSTER_PORT} --routes={}",
        routes.join(",")
    );
    stateful::BackendSpec {
        name: set.into(),
        app_name: "nats".into(),
        service_name: service.into(),
        component: "event-bus".into(),
        legacy_app_selector: None,
        image: NATS_IMAGE.into(),
        command: vec!["sh".into(), "-c".into(), command],
        args: Vec::new(),
        env: vec![field_env("POD_NAME")],
        ports: vec![
            stateful::Port {
                name: "client".into(),
                port: NATS_CLIENT_PORT,
            },
            stateful::Port {
                name: "cluster".into(),
                port: NATS_CLUSTER_PORT,
            },
            stateful::Port {
                name: "monitor".into(),
                port: NATS_MONITOR_PORT,
            },
        ],
        mount_path: "/data".into(),
        storage: STATEFUL_VOLUME.into(),
        storage_class: Some(support::LOCAL_RETAIN_CLASS.into()),
        resources: resources(NATS_RESOURCES),
        probes: stateful::ProbeSet::stateful_http("/healthz", "monitor"),
        pod_management_policy: "Parallel".into(),
        anti_affinity: true,
        replicas: None,
        sidecars: Vec::new(),
        init_containers: Vec::new(),
        extra_mounts: Vec::new(),
        empty_dir_volumes: Vec::new(),
        services: vec![
            stateful::BackendService {
                name: service.into(),
                headless: true,
                publish_not_ready_addresses: true,
                port_names: vec!["client".into(), "cluster".into(), "monitor".into()],
            },
            stateful::BackendService {
                name: "nats-service".into(),
                headless: false,
                publish_not_ready_addresses: false,
                port_names: vec!["client".into(), "monitor".into()],
            },
        ],
    }
}

fn qdrant_backend(inputs: &Inputs, replicas: usize) -> stateful::BackendSpec {
    let set = "qdrant-cluster";
    let service = "qdrant-headless";
    let command = if replicas <= 1 {
        format!(
            "exec /qdrant/qdrant --uri \"http://$POD_NAME.{service}.{}.{CLUSTER_DOMAIN}:6335\"",
            inputs.namespace
        )
    } else {
        let bootstrap = member_host(set, service, &inputs.namespace, 0);
        format!(
            "if [ \"$POD_NAME\" = \"{set}-0\" ]; then \
             exec /qdrant/qdrant --uri \"http://$POD_NAME.{service}.{}.{CLUSTER_DOMAIN}:6335\"; \
             else exec /qdrant/qdrant --uri \"http://$POD_NAME.{service}.{}.{CLUSTER_DOMAIN}:6335\" \
             --bootstrap http://{bootstrap}:6335; fi",
            inputs.namespace, inputs.namespace
        )
    };
    stateful::BackendSpec {
        name: set.into(),
        app_name: "qdrant".into(),
        service_name: service.into(),
        component: "vector-db".into(),
        legacy_app_selector: None,
        image: QDRANT_IMAGE.into(),
        command: vec!["sh".into(), "-c".into(), command],
        args: Vec::new(),
        env: vec![
            field_env("POD_NAME"),
            env("QDRANT__CLUSTER__ENABLED", "true"),
            env("QDRANT__CLUSTER__P2P__PORT", "6335"),
        ],
        ports: vec![
            stateful::Port {
                name: "http".into(),
                port: 6333,
            },
            stateful::Port {
                name: "grpc".into(),
                port: 6334,
            },
            stateful::Port {
                name: "p2p".into(),
                port: 6335,
            },
        ],
        mount_path: "/qdrant/storage".into(),
        storage: STATEFUL_VOLUME.into(),
        storage_class: Some(patroni::STORAGE_CLASS.into()),
        resources: resources(QDRANT_RESOURCES),
        probes: stateful::ProbeSet::stateful_http("/", "http"),
        pod_management_policy: "Parallel".into(),
        anti_affinity: true,
        replicas: None,
        sidecars: Vec::new(),
        init_containers: Vec::new(),
        extra_mounts: Vec::new(),
        empty_dir_volumes: Vec::new(),
        services: vec![
            stateful::BackendService {
                name: service.into(),
                headless: true,
                publish_not_ready_addresses: true,
                port_names: vec!["http".into(), "grpc".into(), "p2p".into()],
            },
            stateful::BackendService {
                name: "qdrant".into(),
                headless: false,
                publish_not_ready_addresses: false,
                port_names: vec!["http".into(), "grpc".into()],
            },
        ],
    }
}

/// The database: one member with its own claim, the server sidecar that reads
/// the same credentials the main container already has, and the headless
/// Service that keeps the name resolvable while the database starts.
fn postgres_backend() -> stateful::BackendSpec {
    stateful::BackendSpec {
        name: "postgres".into(),
        app_name: "postgres".into(),
        service_name: "postgres".into(),
        component: "database".into(),
        legacy_app_selector: None,
        image: POSTGRES_IMAGE.into(),
        command: Vec::new(),
        args: vec![
            "-c".into(),
            format!("timezone={CLUSTER_TIMEZONE}"),
            "-c".into(),
            format!("log_timezone={CLUSTER_TIMEZONE}"),
            "-c".into(),
            format!("max_connections={POSTGRES_SESSION_BUDGET}"),
        ],
        env: vec![
            env("POSTGRES_USER", POSTGRES_USER),
            secret_env("POSTGRES_PASSWORD", SECRET_NAME, POSTGRES_PASSWORD_KEY),
            env("POSTGRES_DB", POSTGRES_DB),
            env("TZ", CLUSTER_TIMEZONE),
        ],
        ports: vec![stateful::Port {
            name: "postgres".into(),
            port: POSTGRES_PORT,
        }],
        mount_path: "/var/lib/postgresql/data".into(),
        storage: POSTGRES_STORAGE.into(),
        storage_class: None,
        resources: resources(POSTGRES_RESOURCES),
        probes: stateful::ProbeSet::stateful_exec(vec![
            "pg_isready".into(),
            "-U".into(),
            POSTGRES_USER.into(),
            "-d".into(),
            POSTGRES_DB.into(),
        ]),
        pod_management_policy: String::new(),
        anti_affinity: false,
        replicas: Some(POSTGRES_REPLICAS),
        init_containers: Vec::new(),
        extra_mounts: Vec::new(),
        empty_dir_volumes: Vec::new(),
        sidecars: vec![stateful::SidecarSpec {
            name: "postgres-exporter".into(),
            image: POSTGRES_EXPORTER_IMAGE.into(),
            image_pull_policy: "IfNotPresent",
            command: Vec::new(),
            args: Vec::new(),
            env: vec![
                env(
                    "DATA_SOURCE_URI",
                    &format!("127.0.0.1:{POSTGRES_PORT}/{POSTGRES_DB}?sslmode=disable"),
                ),
                env("DATA_SOURCE_USER", POSTGRES_USER),
                secret_env("DATA_SOURCE_PASS", SECRET_NAME, POSTGRES_PASSWORD_KEY),
                env("PG_EXPORTER_AUTO_DISCOVER_DATABASES", "false"),
                env("PG_EXPORTER_DISABLE_SETTINGS_METRICS", "false"),
                env("PG_EXPORTER_INCLUDE_DATABASES", POSTGRES_DB),
            ],
            ports: vec![stateful::Port {
                name: "pg-metrics".into(),
                port: POSTGRES_EXPORTER_PORT,
            }],
            resources: serde_yaml::Value::Null,
            startup_probe: None,
            liveness_probe: Some(stateful::ProbeSet::http_with(
                METRICS_PATH,
                "pg-metrics",
                0,
                20,
                10,
                6,
            )),
            readiness_probe: Some(stateful::ProbeSet::http_with(
                METRICS_PATH,
                "pg-metrics",
                0,
                10,
                10,
                6,
            )),
            mounts: Vec::new(),
        }],
        services: vec![stateful::BackendService {
            name: "postgres".into(),
            headless: true,
            publish_not_ready_addresses: true,
            port_names: vec!["postgres".into()],
        }],
    }
}

fn stateful_input(inputs: &Inputs, replicas: usize) -> stateful::StatefulRenderInput {
    let mut backends = vec![
        nats_backend(inputs, replicas),
        qdrant_backend(inputs, replicas),
    ];
    // The multi-site database is the Patroni pair (`patroni`), not this
    // single-replica shape: two sources of the same object were exactly what
    // the deployer could not reconcile — a StatefulSet whose volume claim
    // template differs is immutable, and a second `postgres` Service would
    // take the name the pair's leader Service publishes under.
    if inputs.profile != Profile::Multi {
        backends.push(postgres_backend());
    }
    backends.push(redis::backend(inputs));
    backends.push(redis::replica_backend(inputs));
    stateful::StatefulRenderInput {
        namespace: inputs.namespace.clone(),
        ready_servers: replicas,
        storage_class: None,
        node_selector: if inputs.profile == Profile::Multi {
            BTreeMap::from([(PLACEMENT_LABEL.into(), SITE_SERVER.into())])
        } else {
            BTreeMap::new()
        },
        backends,
    }
}

/// 把活集群里每工作负载/容器的资源声明写回渲染产物。
///
/// 资源回路是这些声明在运行时的写者；渲染器如果继续写自己的静态种子，每次
/// 交付 apply 都会把回路按实测抬高/收回的值改回种子，随后回路再改一次——
/// 中间至少一次无谓的 Pod 滚动（StatefulSet 上就是数据库主从切换），而备份、
/// 长任务会被这次滚动打断。只覆盖 `workload/container` 键：前端角色仍然由
/// 各自的 set_resources 按 `workload` 键写入，键不存在时保留渲染器声明。
/// `workload/container//startupProbe` 同样带上活阈值；`/dev/shm` 的
/// `sizeLimit` 跟同容器的活内存上限走——回路写回这几个字段时都会改 Pod
/// 模板，apply 再改回静态种子就会在同一版里来回滚两次。
fn preserve_live_container_resources(
    docs: &mut [Value],
    live: &std::collections::BTreeMap<String, ContainerResources>,
) {
    for doc in docs.iter_mut() {
        let kind = doc.get("kind").and_then(Value::as_str).unwrap_or_default();
        let pod_pointer = match kind {
            "CronJob" => cog_core::contract::env_supersede::CRONJOB_POD_TEMPLATE,
            "Deployment" | "StatefulSet" | "DaemonSet" => {
                cog_core::contract::env_supersede::POD_TEMPLATE
            }
            _ => continue,
        };
        let Some(workload) = doc
            .pointer("/metadata/name")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            continue;
        };
        let Some(pod) = doc.pointer_mut(pod_pointer) else {
            continue;
        };
        let mut shm_limits: Vec<(String, String)> = Vec::new();
        for field in ["containers", "initContainers"] {
            let Some(containers) = pod.get_mut(field).and_then(Value::as_array_mut) else {
                continue;
            };
            for container in containers.iter_mut() {
                let Some(container_name) = container.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let container_name = container_name.to_string();
                if let Some(res) = live.get(&format!("{workload}/{container_name}")) {
                    if ![
                        &res.requests_cpu,
                        &res.requests_memory,
                        &res.limits_cpu,
                        &res.limits_memory,
                    ]
                    .iter()
                    .any(|value| value.trim().is_empty())
                    {
                        container["resources"] = json!({
                            "requests": {
                                "cpu": res.requests_cpu.trim(),
                                "memory": res.requests_memory.trim(),
                            },
                            "limits": {
                                "cpu": res.limits_cpu.trim(),
                                "memory": res.limits_memory.trim(),
                            },
                        });
                    }
                }
                if let Some(probe) = live.get(&format!("{workload}/{container_name}//startupProbe"))
                {
                    if let Ok(threshold) = probe.requests_cpu.trim().parse::<u64>() {
                        if let Some(startup) = container.get_mut("startupProbe") {
                            startup["failureThreshold"] = json!(threshold);
                        }
                    }
                }
                if let Some(memory) = container
                    .pointer("/resources/limits/memory")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                {
                    for mount in container
                        .get("volumeMounts")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if mount.get("mountPath").and_then(Value::as_str) == Some("/dev/shm") {
                            if let Some(volume) = mount.get("name").and_then(Value::as_str) {
                                shm_limits.push((volume.to_string(), memory.to_string()));
                            }
                        }
                    }
                }
            }
        }
        if let Some(volumes) = pod.get_mut("volumes").and_then(Value::as_array_mut) {
            for volume in volumes {
                let Some(name) = volume.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let memory_only =
                    volume.pointer("/emptyDir/medium").and_then(Value::as_str) == Some("Memory");
                if !memory_only || volume.pointer("/emptyDir/sizeLimit").is_none() {
                    continue;
                }
                if let Some((_, memory)) = shm_limits.iter().find(|(volume, _)| volume == name) {
                    volume["emptyDir"]["sizeLimit"] = json!(memory);
                }
            }
        }
    }
}

/// Render the ported objects for one delivery.
pub fn render(inputs: &Inputs) -> Result<Vec<Value>, RenderError> {
    let replicas = stateful_replicas(inputs)?;
    let input = stateful_input(inputs, replicas);
    let docs = stateful::render_stateful_backends(&input)
        .map_err(|error| RenderError::Stateful(error.to_string()))?;
    let mut out: Vec<Value> = docs
        .into_iter()
        .map(|doc| {
            serde_json::to_value(doc).map_err(|error| RenderError::Stateful(error.to_string()))
        })
        .collect::<Result<_, _>>()?;
    if let Some(replica) = out
        .iter_mut()
        .find(|doc| doc["kind"] == "StatefulSet" && doc["metadata"]["name"] == "redis-replica")
    {
        replica["spec"]["template"]["spec"]["affinity"] = json!({
            "podAntiAffinity": {"requiredDuringSchedulingIgnoredDuringExecution": [{
                "topologyKey": "kubernetes.io/hostname",
                "labelSelector": {"matchLabels": {(cog_core::topology::LABEL_NAME): "redis"}},
            }]}
        });
    }
    out.extend(redis::sentinel(inputs));
    out.extend(registry_writer(inputs));
    // The standard profile keeps autoscaling off (chart default, not overridden).
    if inputs.profile != Profile::Standard {
        out.push(gateway_hpa(inputs));
        out.push(security_gateway_hpa(inputs));
    }
    out.extend(web_search::render(inputs));
    out.extend(meilisearch::render(inputs));
    out.extend(patroni::render(inputs)?);
    out.extend(ingress::render(inputs));
    out.extend(agents::render(inputs));
    out.extend(agents::services(inputs));
    out.extend(node_access::render(inputs));
    out.extend(crawl4ai::render(inputs));
    out.extend(seaweedfs::render(inputs));
    out.extend(webhook::render(inputs));
    out.extend(rbac::render(inputs));
    out.extend(support::render(inputs));
    out.push(security_gateway::render(inputs)?);
    out.extend(app::render(inputs)?);
    out.push(evolution::render(inputs)?);
    out.extend(evolution::standby_objects(inputs)?);
    out.extend(batch::render(inputs)?);
    out.extend(registry_backup::render(inputs)?);
    out.extend(services::render(inputs));
    out.extend(network_policies::render(inputs));
    out.extend(pvcs::render(inputs));
    preserve_live_container_resources(&mut out, &inputs.workload_resources);
    // The standard profile does not turn resourceGovernance on: no admission layer.
    if !inputs.raw && inputs.profile != Profile::Standard {
        out.push(limitrange::render(inputs, &out)?);
    }
    out.extend(configmaps::render(inputs)?);
    out.extend(sandbox::render(inputs)?);
    if !inputs.raw {
        if let Some(quota) = quota::render(inputs, &out) {
            out.push(quota);
        }
    }
    Ok(out)
}

/// The delivery stream: one multi-document YAML for `kubectl apply -f -`.
///
/// The apply path consumes exactly what [`render`] produced; writing it as a
/// stream instead of a directory keeps "what this delivery applies" in one
/// value, so the two delivery paths cannot diverge by reading different files.
pub fn render_yaml(inputs: &Inputs) -> Result<String, RenderError> {
    let docs = render(inputs)?;
    docs.iter()
        .map(|doc| {
            serde_yaml::to_string(doc).map_err(|error| RenderError::Stateful(error.to_string()))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|docs| docs.join("---\n"))
}

/// The request face's horizontal autoscaler.
///
/// `minReplicas` is the fixed floor of one serving pod (a zero-replica request
/// face has no reading to scale from); the ceiling is a reading and the
/// utilisation target a named fixed. A zero (unmeasured) ceiling still renders
/// the floor: it is an absent measurement, not a zero-pod face.
fn hpa(namespace: &str, name: &str, component: &str, ceiling: u32) -> Value {
    json!({
        "apiVersion": "autoscaling/v2",
        "kind": "HorizontalPodAutoscaler",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "labels": labels_with_managed_by("cogneva", component),
            "annotations": {
                "cogneva.io/replica-policy": "hpa",
                "cogneva.io/hpa-bounds-policy": "topology-peak-capacity",
                "cogneva.io/hpa-target-policy": "protocol-seed"
            }
        },
        "spec": {
            "scaleTargetRef": {"apiVersion": "apps/v1", "kind": "Deployment", "name": name},
            "minReplicas": 1,
            "maxReplicas": ceiling.max(1),
            "metrics": [{
                "type": "Resource",
                "resource": {"name": "cpu", "target": {"type": "Utilization", "averageUtilization": CPU_UTILISATION_TARGET}}
            }]
        }
    })
}

fn gateway_hpa(inputs: &Inputs) -> Value {
    hpa(
        &inputs.namespace,
        "cogneva",
        "gateway",
        inputs.gateway_max_replicas,
    )
}

fn security_gateway_hpa(inputs: &Inputs) -> Value {
    hpa(
        &inputs.namespace,
        cog_core::topology::SECURITY_GATEWAY,
        cog_core::topology::COMPONENT_SECURITY_GATEWAY,
        inputs.security_gateway_max_replicas,
    )
}

/// The writer's labels. In a multi-site delivery the writer must be separable
/// from the per-site caches that share `component=cluster-registry`: the cache
/// objects are added by the site controller, so a writer Service that selects
/// only name+component would route `localhost:30500` across the caches too.
fn registry_labels(inputs: &Inputs) -> Value {
    let mut labels = configmaps::helm_labels(COMPONENT_REGISTRY);
    if inputs.profile == Profile::Multi {
        if let Value::Object(ref mut object) = labels {
            object.insert("cogneva.io/registry-site".into(), json!(SITE_SERVER));
            object.insert(REGISTRY_ROLE_LABEL.into(), json!("writer"));
        }
    }
    labels
}

/// The writer registry: the store every site cache pulls through, plus its
/// walker sidecar (the registry image writes the store; only the walker, which
/// runs the platform's own binary, can measure the claim it is mounted on).
fn registry_writer(inputs: &Inputs) -> Vec<Value> {
    let ns = &inputs.namespace;
    let claim = format!("{REGISTRY}-pvc");
    let object_labels = registry_labels(inputs);
    let selector_labels = labels(WORKLOAD_NAME, COMPONENT_REGISTRY);
    let mut pod_labels = selector_labels.clone();
    if let Value::Object(ref mut o) = pod_labels {
        o.insert(
            cog_core::topology::K8S_VERSION_LABEL.into(),
            json!(env!("CARGO_PKG_VERSION")),
        );
    }
    if inputs.profile == Profile::Multi {
        if let Value::Object(ref mut o) = pod_labels {
            o.insert("cogneva.io/registry-site".into(), json!(SITE_SERVER));
            o.insert(REGISTRY_ROLE_LABEL.into(), json!("writer"));
        }
    }
    let gc_script = format!(
        "set -eu\nif [ ! -d \"{root}/docker/registry/v2/repositories\" ]; then\n  echo \"registry storage has no repositories directory yet; nothing to collect\"\n  exit 0\nfi\nexec registry garbage-collect -m {config}\n",
        root = REGISTRY_ROOT,
        config = REGISTRY_CONFIG_PATH,
    );
    let probe = |path: &str, port: &str, misses: u32, period: u32, answer: u32| {
        json!({
            "httpGet": {"path": path, "port": port},
            "failureThreshold": misses,
            "periodSeconds": period,
            "timeoutSeconds": answer,
        })
    };
    let registry_resources = json!({
        "requests": {"cpu": "20m", "memory": "32Mi"},
        "limits": {"cpu": "200m", "memory": "256Mi"},
    });
    let gc_resources = if inputs.profile == Profile::Multi {
        json!({
            "requests": {"cpu": "10m", "memory": "32Mi"},
            "limits": {"cpu": "100m", "memory": "256Mi"},
        })
    } else {
        registry_resources.clone()
    };
    let pvc = json!({
        "apiVersion": "v1",
        "kind": "PersistentVolumeClaim",
        "metadata": {
            "name": claim,
            "namespace": ns,
            "labels": object_labels.clone(),
            "annotations": {"helm.sh/resource-policy": "keep"}
        },
        "spec": {
            "accessModes": ["ReadWriteOnce"],
            "resources": {"requests": {"storage": REGISTRY_STORAGE}}
        }
    });
    let walker_endpoint = format!(
        "http://loki.monitoring.{CLUSTER_DOMAIN}:{}",
        network_policies::LOKI_PUSH_PORT
    );
    let mut deployment = json!({
        "apiVersion": "apps/v1",
        "kind": "Deployment",
        "metadata": {"name": REGISTRY, "namespace": ns, "labels": object_labels.clone()},
        "spec": {
            "strategy": {"type": "Recreate"},
            "selector": {"matchLabels": selector_labels},
            "template": {
                "metadata": {"labels": pod_labels.clone()},
                "spec": {
                    "initContainers": [{
                        "name": "registry-gc",
                        "image": WRITER_REGISTRY_IMAGE,
                        "imagePullPolicy": "IfNotPresent",
                        "command": ["/bin/sh", "-c", gc_script],
                        "resources": gc_resources,
                        "volumeMounts": [{"name": "data", "mountPath": REGISTRY_ROOT}]
                    }],
                    "containers": [
                        {
                            "name": "registry",
                            "image": WRITER_REGISTRY_IMAGE,
                            "imagePullPolicy": "IfNotPresent",
                            "env": [
                                {"name": "REGISTRY_STORAGE_FILESYSTEM_ROOTDIRECTORY", "value": REGISTRY_ROOT},
                                {"name": "REGISTRY_STORAGE_DELETE_ENABLED", "value": "true"}
                            ],
                            "ports": [{"name": "registry", "containerPort": 5000, "protocol": "TCP"}],
                            "startupProbe": probe("/v2/", "registry", REGISTRY_STARTUP_ATTEMPTS, REGISTRY_STARTUP_PERIOD_SECS, REGISTRY_STARTUP_ANSWER_SECS),
                            "livenessProbe": probe("/v2/", "registry", REGISTRY_LIVENESS_MISSES, REGISTRY_LIVENESS_PERIOD_SECS, REGISTRY_LIVENESS_ANSWER_SECS),
                            "readinessProbe": probe("/v2/", "registry", REGISTRY_READINESS_MISSES, REGISTRY_READINESS_PERIOD_SECS, REGISTRY_READINESS_ANSWER_SECS),
                            "resources": registry_resources,
                            "volumeMounts": [{"name": "data", "mountPath": REGISTRY_ROOT}]
                        },
                        {
                            "name": "volume-walker",
                            "image": inputs.image.clone(),
                            // The project image is delivered under a moving rev
                            // tag; IfNotPresent would let a cached previous rev
                            // keep running while the manifest matches.
                            "imagePullPolicy": "Always",
                            "command": [format!("{APP_DIR}/cogneva")],
                            "args": ["volume-walker"],
                            "env": [
                                {"name": "TZ", "value": CLUSTER_TIMEZONE},
                                {"name": cog_core::env::LOKI_ENABLED_ENV, "value": "true"},
                                {"name": cog_core::env::LOKI_ENDPOINT_ENV, "value": walker_endpoint},
                                {"name": cog_core::claim_footprint::MOUNTS_ENV, "value": format!("{claim}={REGISTRY_ROOT}")},
                                {"name": cog_core::claim_footprint::WALKER_PORT_ENV, "value": "9100"}
                            ],
                            "ports": [{"name": "http", "containerPort": 9100, "protocol": "TCP"}],
                            "startupProbe": probe("/health/live", "http", REGISTRY_STARTUP_ATTEMPTS, REGISTRY_STARTUP_PERIOD_SECS, REGISTRY_STARTUP_ANSWER_SECS),
                            "livenessProbe": probe("/health/live", "http", REGISTRY_LIVENESS_MISSES, REGISTRY_LIVENESS_PERIOD_SECS, REGISTRY_LIVENESS_ANSWER_SECS),
                            "readinessProbe": probe("/health/ready", "http", REGISTRY_READINESS_MISSES, REGISTRY_READINESS_PERIOD_SECS, REGISTRY_READINESS_ANSWER_SECS),
                            "volumeMounts": [{"name": "data", "mountPath": REGISTRY_ROOT, "readOnly": true}]
                        }
                    ],
                    "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": claim}}]
                }
            }
        }
    });
    if inputs.profile == Profile::Multi {
        deployment["spec"]["template"]["spec"]["nodeSelector"] =
            json!({PLACEMENT_LABEL: SITE_SERVER});
    }
    let service = json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {"name": REGISTRY, "namespace": ns, "labels": object_labels.clone()},
        "spec": {
            "type": "NodePort",
            "publishNotReadyAddresses": true,
            "selector": pod_labels,
            "ports": [
                {"name": "registry", "port": 5000, "targetPort": "registry", "nodePort": WRITER_REGISTRY_NODE_PORT, "protocol": "TCP"},
                {"name": "http", "port": 9100, "targetPort": "http", "protocol": "TCP"}
            ]
        }
    });
    vec![pvc, deployment, service]
}

/// The two input fixtures the per-workload test modules share, defined once: a
/// copy in each module is a body the duplicate detector reads as two authors.
#[cfg(test)]
pub(crate) fn fixture_workload_resources() -> std::collections::BTreeMap<String, ContainerResources>
{
    let mut m = std::collections::BTreeMap::new();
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
    add("cogneva", "230m", "1104Mi", "4", "12Gi");
    add("cogneva-edge", "500m", "512Mi", "2", "3Gi");
    add("cogneva-evolution", "2050m", "3408Mi", "8", "16Gi");
    add("cogneva-security-gateway", "10m", "32Mi", "500m", "512Mi");
    add("cogneva-sandbox-executor", "50m", "144Mi", "4", "8Gi");
    m
}

/// A minimal content fixture for the ConfigMap inputs. The real bodies are
/// content assets; tests only need forms that carry the fields the renderer
/// reads and the namespace-bearing tokens it rewrites.
#[cfg(test)]
pub(crate) fn fixture_inputs_delivery(profile: Profile) -> Inputs {
    Inputs {
        namespace: "delivery-ns".into(),
        profile,
        ready_servers: 2,
        image: "registry.example.invalid/cogneva:main-abc123".into(),
        secrets_create: false,
        gateway_max_replicas: 1,
        security_gateway_max_replicas: 1,
        limit_range: fixture_limit_range(),
        workload_resources: fixture_workload_resources(),
        topology: Default::default(),
        config: fixture_config(),
        raw: false,
    }
}

#[cfg(test)]
pub(crate) fn fixture_inputs_other(profile: Profile) -> Inputs {
    Inputs {
        namespace: "other-ns".into(),
        profile,
        ready_servers: 2,
        image: "registry.example.invalid/cogneva:main-abc123".into(),
        secrets_create: false,
        gateway_max_replicas: 2,
        security_gateway_max_replicas: 2,
        limit_range: fixture_limit_range(),
        workload_resources: fixture_workload_resources(),
        topology: Default::default(),
        config: fixture_config(),
        raw: false,
    }
}

#[cfg(test)]
pub(crate) fn fixture_config() -> configmaps::ConfigInputs {
    use std::collections::BTreeMap;
    let mut prompts = BTreeMap::new();
    prompts.insert(
        "default.yaml".to_string(),
        "# fixture prompts
"
        .to_string(),
    );
    configmaps::ConfigInputs {
        cogneva_json: r#"{"app":{"name":"cogneva","log_level":"info","data_dir":"/var/lib/cogneva-data","app_dir":"/opt/cogneva"},"providers":{"db":{"provider":"mysql"},"pg":{"provider":"postgres"},"media":{"provider":"local-sfu"},"storage":{"provider":"seaweedfs"}},"dag_executor":{"workspace_id":"default","consumer_group":"cogneva"},"sandbox_executor_url":"http://cogneva-sandbox-executor:9090","redis_host":"redis-0.redis.cogneva.svc.cluster.local:6379"}"#.to_string(),
        prompts,
        evolution_config: r#"{"COGNEVA_SELF_EVOLUTION_EXECUTOR_ENABLED":"true"}"#.to_string(),
        db_role_bootstrap: r##"{"db-role-bootstrap.sh":"#!/bin/sh"}"##.to_string(),
        registry_sites: r#"{"writerSite":"server","siteLabel":"cogneva.io/site","mirrorHost":"localhost:30500","server":"http://127.0.0.1:30500"}"#.to_string(),
    }
}

#[cfg(test)]
pub(crate) fn fixture_limit_range() -> LimitRangeInputs {
    LimitRangeInputs {
        default_cpu: "1437m".into(),
        default_memory: "2669Mi".into(),
        request_cpu: String::new(),
        request_memory: String::new(),
        min_cpu: "10m".into(),
        min_memory: "16Mi".into(),
        pvc_default_storage: "1Gi".into(),
        pvc_max_storage: "935Gi".into(),
        pvc_min_storage: "1Gi".into(),
        largest_cpu_milli: None,
        largest_memory_bytes: None,
        largest_source: LargestLimitSource::Unmeasured,
    }
}

#[cfg(test)]
pub(crate) mod test_fixtures {
    use super::{fixture_limit_range, fixture_workload_resources, Inputs, Profile};

    pub(crate) fn a() -> Inputs {
        Inputs {
            namespace: "cogneva".into(),
            profile: Profile::Multi,
            ready_servers: 1,
            image: "localhost:30500/cogneva:test".into(),
            secrets_create: false,
            gateway_max_replicas: 1,
            security_gateway_max_replicas: 2,
            limit_range: fixture_limit_range(),
            workload_resources: fixture_workload_resources(),
            topology: Default::default(),
            config: crate::render::fixture_config(),
            raw: false,
        }
    }

    pub(crate) fn b() -> Inputs {
        Inputs {
            namespace: "delivery-ns".into(),
            profile: Profile::Multi,
            ready_servers: 2,
            image: "localhost:30500/cogneva:rev-42".into(),
            secrets_create: false,
            gateway_max_replicas: 2,
            security_gateway_max_replicas: 2,
            limit_range: fixture_limit_range(),
            workload_resources: fixture_workload_resources(),
            topology: Default::default(),
            config: crate::render::fixture_config(),
            raw: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn inputs(profile: Profile, ready_servers: usize) -> Inputs {
        Inputs {
            namespace: "cogneva".into(),
            profile,
            ready_servers,
            image: "localhost:30500/cogneva:main-test".into(),
            secrets_create: false,
            gateway_max_replicas: 2,
            security_gateway_max_replicas: 2,
            limit_range: crate::render::fixture_limit_range(),
            workload_resources: crate::render::fixture_workload_resources(),
            topology: Default::default(),
            config: crate::render::fixture_config(),
            raw: false,
        }
    }

    #[test]
    fn live_container_declarations_survive_the_render_for_non_front_workloads() {
        let mut inp = test_fixtures::a();
        inp.workload_resources.insert(
            "patroni/patroni".into(),
            ContainerResources {
                requests_cpu: "3900m".into(),
                requests_memory: "1700Mi".into(),
                limits_cpu: "4700m".into(),
                limits_memory: "3600Mi".into(),
            },
        );
        inp.workload_resources.insert(
            "cogneva-backup/backup".into(),
            ContainerResources {
                requests_cpu: "160m".into(),
                requests_memory: "220Mi".into(),
                limits_cpu: "1".into(),
                limits_memory: "2Gi".into(),
            },
        );
        inp.workload_resources.insert(
            "crawl4ai/crawl4ai".into(),
            ContainerResources {
                requests_cpu: "10m".into(),
                requests_memory: "256Mi".into(),
                limits_cpu: "50m".into(),
                limits_memory: "608Mi".into(),
            },
        );
        inp.workload_resources.insert(
            "cogneva/cogneva//startupProbe".into(),
            ContainerResources {
                requests_cpu: "7437".into(),
                requests_memory: "7437".into(),
                limits_cpu: "7437".into(),
                limits_memory: "7437".into(),
            },
        );
        let docs = render(&inp).unwrap();
        let patroni = docs
            .iter()
            .find(|d| d["kind"] == "StatefulSet" && d["metadata"]["name"] == "patroni")
            .expect("patroni StatefulSet");
        assert_eq!(
            patroni["spec"]["template"]["spec"]["containers"][0]["resources"]["limits"]["cpu"],
            "4700m",
            "renderer must keep the live declaration the adaptive loop wrote"
        );
        assert_eq!(
            patroni["spec"]["template"]["spec"]["containers"][0]["resources"]["requests"]["memory"],
            "1700Mi"
        );
        let backup = docs
            .iter()
            .find(|d| d["kind"] == "CronJob" && d["metadata"]["name"] == "cogneva-backup")
            .expect("backup CronJob");
        assert_eq!(
            backup["spec"]["jobTemplate"]["spec"]["template"]["spec"]["containers"][0]["resources"]
                ["limits"]["memory"],
            "2Gi"
        );
        let crawl = docs
            .iter()
            .find(|d| d["kind"] == "Deployment" && d["metadata"]["name"] == "crawl4ai")
            .expect("crawl4ai Deployment");
        assert_eq!(
            crawl["spec"]["template"]["spec"]["containers"][0]["resources"]["limits"]["memory"],
            "608Mi"
        );
        assert_eq!(
            crawl["spec"]["template"]["spec"]["volumes"][0]["emptyDir"]["sizeLimit"], "608Mi",
            "/dev/shm follows the container's live memory limit"
        );
        let cogneva = docs
            .iter()
            .find(|d| d["kind"] == "Deployment" && d["metadata"]["name"] == "cogneva")
            .expect("cogneva Deployment");
        assert_eq!(
            cogneva["spec"]["template"]["spec"]["containers"][0]["startupProbe"]
                ["failureThreshold"],
            7437,
            "startup probe threshold is owned by the adaptive loop"
        );
    }

    #[test]
    fn raw_render_skips_the_admission_layer_and_its_quota() {
        let full = render(&inputs(Profile::Multi, 2)).expect("full render");
        assert!(full.iter().any(|d| d["kind"] == "LimitRange"));
        assert!(full.iter().any(|d| d["kind"] == "ResourceQuota"));
        let mut raw = inputs(Profile::Multi, 2);
        raw.raw = true;
        raw.limit_range = LimitRangeInputs::default();
        let docs = render(&raw).expect("raw render");
        assert!(!docs.iter().any(|d| d["kind"] == "LimitRange"));
        assert!(!docs.iter().any(|d| d["kind"] == "ResourceQuota"));
        assert!(docs.iter().any(|d| d["kind"] == "Deployment"));
    }

    fn replicas_of(docs: &[Value], name: &str) -> usize {
        docs.iter()
            .find(|d| d["kind"] == "StatefulSet" && d["metadata"]["name"] == name)
            .unwrap_or_else(|| panic!("no StatefulSet {name}"))["spec"]["replicas"]
            .as_u64()
            .unwrap() as usize
    }

    fn stream_replicas_of(docs: &[Value], workload: &str) -> Option<usize> {
        docs.iter()
            .find(|d| {
                d["metadata"]["name"] == workload && d["spec"]["template"]["spec"].is_object()
            })
            .and_then(|d| d["spec"]["template"]["spec"]["containers"].as_array())
            .and_then(|containers| {
                containers
                    .iter()
                    .filter_map(|c| c["env"].as_array())
                    .flatten()
                    .find(|e| e["name"] == "COGNEVA_NATS_STREAM_REPLICAS")
                    .and_then(|e| e["value"].as_str())
                    .and_then(|v| v.parse().ok())
            })
    }

    /// A44's proof: the input changes, the object field follows. 1/2/3 ready
    /// servers render 1/2/3 members; a fourth server does not raise the HA
    /// ceiling; a single-node profile stays one. The stream replication factor
    /// follows the same member count so a stream never asks for more replicas
    /// than the StatefulSet has.
    #[test]
    fn replicas_follow_the_measured_ready_servers() {
        for (ready, want) in [(1, 1), (2, 2), (3, 3), (5, HA_TARGET)] {
            let docs = render(&inputs(Profile::Multi, ready)).expect("render");
            assert_eq!(replicas_of(&docs, "nats-cluster"), want, "ready={ready}");
            assert_eq!(replicas_of(&docs, "qdrant-cluster"), want, "ready={ready}");
            assert_eq!(
                stream_replicas_of(&docs, "cogneva"),
                Some(want),
                "app stream replicas, ready={ready}"
            );
            assert_eq!(
                stream_replicas_of(&docs, "cogneva-edge"),
                Some(want),
                "edge stream replicas, ready={ready}"
            );
        }
        let single = render(&inputs(Profile::Single, 5)).expect("render");
        assert_eq!(replicas_of(&single, "nats-cluster"), 1);
        assert_eq!(stream_replicas_of(&single, "cogneva"), Some(1));
        let standard = render(&inputs(Profile::Standard, 5)).expect("render");
        assert_eq!(replicas_of(&standard, "qdrant-cluster"), 1);
        assert_eq!(stream_replicas_of(&standard, "cogneva"), Some(1));
    }

    /// The multi-site database is the Patroni pair; the single-replica
    /// StatefulSet (and its headless Service) belongs to the single-site
    /// profiles only. Two manifests naming the same object is how the deployer
    /// stalled: one of the two always asks for an immutable field to change.
    #[test]
    fn the_multi_profile_carries_only_the_patroni_database() {
        let docs = render(&inputs(Profile::Multi, 3)).expect("render");
        assert!(
            !docs
                .iter()
                .any(|d| d["kind"] == "StatefulSet" && d["metadata"]["name"] == "postgres"),
            "the single-replica database StatefulSet must not be in the multi render"
        );
        let postgres_services: Vec<_> = docs
            .iter()
            .filter(|d| d["kind"] == "Service" && d["metadata"]["name"] == "postgres")
            .collect();
        assert_eq!(
            postgres_services.len(),
            1,
            "exactly one Service may take the name clients resolve"
        );
        assert_eq!(
            postgres_services[0]["spec"]["selector"]["role"], "primary",
            "the multi-site name follows the pair's leader"
        );
        assert!(
            docs.iter()
                .any(|d| d["kind"] == "StatefulSet" && d["metadata"]["name"] == "patroni"),
            "the pair is rendered in its place"
        );
    }

    /// Postgres is a singleton topology on the single-site profile: the
    /// ready-server reading moves the quorum stores, never the database, and
    /// the multi-site profile does not carry this shape at all (the Patroni
    /// pair is the database there). Its volume is a claim template, its
    /// password is a reference, and the reading sidecar shares the pod.
    #[test]
    fn postgres_is_one_member_with_its_claim_and_reading_sidecar() {
        let docs = render(&inputs(Profile::Single, 3)).expect("render");
        let sts = docs
            .iter()
            .find(|d| d["kind"] == "StatefulSet" && d["metadata"]["name"] == "postgres")
            .expect("postgres StatefulSet");
        assert_eq!(sts["spec"]["replicas"], 1);

        let claim = &sts["spec"]["volumeClaimTemplates"][0];
        assert_eq!(claim["metadata"]["name"], "data");
        assert_eq!(claim["spec"]["resources"]["requests"]["storage"], "10Gi");
        assert!(
            !docs.iter().any(
                |d| d["kind"] == "PersistentVolumeClaim" && d["metadata"]["name"] == "postgres"
            ),
            "postgres must not add a standalone claim"
        );

        let containers = sts["spec"]["template"]["spec"]["containers"]
            .as_array()
            .expect("containers");
        let names: Vec<_> = containers
            .iter()
            .map(|c| c["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["postgres", "postgres-exporter"]);

        let postgres = &containers[0];
        let password = postgres["env"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == "POSTGRES_PASSWORD")
            .expect("password env");
        assert_eq!(
            password["valueFrom"]["secretKeyRef"],
            json!({"name": cog_core::topology::SECRET_INTERNAL, "key": "pg-password"})
        );
        let args: Vec<_> = postgres["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap())
            .collect();
        assert!(args.contains(&"timezone=Asia/Shanghai"));
        assert!(args.contains(&"max_connections=213"));
        assert_eq!(postgres["startupProbe"]["exec"]["command"][0], "pg_isready");
        assert_eq!(postgres["startupProbe"]["failureThreshold"], 60);

        let exporter = &containers[1];
        assert_eq!(exporter["ports"][0]["containerPort"], 9187);
        assert_eq!(
            exporter["readinessProbe"]["httpGet"],
            json!({"path": METRICS_PATH, "port": "pg-metrics"})
        );
        assert!(
            exporter.get("startupProbe").is_none(),
            "the exporter has no startup probe in the chart"
        );
        let exporter_pass = exporter["env"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == "DATA_SOURCE_PASS")
            .expect("exporter password env");
        assert_eq!(
            exporter_pass["valueFrom"]["secretKeyRef"]["key"],
            "pg-password"
        );

        let service = docs
            .iter()
            .find(|d| d["kind"] == "Service" && d["metadata"]["name"] == "postgres")
            .expect("postgres Service");
        assert_eq!(service["spec"]["clusterIP"], "None");
        assert_eq!(service["spec"]["publishNotReadyAddresses"], true);
        assert_eq!(service["spec"]["ports"][0]["port"], 5432);
    }

    /// Redis keeps its own shape: one member, the AOF repair init container,
    /// the two reading sidecars, the small report volume it declares by
    /// default, and the headless Service. The claim it starts from is the
    /// volume loop's own seed, not the quorum store's declaration.
    #[test]
    fn redis_keeps_its_repair_and_reading_sidecars() {
        let docs = render(&inputs(Profile::Multi, 3)).expect("render");
        let sts = docs
            .iter()
            .find(|d| d["kind"] == "StatefulSet" && d["metadata"]["name"] == "redis")
            .expect("redis StatefulSet");
        assert_eq!(sts["spec"]["replicas"], 1);
        assert_eq!(
            sts["spec"]["volumeClaimTemplates"][0]["spec"]["resources"]["requests"]["storage"],
            "5Gi"
        );
        let pod = &sts["spec"]["template"]["spec"];
        let init = pod["initContainers"].as_array().expect("init containers");
        assert_eq!(init.len(), 1);
        assert_eq!(init[0]["name"], "aof-repair");
        let mounts: Vec<_> = init[0]["volumeMounts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["name"].as_str().unwrap())
            .collect();
        assert!(mounts.contains(&"data"));
        assert!(mounts.contains(&"aof-report"));
        let containers = pod["containers"].as_array().unwrap();
        let names: Vec<_> = containers
            .iter()
            .map(|c| c["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            ["redis", "redis-info-exporter", "aof-report-exporter"]
        );
        let redis_command = containers[0]["command"]
            .as_array()
            .unwrap()
            .last()
            .and_then(|v| v.as_str())
            .expect("redis command");
        assert!(
            redis_command.contains("--masterauth \"$REDIS_PASSWORD\""),
            "a demoted primary must authenticate to its new master: {redis_command}"
        );
        assert!(
            redis_command.contains("--replica-announce-ip \"$POD_NAME.redis."),
            "the primary needs a stable name after demotion: {redis_command}"
        );
        assert_eq!(containers[2]["ports"][0]["containerPort"], 9100);
        assert_eq!(
            containers[2]["volumeMounts"][0]["readOnly"], true,
            "the metrics exporter reads the report volume"
        );
        assert_eq!(pod["volumes"][0]["name"], "aof-report");
        assert_eq!(pod["volumes"][0]["emptyDir"]["sizeLimit"], "1Mi");
        let service = docs
            .iter()
            .find(|d| d["kind"] == "Service" && d["metadata"]["name"] == "redis")
            .expect("redis Service");
        assert_eq!(service["spec"]["clusterIP"], "None");
        assert_eq!(service["spec"]["ports"][0]["port"], 6379);
    }

    /// The member lists are derived from the same count: the NATS route list
    /// names exactly the members that exist, and Qdrant's bootstrap never
    /// names a member that does not.
    #[test]
    fn member_lists_name_only_members_that_exist() {
        let docs = render(&inputs(Profile::Multi, 2)).expect("render");
        let sts = docs
            .iter()
            .find(|d| d["kind"] == "StatefulSet" && d["metadata"]["name"] == "nats-cluster")
            .unwrap();
        let command = sts["spec"]["template"]["spec"]["containers"][0]["command"][2]
            .as_str()
            .unwrap();
        assert!(command.contains("nats-cluster-0.nats-headless.cogneva.svc.cluster.local"));
        assert!(command.contains("nats-cluster-1.nats-headless.cogneva.svc.cluster.local"));
        assert!(
            !command.contains("nats-cluster-2."),
            "a two-member cluster must not route to a third member: {command}"
        );

        let single = render(&inputs(Profile::Multi, 1)).expect("render");
        let q = single
            .iter()
            .find(|d| d["kind"] == "StatefulSet" && d["metadata"]["name"] == "qdrant-cluster")
            .unwrap();
        let command = q["spec"]["template"]["spec"]["containers"][0]["command"][2]
            .as_str()
            .unwrap();
        assert!(
            !command.contains("qdrant-cluster-1."),
            "a one-member cluster must not bootstrap through a member that does not exist: {command}"
        );
    }

    /// The chart's client Service names are part of the application contract:
    /// `nats-service:4222`, `qdrant:6333` and `qdrant:6334`. A headless member
    /// Service alone cannot replace the chart because the application reads
    /// these names, so the port keeps both and proves selectors match the pods.
    #[test]
    fn client_services_keep_the_addresses_the_application_reads() {
        let docs = render(&inputs(Profile::Multi, 2)).expect("render");

        for (name, ports) in [
            (
                "nats-service",
                json!([
                    {"name": "client", "port": 4222, "targetPort": "client", "protocol": "TCP"},
                    {"name": "monitor", "port": 8222, "targetPort": "monitor", "protocol": "TCP"}
                ]),
            ),
            (
                "qdrant",
                json!([
                    {"name": "http", "port": 6333, "targetPort": "http", "protocol": "TCP"},
                    {"name": "grpc", "port": 6334, "targetPort": "grpc", "protocol": "TCP"}
                ]),
            ),
        ] {
            let service = docs
                .iter()
                .find(|d| d["kind"] == "Service" && d["metadata"]["name"] == name)
                .unwrap_or_else(|| panic!("no client Service {name}"));
            assert_eq!(service["spec"]["type"], "ClusterIP");
            assert_eq!(service["spec"]["ports"], ports);

            let workload = if name == "nats-service" {
                "nats"
            } else {
                "qdrant"
            };
            let set = docs
                .iter()
                .find(|d| {
                    d["kind"] == "StatefulSet"
                        && d["metadata"]["name"] == format!("{workload}-cluster")
                })
                .unwrap_or_else(|| panic!("no StatefulSet {workload}-cluster"));
            assert_eq!(
                service["spec"]["selector"], set["spec"]["selector"]["matchLabels"],
                "{name} must select the pods of {workload}-cluster"
            );
        }
    }

    /// The request face's ceiling follows its reading; the floor and the
    /// utilisation target are named fixed conventions.
    #[test]
    fn the_gateway_ceiling_follows_its_capacity_reading() {
        for (reading, want) in [(1u32, 1u32), (2, 2), (4, 4)] {
            let mut i = inputs(Profile::Multi, 3);
            i.gateway_max_replicas = reading;
            let hpa = render(&i)
                .expect("render")
                .into_iter()
                .find(|d| d["kind"] == "HorizontalPodAutoscaler")
                .expect("no HPA rendered");
            assert_eq!(hpa["spec"]["maxReplicas"].as_u64().unwrap(), want as u64);
            assert_eq!(hpa["spec"]["minReplicas"].as_u64().unwrap(), 1);
            assert_eq!(
                hpa["spec"]["metrics"][0]["resource"]["target"]["averageUtilization"]
                    .as_u64()
                    .unwrap(),
                CPU_UTILISATION_TARGET as u64
            );
        }
        let mut i = inputs(Profile::Multi, 3);
        i.gateway_max_replicas = 0;
        let hpa = render(&i)
            .expect("render")
            .into_iter()
            .find(|d| d["kind"] == "HorizontalPodAutoscaler")
            .unwrap();
        assert_eq!(hpa["spec"]["maxReplicas"].as_u64().unwrap(), 1);

        // The security gateway's ceiling is its own reading, and both HPAs
        // name the Deployment they scale.
        for (name, reading) in [("cogneva", 3u32), ("cogneva-security-gateway", 4)] {
            let mut i = inputs(Profile::Multi, 2);
            i.gateway_max_replicas = reading;
            i.security_gateway_max_replicas = reading;
            let docs = render(&i).expect("render");
            let hpa = docs
                .iter()
                .find(|d| d["kind"] == "HorizontalPodAutoscaler" && d["metadata"]["name"] == name)
                .unwrap_or_else(|| panic!("no HPA {name}"));
            assert_eq!(hpa["spec"]["maxReplicas"].as_u64().unwrap(), reading as u64);
            assert_eq!(hpa["spec"]["scaleTargetRef"]["name"], name);
        }
    }

    /// The writer registry is part of the delivery: the walker sidecar runs
    /// the rev being delivered, the claim follows the default StorageClass,
    /// and the scheme port is the named fixed.
    #[test]
    fn the_writer_registry_carries_the_rev_and_the_scheme_port() {
        let mut i = inputs(Profile::Multi, 3);
        i.image = "localhost:30500/cogneva:main-rev42".into();
        let docs = render(&i).expect("render");
        let deployment = docs
            .iter()
            .find(|d| d["kind"] == "Deployment" && d["metadata"]["name"] == REGISTRY)
            .expect("no registry deployment");
        let walker = deployment["spec"]["template"]["spec"]["containers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "volume-walker")
            .expect("no walker sidecar");
        assert_eq!(walker["image"], "localhost:30500/cogneva:main-rev42");
        assert_eq!(
            walker["imagePullPolicy"], "Always",
            "the walker follows a moving rev tag; a cached previous rev would keep the registry GC readings absent"
        );
        let pvc = docs
            .iter()
            .find(|d| {
                d["kind"] == "PersistentVolumeClaim"
                    && d["metadata"]["name"] == "cogneva-registry-pvc"
            })
            .expect("no registry claim");
        assert!(pvc["spec"].get("storageClassName").is_none());
        let service = docs
            .iter()
            .find(|d| d["kind"] == "Service" && d["metadata"]["name"] == REGISTRY)
            .expect("no registry service");
        assert!(service["spec"]["ports"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["nodePort"].as_u64() == Some(WRITER_REGISTRY_NODE_PORT as u64)));
    }

    #[test]
    fn the_writer_registry_keeps_the_server_placement_and_gc_shape() {
        let docs = render(&inputs(Profile::Multi, 3)).expect("render");
        let deployment = docs
            .iter()
            .find(|d| d["kind"] == "Deployment" && d["metadata"]["name"] == REGISTRY)
            .expect("no registry deployment");
        assert_eq!(
            deployment["metadata"]["labels"]["app.kubernetes.io/name"],
            "cogneva"
        );
        assert_eq!(deployment["spec"]["strategy"]["type"], "Recreate");
        let pod = &deployment["spec"]["template"]["spec"];
        assert_eq!(pod["nodeSelector"][PLACEMENT_LABEL], SITE_SERVER);
        assert_eq!(pod["initContainers"][0]["name"], "registry-gc");
        assert_eq!(pod["initContainers"][0]["volumeMounts"][0]["name"], "data");

        let registry = pod["containers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|container| container["name"] == "registry")
            .expect("no registry container");
        let env = registry["env"].as_array().unwrap();
        assert!(env.iter().any(|row| {
            row["name"] == "REGISTRY_STORAGE_DELETE_ENABLED" && row["value"] == "true"
        }));
        assert!(env.iter().any(|row| {
            row["name"] == "REGISTRY_STORAGE_FILESYSTEM_ROOTDIRECTORY"
                && row["value"] == REGISTRY_ROOT
        }));

        let pvc = docs
            .iter()
            .find(|d| {
                d["kind"] == "PersistentVolumeClaim"
                    && d["metadata"]["name"] == "cogneva-registry-pvc"
            })
            .expect("no registry claim");
        assert_eq!(
            pvc["metadata"]["annotations"]["helm.sh/resource-policy"],
            "keep"
        );

        let service = docs
            .iter()
            .find(|d| d["kind"] == "Service" && d["metadata"]["name"] == REGISTRY)
            .expect("no registry service");
        assert_eq!(service["spec"]["publishNotReadyAddresses"], true);
        assert_eq!(
            service["spec"]["selector"]["app.kubernetes.io/name"],
            "cogneva"
        );
        assert_eq!(
            service["spec"]["selector"]["cogneva.io/registry-site"],
            SITE_SERVER
        );
        assert_eq!(
            service["spec"]["selector"]["cogneva.io/registry-role"],
            "writer"
        );
    }

    #[test]
    fn the_single_profile_writer_does_not_invent_a_site_role() {
        let docs = render(&inputs(Profile::Single, 1)).expect("render");
        let deployment = docs
            .iter()
            .find(|d| d["kind"] == "Deployment" && d["metadata"]["name"] == REGISTRY)
            .expect("no registry deployment");
        assert!(deployment["spec"]["template"]["spec"]
            .get("nodeSelector")
            .is_none());
        let service = docs
            .iter()
            .find(|d| d["kind"] == "Service" && d["metadata"]["name"] == REGISTRY)
            .expect("no registry service");
        assert!(service["spec"]["selector"]
            .get("cogneva.io/registry-site")
            .is_none());
        assert!(service["spec"]["selector"]
            .get("cogneva.io/registry-role")
            .is_none());
    }

    /// The delivery stream is the same objects as [`render`], one document
    /// each: a delivery that pipes it into `kubectl apply -f -` applies
    /// exactly what the tests judge.
    #[test]
    fn the_delivery_stream_is_the_rendered_objects() {
        let i = inputs(Profile::Multi, 2);
        let docs = render(&i).expect("render");
        let yaml = render_yaml(&i).expect("render stream");
        let parsed: Vec<Value> = serde_yaml::Deserializer::from_str(&yaml)
            .map(|d| serde::Deserialize::deserialize(d).expect("document"))
            .collect();
        assert_eq!(parsed.len(), docs.len());
        for (parsed, rendered) in parsed.iter().zip(docs.iter()) {
            assert_eq!(parsed["kind"], rendered["kind"]);
            assert_eq!(
                parsed["metadata"]["namespace"],
                rendered["metadata"]["namespace"]
            );
        }
    }

    /// The stateful pair keeps the probe contract the chart carried: a
    /// five-minute startup budget, liveness every 20 s and readiness every
    /// 10 s, each with a 10 s timeout and six failures.
    #[test]
    fn stateful_probes_keep_the_chart_timing() {
        let docs = render(&inputs(Profile::Multi, 1)).expect("render");
        let nats = docs
            .iter()
            .find(|d| d["kind"] == "StatefulSet" && d["metadata"]["name"] == "nats-cluster")
            .expect("nats stateful set");
        let container = &nats["spec"]["template"]["spec"]["containers"][0];
        assert_eq!(container["startupProbe"]["periodSeconds"], 5);
        assert_eq!(container["startupProbe"]["timeoutSeconds"], 5);
        assert_eq!(container["startupProbe"]["failureThreshold"], 60);
        assert_eq!(container["livenessProbe"]["periodSeconds"], 20);
        assert_eq!(container["livenessProbe"]["timeoutSeconds"], 10);
        assert_eq!(container["livenessProbe"]["failureThreshold"], 6);
        assert_eq!(container["readinessProbe"]["periodSeconds"], 10);
        assert_eq!(container["readinessProbe"]["timeoutSeconds"], 10);
        assert_eq!(container["readinessProbe"]["failureThreshold"], 6);
    }

    /// The live NATS and Qdrant StatefulSets were created with the component's
    /// short name as `app.kubernetes.io/name`, and their selector/claim
    /// templates are immutable. Rendering a different label or claim class
    /// makes the whole support apply fail with `spec: Forbidden` before any
    /// workload rolls, so the renderer must keep the deployed identity.
    #[test]
    fn stateful_member_selectors_match_the_live_immutable_identity() {
        let docs = render(&inputs(Profile::Multi, 3)).expect("render");
        for (set, app, component, class, services) in [
            (
                "nats-cluster",
                "nats",
                "event-bus",
                "cogneva-local-retain",
                &["nats-headless", "nats-service"][..],
            ),
            (
                "qdrant-cluster",
                "qdrant",
                "vector-db",
                "local-path-hot",
                &["qdrant-headless", "qdrant"][..],
            ),
        ] {
            let sts = docs
                .iter()
                .find(|d| d["kind"] == "StatefulSet" && d["metadata"]["name"] == set)
                .unwrap_or_else(|| panic!("missing StatefulSet {set}"));
            let want = json!({
                "app.kubernetes.io/name": app,
                "app.kubernetes.io/component": component,
            });
            assert_eq!(
                sts["spec"]["selector"]["matchLabels"], want,
                "{set} selector"
            );
            assert_eq!(
                sts["spec"]["template"]["metadata"]["labels"], want,
                "{set} pod labels"
            );
            assert_eq!(
                sts["spec"]["template"]["spec"]["containers"][0]["name"], app,
                "{set} container name"
            );
            assert_eq!(
                sts["spec"]["volumeClaimTemplates"][0]["spec"]["storageClassName"], class,
                "{set} claim class"
            );
            for service in services {
                let svc = docs
                    .iter()
                    .find(|d| d["kind"] == "Service" && d["metadata"]["name"] == *service)
                    .unwrap_or_else(|| panic!("missing Service {service}"));
                assert_eq!(
                    svc["spec"]["selector"], want,
                    "{service} must select the member pods the live selector matches"
                );
            }
        }

        // The redis member sets predate the standard labels: their immutable
        // selectors still say `app: <name>`, so the pods must carry both that
        // label and the standard ones the Services select.
        for (kind, name, app) in [
            ("StatefulSet", "redis-replica", "redis-replica"),
            ("Deployment", "redis-sentinel", "redis-sentinel"),
        ] {
            let object = docs
                .iter()
                .find(|d| d["kind"] == kind && d["metadata"]["name"] == name)
                .unwrap_or_else(|| panic!("missing {kind} {name}"));
            assert_eq!(
                object["spec"]["selector"]["matchLabels"],
                json!({"app": app}),
                "{name} immutable selector"
            );
            let labels = &object["spec"]["template"]["metadata"]["labels"];
            assert_eq!(labels["app"], app, "{name} pod app label");
            assert_eq!(
                labels["app.kubernetes.io/name"], app,
                "{name} pod standard name label"
            );
            assert_eq!(
                labels["app.kubernetes.io/component"], "message-queue",
                "{name} pod standard component label"
            );
        }
    }

    /// A44's storage shape: claims come from `volumeClaimTemplates` against the
    /// cluster's default StorageClass (no `storageClassName`), and the rendered
    /// tree carries no static PV, host name, node IP or local path.
    #[test]
    fn stateful_storage_is_provisioned_and_carries_no_environment_identity() {
        let docs = render(&inputs(Profile::Multi, 3)).expect("render");
        let text = serde_json::to_string(&docs).unwrap();
        // The forbidden spellings are assembled here, not written out: this
        // test's own source is part of the tree the identity gate scans, and a
        // literal host name in a fixture reads exactly like a declaration.
        let node = |n: usize| ["node", &n.to_string()].concat();
        for forbidden in [
            ["\"Persistent", "Volume\""].concat(),
            ["kubernetes.io/", "hostname", "\",\"", "operator"].concat(),
            node(1),
            node(2),
            node(3),
            ["10.126.126", ""].join("."),
            ["192.168", "31", ""].join("."),
            ["/data/k3s", "storage"].join("-"),
        ] {
            assert!(
                !text.contains(&forbidden),
                "rendered tree carries {forbidden}"
            );
        }
        for doc in &docs {
            if doc["kind"] != "StatefulSet" {
                continue;
            }
            let claims = &doc["spec"]["volumeClaimTemplates"];
            assert_eq!(claims.as_array().unwrap().len(), 1);
            let spec = &claims[0]["spec"];
            assert_eq!(spec["accessModes"], json!(["ReadWriteOnce"]));
            // Existing StatefulSet claim templates are immutable. The classes
            // below are the ones the live claims for these members were
            // created with: NATS keeps its retained data class, Qdrant and
            // Patroni keep the hot disk. Redis follows the cluster default.
            let expected_class = match doc["metadata"]["name"].as_str().unwrap() {
                "nats-cluster" => Some("cogneva-local-retain"),
                "qdrant-cluster" | "patroni" => Some("local-path-hot"),
                _ => None,
            };
            match expected_class {
                Some(class) => assert_eq!(
                    spec["storageClassName"], class,
                    "the member's claim class matches the class its existing claim was created with"
                ),
                None => assert!(
                    spec.get("storageClassName").is_none(),
                    "the claim must follow the cluster default StorageClass, not name one"
                ),
            }
            let storage = spec["resources"]["requests"]["storage"]
                .as_str()
                .expect("storage declaration");
            assert!(
                ["10Gi", "5Gi"].contains(&storage),
                "unexpected claim seed {storage}"
            );
        }
    }

    /// The delivery form is an input, not a file: the namespace lands on every
    /// object, and the image reading is not silently replaced by a constant.
    #[test]
    fn delivery_inputs_reach_the_objects() {
        let mut i = inputs(Profile::Multi, 2);
        i.namespace = "other-ns".into();
        let docs = render(&i).expect("render");
        for doc in &docs {
            match doc["kind"].as_str().expect("kind") {
                "Namespace" => assert_eq!(doc["metadata"]["name"], "other-ns"),
                "StorageClass" | "ClusterRole" | "ClusterRoleBinding" => {
                    assert!(doc["metadata"].get("namespace").is_none())
                }
                _ => assert_eq!(doc["metadata"]["namespace"], "other-ns"),
            }
        }
    }

    /// Rebuild proof for discardable claims: remove the rendered PVC object,
    /// ask the declaration source to render again, and compare the canonical
    /// digest of every rebuilt claim with the one that was removed.
    #[test]
    fn discardable_claims_rebuild_to_the_same_digest() {
        use sha2::{Digest, Sha256};
        for profile in [Profile::Single, Profile::Multi] {
            let ready = if profile == Profile::Multi { 2 } else { 1 };
            let i = inputs(profile, ready);
            let docs = render(&i).expect("render");
            let names = batch::discardable_claims(profile);
            assert!(
                !names.is_empty(),
                "{profile:?} must declare discardable claims"
            );
            let mut removed = Vec::new();
            let mut remaining = Vec::new();
            for doc in docs {
                let is_target = doc["kind"] == "PersistentVolumeClaim"
                    && doc["metadata"]["name"]
                        .as_str()
                        .is_some_and(|name| names.contains(&name));
                if is_target {
                    removed.push(doc);
                } else {
                    remaining.push(doc);
                }
            }
            assert!(
                !removed.is_empty(),
                "{profile:?} rendered no discardable PVC"
            );
            let rebuilt = render(&i).expect("render from declaration source");
            let mut first: Vec<String> = removed.iter().map(|d| d.to_string()).collect();
            let mut second: Vec<String> = rebuilt
                .iter()
                .filter(|doc| {
                    doc["kind"] == "PersistentVolumeClaim"
                        && doc["metadata"]["name"]
                            .as_str()
                            .is_some_and(|name| names.contains(&name))
                })
                .map(|d| d.to_string())
                .collect();
            first.sort();
            second.sort();
            assert_eq!(first, second, "{profile:?} rebuild digest differs");
            let digest = |docs: &[String]| {
                let mut hasher = Sha256::new();
                for doc in docs {
                    hasher.update(doc.as_bytes());
                }
                hex::encode(hasher.finalize())
            };
            assert_eq!(digest(&first), digest(&second));
            let _ = remaining;
        }
    }

    /// A failed ready-server reading is not one member. This is the A44
    /// fail-closed contract: a render that cannot measure the cluster holds,
    /// while a single-node profile still has its fixed one-member shape.
    #[test]
    fn a_multi_site_cluster_with_no_reading_is_refused() {
        assert_eq!(
            render(&inputs(Profile::Multi, 0)).unwrap_err(),
            RenderError::UnmeasuredServers
        );
        assert_eq!(
            stateful_replicas(&inputs(Profile::Multi, 0)).unwrap_err(),
            RenderError::UnmeasuredServers
        );
        assert_eq!(
            stateful_replicas(&inputs(Profile::Single, 0)).expect("single profile"),
            1
        );
    }
}
