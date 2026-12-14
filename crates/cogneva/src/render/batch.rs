//! The batch workloads of the delivery (A45): the database-role bootstrap Job and
//! ConfigMap hook, the backup and backup-drill CronJobs, and the image builder
//! DaemonSet.
//!
//! Ported from the chart render. Every schedule, history keep, backoff count and
//! probe budget is a named fixed constant; the cogneva-code containers take the
//! single image input; service addresses follow the delivered namespace.
//!
//! The backup CronJob carries the coverage verdict hash on its own annotation:
//! the SHA-256 of the not-carried table rendered as `name:\n  carriedBy: value`
//! with sorted keys and no trailing newline — the same bytes the chart hashed,
//! so the coverage gate reads the same verdict from either render.

use super::network_policies::{LOKI_PUSH_PORT, POSTGRES_PORT, QDRANT_PORT};
use super::{Inputs, Profile};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const SECRET_NAME: &str = cog_core::topology::SECRET_INTERNAL;
const CLUSTER_DOMAIN: &str = "svc.cluster.local";
const CLUSTER_TIMEZONE: &str = "Asia/Shanghai";
const POSTGRES_IMAGE: &str = "postgres:16-alpine";
const BUILDAH_IMAGE: &str = "quay.io/buildah/stable:latest";
const PROGRESS_DIR: &str = "/var/run/cogneva-progress";
const PROGRESS_FILE: &str = "/var/run/cogneva-progress/beat";
const LOKI_ENDPOINT_HOST: &str = "loki.monitoring.svc.cluster.local";
const K3S_CONTAINERD_PATH: &str = "/run/k3s/containerd";
const KUBE_CONTAINERD_PATH: &str = "/run/containerd";
const K3S_SNAPSHOT_DIR: &str = "/var/lib/rancher/k3s/server/db/snapshots";
const OFFSITE_DIR: &str = "/var/lib/cogneva-offsite";
const OFFSITE_STATE_DIR: &str = "/var/lib/cogneva-backup-offsite";
const APP_GIT_REMOTE_HOST_PATH: &str = "/var/lib/cogneva-data/git-remote";
const GIT_REMOTE_CLAIM: &str = "cogneva-git-remote-pvc";
const DATA_CLAIM: &str = "cogneva-data-pvc";
const MULTI_DATA_CLAIM: &str = "app-data-new";
const EVOLUTION_DATA_CLAIM: &str = "cogneva-evolution-data-pvc";
const BACKUP_CLAIM: &str = "cogneva-backup-pvc";
const BACKUP_SCHEDULE: &str = "17 3 * * *";
const DRILL_SCHEDULE: &str = "47 3 * * *";
const CRON_TIMEZONE: &str = "Etc/UTC";
const BUILD_ROOT: &str = "/var/lib/cogneva-buildah";
const BUILD_WORKSPACE: &str = "/workspace";
const CONTAINERS_STORAGE: &str = "/var/lib/containers";
const BUILD_CPU_REQUEST: &str = "10m";
const BUILD_MEMORY_REQUEST: &str = "16Mi";

