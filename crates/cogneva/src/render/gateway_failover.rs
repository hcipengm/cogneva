//! Request-face failover controller objects (multi-site only).
//!
//! The CronJob runs on the worker site and re-points the `cogneva` Service at
//! the edge replica while no server-side gateway Pod is ready. The objects
//! carry no credentials: the controller only reads Pod readiness and patches
//! the one Service selector.

use serde_json::{json, Value};

use super::{Inputs, Profile};

const NAME: &str = "cogneva-gateway-failover";
const SCHEDULE: &str = "* * * * *";
// cap: fixed — retain one completed and one failed reconcile Job so the last attempt's logs remain inspectable; completed reconcile Jobs are not state.
const HISTORY_LIMIT: i64 = 1;

pub fn objects(inputs: &Inputs) -> Vec<Value> {
    if inputs.profile != Profile::Multi {
        return Vec::new();
    }
    let ns = inputs.namespace.as_str();
    let labels = super::labels(NAME, "failover");
    let service_account = json!({
        "apiVersion": "v1",
        "kind": "ServiceAccount",
        "metadata": {"name": NAME, "namespace": ns, "labels": labels},
    });
    let role = json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "Role",
        "metadata": {"name": NAME, "namespace": ns, "labels": labels},
        "rules": [
            {"apiGroups": [""], "resources": ["pods"], "verbs": ["get", "list"]},
            {
                "apiGroups": [""],
                "resources": ["services"],
                "resourceNames": [cog_core::topology::WORKLOAD_NAME],
                "verbs": ["get", "patch"]
            }
        ],
    });
    let binding = json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "RoleBinding",
        "metadata": {"name": NAME, "namespace": ns, "labels": labels},
        "subjects": [{"kind": "ServiceAccount", "name": NAME, "namespace": ns}],
        "roleRef": {"apiGroup": "rbac.authorization.k8s.io", "kind": "Role", "name": NAME},
    });
    let cluster_role = json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "ClusterRole",
        "metadata": {"name": NAME, "labels": labels},
        "rules": [{"apiGroups": [""], "resources": ["nodes"], "verbs": ["get", "list"]}],
    });
    let cluster_binding = json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "ClusterRoleBinding",
        "metadata": {"name": NAME, "labels": labels},
        "subjects": [{"kind": "ServiceAccount", "name": NAME, "namespace": ns}],
        "roleRef": {"apiGroup": "rbac.authorization.k8s.io", "kind": "ClusterRole", "name": NAME},
    });
    let cronjob = json!({
        "apiVersion": "batch/v1",
        "kind": "CronJob",
        "metadata": {"name": NAME, "namespace": ns, "labels": labels},
        "spec": {
            "schedule": SCHEDULE,
            "timeZone": super::defaults::CLUSTER_TIMEZONE,
            "concurrencyPolicy": "Forbid",
            "successfulJobsHistoryLimit": HISTORY_LIMIT,
            "failedJobsHistoryLimit": HISTORY_LIMIT,
            "jobTemplate": {
                "spec": {
                    "backoffLimit": 1,
                    "template": {
                        "metadata": {"labels": labels},
                        "spec": {
                            "restartPolicy": "Never",
                            "serviceAccountName": NAME,
                            "nodeSelector": {super::PLACEMENT_LABEL: super::SITE_WORKER},
                            "securityContext": {
                                "runAsNonRoot": true,
                                "runAsUser": 1001,
                                "runAsGroup": 1001,
                            },
                            "containers": [{
                                "name": "reconcile",
                                "image": inputs.image,
                                "imagePullPolicy": "Always",
                                "args": ["gateway-failover-reconcile"],
                                "env": [{"name": "TZ", "value": super::defaults::CLUSTER_TIMEZONE}],
                            }],
                        },
                    },
                },
            },
        },
    });
    vec![
        service_account,
        role,
        binding,
        cluster_role,
        cluster_binding,
        cronjob,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(profile: Profile) -> Inputs {
        Inputs {
            namespace: "delivery-ns".into(),
            profile,
            ready_servers: 3,
            image: "localhost:30500/cogneva:rev-42".into(),
            secrets_create: false,
            gateway_max_replicas: 1,
            security_gateway_max_replicas: 1,
            topology: Default::default(),
            config: crate::render::fixture_config(),
        }
    }

    #[test]
    fn multi_site_gets_the_failover_controller_and_single_site_does_not() {
        assert!(objects(&inputs(Profile::Single)).is_empty());
        let docs = objects(&inputs(Profile::Multi));
        let cron = docs
            .iter()
            .find(|d| d["kind"] == "CronJob")
            .expect("cronjob");
        assert_eq!(cron["spec"]["schedule"], SCHEDULE);
        assert_eq!(
            cron["spec"]["jobTemplate"]["spec"]["template"]["spec"]["containers"][0]["args"][0],
            "gateway-failover-reconcile"
        );
        assert_eq!(
            cron["spec"]["jobTemplate"]["spec"]["template"]["spec"]["nodeSelector"]
                [super::super::PLACEMENT_LABEL],
            super::super::SITE_WORKER
        );
        let role = docs.iter().find(|d| d["kind"] == "Role").expect("role");
        let text = serde_json::to_string(role).unwrap();
        assert!(text.contains("services"));
        assert!(text.contains("pods"));
        let cluster = docs
            .iter()
            .find(|d| d["kind"] == "ClusterRole")
            .expect("clusterrole");
        assert_eq!(cluster["rules"][0]["resources"][0], "nodes");
    }
}
