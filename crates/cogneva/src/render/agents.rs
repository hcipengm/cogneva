//! Per-node readers: the host ledger, the claim store and the process census.
//!
//! These are DaemonSets, so their shape is the node set itself: one pod on
//! every node, with a fixed command, a read-only host mount and the node name
//! taken from the downward API. The only delivery values that reach them are
//! the namespace and the revision image; the ports, paths, probe timings and
//! resource seeds are named conventions in this module.

use super::labels;
use super::Inputs;
use cog_core::topology::LOGS_LABEL;
use serde_json::{json, Value};

use cog_core::env::NODE_NAME;
use cog_core::paths::APP_DIR;
use cog_core::topology::{CLUSTER_DOMAIN, K8S_VERSION_LABEL};
use cog_observability::claim_store as claim_env;
use cog_observability::host_ledger as host_ledger_env;
use cog_observability::image_store as image_env;

fn binary() -> String {
    format!("{APP_DIR}/cogneva")
}
fn loki_endpoint() -> String {
    format!("http://loki.monitoring.{CLUSTER_DOMAIN}:3100")
}
// cap: fixed — the claim-store scrape port the Service endpoint and the scraper both name.
const AGENT_PORT: u16 = 9100;
const TIMEZONE: &str = "Asia/Shanghai";

const HOST_CGROUP_PATH: &str = "/sys/fs/cgroup";
const HOST_CGROUP_MOUNT: &str = "/host/cgroup";
const PROCESS_CENSUS_MOUNT: &str = crate::process_census::DEFAULT_ROOT;

const CLAIM_STORAGE_ROOT: &str = "/var/lib/rancher/k3s/storage";
const CLAIM_STORAGE_MOUNT: &str = "/host/storage";
const CONTAINERD_ROOT: &str = "/var/lib/rancher/k3s/agent/containerd";
const CONTAINERD_MOUNT: &str = "/host/containerd";
pub(crate) const PODMAN_ROOT: &str = "/var/lib/containers";
const PODMAN_MOUNT: &str = "/host/podman";
pub(crate) const BUILDAH_ROOT: &str = "/var/lib/cogneva-buildah";
const BUILDAH_MOUNT: &str = "/host/buildah";

// cap: fixed — the per-node reader resource envelope shared with the other
// tiny helper workloads; see the AUX_* seeds in render/mod.rs. Acting on the
// measured OOM floor, not a dial: an undeclared worker would inherit the
// namespace LimitRange's dynamic default limit and charge the quota a
// multi-core limit per node.

/// Render every per-node reader. They intentionally have no replica count:
/// a DaemonSet's count is the set of schedulable nodes, which is a reading the
/// scheduler takes, not a value a delivery chooses.
pub fn render(inputs: &Inputs) -> Vec<Value> {
    let mut out = Vec::new();
    // The standard profile does not enable claim-store (chart: claimStore.enabled=false).
    if inputs.profile != super::Profile::Standard {
        out.push(claim_store(inputs));
    }
    out.push(host_ledger(inputs));
    out.push(process_census(inputs));
    out
}

/// The scrape endpoints for the two readers that expose `/metrics`. Both are
/// headless: a normal ClusterIP would hand the scraper one virtual address and
/// hide the per-node pods the DaemonSets exist to create. The endpoint name
/// `http` is part of the discovery contract, and `process-census` has no
/// Service because it pushes its readings instead of serving a scrape port.
pub fn services(inputs: &Inputs) -> Vec<Value> {
    let mut out = Vec::new();
    if inputs.profile != super::Profile::Standard {
        out.push(reader_service(inputs, "cogneva-claim-store", "claim-store"));
    }
    out.push(reader_service(inputs, "cogneva-host-ledger", "host-ledger"));
    out
}