// cap: fixed — the CronJob schedule deadline: a missed slot starts within half an hour of it.
// keep: 删掉后错过起点的周期没有宽限；由「备份窗口的半小时宽限」兜住
const BACKUP_STARTING_DEADLINE_SECONDS: u64 = 1800;
// cap: fixed — the completed backup jobs the history keeps for inspection.
// keep: 删掉后每周期成功 Job 无限堆积；由「历史只留两格」兜住
const HISTORY_KEEP_DONE: u32 = 2;
// cap: fixed — the failed jobs the history keeps as evidence.
// keep: 删掉后连续失败的证据没处留；由「失败留三格」兜住
const HISTORY_KEEP_FAILED: u32 = 3;
// cap: fixed — a backup run retries once at the Job level; the schedule is the retry.
// keep: 删掉后失败被重试成串；由「下一个周期自然再来」兜住
const BACKUP_BACKOFF_COUNT: u32 = 1;
// cap: fixed — the drill does not retry: a failed drill is the reading.
// keep: 删掉后演练失败被静默重试；由「演练结论只认一次」兜住
const DRILL_BACKOFF_COUNT: u32 = 0;
// cap: fixed — consecutive liveness checks on the progress file before the pod is restarted.
// keep: 删掉后停滞的备份不被判死；由「进度文件的存活探针」兜住
const PROGRESS_PROBE_FAILURES: u32 = 3;
// cap: fixed — the probe starts after two minutes: the first export takes longer than the period.
// keep: 删掉后探针在首次导出前就判死；由「首次导出慢于一次探针周期」兜住
const PROGRESS_PROBE_DELAY_SECONDS: u32 = 120;
// cap: fixed — how often the progress file is asked.
// keep: 删掉后停滞要等很久才被看见；由「半分钟问一次」兜住
const PROGRESS_PROBE_PERIOD_SECONDS: u32 = 30;
// cap: fixed — one check's own response window.
// keep: 删掉后一次慢读被当成停滞；由「检查本身十秒余量」兜住
const PROGRESS_PROBE_RESPONSE_SECONDS: u32 = 10;
// cap: fixed — the UID/GID every image-owned workload runs as (the image declares 1001).
// keep: 删掉后 Pod 与卷的属主不一致；由「镜像用户 1001」兜住
const WORKLOAD_UID: u64 = 1001;
// cap: fixed — the chart's Helm hook weight for the bootstrap Job (runs before the app hooks).
// keep: 删掉后钩子顺序不由约定；由「post-install 之前先建角色」兜住
const BOOTSTRAP_HOOK_WEIGHT: &str = "-5";

/// The backup container's liveness command: one step older than the window is
/// still alive; a progress file whose age exceeds the window is not.
const PROGRESS_PROBE_COMMAND: &str = "f=\"$COGNEVA_PROGRESS_FILE\"; if [ -z \"$f\" ] || [ ! -f \"$f\" ]; then echo \"no progress file (COGNEVA_PROGRESS_FILE='$f')\"; exit 1; fi; age=$(( $(date +%s) - $(date -r \"$f\" +%s) )); win=$(cat \"$f\"); echo \"quiet ${age}s, window ${win}\"; if [ \"$win\" = \"unbounded\" ]; then exit 0; fi; [ \"$age\" -le \"$win\" ]";

fn labels(component: &str, instance: bool) -> Value {
    let mut m = json!({
        "app.kubernetes.io/name": "cogneva",
        "app.kubernetes.io/component": component,
    });
    if instance {
        m["app.kubernetes.io/instance"] = json!("cogneva");
        m["app.kubernetes.io/managed-by"] = json!("Helm");
        m["app.kubernetes.io/version"] = json!(env!("CARGO_PKG_VERSION"));
    }
    m
}

fn secret_env(name: &str, key: &str, optional: bool) -> Value {
    let mut key_ref = json!({"name": SECRET_NAME, "key": key});
    if optional {
        key_ref["optional"] = json!(true);
    }
    json!({"name": name, "valueFrom": {"secretKeyRef": key_ref}})
}

fn value_env(name: &str, value: &str) -> Value {
    json!({"name": name, "value": value})
}

fn progress_probe() -> Value {
    json!({
        "exec": {"command": ["sh", "-c", PROGRESS_PROBE_COMMAND]},
        "failureThreshold": PROGRESS_PROBE_FAILURES,
        "initialDelaySeconds": PROGRESS_PROBE_DELAY_SECONDS,
        "periodSeconds": PROGRESS_PROBE_PERIOD_SECONDS,
        "timeoutSeconds": PROGRESS_PROBE_RESPONSE_SECONDS,
    })
}

fn security_context() -> Value {
    json!({"runAsNonRoot": true, "runAsUser": WORKLOAD_UID, "runAsGroup": WORKLOAD_UID})
}

fn tighten_init(command: &str, mounts: &[(&str, &str)]) -> Value {
    json!({
        "name": "tighten-credential-surface",
        "image": "",
        "imagePullPolicy": "Always",
        "securityContext": {"runAsNonRoot": false, "runAsUser": 0},
        "command": ["sh", "-c", command],
        "volumeMounts": mounts.iter().map(|(n, p)| json!({"name": n, "mountPath": p})).collect::<Vec<_>>(),
    })
}

