//! Typed construction of the workloads the delivery path applies (A45).
//!
//! The chart templates are a structure program with data mixed into them. This
//! module is the first slice of the replacement: a caller supplies the minimal
//! input (namespace, ready-server reading, storage class, placement labels and
//! one [`BackendSpec`] per stateful backend), and the renderer returns the
//! Kubernetes objects as typed YAML values. Nothing here reads a file, calls
//! Helm or knows a node name.
//!
//! The shape is A44's: one StatefulSet per stateful backend, its volume in
//! `volumeClaimTemplates`, the replica count from the measured ready-server
//! count, and the cluster's default StorageClass when the reading does not
//! name one. A standalone PersistentVolumeClaim is never emitted; a volume
//! that is not bound to a StatefulSet replica is the static shape A44 removes.

use anyhow::{bail, Result};
use serde_yaml::{Mapping, Value};
use std::collections::BTreeMap;

/// The upper bound on a stateful backend's replicas.
///
/// cap: fixed — the HA target is a quorum of 2f+1 with f=1, so it is the
/// number of servers a stateful member set may use, not a capacity dial.
// cap: fixed — the HA ceiling for the stateful pair: min(3, ready servers).
pub const HA_TARGET_SERVERS: usize = 3;

/// One published reading: how many `cogneva.site=server` nodes are Ready.
///
/// The renderer never accepts zero. A zero is not "scale to nothing"; it is
/// the absence of a measurement, and rendering it would delete the stateful
/// members. The caller must refuse before calling, and this module refuses
/// again so a future caller cannot bypass it.
pub fn replicas_for(ready_servers: usize) -> Result<usize> {
    if ready_servers == 0 {
        bail!("ready_servers is 0: that is an unmeasured cluster, not a replica count");
    }
    Ok(ready_servers.min(HA_TARGET_SERVERS))
}

/// A named container port. `name` is also the Service targetPort.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Port {
    pub name: String,
    /// cap: fixed — a container port is an address the protocol assigns; the
    /// caller supplies it rather than this module inventing one.
    pub port: u16,
}

/// What a probe asks the kubelet to do. HTTP and exec are the two shapes the
/// chart uses; a probe is one or the other, never both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeAction {
    Http { path: String, port: String },
    Exec { command: Vec<String> },
    Tcp { port: String },
}

/// One probe. The timing fields are the convention shared by every stateful
/// backend here, so they live beside the action rather than in each builder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub action: ProbeAction,
    // cap: fixed — kubelet probe timing; see ProbeSet::http for the reason.
    pub initial_delay_seconds: u32,
    // cap: fixed — kubelet probe timing.
    pub period_seconds: u32,
    // cap: fixed — kubelet probe timing.
    pub timeout_seconds: u32,
    // cap: fixed — kubelet probe timing.
    pub failure_threshold: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeSet {
    pub startup: Probe,
    pub liveness: Probe,
    pub readiness: Probe,
}

impl ProbeSet {
    /// One HTTP probe shape for all three phases.
    ///
    /// The timeout is at least five seconds rather than Kubernetes' one-second
    /// default: Qdrant can exceed a second while merging segments, and a
    /// restart there reloads the segment files for no reason.
    pub fn http(path: impl Into<String>, port: impl Into<String>) -> Self {
        let path = path.into();
        let port = port.into();
        let probe = Probe {
            action: ProbeAction::Http {
                path: path.clone(),
                port: port.clone(),
            },
            // cap: fixed — five seconds is the probe bound the failure it
            // protects against needs; one second is kubelet's default and is
            // too short for a healthy Qdrant under segment merge.
            initial_delay_seconds: 5,
            // cap: fixed — one probe every ten seconds is the sampling the
            // restart/readiness decisions below are defined over.
            period_seconds: 10,
            // cap: fixed — the HTTP timeout; see initial_delay_seconds.
            timeout_seconds: 5,
            // cap: fixed — three consecutive failures is the definition of a
            // failed phase; one sample is not a verdict.
            failure_threshold: 3,
        };
        Self {
            startup: probe.clone(),
            liveness: probe.clone(),
            readiness: probe,
        }
    }