fn reader_service(inputs: &Inputs, name: &str, component: &str) -> Value {
    let selector = object_labels(component);
    json!({
        "apiVersion": "v1",
        "kind": "Service",
        "metadata": {
            "name": name,
            "namespace": inputs.namespace,
            "labels": selector,
        },
        "spec": {
            "type": "ClusterIP",
            "clusterIP": "None",
            "selector": selector,
            "ports": [{
                "name": "http",
                "port": AGENT_PORT,
                "targetPort": "http",
                "protocol": "TCP",
            }],
        },
    })
}

fn claim_store(inputs: &Inputs) -> Value {
    let name = "cogneva-claim-store";
    let component = "claim-store";
    json!({
        "apiVersion": "apps/v1",
        "kind": "DaemonSet",
        "metadata": {
            "name": name,
            "namespace": inputs.namespace,
            "labels": object_labels(component),
            "annotations": {"cogneva.io/startup-policy": "measured"}
        },
        "spec": {
            "selector": {"matchLabels": selector_labels(component)},
            "template": {
                "metadata": {"labels": pod_labels(component)},
                "spec": {
                    "automountServiceAccountToken": false,
                    "securityContext": {
                        "runAsNonRoot": false,
                        "runAsUser": 0,
                        "runAsGroup": 0,
                        "seccompProfile": {"type": "RuntimeDefault"}
                    },
                    "containers": [claim_store_container(inputs)],
                    "volumes": claim_store_volumes(),
                    "tolerations": [{"operator": "Exists"}]
                }
            }
        }
    })
}

fn claim_store_container(inputs: &Inputs) -> Value {
    json!({
        "name": "claim-store",
        "image": inputs.image,
        "imagePullPolicy": "Always",
        "command": [binary()],
        "args": ["claim-store"],
        "env": [
            env("TZ", TIMEZONE),
            env(cog_observability::config::LOKI_ENABLED_ENV, "true"),
            env(cog_observability::config::LOKI_ENDPOINT_ENV, loki_endpoint()),
            env(crate::claim_store::PORT_ENV, AGENT_PORT.to_string()),
            env(claim_env::ROOT_ENV, CLAIM_STORAGE_MOUNT),
            env(image_env::ROOTS_ENV, format!("containerd={CONTAINERD_MOUNT},podman={PODMAN_MOUNT},buildah={BUILDAH_MOUNT}")),
            field_env(NODE_NAME, "spec.nodeName")
        ],
        "ports": [port("http", AGENT_PORT)],
        "startupProbe": http_probe("/health/live", 120),
        "livenessProbe": http_probe_at("/health/live", 6, 20, 10),
        "readinessProbe": http_probe_at("/health/ready", 6, 10, 10),
        "resources": {
            "requests": {"cpu": "10m", "memory": "32Mi"},
            "limits": {"cpu": "1", "memory": "2Gi"}
        },
        "securityContext": {
            "allowPrivilegeEscalation": false,
            "readOnlyRootFilesystem": true,
            "capabilities": {"drop": ["ALL"], "add": ["DAC_READ_SEARCH"]}
        },
        "volumeMounts": [
            read_only_mount("storage-root", CLAIM_STORAGE_MOUNT),
            read_only_mount("image-store-root", CONTAINERD_MOUNT),
            read_only_mount("image-store-podman", PODMAN_MOUNT),
            read_only_mount("image-store-buildah", BUILDAH_MOUNT)
        ]
    })
}

fn claim_store_volumes() -> Value {
    json!([
        {"name": "storage-root", "hostPath": {"path": CLAIM_STORAGE_ROOT, "type": "Directory"}},
        {"name": "image-store-root", "hostPath": {"path": CONTAINERD_ROOT, "type": "Directory"}},
        {"name": "image-store-podman", "hostPath": {"path": PODMAN_ROOT, "type": "DirectoryOrCreate"}},
        {"name": "image-store-buildah", "hostPath": {"path": BUILDAH_ROOT, "type": "DirectoryOrCreate"}}
    ])
}