fn with_images(mut doc: Value, image: &str) -> Value {
    fn walk(value: &mut Value, image: &str) {
        match value {
            Value::Object(map) => {
                if let Some(img) = map.get_mut("image") {
                    let current = img.as_str().unwrap_or("");
                    let base = current.rsplit('/').next().unwrap_or(current);
                    if current.is_empty() || base.starts_with("cogneva:") {
                        *img = json!(image);
                    }
                }
                for v in map.values_mut() {
                    walk(v, image);
                }
            }
            Value::Array(items) => {
                for v in items {
                    walk(v, image);
                }
            }
            _ => {}
        }
    }
    walk(&mut doc, image);
    doc
}

/// The database-role bootstrap ConfigMap is emitted by the configmaps module;
/// this module owns the hook Job that runs it.
pub fn db_role_bootstrap_job(inputs: &Inputs) -> Value {
    let ns = inputs.namespace.as_str();
    json!({
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {
            "name": "cogneva-db-role-bootstrap",
            "namespace": ns,
            "labels": labels("database-bootstrap", true),
            "annotations": {
                "helm.sh/hook": "post-install,pre-upgrade",
                "helm.sh/hook-weight": BOOTSTRAP_HOOK_WEIGHT,
                "helm.sh/hook-delete-policy": "before-hook-creation",
            },
        },
        "spec": {
            "template": {
                "metadata": {
                    "labels": {
                        "app.kubernetes.io/name": "cogneva-db-role-bootstrap",
                        "app.kubernetes.io/component": "database-bootstrap",
                    }
                },
                "spec": {
                    "restartPolicy": "OnFailure",
                    "securityContext": security_context(),
                    "containers": [{
                        "name": "bootstrap",
                        "image": POSTGRES_IMAGE,
                        "imagePullPolicy": "IfNotPresent",
                        "command": ["sh", "/bootstrap/db-role-bootstrap.sh"],
                        "env": [
                            value_env("TZ", CLUSTER_TIMEZONE),
                            value_env("PGHOST", &format!("postgres.{ns}.{CLUSTER_DOMAIN}")),
                            value_env("PGPORT", &POSTGRES_PORT.to_string()),
                            value_env("PGDATABASE", "cogneva"),
                            value_env("PGUSER", "cog_user"),
                            secret_env("PGPASSWORD", "pg-password", false),
                            secret_env("APP_PASSWORD", "app-password", false),
                            secret_env("BACKUP_PASSWORD", "backup-password", false),
                            secret_env("TEST_PASSWORD", "test-password", false),
                        ],
                        "volumeMounts": [{"name": "bootstrap-script", "mountPath": "/bootstrap", "readOnly": true}],
                    }],
                    "volumes": [{
                        "name": "bootstrap-script",
                        "configMap": {"name": "cogneva-db-role-bootstrap"},
                    }],
                }
            }
        }
    })
}

const COVERAGE_COMMON: &[(&str, &str)] = &[
    ("cogneva-evolution-pvc", "discardable"),
    ("cogneva-evolution-source-pvc", "discardable"),
    ("cogneva-git-mirror-pvc", "discardable"),
    ("cogneva-registry-pvc", "discardable"),
    ("meilisearch-pvc", "discardable"),
    ("nats-pvc", "discardable"),
    ("qdrant-pvc", "serviceExport"),
    ("seaweedfs-pvc", "declaredLossy"),
];

/// The not-carried table the coverage annotation hashes. The multi-site profile
/// adds its own cache claim; the hash is over sorted keys, two-space indent,
/// no trailing newline — the bytes the chart's `toYaml | sha256sum` hashes.
fn coverage_hash(profile: Profile) -> String {
    let mut entries: Vec<(&str, &str)> = COVERAGE_COMMON.to_vec();
    if profile == Profile::Multi {
        entries.push(("app-git-remote-new", "discardable"));
    }
    entries.sort_by_key(|(name, _)| *name);
    let text = entries
        .iter()
        .map(|(name, carried)| format!("{name}:\n  carriedBy: {carried}"))
        .collect::<Vec<_>>()
        .join("\n");
    hex::encode(Sha256::digest(text.as_bytes()))
}

