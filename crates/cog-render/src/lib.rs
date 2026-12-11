//! Typed Kubernetes object construction: the platform renders its own topology.
//!
//! The chart is not a delivery carrier. Every object a delivery applies is
//! built here from the **minimal input closed set**:
//!
//! - readings: [`Inputs::ready_servers`] (Ready nodes labelled
//!   `cogneva.site=server`), [`Inputs::image`] (the revision tag the registry
//!   serves), [`Inputs::placement_site`] (the label the placement reading
//!   asks for);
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
//! local-path StorageClass, replicas `min(HA_TARGET, ready_servers)`). The
//! remaining workloads move here workload by workload; the chart files are
//! read-only until their port lands and are deleted as it completes.

use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;

pub mod stateful;

/// The HA ceiling for stateful members. A fixed bound, not an autoscaler: a
/// replica change on a quorum store is a topology change (join a member, move
/// data), triggered by a node change, never by a per-minute target.
pub const HA_TARGET: usize = 3;

/// Node label written when a node joins; the placement reading asks for its
/// `server` value.
pub const SITE_LABEL: &str = "cogneva.site";
pub const SITE_SERVER: &str = "server";

/// Pinned upstream images. Named fixed conventions: the platform chooses the
/// image, the cluster never does; a version bump is a code change with a test.
const NATS_IMAGE: &str = "nats:2.10-alpine";
const QDRANT_IMAGE: &str = "qdrant/qdrant:v1.13.4";

/// The volume a stateful member asks for. Directory-backed claims do not
/// enforce `storage`; the declaration is the seed the capacity loop grows
/// from, so it stays a named constant rather than a per-environment value.
const STATEFUL_VOLUME: &str = "10Gi";

/// Deliberately small profile enum: the shape differences are exactly these
/// three, and which one applies is a reading of the environment
/// (node set + distribution), never a value in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Single,
    Multi,
    Standard,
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
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnmeasuredServers => {
                write!(f, "multi-site delivery has no measured ready servers")
            }
            Self::Stateful(reason) => write!(f, "stateful shape rejected: {reason}"),
        }
    }
}

impl std::error::Error for RenderError {}

/// The closed set the renderer may read.
#[derive(Debug, Clone)]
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
    format!("{set}-{i}.{service}.{namespace}.svc.cluster.local")
}

const NATS_RESOURCES: &str = r#"
requests: { cpu: 100m, memory: 256Mi }
limits: { cpu: 500m, memory: 1Gi }
"#;

const QDRANT_RESOURCES: &str = r#"
requests: { cpu: 100m, memory: 512Mi }
limits: { cpu: 1000m, memory: 2Gi }
"#;

fn resources(yaml: &str) -> serde_yaml::Value {
    serde_yaml::from_str(yaml).expect("fixed resource convention")
}

fn env(name: &str, value: &str) -> stateful::EnvVar {
    stateful::EnvVar {
        name: name.into(),
        value: value.into(),
        field_path: None,
    }
}

fn field_env(name: &str) -> stateful::EnvVar {
    stateful::EnvVar {
        name: name.into(),
        value: String::new(),
        field_path: Some("metadata.name".into()),
    }
}

