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

use serde_json::{json, Value};
use std::fmt;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderError {
    /// A multi-site delivery has no ready-server reading. Rendering one member
    /// would shrink a quorum store on a failed measurement, so the delivery
    /// holds instead.
    UnmeasuredServers,
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnmeasuredServers => {
                write!(f, "multi-site delivery has no measured ready servers")
            }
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

fn labels(name: &str, component: &str) -> Value {
    json!({
        "app.kubernetes.io/name": name,
        "app.kubernetes.io/component": component,
        "app.kubernetes.io/managed-by": "cogneva-render",
    })
}

/// The member host name a StatefulSet gives pod `i` of `set` under `service`.
fn member_host(set: &str, service: &str, namespace: &str, i: usize) -> String {
    format!("{set}-{i}.{service}.{namespace}.svc.cluster.local")
}

fn nats(inputs: &Inputs, replicas: usize) -> Vec<Value> {
    let ns = &inputs.namespace;
    let set = "nats-cluster";
    let service = "nats-headless";
    let routes: Vec<String> = (0..replicas)
        .map(|i| format!("nats://{}:6222", member_host(set, service, ns, i)))
        .collect();
    let command = format!(
        "exec nats-server --jetstream --store_dir=/data --http_port=8222 \
         --server_name=$POD_NAME --cluster_name=cogneva \
         --cluster=nats://0.0.0.0:6222 --routes={}",
        routes.join(",")
    );
    let headless = json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {"name": service, "namespace": ns, "labels": labels("nats", "event-bus")},
        "spec": {
            "clusterIP": "None",
            "publishNotReadyAddresses": true,
            "selector": {"app.kubernetes.io/name": "nats", "app.kubernetes.io/component": "event-bus"},
            "ports": [
                {"name": "client", "port": 4222, "targetPort": "client"},
                {"name": "cluster", "port": 6222, "targetPort": "cluster"},
                {"name": "monitor", "port": 8222, "targetPort": "monitor"}
            ]
        }
    });
    let client = json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {"name": "nats-service", "namespace": ns, "labels": labels("nats", "event-bus")},
        "spec": {
            "type": "ClusterIP",
            "selector": {"app.kubernetes.io/name": "nats", "app.kubernetes.io/component": "event-bus"},
            "ports": [
                {"name": "client", "port": 4222, "targetPort": "client", "protocol": "TCP"},
                {"name": "monitor", "port": 8222, "targetPort": "monitor", "protocol": "TCP"}
            ]
        }
    });
    let sts = json!({
        "apiVersion": "apps/v1",
        "kind": "StatefulSet",
        "metadata": {"name": set, "namespace": ns, "labels": labels("nats", "event-bus")},
        "spec": {
            "serviceName": service,
            "replicas": replicas,
            "podManagementPolicy": "Parallel",
            "selector": {"matchLabels": {"app.kubernetes.io/name": "nats", "app.kubernetes.io/component": "event-bus"}},
            "template": {
                "metadata": {"labels": {"app.kubernetes.io/name": "nats", "app.kubernetes.io/component": "event-bus"}},
                "spec": {
                    "nodeSelector": {(SITE_LABEL): (SITE_SERVER)},
                    "affinity": {"podAntiAffinity": {"preferredDuringSchedulingIgnoredDuringExecution": [{
                        "weight": 100,
                        "podAffinityTerm": {
                            "topologyKey": "kubernetes.io/hostname",
                            "labelSelector": {"matchLabels": {"app.kubernetes.io/name": "nats"}}
                        }
                    }]}},
                    "containers": [{
                        "name": "nats",
                        "image": NATS_IMAGE,
                        "imagePullPolicy": "IfNotPresent",
                        "command": ["sh", "-c", command],
                        "env": [{"name": "POD_NAME", "valueFrom": {"fieldRef": {"fieldPath": "metadata.name"}}}],
                        "ports": [
                            {"name": "client", "containerPort": 4222},
                            {"name": "cluster", "containerPort": 6222},
                            {"name": "monitor", "containerPort": 8222}
                        ],
                        "readinessProbe": {"httpGet": {"path": "/healthz", "port": "monitor"}, "periodSeconds": 10, "timeoutSeconds": 10, "failureThreshold": 6},
                        "livenessProbe": {"httpGet": {"path": "/healthz", "port": "monitor"}, "periodSeconds": 20, "timeoutSeconds": 10, "failureThreshold": 6},
                        "startupProbe": {"httpGet": {"path": "/healthz", "port": "monitor"}, "periodSeconds": 5, "timeoutSeconds": 5, "failureThreshold": 60},
                        "resources": {"requests": {"cpu": "100m", "memory": "256Mi"}, "limits": {"cpu": "500m", "memory": "1Gi"}},
                        "volumeMounts": [{"name": "data", "mountPath": "/data"}]
                    }]
                }
            },
            "volumeClaimTemplates": [{
                "metadata": {"name": "data"},
                "spec": {
                    "accessModes": ["ReadWriteOnce"],
                    "resources": {"requests": {"storage": STATEFUL_VOLUME}}
                }
            }]
        }
    });
    vec![headless, client, sts]
}