fn backup_job(inputs: &Inputs) -> Value {
    let ns = inputs.namespace.as_str();
    let (data_claim, git_remote_volume) = if inputs.profile == Profile::Multi {
        (
            MULTI_DATA_CLAIM,
            json!({"name": "git-remote", "persistentVolumeClaim": {"claimName": GIT_REMOTE_CLAIM}}),
        )
    } else {
        (
            DATA_CLAIM,
            json!({"name": "git-remote", "hostPath": {"path": APP_GIT_REMOTE_HOST_PATH, "type": "Directory"}}),
        )
    };
    let host = |service: &str| format!("{service}.{ns}.{CLUSTER_DOMAIN}");
    let doc = json!({
        "apiVersion": "batch/v1",
        "kind": "CronJob",
        "metadata": {
            "name": "cogneva-backup",
            "namespace": ns,
            "labels": labels("backup", false),
            "annotations": {
                "cogneva.io/backup-coverage": coverage_hash(inputs.profile),
                "cogneva.io/backup-offsite-restore-from-restic": null,
            },
        },
        "spec": {
            "schedule": BACKUP_SCHEDULE,
            "timeZone": CRON_TIMEZONE,
            "concurrencyPolicy": "Forbid",
            "startingDeadlineSeconds": BACKUP_STARTING_DEADLINE_SECONDS,
            "successfulJobsHistoryLimit": HISTORY_KEEP_DONE,
            "failedJobsHistoryLimit": HISTORY_KEEP_FAILED,
            "jobTemplate": {
                "spec": {
                    "backoffLimit": BACKUP_BACKOFF_COUNT,
                    "template": {
                        "metadata": {
                            "labels": {
                                "app.kubernetes.io/name": "cogneva",
                                "app.kubernetes.io/component": "backup",
                                "cogneva.io/logs": "self",
                            }
                        },
                        "spec": {
                            "restartPolicy": "Never",
                            "securityContext": security_context(),
                            "affinity": {"podAffinity": {"requiredDuringSchedulingIgnoredDuringExecution": [{
                                "labelSelector": {"matchLabels": {
                                    "app.kubernetes.io/name": "cogneva-evolution",
                                    "app.kubernetes.io/component": "evolution",
                                }},
                                "topologyKey": "kubernetes.io/hostname",
                            }]}},
                            "initContainers": [tighten_init(
                                "chown -R 1001:1001 /backups /offsite && chmod 0700 /backups /offsite",
                                &[("backup", "/backups"), ("offsite", "/offsite")],
                            )],
                            "containers": [{
                                "name": "backup",
                                "image": "",
                                "imagePullPolicy": "Always",
                                "args": ["backup"],
                                "livenessProbe": progress_probe(),
                                "env": [
                                    value_env("TZ", CLUSTER_TIMEZONE),
                                    value_env("COGNEVA_LOKI_ENABLED", "true"),
                                    value_env("COGNEVA_LOKI_ENDPOINT", &format!("http://{LOKI_ENDPOINT_HOST}:{LOKI_PUSH_PORT}")),
                                    value_env("COGNEVA_PROGRESS_FILE", PROGRESS_FILE),
                                    secret_env("APP_PASSWORD", "app-password", false),
                                    value_env("COGNEVA_DATABASE_URL", &format!("postgres://cog_app:$(APP_PASSWORD)@{}:{}/cogneva", host("postgres"), POSTGRES_PORT)),
                                    value_env("COGNEVA_QDRANT_HTTP_URL", &format!("http://{}:{}", host("qdrant"), QDRANT_PORT)),
                                    secret_env("COGNEVA_INSTANCE_FINGERPRINT", "instance-fingerprint", true),
                                    {"name": "COGNEVA_NAMESPACE", "valueFrom": {"fieldRef": {"fieldPath": "metadata.namespace"}}},
                                    value_env("COGNEVA_IMAGE_REF", &inputs.image),
                                    value_env("COGNEVA_BACKUP_EXTRA_DATA_ROOTS", "evolution=/var/lib/cogneva-evolution-data"),
                                    value_env("COGNEVA_BACKUP_GIT_REMOTE_DIR", "/git-remote"),
                                    value_env("COGNEVA_BACKUP_OFFSITE_DIR", "/offsite"),
                                    value_env("COGNEVA_BACKUP_ETCD_SNAPSHOT_DIR", "/etcd-snapshots"),
                                ],
                                "resources": null,
                                "volumeMounts": [
                                    {"name": "data", "mountPath": "/var/lib/cogneva-data", "readOnly": true},
                                    {"name": "evolution-data", "mountPath": "/var/lib/cogneva-evolution-data", "readOnly": true},
                                    {"name": "git-remote", "mountPath": "/git-remote", "readOnly": true},
                                    {"name": "backup", "mountPath": "/backups"},
                                    {"name": "offsite", "mountPath": "/offsite"},
                                    {"name": "etcd-snapshots", "mountPath": "/etcd-snapshots", "readOnly": true},
                                    {"name": "progress", "mountPath": PROGRESS_DIR},
                                ],
                            }],
                            "volumes": [
                                {"name": "progress", "emptyDir": {}},
                                {"name": "data", "persistentVolumeClaim": {"claimName": data_claim}},
                                {"name": "evolution-data", "persistentVolumeClaim": {"claimName": EVOLUTION_DATA_CLAIM}},
                                git_remote_volume,
                                {"name": "backup", "persistentVolumeClaim": {"claimName": BACKUP_CLAIM}},
                                {"name": "offsite", "hostPath": {"path": OFFSITE_DIR, "type": "DirectoryOrCreate"}},
                                {"name": "etcd-snapshots", "hostPath": {"path": K3S_SNAPSHOT_DIR, "type": "DirectoryOrCreate"}},
                            ],
                        }
                    }
                }
            }
        }
    });
    with_images(doc, &inputs.image)
}