fn host_ledger(inputs: &Inputs) -> Value {
    let name = "cogneva-host-ledger";
    let component = "host-ledger";
    json!({
        "apiVersion": "apps/v1",
        "kind": "DaemonSet",
        "metadata": {
            "name": name,
            "namespace": inputs.namespace,
            "labels": object_labels(component)
        },
        "spec": {
            "selector": {"matchLabels": selector_labels(component)},
            "template": {
                "metadata": {"labels": pod_labels(component)},
                "spec": {
                    "securityContext": {
                        "runAsNonRoot": true,
                        "runAsUser": 65534,
                        "runAsGroup": 65534,
                        "seccompProfile": {"type": "RuntimeDefault"}
                    },
                    "containers": [host_ledger_container(inputs)],
                    "volumes": [host_cgroup_volume()],
                    "tolerations": [{"operator": "Exists"}]
                }
            }
        }
    })
}

fn host_ledger_container(inputs: &Inputs) -> Value {
    json!({
        "name": "host-ledger",
        "image": inputs.image,
        "imagePullPolicy": "Always",
        "command": [binary()],
        "args": ["host-ledger"],
        "env": [
            env("TZ", TIMEZONE),
            env(cog_observability::config::LOKI_ENABLED_ENV, "true"),
            env(cog_observability::config::LOKI_ENDPOINT_ENV, loki_endpoint()),
            env(crate::host_ledger::PORT_ENV, AGENT_PORT.to_string()),
            env(host_ledger_env::ROOT_ENV, HOST_CGROUP_MOUNT),
            field_env(NODE_NAME, "spec.nodeName")
        ],
        "ports": [port("http", AGENT_PORT)],
        "startupProbe": http_probe("/health/live", 60),
        "livenessProbe": http_probe_at("/health/live", 6, 20, 10),
        "readinessProbe": http_probe_at("/health/ready", 6, 10, 10),
        "resources": {
            "requests": {"cpu": super::AUX_CPU_REQUEST_SEED, "memory": super::AUX_MEMORY_REQUEST_SEED},
            "limits": {"cpu": super::AUX_CPU_LIMIT_SEED, "memory": super::AUX_MEMORY_LIMIT_SEED}
        },
        "securityContext": {
            "allowPrivilegeEscalation": false,
            "readOnlyRootFilesystem": true,
            "capabilities": {"drop": ["ALL"]}
        },
        "volumeMounts": [read_only_mount("host-cgroup", HOST_CGROUP_MOUNT)]
    })
}

fn process_census(inputs: &Inputs) -> Value {
    let name = "cogneva-process-census";
    let component = "process-census";
    let mut labels = pod_labels(component);
    labels["cogneva.io/readings-delivery"] = json!("push");
    labels[K8S_VERSION_LABEL] = json!(env!("CARGO_PKG_VERSION"));
    json!({
        "apiVersion": "apps/v1",
        "kind": "DaemonSet",
        "metadata": {
            "name": name,
            "namespace": inputs.namespace,
            "labels": object_labels(component)
        },
        "spec": {
            "selector": {"matchLabels": selector_labels(component)},
            "template": {
                "metadata": {"labels": labels},
                "spec": {
                    "hostPID": true,
                    "automountServiceAccountToken": false,
                    "securityContext": {
                        "runAsNonRoot": true,
                        "runAsUser": 65534,
                        "runAsGroup": 65534,
                        "seccompProfile": {"type": "RuntimeDefault"}
                    },
                    "containers": [process_census_container(inputs)],
                    "volumes": [host_cgroup_volume()],
                    "tolerations": [{"operator": "Exists"}]
                }
            }
        }
    })
}

