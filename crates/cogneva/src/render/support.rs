//! Namespace and storage-class support objects.
//!
//! The namespace is the delivery form itself. The retain StorageClass is a
//! k3s convention the stateful work depends on: local-path's own class deletes
//! its data with the claim, while a source checkout or a StatefulSet volume
//! must survive a reinstall. A standard Kubernetes cluster has no
//! `rancher.io/local-path` provisioner, so the class is not emitted there.

use serde_json::{json, Value};

use super::{Inputs, Profile};

const LOCAL_RETAIN_CLASS: &str = "cogneva-local-retain";
const LOCAL_PATH_PROVISIONER: &str = "rancher.io/local-path";

/// Render the support objects that do not depend on a workload reading.
pub fn render(inputs: &Inputs) -> Vec<Value> {
    let mut out = vec![namespace(inputs)];
    out.extend(service_accounts(inputs));
    out.extend(topology_reader(inputs));
    if inputs.profile != Profile::Standard {
        out.push(local_retain_class());
    }
    out
}

fn namespace(inputs: &Inputs) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "Namespace",
        "metadata": {
            "name": inputs.namespace,
            "labels": {
                "app.kubernetes.io/name": "cogneva",
                "app.kubernetes.io/managed-by": "cogneva-render"
            }
        }
    })
}

fn local_retain_class() -> Value {
    json!({
        "apiVersion": "storage.k8s.io/v1",
        "kind": "StorageClass",
        "metadata": {
            "name": LOCAL_RETAIN_CLASS,
            "labels": {
                "app.kubernetes.io/name": "cogneva",
                "app.kubernetes.io/component": "storage",
                "app.kubernetes.io/managed-by": "cogneva-render"
            }
        },
        "provisioner": LOCAL_PATH_PROVISIONER,
        "reclaimPolicy": "Retain",
        "volumeBindingMode": "WaitForFirstConsumer",
        "allowVolumeExpansion": true
    })
}

fn service_accounts(inputs: &Inputs) -> Vec<Value> {
    [
        ("cogneva", "gateway"),
        ("cogneva-evolution", "evolution"),
        ("cogneva-security-gateway", "security-gateway"),
    ]
    .into_iter()
    .map(|(name, component)| {
        json!({
            "apiVersion": "v1",
            "kind": "ServiceAccount",
            "metadata": {
                "name": name,
                "namespace": inputs.namespace,
                "labels": {
                    "app.kubernetes.io/name": "cogneva",
                    "app.kubernetes.io/component": component,
                    "app.kubernetes.io/managed-by": "cogneva-render"
                }
            }
        })
    })
    .collect()
}

fn topology_reader(inputs: &Inputs) -> Vec<Value> {
    let labels = json!({
        "app.kubernetes.io/name": "cogneva",
        "app.kubernetes.io/component": "gateway",
        "app.kubernetes.io/managed-by": "cogneva-render"
    });
    vec![
        json!({
            "apiVersion": "rbac.authorization.k8s.io/v1",
            "kind": "ClusterRole",
            "metadata": {
                "name": "cogneva-topology-reader",
                "labels": labels
            },
            "rules": [
                {"apiGroups": [""], "resources": ["nodes"], "verbs": ["get", "list"]},
                {"apiGroups": [""], "resources": ["pods"], "verbs": ["get", "list"]},
                {"apiGroups": ["metrics.k8s.io"], "resources": ["pods"], "verbs": ["get", "list"]},
                {"apiGroups": [""], "resources": ["resourcequotas", "limitranges"], "verbs": ["get", "list"]},
                {"apiGroups": ["apps"], "resources": ["deployments", "statefulsets", "daemonsets"], "verbs": ["get", "list"]},
                {"apiGroups": ["batch"], "resources": ["jobs", "cronjobs"], "verbs": ["get", "list"]},
                {"apiGroups": [""], "resources": ["events", "persistentvolumeclaims"], "verbs": ["get", "list"]},
                {"apiGroups": [""], "resources": ["services", "endpoints"], "verbs": ["get", "list"]}
            ]
        }),
        json!({
            "apiVersion": "rbac.authorization.k8s.io/v1",
            "kind": "ClusterRoleBinding",
            "metadata": {
                "name": "cogneva-topology-reader",
                "labels": labels
            },
            "subjects": [
                {"kind": "ServiceAccount", "name": "cogneva", "namespace": inputs.namespace},
                {"kind": "ServiceAccount", "name": "cogneva-evolution", "namespace": inputs.namespace}
            ],
            "roleRef": {
                "kind": "ClusterRole",
                "name": "cogneva-topology-reader",
                "apiGroup": "rbac.authorization.k8s.io"
            }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(profile: Profile) -> Inputs {
        Inputs {
            namespace: "delivery-ns".into(),
            profile,
            ready_servers: 1,
            image: "localhost:30500/cogneva:rev-42".into(),
            secrets_create: false,
            gateway_max_replicas: 1,
            security_gateway_max_replicas: 1,
        }
    }

    #[test]
    fn the_namespace_follows_the_delivery_form() {
        let docs = render(&inputs(Profile::Multi));
        let namespace = docs
            .iter()
            .find(|doc| doc["kind"] == "Namespace")
            .expect("namespace");
        assert_eq!(namespace["metadata"]["name"], "delivery-ns");
    }

    #[test]
    fn k3s_gets_a_retain_class_and_standard_kubernetes_does_not() {
        for profile in [Profile::Single, Profile::Multi] {
            let docs = render(&inputs(profile));
            let class = docs
                .iter()
                .find(|doc| doc["kind"] == "StorageClass")
                .expect("k3s retain class");
            assert_eq!(class["metadata"]["name"], LOCAL_RETAIN_CLASS);
            assert_eq!(class["provisioner"], LOCAL_PATH_PROVISIONER);
            assert_eq!(class["reclaimPolicy"], "Retain");
            assert_eq!(class["volumeBindingMode"], "WaitForFirstConsumer");
            assert_eq!(class["allowVolumeExpansion"], true);
        }
        let docs = render(&inputs(Profile::Standard));
        assert!(!docs.iter().any(|doc| doc["kind"] == "StorageClass"));
    }

    #[test]
    fn the_workload_service_accounts_follow_the_namespace() {
        let docs = render(&inputs(Profile::Multi));
        let accounts: Vec<_> = docs
            .iter()
            .filter(|doc| doc["kind"] == "ServiceAccount")
            .collect();
        assert_eq!(accounts.len(), 3);
        for account in accounts {
            assert_eq!(account["metadata"]["namespace"], "delivery-ns");
            assert!(account["metadata"]["name"]
                .as_str()
                .is_some_and(|name| name.starts_with("cogneva")));
        }
    }

    #[test]
    fn the_topology_reader_covers_nodes_pods_and_metrics() {
        let docs = render(&inputs(Profile::Multi));
        let role = docs
            .iter()
            .find(|doc| doc["kind"] == "ClusterRole")
            .expect("cluster role");
        let rules = role["rules"].as_array().expect("rules");
        let text = serde_json::to_string(rules).unwrap();
        for resource in ["nodes", "pods", "metrics.k8s.io", "resourcequotas"] {
            assert!(text.contains(resource), "topology reader misses {resource}");
        }
        let binding = docs
            .iter()
            .find(|doc| doc["kind"] == "ClusterRoleBinding")
            .expect("cluster role binding");
        for subject in binding["subjects"].as_array().expect("subjects") {
            assert_eq!(subject["namespace"], "delivery-ns");
        }
    }
}