fn backup_drill_job(inputs: &Inputs) -> Value {
    let ns = inputs.namespace.as_str();
    let host = |service: &str| format!("{service}.{ns}.{CLUSTER_DOMAIN}");
    let doc = json!({
        "apiVersion": "batch/v1",
        "kind": "CronJob",
        "metadata": {
            "name": "cogneva-backup-drill",
            "namespace": ns,
            "labels": labels("backup-drill", false),
        },
        "spec": {
            "schedule": DRILL_SCHEDULE,
            "timeZone": CRON_TIMEZONE,
            "concurrencyPolicy": "Forbid",
            "startingDeadlineSeconds": BACKUP_STARTING_DEADLINE_SECONDS,
            "successfulJobsHistoryLimit": HISTORY_KEEP_DONE,
            "failedJobsHistoryLimit": HISTORY_KEEP_FAILED,
            "jobTemplate": {
                "spec": {
                    "backoffLimit": DRILL_BACKOFF_COUNT,
                    "template": {
                        "metadata": {
                            "labels": {
                                "app.kubernetes.io/name": "cogneva",
                                "app.kubernetes.io/component": "backup-drill",
                                "cogneva.io/logs": "self",
                            }
                        },
                        "spec": {
                            "restartPolicy": "Never",
                            "securityContext": security_context(),
                            "initContainers": [tighten_init(
                                "chown -R 1001:1001 /backups /offsite /offsite-state && chmod 0700 /backups /offsite /offsite-state",
                                &[("backup", "/backups"), ("offsite", "/offsite"), ("offsite-state", "/offsite-state")],
                            )],
                            "containers": [{
                                "name": "drill",
                                "image": "",
                                "imagePullPolicy": "Always",
                                "args": ["backup-drill", "--also-unproven"],
                                "livenessProbe": progress_probe(),
                                "env": [
                                    value_env("TZ", CLUSTER_TIMEZONE),
                                    value_env("COGNEVA_LOKI_ENABLED", "true"),
                                    value_env("COGNEVA_LOKI_ENDPOINT", &format!("http://{LOKI_ENDPOINT_HOST}:{LOKI_PUSH_PORT}")),
                                    value_env("COGNEVA_PROGRESS_FILE", PROGRESS_FILE),
                                    secret_env("BACKUP_PASSWORD", "backup-password", false),
                                    value_env("COGNEVA_DATABASE_URL", &format!("postgres://cog_backup:$(BACKUP_PASSWORD)@{}:{}/cogneva", host("postgres"), POSTGRES_PORT)),
                                    value_env("COGNEVA_BACKUP_OFFSITE_DIR", "/offsite"),
                                    value_env("COGNEVA_BACKUP_OFFSITE_STATE_DIR", "/offsite-state"),
                                ],
                                "volumeMounts": [
                                    {"name": "backup", "mountPath": "/backups", "readOnly": true},
                                    {"name": "offsite", "mountPath": "/offsite", "readOnly": true},
                                    {"name": "offsite-state", "mountPath": "/offsite-state", "readOnly": true},
                                    {"name": "progress", "mountPath": PROGRESS_DIR},
                                ],
                            }],
                            "volumes": [
                                {"name": "progress", "emptyDir": {}},
                                {"name": "backup", "persistentVolumeClaim": {"claimName": BACKUP_CLAIM}},
                                {"name": "offsite", "hostPath": {"path": OFFSITE_DIR, "type": "DirectoryOrCreate"}},
                                {"name": "offsite-state", "hostPath": {"path": OFFSITE_STATE_DIR, "type": "DirectoryOrCreate"}},
                            ],
                        }
                    }
                }
            }
        }
    });
    with_images(doc, &inputs.image)
}