fn process_census_container(inputs: &Inputs) -> Value {
    json!({
        "name": "process-census",
        "image": inputs.image,
        "imagePullPolicy": "Always",
        "command": [binary()],
        "args": ["process-census"],
        "env": [
            env("TZ", TIMEZONE),
            env(cog_observability::config::LOKI_ENABLED_ENV, "true"),
            env(cog_observability::config::LOKI_ENDPOINT_ENV, loki_endpoint()),
            env(crate::process_census::ROOT_ENV, PROCESS_CENSUS_MOUNT),
            field_env(NODE_NAME, "spec.nodeName")
        ],
        "resources": {
            "requests": {"cpu": super::AUX_CPU_REQUEST_SEED, "memory": super::AUX_MEMORY_REQUEST_SEED},
            "limits": {"cpu": super::AUX_CPU_LIMIT_SEED, "memory": super::AUX_MEMORY_LIMIT_SEED}
        },
        "securityContext": {
            "allowPrivilegeEscalation": false,
            "readOnlyRootFilesystem": true,
            "capabilities": {"drop": ["ALL"]}
        },
        "volumeMounts": [read_only_mount("host-cgroup", PROCESS_CENSUS_MOUNT)]
    })
}

fn object_labels(component: &str) -> Value {
    json!(labels("cogneva", component))
}

fn selector_labels(component: &str) -> Value {
    json!(labels("cogneva", component))
}

fn pod_labels(component: &str) -> Value {
    let mut m = labels("cogneva", component);
    if let Value::Object(ref mut o) = m {
        o.insert(LOGS_LABEL.into(), json!("self"));
        o.insert(K8S_VERSION_LABEL.into(), json!(env!("CARGO_PKG_VERSION")));
    }
    m
}

fn env(name: &str, value: impl Into<String>) -> Value {
    json!({"name": name, "value": value.into()})
}

fn field_env(name: &str, field_path: &str) -> Value {
    json!({"name": name, "valueFrom": {"fieldRef": {"fieldPath": field_path}}})
}

fn port(name: &str, port: u16) -> Value {
    json!({"name": name, "containerPort": port, "protocol": "TCP"})
}

fn http_probe(path: &str, failure_threshold: u32) -> Value {
    http_probe_at(path, failure_threshold, 5, 5)
}

fn http_probe_at(path: &str, failure_threshold: u32, period: u32, timeout: u32) -> Value {
    json!({
        "httpGet": {"path": path, "port": "http"},
        "failureThreshold": failure_threshold,
        "periodSeconds": period,
        "timeoutSeconds": timeout
    })
}

fn read_only_mount(name: &str, mount_path: &str) -> Value {
    json!({"name": name, "mountPath": mount_path, "readOnly": true})
}