    /// The probe contract the stateful backends already carry: a five-minute
    /// startup window, the liveness period chosen for a busy node, and the
    /// readiness period the chart documented. The initial delay is zero
    /// because these processes bind after their data is mounted, and the
    /// chart did not delay the first probe.
    pub fn stateful_http(path: impl Into<String>, port: impl Into<String>) -> Self {
        let path = path.into();
        let port = port.into();
        let probe = |initial: u32, period: u32, timeout: u32, failures: u32| Probe {
            action: ProbeAction::Http {
                path: path.clone(),
                port: port.clone(),
            },
            initial_delay_seconds: initial,
            period_seconds: period,
            timeout_seconds: timeout,
            failure_threshold: failures,
        };
        Self {
            startup: probe(0, 5, 5, 60),
            liveness: probe(0, 20, 10, 6),
            readiness: probe(0, 10, 10, 6),
        }
    }

    /// The exec-probe contract: a startup budget for the slowest legitimate
    /// start, then the liveness/readiness timings the chart used. `pg_isready`
    /// can exceed one second while the server checkpoints, so the timeout is
    /// the same ten seconds the chart gives it.
    pub fn stateful_exec(command: Vec<String>) -> Self {
        let probe = |initial: u32, period: u32, timeout: u32, failures: u32| Probe {
            action: ProbeAction::Exec {
                command: command.clone(),
            },
            initial_delay_seconds: initial,
            period_seconds: period,
            timeout_seconds: timeout,
            failure_threshold: failures,
        };
        Self {
            startup: probe(0, 5, 5, 60),
            liveness: probe(0, 20, 10, 6),
            readiness: probe(0, 10, 10, 6),
        }
    }

    /// One probe with explicit timings, for a sidecar whose contract differs
    /// from the stateful main container (the exporter has no startup probe).
    pub fn http_with(
        path: impl Into<String>,
        port: impl Into<String>,
        initial: u32,
        period: u32,
        timeout: u32,
        failures: u32,
    ) -> Probe {
        Probe {
            action: ProbeAction::Http {
                path: path.into(),
                port: port.into(),
            },
            initial_delay_seconds: initial,
            period_seconds: period,
            timeout_seconds: timeout,
            failure_threshold: failures,
        }
    }

    /// A socket probe: the process is alive when the port accepts a
    /// connection. Redis uses this for startup/liveness because it has no HTTP
    /// endpoint; readiness is a separate exec probe.
    pub fn tcp_probe(
        port: impl Into<String>,
        initial: u32,
        period: u32,
        timeout: u32,
        failures: u32,
    ) -> Probe {
        Probe {
            action: ProbeAction::Tcp { port: port.into() },
            initial_delay_seconds: initial,
            period_seconds: period,
            timeout_seconds: timeout,
            failure_threshold: failures,
        }
    }
}

/// A volume mounted into a container. The data claim is mounted by the
/// renderer itself; this carries the extra mounts a workload names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeMount {
    pub name: String,
    pub mount_path: String,
    pub read_only: bool,
}

/// A pod-scoped emptyDir volume. Its size limit is the bound a broken writer
/// cannot grow past.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmptyDirVolume {
    pub name: String,
    pub size_limit: Option<String>,
}

/// Everything that makes one stateful workload's objects, with no data hidden
/// in this module. The caller reads `image`, ports, resources and probes from
/// the deployment convention; only `replicas` is derived here.
#[derive(Debug, Clone)]
pub struct BackendSpec {
    /// The object name of the StatefulSet (and the prefix of its pod names).
    pub name: String,
    /// The `app.kubernetes.io/name` label value, Service selector label and
    /// main container name. Kept apart from `name` because the live member
    /// sets were created with the component's short name (`nats`, `qdrant`)
    /// while their StatefulSet object names carry the `-cluster` suffix: the
    /// selector is immutable once created, so the label must stay the one the
    /// existing pods and claims already carry.
    pub app_name: String,
    pub service_name: String,
    pub component: String,
    /// Some live StatefulSets were created with the pre-standardisation
    /// `app: <name>` selector. `spec.selector` is immutable, so a renderer
    /// that changes it in place can never be applied; when set, the selector
    /// keeps that label and the pod template carries both sets so Services
    /// selecting the standard labels still reach the pods.
    pub legacy_app_selector: Option<String>,
    pub image: String,
    pub command: Vec<String>,
    pub args: Vec<String>,
    pub env: Vec<EnvVar>,
    pub ports: Vec<Port>,
    pub mount_path: String,
    pub storage: String,
    /// The StorageClass this backend's claim template was provisioned with.
    /// `None` follows the cluster default; a backend whose existing claims
    /// were created under a named class keeps that class because the claim
    /// template is immutable on a StatefulSet.
    pub storage_class: Option<String>,
    pub resources: Value,
    pub probes: ProbeSet,
    pub pod_management_policy: String,
    pub anti_affinity: bool,
    pub services: Vec<BackendService>,
    /// A backend whose topology is fixed (a singleton database) sets this;
    /// `None` follows the measured ready-server count.
    pub replicas: Option<usize>,
    /// Extra containers in the same pod. The exporter reads the database it
    /// shares credentials with; it is not a second workload.
    pub sidecars: Vec<SidecarSpec>,
    /// Containers that run before the main one (the AOF repair).
    pub init_containers: Vec<SidecarSpec>,
    /// Extra mounts on the main container beside the data claim.
    pub extra_mounts: Vec<VolumeMount>,
    /// Pod-scoped emptyDir volumes.
    pub empty_dir_volumes: Vec<EmptyDirVolume>,
}

