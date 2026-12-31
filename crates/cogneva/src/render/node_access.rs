//! Per-node cluster access workload and its least-privilege identity.
//!
//! Every node needs to discover the control plane, the database Service and
//! task facts without an operator reaching a server node over SSH. The
//! DaemonSet below runs on every node (including nodes that join later) and
//! publishes a host-readable kubeconfig from its own projected token. Its
//! ServiceAccount is granted only cluster reads of discovery objects plus
//! `pods/exec` inside the delivery namespace, which is what locating Patroni
//! and reading the database URL from the application pod requires.

use super::{labels, Inputs};
use cog_core::env::NODE_NAME;
use cog_core::host::K3S_KUBELET_DROPIN_DIR;
use cog_core::paths::APP_DIR;
use cog_core::topology::{
    CLUSTER_DOMAIN, K8S_VERSION_LABEL, LOGS_LABEL, WORKLOAD_NAME as MAIN_WORKLOAD,
};
use serde_json::{json, Value};

use crate::node_access::{host_dir, RANCHER_K3S_DIR, ROOT_HOME_DIR};
use crate::node_access_discovery::{HEALTH_LIVE_PATH, HEALTH_PORT, HEALTH_READY_PATH};

/// Workload, ServiceAccount, Role and log-stream name for node access.
pub const WORKLOAD: &str = "cogneva-node-access";
const COMPONENT: &str = "node-access";
const TIMEZONE: &str = "Asia/Shanghai";

fn binary() -> String {
    format!("{APP_DIR}/cogneva")
}

fn loki_endpoint() -> String {
    format!("http://loki.monitoring.{CLUSTER_DOMAIN}:3100")
}

fn labels_for(component: &str) -> Value {
    labels(MAIN_WORKLOAD, component)
}

fn metadata(inputs: &Inputs, kind_component: &str) -> Value {
    json!({
        "name": WORKLOAD,
        "namespace": inputs.namespace,
        "labels": super::labels_with_managed_by(MAIN_WORKLOAD, kind_component)
    })
}

fn cluster_metadata(kind_component: &str) -> Value {
    json!({
        "name": WORKLOAD,
        "labels": super::labels_with_managed_by(MAIN_WORKLOAD, kind_component)
    })
}

fn service_account(inputs: &Inputs) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "ServiceAccount",
        "metadata": metadata(inputs, COMPONENT),
    })
}

fn cluster_role() -> Value {
    json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "ClusterRole",
        "metadata": cluster_metadata(COMPONENT),
        "rules": [
            {"apiGroups": [""], "resources": ["nodes"], "verbs": ["get", "list"]},
            {"apiGroups": [""], "resources": ["pods", "services", "endpoints", "namespaces", "events"], "verbs": ["get", "list"]},
            {"apiGroups": ["discovery.k8s.io"], "resources": ["endpointslices"], "verbs": ["get", "list"]},
            {"apiGroups": ["apps"], "resources": ["deployments", "statefulsets", "daemonsets"], "verbs": ["get", "list"]},
            {"apiGroups": ["batch"], "resources": ["jobs", "cronjobs"], "verbs": ["get", "list"]},
        ]
    })
}

fn cluster_role_binding(inputs: &Inputs) -> Value {
    json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "ClusterRoleBinding",
        "metadata": cluster_metadata(COMPONENT),
        "subjects": [{
            "kind": "ServiceAccount",
            "name": WORKLOAD,
            "namespace": inputs.namespace
        }],
        "roleRef": {
            "kind": "ClusterRole",
            "name": WORKLOAD,
            "apiGroup": "rbac.authorization.k8s.io"
        }
    })
}

fn role(inputs: &Inputs) -> Value {
    json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "Role",
        "metadata": metadata(inputs, COMPONENT),
        "rules": [
            {"apiGroups": [""], "resources": ["pods"], "verbs": ["get", "list"]},
            {"apiGroups": [""], "resources": ["pods/exec", "pods/log"], "verbs": ["create", "get"]},
        ]
    })
}

fn role_binding(inputs: &Inputs) -> Value {
    json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "RoleBinding",
        "metadata": metadata(inputs, COMPONENT),
        "subjects": [{
            "kind": "ServiceAccount",
            "name": WORKLOAD,
            "namespace": inputs.namespace
        }],
        "roleRef": {
            "kind": "Role",
            "name": WORKLOAD,
            "apiGroup": "rbac.authorization.k8s.io"
        }
    })
}