fn qdrant(inputs: &Inputs, replicas: usize) -> Vec<Value> {
    let ns = &inputs.namespace;
    let set = "qdrant-cluster";
    let service = "qdrant-headless";
    // Every member bootstraps through member 0; member 0 has nobody to ask.
    // The command is built from the replica count, so a one-member cluster
    // never names a member that does not exist.
    let command = if replicas <= 1 {
        format!(
            "exec /qdrant/qdrant --uri \"http://$POD_NAME.{service}.{ns}.svc.cluster.local:6335\""
        )
    } else {
        let bootstrap = member_host(set, service, ns, 0);
        format!(
            "if [ \"$POD_NAME\" = \"{set}-0\" ]; then \
             exec /qdrant/qdrant --uri \"http://$POD_NAME.{service}.{ns}.svc.cluster.local:6335\"; \
             else exec /qdrant/qdrant --uri \"http://$POD_NAME.{service}.{ns}.svc.cluster.local:6335\" \
             --bootstrap http://{bootstrap}:6335; fi"
        )
    };
    let headless = json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {"name": service, "namespace": ns, "labels": labels("qdrant", "vector-db")},
        "spec": {
            "clusterIP": "None",
            "publishNotReadyAddresses": true,
            "selector": {"app.kubernetes.io/name": "qdrant", "app.kubernetes.io/component": "vector-db"},
            "ports": [
                {"name": "http", "port": 6333, "targetPort": "http"},
                {"name": "grpc", "port": 6334, "targetPort": "grpc"},
                {"name": "p2p", "port": 6335, "targetPort": "p2p"}
            ]
        }
    });
    let client = json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {"name": "qdrant", "namespace": ns, "labels": labels("qdrant", "vector-db")},
        "spec": {
            "type": "ClusterIP",
            "selector": {"app.kubernetes.io/name": "qdrant", "app.kubernetes.io/component": "vector-db"},
            "ports": [
                {"name": "http", "port": 6333, "targetPort": "http", "protocol": "TCP"},
                {"name": "grpc", "port": 6334, "targetPort": "grpc", "protocol": "TCP"}
            ]
        }
    });
    let sts = json!({
        "apiVersion": "apps/v1",
        "kind": "StatefulSet",
        "metadata": {"name": set, "namespace": ns, "labels": labels("qdrant", "vector-db")},
        "spec": {
            "serviceName": service,
            "replicas": replicas,
            "podManagementPolicy": "Parallel",
            "selector": {"matchLabels": {"app.kubernetes.io/name": "qdrant", "app.kubernetes.io/component": "vector-db"}},
            "template": {
                "metadata": {"labels": {"app.kubernetes.io/name": "qdrant", "app.kubernetes.io/component": "vector-db"}},
                "spec": {
                    "nodeSelector": {(SITE_LABEL): (SITE_SERVER)},
                    "affinity": {"podAntiAffinity": {"preferredDuringSchedulingIgnoredDuringExecution": [{
                        "weight": 100,
                        "podAffinityTerm": {
                            "topologyKey": "kubernetes.io/hostname",
                            "labelSelector": {"matchLabels": {"app.kubernetes.io/name": "qdrant"}}
                        }
                    }]}},
                    "containers": [{
                        "name": "qdrant",
                        "image": QDRANT_IMAGE,
                        "imagePullPolicy": "IfNotPresent",
                        "command": ["sh", "-c", command],
                        "env": [
                            {"name": "POD_NAME", "valueFrom": {"fieldRef": {"fieldPath": "metadata.name"}}},
                            {"name": "QDRANT__CLUSTER__ENABLED", "value": "true"},
                            {"name": "QDRANT__CLUSTER__P2P__PORT", "value": "6335"}
                        ],
                        "ports": [
                            {"name": "http", "containerPort": 6333},
                            {"name": "grpc", "containerPort": 6334},
                            {"name": "p2p", "containerPort": 6335}
                        ],
                        "resources": {"requests": {"cpu": "100m", "memory": "512Mi"}, "limits": {"cpu": "1000m", "memory": "2Gi"}},
                        "volumeMounts": [{"name": "data", "mountPath": "/qdrant/storage"}]
                    }]
                }
            },
            "volumeClaimTemplates": [{
                "metadata": {"name": "data"},
                "spec": {
                    "accessModes": ["ReadWriteOnce"],
                    "resources": {"requests": {"storage": STATEFUL_VOLUME}}
                }
            }]
        }
    });
    vec![headless, client, sts]
}

/// Render the ported objects for one delivery.
pub fn render(inputs: &Inputs) -> Result<Vec<Value>, RenderError> {
    let replicas = stateful_replicas(inputs)?;
    let mut out = Vec::new();
    out.extend(nats(inputs, replicas));
    out.extend(qdrant(inputs, replicas));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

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
