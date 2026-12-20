//! The writer registry's own backup job.
//!
//! The writer's claim is a local-path RWO volume on the writer's node. The
//! package backup runs on the evolution pod's node and cannot mount it across
//! nodes, so this is a separate CronJob that mounts the claim and runs on the
//! writer's node. Placement follows the writer pod by label (and therefore the
//! claim's node affinity), never a node name.
//!
//! The job archives the registry store and streams it to the object store that
//! already serves this deployment (SeaweedFS S3). The archive and its manifest
//! carry the digest and the object key; retention stays the registry GC's job,
//! distinct from backup retention.

use super::network_policies::LOKI_PUSH_PORT;
use cog_core::topology::CLUSTER_DOMAIN;
use serde_json::{json, Value};

use super::{labels as object_labels, Inputs, PLACEMENT_LABEL, SITE_SERVER, WORKLOAD_NAME};
use cog_core::env::{
    IMAGE_REF, REGISTRY_BACKUP_CLAIM, REGISTRY_BACKUP_ID, REGISTRY_BACKUP_PREFIX,
    REGISTRY_BACKUP_ROOT,
};
use cog_core::paths::CONFIG_DIR;
use cog_core::topology::{
    COMPONENT_REGISTRY, CONFIG_CONFIGMAP, REGISTRY_BACKUP, REGISTRY_CLAIM, SECRET_INTERNAL,
};

pub(crate) const WRITER_CLAIM: &str = REGISTRY_CLAIM;
const REGISTRY_ROOT_MOUNT: &str = "/registry-data";

// cap: fixed — the daily package backup is at 03:17 UTC; this run follows it by
// half an hour so the two jobs do not compete for the writer node's disk.
const BACKUP_SCHEDULE: &str = "47 3 * * *";
// cap: fixed — the backup window is expressed in UTC by the deployment's
// backup convention, not by the node's local time.
const BACKUP_TIME_ZONE: &str = "Etc/UTC";
// cap: fixed — the same missed-schedule window as the package backup: a late
// run is still the same nightly archive, and the controller records a miss
// after this.
// wall: waits for the CronJob controller to start a missed scheduled run / a miss past this deadline is recorded as a missed schedule and not started / resumes at the next nightly schedule.
const STARTING_DEADLINE_SECONDS: u32 = 1800;
// cap: fixed — two successful runs are enough to compare last night with the
// night before; failures keep three so a repeat cause remains visible.
const SUCCESSFUL_JOBS_HISTORY: u32 = 2;
// cap: fixed — one more failed run than successful ones: a repeat failure and
// the last success beside it are the pair a reader compares.
const FAILED_JOBS_HISTORY: u32 = 3;
// cap: fixed — one retry: the next schedule is the real retry; a retry string
// would only hit the same failed upload.
const BACKOFF_LIMIT: u32 = 1;

// cap: fixed — the cluster LimitRange seed convention for one container:
// by default request 50m/64Mi and limit 500m/512Mi are the declared resources of a unit;
// the backup job declares the same seed shape and streams the archive while
// the object store keeps the bytes.
const BACKUP_CPU_REQUEST: &str = "50m";
const BACKUP_MEMORY_REQUEST: &str = "64Mi";
const BACKUP_CPU_LIMIT: &str = "500m";
const BACKUP_MEMORY_LIMIT: &str = "512Mi";