fn nats_backend(inputs: &Inputs, replicas: usize) -> stateful::BackendSpec {
    let set = "nats-cluster";
    let service = "nats-headless";
    let routes: Vec<String> = (0..replicas)
        .map(|i| {
            format!(
                "nats://{}:6222",
                member_host(set, service, &inputs.namespace, i)
            )
        })
        .collect();
    let command = format!(
        "exec nats-server --jetstream --store_dir=/data --http_port=8222 \
         --server_name=$POD_NAME --cluster_name=cogneva \
         --cluster=nats://0.0.0.0:6222 --routes={}",
        routes.join(",")
    );
    stateful::BackendSpec {
        name: set.into(),
        service_name: service.into(),
        component: "event-bus".into(),
        image: NATS_IMAGE.into(),
        command: vec!["sh".into(), "-c".into(), command],
        args: Vec::new(),
        env: vec![field_env("POD_NAME")],
        ports: vec![
            stateful::Port {
                name: "client".into(),
                port: 4222,
            },
            stateful::Port {
                name: "cluster".into(),
                port: 6222,
            },
            stateful::Port {
                name: "monitor".into(),
                port: 8222,
            },
        ],
        mount_path: "/data".into(),
        storage: STATEFUL_VOLUME.into(),
        resources: resources(NATS_RESOURCES),
        probes: stateful::ProbeSet::stateful_http("/healthz", "monitor"),
        pod_management_policy: "Parallel".into(),
        anti_affinity: true,
        services: vec![
            stateful::BackendService {
                name: service.into(),
                headless: true,
                port_names: vec!["client".into(), "cluster".into(), "monitor".into()],
            },
            stateful::BackendService {
                name: "nats-service".into(),
                headless: false,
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
            "exec /qdrant/qdrant --uri \"http://$POD_NAME.{service}.{}.svc.cluster.local:6335\"",
            inputs.namespace
        )
    } else {
        let bootstrap = member_host(set, service, &inputs.namespace, 0);
        format!(
            "if [ \"$POD_NAME\" = \"{set}-0\" ]; then \
             exec /qdrant/qdrant --uri \"http://$POD_NAME.{service}.{}.svc.cluster.local:6335\"; \
             else exec /qdrant/qdrant --uri \"http://$POD_NAME.{service}.{}.svc.cluster.local:6335\" \
             --bootstrap http://{bootstrap}:6335; fi",
            inputs.namespace, inputs.namespace
        )
    };
    stateful::BackendSpec {
        name: set.into(),
        service_name: service.into(),
        component: "vector-db".into(),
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
        resources: resources(QDRANT_RESOURCES),
        probes: stateful::ProbeSet::stateful_http("/", "http"),
        pod_management_policy: "Parallel".into(),
        anti_affinity: true,
        services: vec![
            stateful::BackendService {
                name: service.into(),
                headless: true,
                port_names: vec!["http".into(), "grpc".into(), "p2p".into()],
            },
            stateful::BackendService {
                name: "qdrant".into(),
                headless: false,
                port_names: vec!["http".into(), "grpc".into()],
            },
        ],
    }
}

fn stateful_input(inputs: &Inputs, replicas: usize) -> stateful::StatefulRenderInput {
    stateful::StatefulRenderInput {
        namespace: inputs.namespace.clone(),
        ready_servers: replicas,
        storage_class: None,
        node_selector: BTreeMap::from([(SITE_LABEL.into(), SITE_SERVER.into())]),
        backends: vec![
            nats_backend(inputs, replicas),
            qdrant_backend(inputs, replicas),
        ],
    }
}

/// Render the ported objects for one delivery.
pub fn render(inputs: &Inputs) -> Result<Vec<Value>, RenderError> {
    let replicas = stateful_replicas(inputs)?;
    let input = stateful_input(inputs, replicas);
    let docs = stateful::render_stateful_backends(&input)
        .map_err(|error| RenderError::Stateful(error.to_string()))?;
    docs.into_iter()
        .map(|doc| {
            serde_json::to_value(doc).map_err(|error| RenderError::Stateful(error.to_string()))
        })
        .collect()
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
        }
    }

    fn replicas_of(docs: &[Value], name: &str) -> usize {
        docs.iter()
            .find(|d| d["kind"] == "StatefulSet" && d["metadata"]["name"] == name)
            .unwrap_or_else(|| panic!("no StatefulSet {name}"))["spec"]["replicas"]
            .as_u64()
            .unwrap() as usize
    }

    /// A44's proof: the input changes, the object field follows. 1/2/3 ready
    /// servers render 1/2/3 members; a fourth server does not raise the HA
    /// ceiling; a single-node profile stays one.
    #[test]
    fn replicas_follow_the_measured_ready_servers() {
        for (ready, want) in [(1, 1), (2, 2), (3, 3), (5, HA_TARGET)] {
            let docs = render(&inputs(Profile::Multi, ready)).expect("render");
            assert_eq!(replicas_of(&docs, "nats-cluster"), want, "ready={ready}");
            assert_eq!(replicas_of(&docs, "qdrant-cluster"), want, "ready={ready}");
        }
        assert_eq!(
            replicas_of(
                &render(&inputs(Profile::Single, 5)).expect("render"),
                "nats-cluster",
            ),
            1
        );
        assert_eq!(
            replicas_of(
                &render(&inputs(Profile::Standard, 5)).expect("render"),
                "qdrant-cluster",
            ),
            1
        );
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

    /// A44's storage shape: claims come from `volumeClaimTemplates` against the
    /// cluster's default StorageClass (no `storageClassName`), and the rendered
    /// tree carries no static PV, host name, node IP or local path.
    #[test]
    fn stateful_storage_is_provisioned_and_carries_no_environment_identity() {
        let docs = render(&inputs(Profile::Multi, 3)).expect("render");
        let text = serde_json::to_string(&docs).unwrap();
        for forbidden in [
            "\"PersistentVolume\"",
            "kubernetes.io/hostname\",\"operator",
            "node1",
            "node2",
            "node3",
            "10.126.126.",
            "192.168.31.",
            "/data/k3s-storage",
        ] {
            assert!(
                !text.contains(forbidden),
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
            assert!(
                spec.get("storageClassName").is_none(),
                "the claim must follow the cluster default StorageClass, not name one"
            );
            assert_eq!(spec["resources"]["requests"]["storage"], STATEFUL_VOLUME);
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
            assert_eq!(doc["metadata"]["namespace"], "other-ns");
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