/// The image builder DaemonSet: every node gets the buildah store and the
/// containerd socket; the standard k8s profile mounts containerd at its usual
/// path instead of the k3s path.
pub fn buildah_daemonset(inputs: &Inputs) -> Value {
    let containerd = if inputs.profile == Profile::Standard {
        KUBE_CONTAINERD_PATH
    } else {
        K3S_CONTAINERD_PATH
    };
    json!({
        "apiVersion": "apps/v1",
        "kind": "DaemonSet",
        "metadata": {
            "name": "cogneva-buildah",
            "namespace": inputs.namespace,
            "labels": labels("image-builder", true),
        },
        "spec": {
            "selector": {"matchLabels": {
                "app.kubernetes.io/name": "cogneva",
                "app.kubernetes.io/component": "image-builder",
            }},
            "template": {
                "metadata": {"labels": {
                    "app.kubernetes.io/name": "cogneva",
                    "app.kubernetes.io/component": "image-builder",
                }},
                "spec": {
                    "hostPID": true,
                    "containers": [{
                        "name": "buildah",
                        "image": BUILDAH_IMAGE,
                        "imagePullPolicy": "IfNotPresent",
                        "command": ["sleep", "infinity"],
                        "securityContext": {"privileged": true},
                        "resources": {"requests": {"cpu": BUILD_CPU_REQUEST, "memory": BUILD_MEMORY_REQUEST}},
                        "volumeMounts": [
                            {"name": "containers-storage", "mountPath": CONTAINERS_STORAGE},
                            {"name": "containerd-socket", "mountPath": containerd},
                            {"name": "build-workspace", "mountPath": BUILD_WORKSPACE},
                        ],
                    }],
                    "volumes": [
                        {"name": "containers-storage", "hostPath": {"path": BUILD_ROOT, "type": "DirectoryOrCreate"}},
                        {"name": "containerd-socket", "hostPath": {"path": containerd, "type": "Directory"}},
                        {"name": "build-workspace", "emptyDir": {}},
                    ],
                    "tolerations": [{"operator": "Exists"}],
                }
            }
        }
    })
}

/// The batch objects of the delivery, in chart order: the bootstrap Job (where
/// the plain postgres backends are delivered), the backup and drill CronJobs,
/// and the buildah DaemonSet.
pub fn render(inputs: &Inputs) -> Vec<Value> {
    let mut out = Vec::new();
    if inputs.profile != Profile::Multi {
        out.push(db_role_bootstrap_job(inputs));
    }
    out.push(backup_job(inputs));
    out.push(backup_drill_job(inputs));
    out.push(buildah_daemonset(inputs));
    out
}

#[cfg(test)]
mod tests {
    use super::super::{fixture_limit_range, Inputs, Profile};
    use super::*;