/// One additional container in a stateful pod. It carries its own ports,
/// probes and resources, and shares the pod's network and credential scope.
#[derive(Debug, Clone)]
pub struct SidecarSpec {
    pub name: String,
    pub image: String,
    /// `Always` for the project image (its rev tag moves), `IfNotPresent` for a
    /// pinned third-party image. The renderer does not guess this from the
    /// image string: the sidecar that runs our binary has to say so.
    pub image_pull_policy: &'static str,
    pub command: Vec<String>,
    pub args: Vec<String>,
    pub env: Vec<EnvVar>,
    pub ports: Vec<Port>,
    pub resources: Value,
    pub startup_probe: Option<Probe>,
    pub liveness_probe: Option<Probe>,
    pub readiness_probe: Option<Probe>,
    pub mounts: Vec<VolumeMount>,
}

/// One Service in front of a stateful backend. The headless service must be
/// the one named by the StatefulSet; client services keep the names callers
/// already resolve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendService {
    pub name: String,
    pub headless: bool,
    pub publish_not_ready_addresses: bool,
    pub port_names: Vec<String>,
}

/// One environment value. A field reference reads the pod's own metadata; a
/// literal is the deployment convention the image documents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvVar {
    pub name: String,
    pub value: String,
    pub field_path: Option<String>,
    pub secret_key_ref: Option<SecretKeyRef>,
}

/// A Secret key reference. The renderer never reads or carries the value;
/// only the object and key names appear in the delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretKeyRef {
    pub name: String,
    pub key: String,
}

/// The minimal input closed set for the stateful slice.
#[derive(Debug, Clone)]
pub struct StatefulRenderInput {
    pub namespace: String,
    pub ready_servers: usize,
    pub storage_class: Option<String>,
    pub node_selector: BTreeMap<String, String>,
    pub backends: Vec<BackendSpec>,
}

/// Construct the StatefulSet and Service for every backend, in input order.
///
/// The return value is one YAML document per object. A caller that applies
/// them never needs a chart; a caller that writes them to disk gets the same
/// objects a later `kubectl apply -f -` reads.
pub fn render_stateful_backends(input: &StatefulRenderInput) -> Result<Vec<Value>> {
    let replicas = replicas_for(input.ready_servers)?;
    let mut docs = Vec::with_capacity(
        input
            .backends
            .iter()
            .map(|backend| 1 + backend.services.len())
            .sum(),
    );
    for backend in &input.backends {
        let backend_replicas = match backend.replicas {
            Some(0) => bail!(
                "backend {} asks for zero replicas: that is a missing reading, not a topology",
                backend.name
            ),
            Some(fixed) => fixed.min(HA_TARGET_SERVERS),
            None => replicas,
        };
        docs.push(stateful_set(input, backend, backend_replicas)?);
        for service in &backend.services {
            docs.push(service_object(input, backend, service)?);
        }
    }
    Ok(docs)
}

/// Render the documents as one multi-document YAML stream.
pub fn render_stateful_yaml(input: &StatefulRenderInput) -> Result<String> {
    let docs = render_stateful_backends(input)?;
    let mut out = String::new();
    for doc in docs {
        out.push_str("---\n");
        out.push_str(&serde_yaml::to_string(&doc)?);
    }
    Ok(out)
}