fn pod_labels() -> Value {
    let mut m = labels_for(COMPONENT);
    if let Value::Object(ref mut o) = m {
        o.insert(LOGS_LABEL.into(), json!("self"));
        o.insert(K8S_VERSION_LABEL.into(), json!(env!("CARGO_PKG_VERSION")));
    }
    m
}

fn daemonset(inputs: &Inputs) -> Value {
    json!({
        "apiVersion": "apps/v1",
        "kind": "DaemonSet",
        "metadata": {
            "name": WORKLOAD,
            "namespace": inputs.namespace,
            "labels": labels_for(COMPONENT)
        },
        "spec": {
            "selector": {"matchLabels": labels_for(COMPONENT)},
            "template": {
                "metadata": {"labels": pod_labels()},
                "spec": {
                    "serviceAccountName": WORKLOAD,
                    "automountServiceAccountToken": true,
                    "hostPID": true,
                    "securityContext": {
                        "runAsNonRoot": false,
                        "runAsUser": 0,
                        "runAsGroup": 0,
                        "seccompProfile": {"type": "RuntimeDefault"}
                    },
                    "containers": [container(inputs)],
                    "volumes": [
                        {"name": "node-access-root", "hostPath": {"path": host_dir(), "type": "DirectoryOrCreate"}},
                        {"name": "rancher-k3s", "hostPath": {"path": RANCHER_K3S_DIR, "type": "DirectoryOrCreate"}},
                        {"name": "root-home", "hostPath": {"path": ROOT_HOME_DIR, "type": "DirectoryOrCreate"}},
                        {"name": "kubelet-dropin", "hostPath": {"path": K3S_KUBELET_DROPIN_DIR, "type": "DirectoryOrCreate"}}
                    ],
                    "tolerations": [{"operator": "Exists"}]
                }
            }
        }
    })
}

fn container(inputs: &Inputs) -> Value {
    json!({
        "name": "node-access",
        "image": inputs.image,
        "imagePullPolicy": "Always",
        "command": [binary()],
        "args": ["node-access"],
        "env": [
            {"name": "TZ", "value": TIMEZONE},
            {"name": cog_observability::config::LOKI_ENABLED_ENV, "value": "true"},
            {"name": cog_observability::config::LOKI_ENDPOINT_ENV, "value": loki_endpoint()},
            {"name": NODE_NAME, "valueFrom": {"fieldRef": {"fieldPath": "spec.nodeName"}}}
        ],
        "ports": [{"name": "health", "containerPort": HEALTH_PORT, "protocol": "TCP"}],
        "startupProbe": {
            "httpGet": {"path": HEALTH_LIVE_PATH, "port": "health"},
            "failureThreshold": 30, "periodSeconds": 5, "timeoutSeconds": 5
        },
        "livenessProbe": {
            "httpGet": {"path": HEALTH_LIVE_PATH, "port": "health"},
            "failureThreshold": 6, "periodSeconds": 20, "timeoutSeconds": 10
        },
        "readinessProbe": {
            "httpGet": {"path": HEALTH_READY_PATH, "port": "health"},
            "failureThreshold": 6, "periodSeconds": 10, "timeoutSeconds": 10
        },
        "securityContext": {
            "privileged": true,
            "readOnlyRootFilesystem": true
        },
        "volumeMounts": [
            {"name": "node-access-root", "mountPath": host_dir()},
            {"name": "rancher-k3s", "mountPath": RANCHER_K3S_DIR},
            {"name": "root-home", "mountPath": ROOT_HOME_DIR},
            {"name": "kubelet-dropin", "mountPath": K3S_KUBELET_DROPIN_DIR}
        ]
    })
}