    fn inputs(profile: Profile) -> Inputs {
        Inputs {
            namespace: "delivery-ns".into(),
            profile,
            ready_servers: 2,
            image: "registry.example.invalid/cogneva:main-abc123".into(),
            secrets_create: false,
            gateway_max_replicas: 1,
            security_gateway_max_replicas: 1,
            limit_range: fixture_limit_range(),
            workload_resources: crate::render::fixture_workload_resources(),
            topology: Default::default(),
            config: crate::render::fixture_config(),
        }
    }

    fn by_kind<'a>(docs: &'a [Value], kind: &str, name: &str) -> &'a Value {
        docs.iter()
            .find(|d| d["kind"] == kind && d["metadata"]["name"] == name)
            .unwrap_or_else(|| panic!("no {kind}/{name}"))
    }

    #[test]
    fn the_bootstrap_job_exists_exactly_where_the_plain_postgres_backend_is() {
        let single = render(&inputs(Profile::Single));
        let standard = render(&inputs(Profile::Standard));
        let multi = render(&inputs(Profile::Multi));
        assert!(single
            .iter()
            .any(|d| d["kind"] == "Job" && d["metadata"]["name"] == "cogneva-db-role-bootstrap"));
        assert!(standard
            .iter()
            .any(|d| d["kind"] == "Job" && d["metadata"]["name"] == "cogneva-db-role-bootstrap"));
        assert!(!multi.iter().any(|d| d["kind"] == "Job"));
    }

    #[test]
    fn the_background_containers_take_the_single_image_input() {
        for profile in [Profile::Single, Profile::Multi, Profile::Standard] {
            let docs = render(&inputs(profile));
            for doc in &docs {
                let spec = doc["spec"]
                    .get("jobTemplate")
                    .map(|j| &j["spec"]["template"]["spec"])
                    .unwrap_or(&doc["spec"]["template"]["spec"]);
                for key in ["containers", "initContainers"] {
                    if let Some(list) = spec.get(key).and_then(Value::as_array) {
                        for c in list {
                            let img = c["image"].as_str().unwrap_or("");
                            if img.contains("cogneva")
                                || img == "registry.example.invalid/cogneva:main-abc123"
                            {
                                assert_eq!(img, "registry.example.invalid/cogneva:main-abc123");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_coverage_hash_is_the_same_bytes_the_chart_hashed() {
        assert_eq!(
            coverage_hash(Profile::Single),
            "98b984b1c8ffc21645e17ab780a51d9314aa809bd937ff31b4b772e374d00305"
        );
        assert_eq!(
            coverage_hash(Profile::Standard),
            "98b984b1c8ffc21645e17ab780a51d9314aa809bd937ff31b4b772e374d00305"
        );
        assert_eq!(
            coverage_hash(Profile::Multi),
            "a8325bf61ec22120dcffc198754f7d1073e24d8bd3dabc256f83b20f2360241f"
        );
    }

    #[test]
    fn the_multi_profile_keeps_its_own_claims_and_the_drill_is_profile_free() {
        let single = render(&inputs(Profile::Single));
        let multi = render(&inputs(Profile::Multi));
        let drill_single = by_kind(&single, "CronJob", "cogneva-backup-drill");
        let drill_multi = by_kind(&multi, "CronJob", "cogneva-backup-drill");
        assert_eq!(
            drill_single["spec"], drill_multi["spec"],
            "the drill CronJob has no profile-dependent fields"
        );
        let backup_multi = by_kind(&multi, "CronJob", "cogneva-backup");
        let claims: Vec<&str> = backup_multi["spec"]["jobTemplate"]["spec"]["template"]["spec"]
            ["volumes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v["persistentVolumeClaim"]["claimName"].as_str())
            .collect();
        assert!(claims.contains(&"app-data-new"));
        assert!(claims.contains(&"cogneva-git-remote-pvc"));
    }

    #[test]
    fn buildah_mounts_the_profiles_containerd_path() {
        let k3s = buildah_daemonset(&inputs(Profile::Single));
        let kube = buildah_daemonset(&inputs(Profile::Standard));
        assert_eq!(
            k3s["spec"]["template"]["spec"]["volumes"][1]["hostPath"]["path"],
            "/run/k3s/containerd"
        );
        assert_eq!(
            kube["spec"]["template"]["spec"]["volumes"][1]["hostPath"]["path"],
            "/run/containerd"
        );
    }
}