fn stateful_set(
    input: &StatefulRenderInput,
    backend: &BackendSpec,
    replicas: usize,
) -> Result<Value> {
    validate(backend)?;
    let labels = labels(backend);
    let selector = selector_labels(backend);
    let pod_labels = template_labels(backend);
    let mut pod_spec = Mapping::new();
    let mut containers = vec![container(backend)];
    containers.extend(backend.sidecars.iter().map(sidecar_container));
    pod_spec.insert(s("containers"), Value::Sequence(containers));
    if !backend.init_containers.is_empty() {
        pod_spec.insert(
            s("initContainers"),
            Value::Sequence(
                backend
                    .init_containers
                    .iter()
                    .map(sidecar_container)
                    .collect(),
            ),
        );
    }
    if !backend.empty_dir_volumes.is_empty() {
        let volumes = backend
            .empty_dir_volumes
            .iter()
            .map(|volume| {
                let mut empty_dir = Mapping::new();
                if let Some(limit) = &volume.size_limit {
                    empty_dir.insert(s("sizeLimit"), s(limit));
                }
                mapping(vec![
                    ("name", s(&volume.name)),
                    ("emptyDir", Value::Mapping(empty_dir)),
                ])
            })
            .collect();
        pod_spec.insert(s("volumes"), Value::Sequence(volumes));
    }
    if backend.anti_affinity {
        pod_spec.insert(
            s("affinity"),
            mapping(vec![(
                "podAntiAffinity",
                mapping(vec![(
                    "preferredDuringSchedulingIgnoredDuringExecution",
                    Value::Sequence(vec![mapping(vec![
                        ("weight", Value::Number(100.into())),
                        (
                            "podAffinityTerm",
                            mapping(vec![
                                (
                                    "labelSelector",
                                    mapping(vec![(
                                        "matchLabels",
                                        mapping(vec![(
                                            cog_core::topology::LABEL_NAME,
                                            s(&backend.app_name),
                                        )]),
                                    )]),
                                ),
                                ("topologyKey", s("kubernetes.io/hostname")),
                            ]),
                        ),
                    ])]),
                )]),
            )]),
        );
    }
    if !input.node_selector.is_empty() {
        let mut selector = Mapping::new();
        for (key, value) in &input.node_selector {
            selector.insert(s(key), s(value));
        }
        pod_spec.insert(s("nodeSelector"), Value::Mapping(selector));
    }

    let template = mapping(vec![
        ("metadata", mapping(vec![("labels", pod_labels)])),
        ("spec", Value::Mapping(pod_spec)),
    ]);
    let volume_claim = volume_claim_template(
        backend,
        backend
            .storage_class
            .as_deref()
            .or(input.storage_class.as_deref()),
    );

    let mut spec = mapping_map(vec![
        ("serviceName", s(&backend.service_name)),
        ("replicas", Value::Number(replicas.into())),
        ("selector", mapping(vec![("matchLabels", selector)])),
        ("template", template),
        ("volumeClaimTemplates", Value::Sequence(vec![volume_claim])),
    ]);
    if !backend.pod_management_policy.is_empty() {
        spec.insert(s("podManagementPolicy"), s(&backend.pod_management_policy));
    }

    Ok(mapping(vec![
        ("apiVersion", s("apps/v1")),
        ("kind", s("StatefulSet")),
        ("metadata", metadata(input, backend, labels)),
        ("spec", Value::Mapping(spec)),
    ]))
}

fn service_object(
    input: &StatefulRenderInput,
    backend: &BackendSpec,
    service: &BackendService,
) -> Result<Value> {
    validate(backend)?;
    let labels = labels(backend);
    let ports = service
        .port_names
        .iter()
        .map(|name| {
            backend
                .ports
                .iter()
                .find(|port| &port.name == name)
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "service {} names unknown port {} on backend {}",
                        service.name,
                        name,
                        backend.name
                    )
                })
        })
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .map(|port| {
            mapping(vec![
                ("name", s(&port.name)),
                ("port", Value::Number(port.port.into())),
                ("targetPort", s(&port.name)),
                ("protocol", s("TCP")),
            ])
        })
        .collect::<Vec<_>>();
    let mut spec = mapping_map(vec![
        ("type", s("ClusterIP")),
        ("selector", labels.clone()),
        ("ports", Value::Sequence(ports)),
    ]);
    if service.headless {
        spec.insert(s("clusterIP"), s("None"));
        if service.publish_not_ready_addresses {
            spec.insert(s("publishNotReadyAddresses"), Value::Bool(true));
        }
    }
    Ok(mapping(vec![
        ("apiVersion", s("v1")),
        ("kind", s("Service")),
        (
            "metadata",
            mapping(vec![
                ("name", s(&service.name)),
                ("namespace", s(&input.namespace)),
                ("labels", labels),
            ]),
        ),
        ("spec", Value::Mapping(spec)),
    ]))
}