/// Render the node-access identity, permissions and per-node DaemonSet.
pub fn render(inputs: &Inputs) -> Vec<Value> {
    vec![
        service_account(inputs),
        cluster_role(),
        cluster_role_binding(inputs),
        role(inputs),
        role_binding(inputs),
        daemonset(inputs),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node_access::{
        root_kube_dir, CA_FILE, K3S_LINK_NAME, KUBECONFIG_FILE, ROOT_LINK_NAME,
    };
    use crate::node_access_discovery::STATUS_FILE;
    use crate::render::Profile;

    use crate::render::fixture_inputs_delivery as inputs;

    fn find<'a>(docs: &'a [Value], kind: &str) -> &'a Value {
        docs.iter()
            .find(|doc| doc["kind"] == kind)
            .unwrap_or_else(|| panic!("no {kind}"))
    }

    #[test]
    fn node_access_is_a_per_node_daemonset_that_can_join_future_nodes() {
        let docs = render(&inputs(Profile::Multi));
        let ds = find(&docs, "DaemonSet");
        assert_eq!(ds["metadata"]["name"], WORKLOAD);
        assert_eq!(ds["metadata"]["namespace"], "delivery-ns");
        let pod = &ds["spec"]["template"]["spec"];
        assert_eq!(pod["serviceAccountName"], WORKLOAD);
        assert_eq!(pod["automountServiceAccountToken"], true);
        assert!(
            pod.get("nodeSelector").is_none(),
            "must schedule on every node"
        );
        assert_eq!(pod["tolerations"], json!([{"operator": "Exists"}]));
        assert_eq!(pod["hostPID"], true);
        let container = &pod["containers"][0];
        assert_eq!(container["securityContext"]["privileged"], true);
        assert_eq!(container["args"], json!(["node-access"]));
        assert_eq!(container["image"], inputs(Profile::Multi).image);
        assert!(container["env"]
            .as_array()
            .unwrap()
            .iter()
            .any(|env| env["name"] == NODE_NAME));
        assert_eq!(container["ports"][0]["name"], "health");
        assert_eq!(container["ports"][0]["containerPort"], HEALTH_PORT);
        assert_eq!(
            container["readinessProbe"]["httpGet"]["path"],
            HEALTH_READY_PATH
        );
        assert_eq!(container["readinessProbe"]["httpGet"]["port"], "health");
        assert_eq!(
            container["livenessProbe"]["httpGet"]["path"],
            HEALTH_LIVE_PATH
        );
        assert_eq!(STATUS_FILE, "status.json");
    }

    #[test]
    fn the_mounts_reach_the_same_host_paths_the_binary_writes() {
        let docs = render(&inputs(Profile::Multi));
        let ds = find(&docs, "DaemonSet");
        let pod = &ds["spec"]["template"]["spec"];
        let mounts = pod["containers"][0]["volumeMounts"].as_array().unwrap();
        let mount_paths: Vec<_> = mounts
            .iter()
            .map(|mount| mount["mountPath"].as_str().unwrap())
            .collect();
        assert_eq!(
            mount_paths,
            vec![
                host_dir(),
                RANCHER_K3S_DIR.to_string(),
                ROOT_HOME_DIR.to_string(),
                K3S_KUBELET_DROPIN_DIR.to_string()
            ]
        );
        let volumes = pod["volumes"].as_array().unwrap();
        for (volume, expected) in volumes.iter().zip([
            host_dir(),
            RANCHER_K3S_DIR.to_string(),
            ROOT_HOME_DIR.to_string(),
            K3S_KUBELET_DROPIN_DIR.to_string(),
        ]) {
            assert_eq!(volume["hostPath"]["path"], expected);
            assert_eq!(volume["hostPath"]["type"], "DirectoryOrCreate");
        }
        assert!(root_kube_dir().starts_with(ROOT_HOME_DIR));
        assert_eq!(CA_FILE, "ca.crt");
        assert_eq!(KUBECONFIG_FILE, "kubeconfig");
        assert_eq!(K3S_LINK_NAME, "k3s.yaml");
        assert_eq!(ROOT_LINK_NAME, "config");
    }

    #[test]
    fn the_identity_can_discover_the_cluster_and_exec_inside_the_namespace_only() {
        let docs = render(&inputs(Profile::Multi));
        let sa = find(&docs, "ServiceAccount");
        assert_eq!(sa["metadata"]["name"], WORKLOAD);
        let cluster_role = find(&docs, "ClusterRole");
        assert!(cluster_role["metadata"].get("namespace").is_none());
        let rules = serde_json::to_string(&cluster_role["rules"]).unwrap();
        for resource in [
            "nodes",
            "pods",
            "services",
            "endpoints",
            "endpointslices",
            "statefulsets",
            "deployments",
        ] {
            assert!(
                rules.contains(resource),
                "missing read access to {resource}"
            );
        }
        assert!(!rules.contains("secrets"));
        assert!(!rules.contains("pods/exec"));
        let role = find(&docs, "Role");
        assert_eq!(role["metadata"]["namespace"], "delivery-ns");
        let role_rules = serde_json::to_string(&role["rules"]).unwrap();
        assert!(role_rules.contains("pods/exec"));
        let crb = find(&docs, "ClusterRoleBinding");
        assert!(crb["metadata"].get("namespace").is_none());
        assert_eq!(crb["subjects"][0]["name"], WORKLOAD);
        assert_eq!(crb["subjects"][0]["namespace"], "delivery-ns");
        let rb = find(&docs, "RoleBinding");
        assert_eq!(rb["subjects"][0]["name"], WORKLOAD);
        assert_eq!(rb["metadata"]["namespace"], "delivery-ns");
    }
}