pub fn render(inputs: &Inputs) -> Result<Vec<Value>, super::RenderError> {
    let checksum = super::configmaps::config_checksum(inputs)?;
    let labels = object_labels(REGISTRY_BACKUP, "registry-backup");
    let mut pod_labels = labels.clone();
    if let Some(map) = pod_labels.as_object_mut() {
        map.insert(cog_core::topology::LOGS_LABEL.into(), json!("self"));
    }
    let writer_labels = object_labels(WORKLOAD_NAME, COMPONENT_REGISTRY);
    let env = json!([

        {"name": "TZ", "value": super::defaults::CLUSTER_TIMEZONE},
        {"name": cog_core::env::LOKI_ENABLED_ENV, "value": "true"},
        {"name": cog_core::env::LOKI_ENDPOINT_ENV, "value": format!("http://loki.monitoring.{CLUSTER_DOMAIN}:{LOKI_PUSH_PORT}")},
        {"name": REGISTRY_BACKUP_ROOT, "value": REGISTRY_ROOT_MOUNT},
        {"name": REGISTRY_BACKUP_CLAIM, "value": WRITER_CLAIM},
        {"name": REGISTRY_BACKUP_ID, "valueFrom": {"fieldRef": {
            "fieldPath": "metadata.labels['job-name']",
        }}},
        {"name": REGISTRY_BACKUP_PREFIX, "value": "registry-backups"},
        {"name": cog_core::paths::CONFIG_PATH_ENV, "value": super::config_file_path()},
        {"name": IMAGE_REF, "value": inputs.image},
        {"name": "S3_ACCESS_KEY", "valueFrom": {"secretKeyRef": {
            "name": SECRET_INTERNAL, "key": "s3-access-key",
        }}},
        {"name": "S3_SECRET_KEY", "valueFrom": {"secretKeyRef": {
            "name": SECRET_INTERNAL, "key": "s3-secret-key",
        }}},
    ]);
    let cronjob = json!({
        "apiVersion": "batch/v1",
        "kind": "CronJob",
        "metadata": {
            "name": REGISTRY_BACKUP,
            "namespace": inputs.namespace,
            "labels": labels,
        },
        "spec": {
            "schedule": BACKUP_SCHEDULE,
            "timeZone": BACKUP_TIME_ZONE,
            "concurrencyPolicy": "Forbid",
            "startingDeadlineSeconds": STARTING_DEADLINE_SECONDS,
            "successfulJobsHistoryLimit": SUCCESSFUL_JOBS_HISTORY,
            "failedJobsHistoryLimit": FAILED_JOBS_HISTORY,
            "jobTemplate": {
                "spec": {
                    "backoffLimit": BACKOFF_LIMIT,
                    "template": {
                        "metadata": {
                            "labels": pod_labels,
                            "annotations": {"checksum/config": checksum},
                        },
                        "spec": {
                            "restartPolicy": "Never",
                            "nodeSelector": {PLACEMENT_LABEL: SITE_SERVER},
                            "affinity": {
                                "podAffinity": {
                                    "requiredDuringSchedulingIgnoredDuringExecution": [{
                                        "labelSelector": {"matchLabels": writer_labels},
                                        "topologyKey": "kubernetes.io/hostname",
                                    }]
                                }
                            },
                            "securityContext": {
                                "runAsNonRoot": true,
                                "runAsUser": 1001,
                                "runAsGroup": 1001,
                            },
                            "containers": [{
                                "name": "registry-backup",
                                "image": inputs.image,
                                "imagePullPolicy": "Always",
                                "args": ["registry-backup"],
                                "env": env,

                                "resources": {
                                    "requests": {
                                        "cpu": BACKUP_CPU_REQUEST,
                                        "memory": BACKUP_MEMORY_REQUEST,
                                    },
                                    "limits": {
                                        "cpu": BACKUP_CPU_LIMIT,
                                        "memory": BACKUP_MEMORY_LIMIT,
                                    },
                                },
                                "volumeMounts": [
                                    {"name": "registry-data", "mountPath": REGISTRY_ROOT_MOUNT, "readOnly": true},
                                    {"name": "config", "mountPath": CONFIG_DIR, "readOnly": true},
                                ],
                            }],
                            "volumes": [
                                {"name": "registry-data", "persistentVolumeClaim": {
                                    "claimName": WRITER_CLAIM, "readOnly": true,
                                }},
                                {"name": "config", "configMap": {"name": CONFIG_CONFIGMAP}},
                            ],
                        },
                    },
                },
            },
        },
    });
    Ok(vec![cronjob])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{fixture_limit_range, fixture_workload_resources, Profile};

    fn inputs() -> Inputs {
        Inputs {
            namespace: "cogneva".into(),
            profile: Profile::Multi,
            ready_servers: 2,
            image: "localhost:30500/cogneva:test".into(),
            secrets_create: false,
            gateway_max_replicas: 1,
            security_gateway_max_replicas: 1,
            limit_range: fixture_limit_range(),
            workload_resources: fixture_workload_resources(),
            topology: Default::default(),
            config: crate::render::fixture_config(),
            raw: false,
        }
    }

    #[test]
    fn it_renders_one_cronjob_that_mounts_the_writer_claim_read_only() {
        let docs = render(&inputs()).unwrap();
        assert_eq!(docs.len(), 1);
        let doc = &docs[0];
        assert_eq!(doc["kind"], "CronJob");
        assert_eq!(doc["metadata"]["name"], "cogneva-registry-backup");
        let template = &doc["spec"]["jobTemplate"]["spec"]["template"];
        assert_eq!(
            template["metadata"]["annotations"]["checksum/config"],
            super::super::configmaps::config_checksum(&inputs()).unwrap()
        );
        let pod = &template["spec"];
        assert_eq!(pod["containers"][0]["args"][0], "registry-backup");
        let volumes = pod["volumes"].as_array().unwrap();
        let claim = volumes
            .iter()
            .find(|volume| volume["name"] == "registry-data")
            .unwrap();
        assert_eq!(claim["persistentVolumeClaim"]["claimName"], WRITER_CLAIM);
        assert_eq!(claim["persistentVolumeClaim"]["readOnly"], true);
        let mounts = pod["containers"][0]["volumeMounts"].as_array().unwrap();
        assert!(mounts.iter().any(|mount| mount["name"] == "registry-data"
            && mount["readOnly"] == true
            && mount["mountPath"] == REGISTRY_ROOT_MOUNT));
    }

    #[test]
    fn the_object_key_comes_from_the_job_name_not_a_hand_written_value() {
        let docs = render(&inputs()).unwrap();
        let env = docs[0]["spec"]["jobTemplate"]["spec"]["template"]["spec"]["containers"][0]
            ["env"]
            .as_array()
            .unwrap();
        let id = env
            .iter()
            .find(|item| item["name"] == "COGNEVA_REGISTRY_BACKUP_ID")
            .unwrap();
        assert_eq!(
            id["valueFrom"]["fieldRef"]["fieldPath"],
            "metadata.labels['job-name']"
        );
        let root = env
            .iter()
            .find(|item| item["name"] == "COGNEVA_REGISTRY_BACKUP_ROOT")
            .unwrap();
        assert_eq!(root["value"], REGISTRY_ROOT_MOUNT);
    }

    #[test]
    fn placement_follows_the_writer_pod_and_never_a_node_name() {
        let docs = render(&inputs()).unwrap();
        let pod = &docs[0]["spec"]["jobTemplate"]["spec"]["template"]["spec"];
        assert_eq!(pod["nodeSelector"][PLACEMENT_LABEL], SITE_SERVER);
        let affinity =
            &pod["affinity"]["podAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"][0];
        assert_eq!(
            affinity["labelSelector"]["matchLabels"]["app.kubernetes.io/name"],
            WORKLOAD_NAME
        );
        let text = serde_json::to_string(&docs).unwrap();
        for forbidden in ["hostPath", "nodeName", "10.126.", "/var/lib/"] {
            assert!(!text.contains(forbidden), "found {forbidden}");
        }
    }

    #[test]
    fn the_object_store_credentials_are_references_not_literals() {
        let docs = render(&inputs()).unwrap();
        let env = docs[0]["spec"]["jobTemplate"]["spec"]["template"]["spec"]["containers"][0]
            ["env"]
            .as_array()
            .unwrap();
        for key in ["S3_ACCESS_KEY", "S3_SECRET_KEY"] {
            let item = env.iter().find(|item| item["name"] == key).unwrap();
            assert_eq!(item["valueFrom"]["secretKeyRef"]["name"], "cogneva-secrets");
        }
        let text = serde_json::to_string(&docs).unwrap();
        assert!(!text.contains("minioadmin"));
    }
}