fn container(backend: &BackendSpec) -> Value {
    let ports = backend
        .ports
        .iter()
        .map(|port| {
            mapping(vec![
                ("name", s(&port.name)),
                ("containerPort", Value::Number(port.port.into())),
                ("protocol", s("TCP")),
            ])
        })
        .collect();
    let mut container = mapping_map(vec![
        ("name", s(&backend.app_name)),
        ("image", s(&backend.image)),
        ("imagePullPolicy", s("IfNotPresent")),
        ("ports", Value::Sequence(ports)),
        ("startupProbe", probe_value(&backend.probes.startup)),
        ("livenessProbe", probe_value(&backend.probes.liveness)),
        ("readinessProbe", probe_value(&backend.probes.readiness)),
        ("resources", backend.resources.clone()),
        ("volumeMounts", mounts_value(backend)),
    ]);
    if !backend.env.is_empty() {
        container.insert(
            s("env"),
            Value::Sequence(backend.env.iter().map(env_value).collect()),
        );
    }
    if !backend.command.is_empty() {
        container.insert(
            s("command"),
            Value::Sequence(backend.command.iter().map(s).collect()),
        );
    }
    if !backend.args.is_empty() {
        container.insert(
            s("args"),
            Value::Sequence(backend.args.iter().map(s).collect()),
        );
    }
    Value::Mapping(container)
}

fn sidecar_container(sidecar: &SidecarSpec) -> Value {
    let ports: Vec<Value> = sidecar
        .ports
        .iter()
        .map(|port| {
            mapping(vec![
                ("name", s(&port.name)),
                ("containerPort", Value::Number(port.port.into())),
                ("protocol", s("TCP")),
            ])
        })
        .collect();
    let mut container = mapping_map(vec![
        ("name", s(&sidecar.name)),
        ("image", s(&sidecar.image)),
        ("imagePullPolicy", s(sidecar.image_pull_policy)),
    ]);
    if !sidecar.resources.is_null() {
        container.insert(s("resources"), sidecar.resources.clone());
    }
    if !ports.is_empty() {
        container.insert(s("ports"), Value::Sequence(ports));
    }
    if let Some(probe) = &sidecar.startup_probe {
        container.insert(s("startupProbe"), probe_value(probe));
    }
    if let Some(probe) = &sidecar.liveness_probe {
        container.insert(s("livenessProbe"), probe_value(probe));
    }
    if let Some(probe) = &sidecar.readiness_probe {
        container.insert(s("readinessProbe"), probe_value(probe));
    }
    if !sidecar.mounts.is_empty() {
        container.insert(
            s("volumeMounts"),
            Value::Sequence(sidecar.mounts.iter().map(volume_mount).collect()),
        );
    }
    if !sidecar.env.is_empty() {
        container.insert(
            s("env"),
            Value::Sequence(sidecar.env.iter().map(env_value).collect()),
        );
    }
    if !sidecar.command.is_empty() {
        container.insert(
            s("command"),
            Value::Sequence(sidecar.command.iter().map(s).collect()),
        );
    }
    if !sidecar.args.is_empty() {
        container.insert(
            s("args"),
            Value::Sequence(sidecar.args.iter().map(s).collect()),
        );
    }
    Value::Mapping(container)
}

fn mounts_value(backend: &BackendSpec) -> Value {
    let mut mounts = vec![mapping(vec![
        ("name", s("data")),
        ("mountPath", s(&backend.mount_path)),
    ])];
    mounts.extend(backend.extra_mounts.iter().map(volume_mount));
    Value::Sequence(mounts)
}

fn volume_mount(mount: &VolumeMount) -> Value {
    let mut entry = mapping_map(vec![
        ("name", s(&mount.name)),
        ("mountPath", s(&mount.mount_path)),
    ]);
    if mount.read_only {
        entry.insert(s("readOnly"), Value::Bool(true));
    }
    Value::Mapping(entry)
}

fn env_value(env: &EnvVar) -> Value {
    let mut entry = mapping_map(vec![("name", s(&env.name))]);
    if let Some(secret) = &env.secret_key_ref {
        entry.insert(
            s("valueFrom"),
            mapping(vec![(
                "secretKeyRef",
                mapping(vec![("name", s(&secret.name)), ("key", s(&secret.key))]),
            )]),
        );
    } else if let Some(field_path) = &env.field_path {
        entry.insert(
            s("valueFrom"),
            mapping(vec![(
                "fieldRef",
                mapping(vec![("fieldPath", s(field_path))]),
            )]),
        );
    } else {
        entry.insert(s("value"), s(&env.value));
    }
    Value::Mapping(entry)
}

