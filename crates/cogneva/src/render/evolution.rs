//! `cogneva-evolution`, ported into the renderer (A45), including its init
//! container `seed-source`. Both containers take the single image input.

use super::{
    security_gateway::{set_config_checksum, set_images, set_resources},
    Inputs, RenderError, PLACEMENT_LABEL,
};
use cog_core::topology::{EVOLUTION, LABEL_NAME, SECRET_INTERNAL};
use serde_json::{json, Value};

pub(crate) const STANDBY_NAME: &str = "evolution-standby";
const RECONCILE_NAME: &str = "evolution-standby-reconcile";
// cap: fixed — Kubernetes CronJob cadence for watching the advisory-lock lease;
// the observer is a short read+scale and the lease itself releases on TCP close.
const RECONCILE_SCHEDULE: &str = "* * * * *";
// cap: fixed — retain one completed and one failed reconcile Job so the last
// attempt's logs remain inspectable; completed reconcile Jobs are not state.
const RECONCILE_HISTORY_LIMIT: i64 = 1;
// cap: fixed — the reconcile tick runs one advisory-lock query and one scale
// PATCH; it uses the shared helper seeds in render/mod.rs so every-minute
// CronJob pods do not inherit the namespace's dynamic default CPU limit.

pub fn render(inputs: &Inputs) -> Result<Value, RenderError> {
    let mut doc = super::profile_shapes::shape(
        EVOLUTION,
        inputs.profile,
        &inputs.namespace,
        &inputs.image,
    )
    .ok_or_else(|| RenderError::Stateful("evolution shape missing for this profile".into()))?;
    doc["metadata"]["namespace"] = json!(inputs.namespace);
    set_images(&mut doc, &inputs.image);
    set_resources(&mut doc, EVOLUTION, inputs)?;
    set_config_checksum(&mut doc, inputs)?;
    Ok(doc)
}