fn host_cgroup_volume() -> Value {
    json!({"name": "host-cgroup", "hostPath": {"path": HOST_CGROUP_PATH, "type": "Directory"}})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Profile;

    fn inputs() -> Inputs {
        Inputs {
            namespace: "delivery-ns".into(),
            profile: Profile::Multi,
            ready_servers: 2,
            image: "localhost:30500/cogneva:rev-42".into(),
            secrets_create: false,
            gateway_max_replicas: 3,
            security_gateway_max_replicas: 2,
            limit_range: crate::render::fixture_limit_range(),
            workload_resources: crate::render::fixture_workload_resources(),
            topology: Default::default(),
            config: crate::render::fixture_config(),
            raw: false,
        }
    }

    #[test]
    fn the_three_per_node_readers_are_one_daemonset_each() {
        let docs = render(&inputs());
        let names: Vec<_> = docs
            .iter()
            .map(|doc| doc["metadata"]["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "cogneva-claim-store",
                "cogneva-host-ledger",
                "cogneva-process-census"
            ]
        );
        for doc in docs {
            assert_eq!(doc["kind"], "DaemonSet");
            assert_eq!(doc["metadata"]["namespace"], "delivery-ns");
            assert_eq!(
                doc["spec"]["template"]["spec"]["containers"][0]["image"],
                "localhost:30500/cogneva:rev-42"
            );
            assert_eq!(
                doc["spec"]["template"]["spec"]["tolerations"][0]["operator"],
                "Exists"
            );
        }
    }

    #[test]
    fn the_two_reader_services_are_headless_scrape_endpoints() {
        let docs = services(&inputs());
        let names: Vec<_> = docs
            .iter()
            .map(|doc| doc["metadata"]["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["cogneva-claim-store", "cogneva-host-ledger"]);
        for doc in docs {
            assert_eq!(doc["kind"], "Service");
            assert_eq!(doc["metadata"]["namespace"], "delivery-ns");
            assert_eq!(doc["spec"]["type"], "ClusterIP");
            assert_eq!(doc["spec"]["clusterIP"], "None");
            assert_eq!(doc["spec"]["selector"], doc["metadata"]["labels"]);
            assert_eq!(doc["spec"]["ports"][0]["name"], "http");
            assert_eq!(doc["spec"]["ports"][0]["port"], AGENT_PORT);
            assert_eq!(doc["spec"]["ports"][0]["targetPort"], "http");
        }
    }

    #[test]
    fn the_claim_store_keeps_only_the_privilege_its_walk_needs() {
        let docs = render(&inputs());
        let claim = docs
            .iter()
            .find(|doc| doc["metadata"]["name"] == "cogneva-claim-store")
            .expect("claim store");
        let pod = &claim["spec"]["template"]["spec"];
        assert_eq!(pod["securityContext"]["runAsUser"], 0);
        let container = &pod["containers"][0];
        assert_eq!(
            container["securityContext"]["capabilities"]["drop"],
            json!(["ALL"])
        );
        assert_eq!(
            container["securityContext"]["capabilities"]["add"],
            json!(["DAC_READ_SEARCH"])
        );
        let mounts = container["volumeMounts"].as_array().unwrap();
        assert!(mounts.iter().all(|mount| mount["readOnly"] == true));
        assert!(mounts
            .iter()
            .any(|mount| mount["mountPath"] == CLAIM_STORAGE_MOUNT));
    }

    #[test]
    fn the_process_census_reads_host_pids_without_a_service_account() {
        let docs = render(&inputs());
        let census = docs
            .iter()
            .find(|doc| doc["metadata"]["name"] == "cogneva-process-census")
            .expect("process census");
        let pod = &census["spec"]["template"]["spec"];
        assert_eq!(pod["hostPID"], true);
        assert_eq!(pod["automountServiceAccountToken"], false);
        assert_eq!(
            census["spec"]["template"]["metadata"]["labels"]["cogneva.io/readings-delivery"],
            "push"
        );
        let resources = &pod["containers"][0]["resources"];
        assert_eq!(
            resources["limits"]["cpu"],
            crate::render::AUX_CPU_LIMIT_SEED
        );
        assert_eq!(
            resources["limits"]["memory"],
            crate::render::AUX_MEMORY_LIMIT_SEED
        );
        assert_eq!(
            resources["requests"]["cpu"],
            crate::render::AUX_CPU_REQUEST_SEED
        );
        assert_eq!(
            resources["requests"]["memory"],
            crate::render::AUX_MEMORY_REQUEST_SEED
        );
    }

    #[test]
    fn the_host_ledger_mount_is_read_only_and_takes_the_node_name_from_the_api() {
        let docs = render(&inputs());
        let ledger = docs
            .iter()
            .find(|doc| doc["metadata"]["name"] == "cogneva-host-ledger")
            .expect("host ledger");
        let container = &ledger["spec"]["template"]["spec"]["containers"][0];
        assert_eq!(container["volumeMounts"][0]["mountPath"], HOST_CGROUP_MOUNT);
        assert_eq!(container["volumeMounts"][0]["readOnly"], true);
        let node_env = container["env"]
            .as_array()
            .unwrap()
            .iter()
            .find(|env| env["name"] == "COGNEVA_NODE_NAME")
            .expect("node name env");
        assert_eq!(
            node_env["valueFrom"]["fieldRef"]["fieldPath"],
            "spec.nodeName"
        );
    }
}