fn volume_claim_template(backend: &BackendSpec, storage_class: Option<&str>) -> Value {
    let mut spec = mapping_map(vec![
        ("accessModes", Value::Sequence(vec![s("ReadWriteOnce")])),
        (
            "resources",
            mapping(vec![(
                "requests",
                mapping(vec![("storage", s(&backend.storage))]),
            )]),
        ),
    ]);
    if let Some(storage_class) = storage_class {
        spec.insert(s("storageClassName"), s(storage_class));
    }
    // 数据库那一个组件的卷带标签：按标签选卷的那一侧（备份/恢复的写者）不必知道
    // 序数拼出来的 claim 名，也不必有人把那个名字写进代码。
    let mut claim_metadata = mapping_map(vec![("name", s("data"))]);
    if backend.component == "database" {
        claim_metadata.insert(
            s("labels"),
            mapping(vec![(
                cog_core::topology::LABEL_DATABASE_VOLUME,
                s(cog_core::topology::DATABASE_VOLUME_LABEL_VALUE),
            )]),
        );
    }
    mapping(vec![
        ("metadata", Value::Mapping(claim_metadata)),
        ("spec", Value::Mapping(spec)),
    ])
}

pub(crate) fn probe_value(probe: &Probe) -> Value {
    let action = match &probe.action {
        ProbeAction::Http { path, port } => (
            "httpGet",
            mapping(vec![("path", s(path)), ("port", s(port))]),
        ),
        ProbeAction::Exec { command } => (
            "exec",
            mapping(vec![(
                "command",
                Value::Sequence(command.iter().map(s).collect()),
            )]),
        ),
        ProbeAction::Tcp { port } => ("tcpSocket", mapping(vec![("port", s(port))])),
    };
    mapping(vec![
        action,
        (
            "initialDelaySeconds",
            Value::Number(probe.initial_delay_seconds.into()),
        ),
        ("periodSeconds", Value::Number(probe.period_seconds.into())),
        (
            "timeoutSeconds",
            Value::Number(probe.timeout_seconds.into()),
        ),
        (
            "failureThreshold",
            Value::Number(probe.failure_threshold.into()),
        ),
    ])
}

fn metadata(input: &StatefulRenderInput, backend: &BackendSpec, labels: Value) -> Value {
    mapping(vec![
        ("name", s(&backend.name)),
        ("namespace", s(&input.namespace)),
        ("labels", labels),
    ])
}

fn labels(backend: &BackendSpec) -> Value {
    mapping(vec![
        (cog_core::topology::LABEL_NAME, s(&backend.app_name)),
        (cog_core::topology::LABEL_COMPONENT, s(&backend.component)),
    ])
}

/// The selector that must match `spec.template.metadata.labels` and the live
/// StatefulSet's immutable `spec.selector`.
fn selector_labels(backend: &BackendSpec) -> Value {
    match &backend.legacy_app_selector {
        Some(app) => mapping(vec![("app", s(app))]),
        None => labels(backend),
    }
}

/// The pod template labels. A live StatefulSet with a legacy selector keeps
/// its `app` label so the immutable selector stays satisfied, and also
/// carries the standard labels so Services and policies selecting those find
/// the same pods.
fn template_labels(backend: &BackendSpec) -> Value {
    let mut labels = match labels(backend) {
        Value::Mapping(map) => map,
        _ => unreachable!("labels() always builds a mapping"),
    };
    if let Some(app) = &backend.legacy_app_selector {
        labels.insert(s("app"), s(app));
    }
    Value::Mapping(labels)
}

fn validate(backend: &BackendSpec) -> Result<()> {
    for (field, value) in [
        ("name", &backend.name),
        ("app_name", &backend.app_name),
        ("service_name", &backend.service_name),
        ("component", &backend.component),
        ("image", &backend.image),
        ("mount_path", &backend.mount_path),
        ("storage", &backend.storage),
    ] {
        if value.trim().is_empty() {
            bail!("backend {field} is empty");
        }
    }
    if backend.ports.is_empty() {
        bail!("backend {} has no ports", backend.name);
    }
    for sidecar in backend.sidecars.iter().chain(&backend.init_containers) {
        if sidecar.name.trim().is_empty() || sidecar.image.trim().is_empty() {
            bail!(
                "backend {} has a sidecar without name or image",
                backend.name
            );
        }
    }
    if !backend
        .services
        .iter()
        .any(|service| service.headless && service.name == backend.service_name)
    {
        bail!(
            "backend {} needs a headless service named {}",
            backend.name,
            backend.service_name
        );
    }
    for service in &backend.services {
        if service.name.trim().is_empty() {
            bail!("backend {} has a service with an empty name", backend.name);
        }
        if service.port_names.is_empty() {
            bail!("service {} has no ports", service.name);
        }
        for name in &service.port_names {
            if !backend.ports.iter().any(|port| &port.name == name) {
                bail!("service {} names unknown port {}", service.name, name);
            }
        }
    }
    Ok(())
}