/// Multi-site evolution standby plus its external reconciler.
///
/// The standby starts at zero replicas on a worker node with disposable local
/// workspace volumes; it waits on the same Postgres advisory lock the primary
/// holds (`hold`). The CronJob observes the lock from outside the lease holder:
/// while the primary lock is held it keeps the standby at zero, and once the
/// primary connection is gone it scales the standby to one; the standby then
/// acquires the lease and marks itself active so later ticks leave it alone.
pub fn standby_objects(inputs: &Inputs) -> Result<Vec<Value>, RenderError> {
    if inputs.profile != super::Profile::Multi {
        return Ok(Vec::new());
    }
    let mut doc = render(inputs)?;
    doc["metadata"]["name"] = json!(STANDBY_NAME);
    doc["metadata"]["annotations"] = json!({
        "cogneva.io/scaled-by": "evolution-standby-reconcile",
    });
    doc["metadata"]["labels"][LABEL_NAME] = json!(STANDBY_NAME);
    doc["spec"]["replicas"] = json!(0);
    doc["spec"]["selector"]["matchLabels"][LABEL_NAME] = json!(STANDBY_NAME);
    doc["spec"]["template"]["metadata"]["labels"][LABEL_NAME] = json!(STANDBY_NAME);
    let pod = doc["spec"]["template"]["spec"]
        .as_object_mut()
        .ok_or_else(|| RenderError::Stateful("evolution standby pod missing".into()))?;
    pod.remove("nodeSelector");
    pod.insert(
        "affinity".into(),
        json!({
            "nodeAffinity": {
                "requiredDuringSchedulingIgnoredDuringExecution": {
                    "nodeSelectorTerms": [{
                        "matchExpressions": [{
                            "key": PLACEMENT_LABEL,
                            "operator": "In",
                            "values": ["worker"],
                        }],
                    }],
                },
            },
        }),
    );
    if let Some(containers) = pod.get_mut("containers").and_then(Value::as_array_mut) {
        for container in containers {
            if let Some(env) = container.get_mut("env").and_then(Value::as_array_mut) {
                env.retain(|entry| {
                    !matches!(
                        entry.get("name").and_then(Value::as_str),
                        Some(cog_core::claim_footprint::CLAIM_ENV)
                            | Some(cog_core::claim_footprint::MOUNTS_ENV)
                            | Some(cog_reflection::registry_footprint::CLAIM_ENV)
                    )
                });
                for entry in env {
                    match entry.get("name").and_then(Value::as_str) {
                        Some(cog_core::env::EVOLUTION_LEASE_MODE) => entry["value"] = json!("wait"),
                        Some(cog_core::env::DEPLOYMENT_NAME_ENV) => {
                            entry["value"] = json!(STANDBY_NAME)
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    if let Some(volumes) = pod.get_mut("volumes").and_then(Value::as_array_mut) {
        for volume in volumes {
            match volume.get("name").and_then(Value::as_str) {
                Some("app-data") | Some("sandbox-data") => {
                    *volume = json!({
                        "name": volume["name"].clone(),
                        "emptyDir": {},
                    });
                }
                Some("git-remote") => {
                    *volume = json!({
                        "name": "git-remote",
                        "hostPath": {
                            "path": crate::render::git_mirror_host_path(),
                            "type": "DirectoryOrCreate",
                        },
                    });
                }
                _ => {}
            }
        }
    }

    let labels = super::labels(STANDBY_NAME, "reconcile");
    let namespace = inputs.namespace.as_str();
    let database_url = format!(
        "postgres://cog_app:$(APP_PASSWORD)@postgres.{namespace}.{}:5432/cogneva",
        cog_core::topology::CLUSTER_DOMAIN
    );
    let sa = json!({
        "apiVersion": "v1",
        "kind": "ServiceAccount",
        "metadata": {"name": RECONCILE_NAME, "namespace": namespace, "labels": labels},
    });
    let role = json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "Role",
        "metadata": {"name": RECONCILE_NAME, "namespace": namespace, "labels": labels},
        "rules": [{
            "apiGroups": ["apps"],
            "resources": ["deployments/scale"],
            "resourceNames": [STANDBY_NAME],
            "verbs": ["get", "patch", "update"],
        }],
    });
    let binding = json!({
        "apiVersion": "rbac.authorization.k8s.io/v1",
        "kind": "RoleBinding",
        "metadata": {"name": RECONCILE_NAME, "namespace": namespace, "labels": labels},
        "subjects": [{
            "kind": "ServiceAccount",
            "name": RECONCILE_NAME,
            "namespace": namespace,
        }],
        "roleRef": {
            "apiGroup": "rbac.authorization.k8s.io",
            "kind": "Role",
            "name": RECONCILE_NAME,
        },
    });
    let cronjob = json!({
        "apiVersion": "batch/v1",
        "kind": "CronJob",
        "metadata": {"name": RECONCILE_NAME, "namespace": namespace, "labels": labels},
        "spec": {
            "schedule": RECONCILE_SCHEDULE,
            "timeZone": super::defaults::CLUSTER_TIMEZONE,
            "concurrencyPolicy": "Forbid",
            "successfulJobsHistoryLimit": RECONCILE_HISTORY_LIMIT,
            "failedJobsHistoryLimit": RECONCILE_HISTORY_LIMIT,
            "jobTemplate": {
                "spec": {
                    "backoffLimit": 1,
                    "template": {
                        "metadata": {"labels": labels},
                        "spec": {
                            "restartPolicy": "Never",
                            "serviceAccountName": RECONCILE_NAME,
                            "securityContext": {
                                "runAsNonRoot": true,
                                "runAsUser": 1001,
                                "runAsGroup": 1001,
                            },
                            "containers": [{
                                "name": "reconcile",
                                "image": inputs.image,
                                "imagePullPolicy": "Always",
                                "args": ["evolution-standby-reconcile"],
                                "resources": {
                                    "requests": {
                                        "cpu": super::AUX_CPU_REQUEST_SEED,
                                        "memory": super::AUX_MEMORY_REQUEST_SEED,
                                    },
                                    "limits": {
                                        "cpu": super::AUX_CPU_LIMIT_SEED,
                                        "memory": super::AUX_MEMORY_LIMIT_SEED,
                                    },
                                },
                                "env": [
                                    {"name": "TZ", "value": super::defaults::CLUSTER_TIMEZONE},
                                    {
                                        "name": "APP_PASSWORD",
                                        "valueFrom": {"secretKeyRef": {
                                            "name": SECRET_INTERNAL,
                                            "key": "app-password",
                                        }},
                                    },
                                    {"name": cog_core::env::DATABASE_URL, "value": database_url},
                                ],
                            }],
                        },
                    },
                },
            },
        },
    });
    Ok(vec![doc, sa, role, binding, cronjob])
}

#[cfg(test)]
mod tests {
    use super::super::{fixture_limit_range, fixture_workload_resources, Inputs, Profile};
    use super::*;

    #[test]
    fn the_multi_profile_mounts_the_rebuilt_v2_claims_and_drops_the_source_volume() {
        let mut inputs = Inputs {
            namespace: "cogneva".into(),
            profile: Profile::Multi,
            ready_servers: 3,
            image: "registry.example.invalid/cogneva:main-abc123".into(),
            secrets_create: false,
            gateway_max_replicas: 2,
            security_gateway_max_replicas: 2,
            limit_range: fixture_limit_range(),
            workload_resources: fixture_workload_resources(),
            topology: Default::default(),
            config: crate::render::fixture_config(),
            raw: false,
        };
        for profile in [Profile::Single, Profile::Standard] {
            inputs.profile = profile;
            let doc = render(&inputs).unwrap();
            let pod = &doc["spec"]["template"]["spec"];
            assert!(
                pod["volumes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v["name"] == "source"),
                "{profile:?} keeps the source volume"
            );
        }
        inputs.profile = Profile::Multi;
        let doc = render(&inputs).unwrap();
        let pod = &doc["spec"]["template"]["spec"];
        let mut claims: Vec<(String, String)> = pod["volumes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| {
                Some((
                    v["name"].as_str()?.to_string(),
                    v["persistentVolumeClaim"]["claimName"]
                        .as_str()?
                        .to_string(),
                ))
            })
            .collect();
        claims.sort();
        assert_eq!(
            claims,
            vec![
                (
                    "app-data".to_string(),
                    "cogneva-evolution-v2-data".to_string()
                ),
                (
                    "git-remote".to_string(),
                    "cogneva-git-remote-v2".to_string()
                ),
                (
                    "sandbox-data".to_string(),
                    "cogneva-evolution-v2-sandbox".to_string()
                ),
            ]
        );
        assert!(!pod["volumes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["name"] == "source"));
        let env = pod["containers"][0]["env"].as_array().unwrap();
        let mounts = env
            .iter()
            .find(|e| e["name"] == "COGNEVA_DATA_VOLUME_MOUNTS")
            .unwrap()["value"]
            .as_str()
            .unwrap();
        assert!(mounts.contains("cogneva-evolution-v2-data=/var/lib/cogneva-data"));
        assert!(mounts.contains("cogneva-evolution-v2-sandbox=/opt/cogneva/sandbox"));
    }

    #[test]
    fn init_and_main_containers_both_take_the_single_image_input() {
        let inputs = Inputs {
            namespace: "other-ns".into(),
            profile: Profile::Multi,
            ready_servers: 2,
            image: "registry.example.invalid/cogneva:main-abc123".into(),
            secrets_create: false,
            gateway_max_replicas: 2,
            security_gateway_max_replicas: 2,
            limit_range: fixture_limit_range(),
            workload_resources: fixture_workload_resources(),
            topology: Default::default(),
            config: crate::render::fixture_config(),
            raw: false,
        };
        let doc = render(&inputs).unwrap();
        let pod = &doc["spec"]["template"]["spec"];
        assert_eq!(pod["containers"][0]["name"], "cogneva");
        assert_eq!(
            pod["containers"][0]["image"],
            "registry.example.invalid/cogneva:main-abc123"
        );
        assert_eq!(pod["initContainers"][0]["name"], "seed-source");
        assert_eq!(
            pod["initContainers"][0]["image"],
            "registry.example.invalid/cogneva:main-abc123"
        );
        assert_eq!(doc["metadata"]["namespace"], "other-ns");
    }
    #[test]
    fn multi_profile_renders_a_zero_replica_worker_standby_and_reconciler() {
        let inputs = Inputs {
            namespace: "cogneva".into(),
            profile: Profile::Multi,
            ready_servers: 3,
            image: "registry.example.invalid/cogneva:main-abc123".into(),
            secrets_create: false,
            gateway_max_replicas: 2,
            security_gateway_max_replicas: 2,
            limit_range: fixture_limit_range(),
            workload_resources: fixture_workload_resources(),
            topology: Default::default(),
            config: crate::render::fixture_config(),
            raw: false,
        };
        let objects = standby_objects(&inputs).unwrap();
        assert_eq!(objects.len(), 5);
        let standby = &objects[0];
        assert_eq!(standby["metadata"]["name"], "evolution-standby");
        assert_eq!(standby["spec"]["replicas"], 0);
        let pod = &standby["spec"]["template"]["spec"];
        assert_eq!(pod["hostNetwork"], true);
        assert_eq!(pod["dnsPolicy"], "ClusterFirstWithHostNet");
        assert_eq!(
            pod["affinity"]["nodeAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"]
                ["nodeSelectorTerms"][0]["matchExpressions"][0]["values"][0],
            "worker"
        );
        let env = pod["containers"][0]["env"].as_array().unwrap();
        assert!(env
            .iter()
            .any(|e| e["name"] == "COGNEVA_EVOLUTION_LEASE_MODE" && e["value"] == "wait"));
        let git = pod["volumes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == "git-remote")
            .expect("standby git-remote volume");
        let mirror_path = git["hostPath"]["path"].as_str().unwrap();
        assert!(
            mirror_path.ends_with("/git-mirror"),
            "standby rebuilds from the worker mirror, not {mirror_path}"
        );
        let cron = &objects[4];
        assert_eq!(cron["kind"], "CronJob");
        assert_eq!(
            cron["spec"]["jobTemplate"]["spec"]["template"]["spec"]["containers"][0]["args"][0],
            "evolution-standby-reconcile"
        );
        let resources =
            &cron["spec"]["jobTemplate"]["spec"]["template"]["spec"]["containers"][0]["resources"];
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
        let single = Inputs {
            profile: Profile::Single,
            ..inputs
        };
        assert!(standby_objects(&single).unwrap().is_empty());
    }
}