fn s(value: impl Into<String>) -> Value {
    Value::String(value.into())
}

fn mapping(entries: Vec<(&str, Value)>) -> Value {
    Value::Mapping(mapping_map(entries))
}

fn mapping_map(entries: Vec<(&str, Value)>) -> Mapping {
    let mut map = Mapping::new();
    for (key, value) in entries {
        map.insert(s(key), value);
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backend(name: &str, component: &str) -> BackendSpec {
        BackendSpec {
            name: name.into(),
            app_name: name.into(),
            service_name: format!("{name}-headless"),
            component: component.into(),
            legacy_app_selector: None,
            image: format!("example/{name}:test"),
            command: Vec::new(),
            args: Vec::new(),
            env: Vec::new(),
            ports: vec![Port {
                name: "http".into(),
                port: 8080,
            }],
            mount_path: "/data".into(),
            storage: "10Gi".into(),
            storage_class: None,
            resources: value(
                r#"
                requests: { cpu: 100m, memory: 128Mi }
                limits: { cpu: 500m, memory: 512Mi }
                "#,
            ),
            probes: ProbeSet::http("/healthz", "http"),
            pod_management_policy: "Parallel".into(),
            anti_affinity: true,
            replicas: None,
            sidecars: Vec::new(),
            init_containers: Vec::new(),
            extra_mounts: Vec::new(),
            empty_dir_volumes: Vec::new(),
            services: vec![
                BackendService {
                    name: format!("{name}-headless"),
                    headless: true,
                    publish_not_ready_addresses: true,
                    port_names: vec!["http".into()],
                },
                BackendService {
                    name: format!("{name}-service"),
                    headless: false,
                    publish_not_ready_addresses: false,
                    port_names: vec!["http".into()],
                },
            ],
        }
    }

    fn input(ready_servers: usize) -> StatefulRenderInput {
        StatefulRenderInput {
            namespace: "cogneva".into(),
            ready_servers,
            storage_class: None,
            node_selector: BTreeMap::new(),
            backends: vec![backend("nats", "event-bus"), backend("qdrant", "vector-db")],
        }
    }

    fn value(yaml: &str) -> Value {
        serde_yaml::from_str(yaml).expect("fixture yaml")
    }

    fn json(doc: &Value) -> serde_json::Value {
        serde_json::to_value(doc).expect("yaml value is json-compatible")
    }

    #[test]
    fn a_legacy_selector_stays_on_the_statefulset_while_pods_carry_both_labels() {
        let mut legacy = input(1);
        legacy.backends = vec![{
            let mut backend = backend("redis-replica", "message-queue");
            backend.legacy_app_selector = Some("redis-replica".into());
            backend
        }];
        let docs = render_stateful_backends(&legacy).expect("render");
        let sts = docs
            .iter()
            .find(|doc| doc.get("kind").and_then(Value::as_str) == Some("StatefulSet"))
            .map(json)
            .expect("statefulset");
        assert_eq!(
            sts["spec"]["selector"]["matchLabels"],
            serde_json::json!({"app": "redis-replica"})
        );
        let labels = &sts["spec"]["template"]["metadata"]["labels"];
        assert_eq!(labels["app"], "redis-replica");
        assert_eq!(labels[cog_core::topology::LABEL_NAME], "redis-replica");
        assert_eq!(labels[cog_core::topology::LABEL_COMPONENT], "message-queue");
        let service = docs
            .iter()
            .find(|doc| doc.get("kind").and_then(Value::as_str) == Some("Service"))
            .map(json)
            .expect("service");
        assert_eq!(
            service["spec"]["selector"],
            serde_json::json!({
                cog_core::topology::LABEL_NAME: "redis-replica",
                cog_core::topology::LABEL_COMPONENT: "message-queue",
            })
        );
    }

    /// N120：数据库那一块卷带标签，别的有状态卷不带——按标签选卷的写者因此选不到缓存。
    #[test]
    fn only_the_database_claim_carries_the_database_volume_label() {
        let mut with_db = input(3);
        with_db.backends.push(backend("postgres", "database"));
        let docs = render_stateful_backends(&with_db).expect("render");
        let mut seen = 0;
        for doc in docs
            .iter()
            .filter(|doc| doc.get("kind").and_then(Value::as_str) == Some("StatefulSet"))
        {
            let rendered = json(doc);
            let name = rendered
                .pointer("/metadata/name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string();
            let label = rendered
                .pointer("/spec/volumeClaimTemplates/0/metadata/labels")
                .and_then(|labels| labels.get(cog_core::topology::LABEL_DATABASE_VOLUME))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            if name == "postgres" {
                assert_eq!(
                    label.as_deref(),
                    Some("true"),
                    "{name} claim must carry the label"
                );
                seen += 1;
            } else {
                assert!(
                    label.is_none(),
                    "{name} claim must not carry the database label"
                );
            }
        }
        assert_eq!(seen, 1, "exactly one database backend in the fixture");
    }

    #[test]
    fn replicas_follow_the_ready_server_reading() {
        for ready in 1..=3 {
            let docs = render_stateful_backends(&input(ready)).expect("render");
            for doc in docs
                .iter()
                .filter(|doc| doc.get("kind").and_then(Value::as_str) == Some("StatefulSet"))
            {
                assert_eq!(
                    json(doc)
                        .pointer("/spec/replicas")
                        .and_then(serde_json::Value::as_u64),
                    Some(ready as u64),
                    "ready={ready} must move every stateful replica"
                );
            }
        }
    }

    #[test]
    fn more_than_the_ha_target_is_capped() {
        let docs = render_stateful_backends(&input(9)).expect("render");
        for doc in docs
            .iter()
            .filter(|doc| doc.get("kind").and_then(Value::as_str) == Some("StatefulSet"))
        {
            assert_eq!(
                json(doc)
                    .pointer("/spec/replicas")
                    .and_then(serde_json::Value::as_u64),
                Some(HA_TARGET_SERVERS as u64)
            );
        }
    }

    #[test]
    fn zero_ready_servers_is_refused_not_rendered_as_zero() {
        let error = render_stateful_backends(&input(0)).expect_err("zero must fail");
        assert!(error.to_string().contains("unmeasured cluster"));
    }

    #[test]
    fn the_volume_is_a_claim_template_not_a_standalone_claim() {
        let docs = render_stateful_backends(&input(2)).expect("render");
        assert!(
            docs.iter()
                .all(|doc| doc.get("kind").and_then(Value::as_str) != Some("PersistentVolumeClaim")),
            "a standalone PVC is the static shape A44 removes"
        );
        for doc in docs
            .iter()
            .filter(|doc| doc.get("kind").and_then(Value::as_str) == Some("StatefulSet"))
        {
            let rendered = json(doc);
            let claims = rendered
                .pointer("/spec/volumeClaimTemplates")
                .and_then(serde_json::Value::as_array)
                .expect("volumeClaimTemplates");
            assert_eq!(claims.len(), 1);
            assert_eq!(
                claims[0]
                    .pointer("/metadata/name")
                    .and_then(serde_json::Value::as_str),
                Some("data")
            );
            assert!(
                claims[0].pointer("/spec/volumeMode").is_none(),
                "the claim template omits the API default, as the chart did"
            );
            assert!(
                claims[0]
                    .pointer("/spec/resources/requests/storage")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|size| !size.is_empty()),
                "the claim template must carry a storage request"
            );
        }
    }

    #[test]
    fn the_default_storage_class_is_omitted_and_a_named_one_is_set() {
        let mut input = input(1);
        let docs = render_stateful_backends(&input).expect("render");
        assert!(docs.iter().all(|doc| {
            json(doc)
                .pointer("/spec/volumeClaimTemplates/0/spec/storageClassName")
                .is_none()
        }));

        input.storage_class = Some("local-path".into());
        let docs = render_stateful_backends(&input).expect("render");
        for doc in docs
            .iter()
            .filter(|doc| doc.get("kind").and_then(Value::as_str) == Some("StatefulSet"))
        {
            assert_eq!(
                json(doc)
                    .pointer("/spec/volumeClaimTemplates/0/spec/storageClassName")
                    .and_then(serde_json::Value::as_str),
                Some("local-path")
            );
        }
    }

    #[test]
    fn placement_is_a_label_selector_never_a_node_name() {
        let mut input = input(1);
        input
            .node_selector
            .insert("cogneva.site".into(), "server".into());
        let docs = render_stateful_backends(&input).expect("render");
        for doc in docs
            .iter()
            .filter(|doc| doc.get("kind").and_then(Value::as_str) == Some("StatefulSet"))
        {
            assert_eq!(
                json(doc)
                    .pointer("/spec/template/spec/nodeSelector/cogneva.site")
                    .and_then(serde_json::Value::as_str),
                Some("server")
            );
        }
    }
}
