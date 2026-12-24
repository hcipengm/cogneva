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

use super::agents::{BUILDAH_ROOT, PODMAN_ROOT};
use super::defaults::CLUSTER_TIMEZONE;
use super::network_policies::{LOKI_PUSH_PORT, POSTGRES_PORT, QDRANT_PORT};
use super::pvcs::{APP_DATA_CLAIM_MULTI, APP_DATA_CLAIM_SINGLE};
use super::{Inputs, Profile, PER_SITE_KEY, PLACEMENT_LABEL, SITE_SERVER, SITE_WORKER};
use cog_core::env::{DATABASE_URL, IMAGE_REF, INSTANCE_FINGERPRINT};
use cog_core::paths::{DATA_DIR, PROGRESS_DIR, PROGRESS_FILE};
use cog_core::progress::PROGRESS_FILE_ENV;
use cog_core::topology::{
    CLUSTER_DOMAIN, DB_ROLE_BOOTSTRAP_CONFIGMAP, EVOLUTION, EVOLUTION_CLAIM, EVOLUTION_DATA_CLAIM,
    EVOLUTION_SOURCE_CLAIM, EVOLUTION_V2_DATA_CLAIM, EVOLUTION_V2_SANDBOX_CLAIM,
    GIT_REMOTE_V2_CLAIM, K8S_INSTANCE_LABEL, K8S_VERSION_LABEL, LABEL_COMPONENT, LABEL_NAME,
    LOGS_LABEL, MANAGED_BY_LABEL, REGISTRY_CLAIM,
};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

const SECRET_NAME: &str = cog_core::topology::SECRET_INTERNAL;
const POSTGRES_IMAGE: &str = "postgres:16-alpine";
const BUILDAH_IMAGE: &str = "quay.io/buildah/stable:latest";
const K3S_CONTAINERD_PATH: &str = "/run/k3s/containerd";
const KUBE_CONTAINERD_PATH: &str = "/run/containerd";
const K3S_SNAPSHOT_DIR: &str = "/var/lib/rancher/k3s/server/db/snapshots";
const OFFSITE_DIR: &str = "/var/lib/cogneva-offsite";
const OFFSITE_STATE_DIR: &str = "/var/lib/cogneva-backup-offsite";
const GIT_REMOTE_CLAIM: &str = "cogneva-git-remote-pvc";
const BACKUP_CLAIM: &str = "cogneva-backup-pvc";
const BACKUP_SCHEDULE: &str = "17 3 * * *";

/// Derive the backup CronJob cadence from the measured RPO reading. A zero
/// reading keeps the declared daily fallback; a measured RPO is rounded down to
/// the largest cron cadence no slower than the reading, so the schedule never
/// promises a recovery point worse than the measured objective.
pub fn backup_schedule(topology: &super::TopologyReadings) -> String {
    let rpo = topology.backup_rpo_seconds;
    if rpo == 0 {
        return BACKUP_SCHEDULE.to_string();
    }
    if rpo < 60 {
        return "* * * * *".to_string();
    }
    if rpo < 3600 {
        let minutes = (rpo / 60).clamp(1, 59);
        return format!("*/{minutes} * * * *");
    }
    let hours = (rpo / 3600).clamp(1, 23);
    if rpo >= 86_400 {
        return BACKUP_SCHEDULE.to_string();
    }
    format!("17 */{hours} * * *")
}
const DRILL_SCHEDULE: &str = "47 3 * * *";
const CRON_TIMEZONE: &str = "Etc/UTC";
const BUILD_WORKSPACE: &str = cog_core::contract::eval_case_job::WORKSPACE_MOUNT_PATH;
const BUILD_MEMORY_REQUEST: &str = "16Mi";

// cap: fixed — the CronJob schedule deadline: a missed slot starts within half an hour of it.
// wall: 等=错过周期的 Job 允许起步的宽限 / 等不到=这一拍不启动，留待下一个周期 / 续跑=下一个周期重新排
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

fn labels_named(name: &str, component: &str) -> Value {
    let mut m = Map::new();
    m.insert(LABEL_NAME.to_string(), Value::String(name.to_string()));
    m.insert(
        LABEL_COMPONENT.to_string(),
        Value::String(component.to_string()),
    );
    Value::Object(m)
}

fn labels(component: &str, instance: bool) -> Value {
    let mut m = match labels_named("cogneva", component) {
        Value::Object(m) => m,
        _ => unreachable!(),
    };
    if instance {
        m.insert(K8S_INSTANCE_LABEL.to_string(), json!("cogneva"));
        m.insert(MANAGED_BY_LABEL.to_string(), json!("Helm"));
        m.insert(
            K8S_VERSION_LABEL.to_string(),
            json!(env!("CARGO_PKG_VERSION")),
        );
    }
    Value::Object(m)
}

fn pod_labels(component: &str) -> Value {
    let mut m = match labels(component, false) {
        Value::Object(m) => m,
        _ => unreachable!(),
    };
    m.insert(LOGS_LABEL.to_string(), json!("self"));
    Value::Object(m)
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

fn secret_env_from(secret: &str, name: &str, key: &str) -> Value {
    json!({"name": name, "valueFrom": {"secretKeyRef": {"name": secret, "key": key}}})
}

/// CronJob that takes the daily physical PostgreSQL base backup and streams it
/// to the shared object prefix alongside the WAL archive.
fn pg_basebackup_job(inputs: &Inputs, config_checksum: &str) -> Value {
    let ns = inputs.namespace.as_str();
    let host = |service: &str| format!("{service}.{ns}.{CLUSTER_DOMAIN}");
    let shared_dir = crate::pg_wal_archive::PG_BASEBACKUP_SHARED_DIR;
    let pg_env = json!([
        value_env(
            crate::pg_wal_archive::PG_BASEBACKUP_HOST_ENV,
            &host("postgres")
        ),
        value_env(
            crate::pg_wal_archive::PG_BASEBACKUP_PORT_ENV,
            &POSTGRES_PORT.to_string()
        ),
        value_env(crate::pg_wal_archive::PG_BASEBACKUP_USER_ENV, "replicator"),
        secret_env_from("patroni-credentials", "PGPASSWORD", "replication-password"),
    ]);
    let resources = json!({
        "requests": {"cpu": "100m", "memory": "128Mi"},
        "limits": {"cpu": "1", "memory": "1Gi"},
    });
    let mut env = vec![
        value_env("TZ", CLUSTER_TIMEZONE),
        value_env(cog_core::paths::CONFIG_PATH_ENV, &super::config_file_path()),
        value_env(
            crate::pg_wal_archive::PG_BASEBACKUP_PREFIX_ENV,
            crate::pg_wal_archive::PG_BASEBACKUP_PREFIX,
        ),
        value_env(crate::pg_wal_archive::PG_BASEBACKUP_DIR_ENV, shared_dir),
    ];
    env.extend(pg_env.as_array().cloned().unwrap_or_default());
    env.push(secret_env("S3_ACCESS_KEY", "s3-access-key", false));
    env.push(secret_env("S3_SECRET_KEY", "s3-secret-key", false));
    let capture = format!(
        "mkdir -p {shared_dir} && exec pg_basebackup -h \"$COGNEVA_PG_BASEBACKUP_HOST\" -p \"$COGNEVA_PG_BASEBACKUP_PORT\" -U \"$COGNEVA_PG_BASEBACKUP_USER\" -D {shared_dir} -F t -z -X none --checkpoint=fast"
    );
    let doc = json!({
        "apiVersion": "batch/v1",
        "kind": "CronJob",
        "metadata": {
            "name": "cogneva-pg-basebackup",
            "namespace": ns,
            "labels": labels("pg-basebackup", false),
        },
        "spec": {
            "schedule": "47 2 * * *",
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
                            "labels": labels("pg-basebackup", false),
                            "annotations": {"checksum/config": config_checksum},
                        },
                        "spec": {
                            "restartPolicy": "Never",
                            "securityContext": security_context(),
                            "nodeSelector": {PLACEMENT_LABEL: SITE_SERVER},
                            "initContainers": [{
                                "name": "pg-basebackup-capture",
                                "image": super::patroni::image(),
                                "imagePullPolicy": "IfNotPresent",
                                "command": ["sh", "-c", capture],
                                "env": pg_env,
                                "resources": resources,
                                "volumeMounts": [
                                    {"name": "pg-basebackup", "mountPath": shared_dir},
                                ],
                            }],
                            "containers": [{
                                "name": "pg-basebackup",
                                "image": "",
                                "imagePullPolicy": "Always",
                                "args": ["pg-basebackup-ship"],
                                "env": env,
                                "resources": resources,
                                "volumeMounts": [
                                    {"name": cog_core::topology::ENV_CONFIGMAP, "mountPath": cog_core::paths::CONFIG_DIR, "readOnly": true},
                                    {"name": "pg-basebackup", "mountPath": shared_dir, "readOnly": true},
                                ],
                            }],
                            "volumes": [
                                {"name": cog_core::topology::ENV_CONFIGMAP, "configMap": {"name": cog_core::topology::CONFIG_CONFIGMAP}},
                                {"name": "pg-basebackup", "emptyDir": {}},
                            ],
                        },
                    },
                },
            },
        },
    });
    with_images(doc, &inputs.image)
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
        // Without an explicit declaration the LimitRange default (an equal
        // share of the whole cluster's CPU) becomes this tiny chmod's limit
        // and ResourceQuota charges every CronJob pod that much.
        "resources": {
            "requests": {"cpu": super::AUX_CPU_REQUEST_SEED, "memory": super::AUX_MEMORY_REQUEST_SEED},
            "limits": {"cpu": super::AUX_CPU_LIMIT_SEED, "memory": super::AUX_MEMORY_LIMIT_SEED},
        },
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
    // The plain single-profile Postgres bootstraps a superuser named after the
    // image's POSTGRES_USER (cog_user, password pg-password). The Patroni pair
    // never creates that role: its bootstrap identity is the `postgres`
    // superuser with the password from patroni-credentials. A fresh multi-site
    // restore has neither the cogneva database nor the restricted roles until
    // this Job runs, so it carries its own name and credential reference.
    let (job_name, component, pg_user, pg_password) = if inputs.profile == Profile::Multi {
        (
            "cogneva-patroni-role-bootstrap",
            "database-bootstrap-patroni",
            "postgres",
            json!({"name": "PGPASSWORD", "valueFrom": {"secretKeyRef": {
                "name": "patroni-credentials",
                "key": "superuser-password",
            }}}),
        )
    } else {
        (
            DB_ROLE_BOOTSTRAP_CONFIGMAP,
            "database-bootstrap",
            "cog_user",
            secret_env("PGPASSWORD", "pg-password", false),
        )
    };
    json!({
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {
            "name": job_name,
            "namespace": ns,
            "labels": labels(component, true),
            "annotations": {
                "helm.sh/hook": "post-install,pre-upgrade",
                "helm.sh/hook-weight": BOOTSTRAP_HOOK_WEIGHT,
                "helm.sh/hook-delete-policy": "before-hook-creation",
            },
        },
        "spec": {
            "template": {
                "metadata": {
                    "labels": labels_named(job_name, component)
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
                            value_env("PGUSER", pg_user),
                            pg_password,
                            secret_env("APP_PASSWORD", "app-password", false),
                            secret_env("BACKUP_PASSWORD", "backup-password", false),
                            secret_env("TEST_PASSWORD", "test-password", false),
                        ],
                        "volumeMounts": [{"name": "bootstrap-script", "mountPath": "/bootstrap", "readOnly": true}],
                    }],
                    "volumes": [{
                        "name": "bootstrap-script",
                        "configMap": {"name": DB_ROLE_BOOTSTRAP_CONFIGMAP},
                    }],
                }
            }
        }
    })
}

const COVERAGE_COMMON: &[(&str, &str)] = &[
    (EVOLUTION_CLAIM, "discardable"),
    (EVOLUTION_SOURCE_CLAIM, "discardable"),
    ("cogneva-git-mirror-pvc", "discardable"),
    // Owner ruling: the writer's build is not reproducible, so its claim is
    // persistent and its service-level export (registry-backup CronJob) is the
    // backup path, not discardable.
    (REGISTRY_CLAIM, "serviceExport"),
    ("meilisearch-pvc", "discardable"),
    // StatefulSet volumeClaimTemplates are named by template + set (the actual
    // claim appends the ordinal): data-<set> is the template's claim family.
    ("data-nats-cluster", "discardable"),
    ("data-qdrant-cluster", "serviceExport"),
    ("data-postgres", "serviceExport"),
    ("data-patroni", "serviceExport"),
    ("data-redis", "discardable"),
    ("data-redis-replica", "discardable"),
    (
        concat!("sandbox-data-", "cogneva", "-sandbox-executor"),
        "discardable",
    ),
];

/// Claims whose verdict is discardable: their data has a declaration source
/// that can rebuild them, so a proof can delete the rendered object and ask
/// the same renderer to build it again.
#[cfg(test)]
pub(crate) fn discardable_claims(profile: Profile) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = COVERAGE_COMMON
        .iter()
        .filter(|(_, verdict)| *verdict == "discardable")
        .map(|(name, _)| *name)
        .collect();
    if profile == Profile::Multi {
        out.push(EVOLUTION_V2_SANDBOX_CLAIM);
        out.push("app-git-remote-new");
    }
    out.sort_unstable();
    out
}

/// The not-carried table the coverage annotation hashes. The multi-site profile
/// adds its own cache claim; the hash is over sorted keys, two-space indent,
/// no trailing newline — the bytes the chart's `toYaml | sha256sum` hashes.
fn coverage_hash(profile: Profile) -> String {
    let mut entries: Vec<(&str, &str)> = COVERAGE_COMMON.to_vec();
    if profile == Profile::Multi {
        entries.push((EVOLUTION_V2_SANDBOX_CLAIM, "discardable"));
        entries.push(("app-git-remote-new", "discardable"));
        // Multi-site reads SeaweedFS through its S3 service instead of mounting
        // the node-local claim in the backup pod; the service-level export is
        // the carried form, so name that verdict rather than a mount.
        entries.push(("seaweedfs-pvc", "serviceExport"));
    }
    entries.sort_by_key(|(name, _)| *name);
    let text = entries
        .iter()
        .map(|(name, carried)| format!("{name}:\n  carriedBy: {carried}"))
        .collect::<Vec<_>>()
        .join("\n");
    hex::encode(Sha256::digest(text.as_bytes()))
}

fn backup_job(inputs: &Inputs, config_checksum: &str) -> Value {
    let ns = inputs.namespace.as_str();
    let data_claim = if inputs.profile == Profile::Multi {
        APP_DATA_CLAIM_MULTI
    } else {
        APP_DATA_CLAIM_SINGLE
    };
    let evolution_data_claim = if inputs.profile == Profile::Multi {
        EVOLUTION_V2_DATA_CLAIM
    } else {
        EVOLUTION_DATA_CLAIM
    };
    let git_remote_volume = if inputs.profile == Profile::Single {
        json!({"name": "git-remote", "hostPath": {"path": format!("{}/git-remote", DATA_DIR), "type": "Directory"}})
    } else if inputs.profile == Profile::Multi {
        json!({"name": "git-remote", "persistentVolumeClaim": {"claimName": GIT_REMOTE_V2_CLAIM}})
    } else {
        json!({"name": "git-remote", "persistentVolumeClaim": {"claimName": GIT_REMOTE_CLAIM}})
    };
    let host = |service: &str| format!("{service}.{ns}.{CLUSTER_DOMAIN}");
    let evolution_data_dir = format!("/var/lib/{EVOLUTION}-data");
    let render_inputs_b64 = {
        use base64::Engine;
        // The pod mounts cogneva.json at CONFIG_DIR from the cogneva-json
        // ConfigMap; carrying that large document in an env var duplicates it
        // into every Pod spec and pushes the rendered CronJob past the API's
        // annotation limit. Backup refills it from the mounted file.
        let mut carried = inputs.clone();
        carried.config.cogneva_json.clear();
        base64::engine::general_purpose::STANDARD
            .encode(serde_json::to_vec(&carried).unwrap_or_default())
    };
    let backup_env = json!([
        value_env("TZ", CLUSTER_TIMEZONE),
        value_env(cog_core::env::LOKI_ENABLED_ENV, "true"),
        value_env(cog_core::env::LOKI_ENDPOINT_ENV, &format!("http://loki.monitoring.{CLUSTER_DOMAIN}:{LOKI_PUSH_PORT}")),
        value_env(PROGRESS_FILE_ENV, PROGRESS_FILE),
        secret_env("APP_PASSWORD", "app-password", false),
        value_env(DATABASE_URL, &format!("postgres://cog_app:$(APP_PASSWORD)@{}:{}/cogneva", host("postgres"), POSTGRES_PORT)),
        value_env(cog_core::env::QDRANT_HTTP_URL, &format!("http://{}:{}", host("qdrant"), QDRANT_PORT)),
        secret_env(INSTANCE_FINGERPRINT, "instance-fingerprint", true),
        {"name": cog_core::env::NAMESPACE, "valueFrom": {"fieldRef": {"fieldPath": "metadata.namespace"}}},
        value_env(IMAGE_REF, &inputs.image),
        value_env(crate::render::RENDER_INPUTS_JSON_ENV, &render_inputs_b64),
        value_env(cog_core::env::BACKUP_EXTRA_DATA_ROOTS, &format!("evolution={evolution_data_dir}")),
        value_env(cog_core::env::BACKUP_GIT_REMOTE_DIR, "/git-remote"),
        value_env(cog_core::env::BACKUP_OFFSITE_DIR, "/offsite"),
        value_env(cog_core::env::BACKUP_ETCD_SNAPSHOT_DIR, "/etcd-snapshots"),
        value_env(cog_core::env::BACKUP_SEAWEEDFS_DIR, "/seaweedfs"),
        value_env(cog_core::paths::CONFIG_PATH_ENV, &super::config_file_path()),
        value_env(
            crate::pg_wal_archive::WAL_ARCHIVE_PREFIX_ENV,
            crate::pg_wal_archive::WAL_ARCHIVE_PREFIX,
        ),
        value_env(
            crate::pg_wal_archive::PG_BASEBACKUP_PREFIX_ENV,
            crate::pg_wal_archive::PG_BASEBACKUP_PREFIX,
        ),
        value_env(
            crate::pg_wal_archive::BACKUP_OBJECT_PREFIX_ENV,
            crate::pg_wal_archive::BACKUP_OBJECT_PREFIX,
        ),
        // 包加密是可选的：没有这个键时包写明文，备份照样成立。
        secret_env(crate::backup_crypto::KEY_ENV, "backup-package-key", true),
        secret_env("S3_ACCESS_KEY", "s3-access-key", false),
        secret_env("S3_SECRET_KEY", "s3-secret-key", false),
    ]);
    let mut backup_env = backup_env;
    if inputs.topology.backup_rpo_seconds > 0 {
        backup_env.as_array_mut().unwrap().push(value_env(
            cog_core::env::BACKUP_RPO_SECONDS,
            &inputs.topology.backup_rpo_seconds.to_string(),
        ));
    }
    if inputs.profile == Profile::Multi {
        let env = backup_env.as_array_mut().unwrap();
        env.retain(|e| e["name"] != cog_core::env::BACKUP_SEAWEEDFS_DIR);
        env.push(value_env(
            crate::backup::BACKUP_SEAWEEDFS_OBJECT_STORE_ENV,
            "1",
        ));
    }
    let mut backup_mounts = json!([
        {"name": "data", "mountPath": DATA_DIR, "readOnly": true},
        {"name": "evolution-data", "mountPath": evolution_data_dir, "readOnly": true},
        {"name": "git-remote", "mountPath": "/git-remote", "readOnly": true},
        {"name": "backup", "mountPath": "/backups"},
        {"name": "offsite", "mountPath": "/offsite"},
        {"name": "etcd-snapshots", "mountPath": "/etcd-snapshots", "readOnly": true},
        {"name": "seaweedfs", "mountPath": "/seaweedfs", "readOnly": true},
        {"name": cog_core::topology::ENV_CONFIGMAP, "mountPath": cog_core::paths::CONFIG_DIR, "readOnly": true},
        {"name": "progress", "mountPath": PROGRESS_DIR},
    ]);
    if inputs.profile == Profile::Multi {
        backup_mounts
            .as_array_mut()
            .unwrap()
            .retain(|m| m["name"] != "seaweedfs");
    }
    let mut backup_volumes = json!([
        {"name": "progress", "emptyDir": {}},
        {"name": "data", "persistentVolumeClaim": {"claimName": data_claim}},
        {"name": "evolution-data", "persistentVolumeClaim": {"claimName": evolution_data_claim}},
        git_remote_volume,
        {"name": "backup", "persistentVolumeClaim": {"claimName": BACKUP_CLAIM}},
        {"name": "offsite", "hostPath": {"path": OFFSITE_DIR, "type": "DirectoryOrCreate"}},
        {"name": "etcd-snapshots", "hostPath": {"path": K3S_SNAPSHOT_DIR, "type": "DirectoryOrCreate"}},
        {"name": "seaweedfs", "persistentVolumeClaim": {"claimName": "seaweedfs-pvc"}},
        {"name": cog_core::topology::ENV_CONFIGMAP, "configMap": {"name": cog_core::topology::CONFIG_CONFIGMAP}},
    ]);
    if inputs.profile == Profile::Multi {
        let volumes = backup_volumes.as_array_mut().unwrap();
        for volume in volumes.iter_mut() {
            if volume["name"] == "backup" {
                *volume = json!({"name": "backup", "emptyDir": {}});
            }
        }
        volumes.retain(|v| v["name"] != "seaweedfs");
    }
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
            "schedule": backup_schedule(&inputs.topology),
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
                            "labels": pod_labels("backup"),
                            "annotations": {"checksum/config": config_checksum},
                        },
                        "spec": {
                            "restartPolicy": "Never",
                            "securityContext": security_context(),
                            "affinity": {"podAffinity": {"requiredDuringSchedulingIgnoredDuringExecution": [{
                                "labelSelector": {"matchLabels": labels_named(EVOLUTION, "evolution")},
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
                                "env": backup_env,
                                "resources": null,
                                "volumeMounts": backup_mounts,
                            }],
                            "volumes": backup_volumes,
                        }
                    }
                }
            }
        }
    });
    with_images(doc, &inputs.image)
}

fn backup_drill_job(inputs: &Inputs, config_checksum: &str) -> Value {
    let ns = inputs.namespace.as_str();
    let host = |service: &str| format!("{service}.{ns}.{CLUSTER_DOMAIN}");
    let multi = inputs.profile == Profile::Multi;
    let mut env = json!([
        value_env("TZ", CLUSTER_TIMEZONE),
        value_env(cog_core::env::LOKI_ENABLED_ENV, "true"),
        value_env(
            cog_core::env::LOKI_ENDPOINT_ENV,
            &format!("http://loki.monitoring.{CLUSTER_DOMAIN}:{LOKI_PUSH_PORT}")
        ),
        value_env(PROGRESS_FILE_ENV, PROGRESS_FILE),
        secret_env("BACKUP_PASSWORD", "backup-password", false),
        // 与备份写端同一档：没有口令时演练按明文包验证，不把缺键判成故障。
        secret_env(crate::backup_crypto::KEY_ENV, "backup-package-key", true),
        value_env(
            DATABASE_URL,
            &format!(
                "postgres://cog_backup:$(BACKUP_PASSWORD)@{}:{}/cogneva",
                host("postgres"),
                POSTGRES_PORT
            )
        ),
        value_env(cog_core::env::BACKUP_OFFSITE_DIR, "/offsite"),
        value_env(cog_core::env::BACKUP_OFFSITE_STATE_DIR, "/offsite-state"),
        secret_env("S3_ACCESS_KEY", "s3-access-key", false),
        secret_env("S3_SECRET_KEY", "s3-secret-key", false),
    ]);
    if multi {
        env.as_array_mut().unwrap().extend([
            value_env(cog_core::paths::CONFIG_PATH_ENV, &super::config_file_path()),
            value_env(
                crate::pg_wal_archive::BACKUP_OBJECT_PREFIX_ENV,
                crate::pg_wal_archive::BACKUP_OBJECT_PREFIX,
            ),
            value_env(crate::backup::BACKUP_DRILL_FETCH_OBJECT_ENV, "1"),
        ]);
    }
    let mut volumes = json!([
        {"name": "progress", "emptyDir": {}},
        {"name": "backup", "persistentVolumeClaim": {"claimName": BACKUP_CLAIM}},
        {"name": "offsite", "hostPath": {"path": OFFSITE_DIR, "type": "DirectoryOrCreate"}},
        {"name": "offsite-state", "hostPath": {"path": OFFSITE_STATE_DIR, "type": "DirectoryOrCreate"}},
    ]);
    let mut mounts = json!([
        {"name": "backup", "mountPath": "/backups", "readOnly": true},
        {"name": "offsite", "mountPath": "/offsite", "readOnly": true},
        {"name": "offsite-state", "mountPath": "/offsite-state", "readOnly": true},
        {"name": "progress", "mountPath": PROGRESS_DIR},
    ]);
    if multi {
        let volume_list = volumes.as_array_mut().unwrap();
        for volume in volume_list.iter_mut() {
            if volume["name"] == "backup" {
                *volume = json!({"name": "backup", "emptyDir": {}});
            }
        }
        volume_list.push(json!({
            "name": cog_core::topology::ENV_CONFIGMAP,
            "configMap": {"name": cog_core::topology::CONFIG_CONFIGMAP},
        }));
        let mount_list = mounts.as_array_mut().unwrap();
        for mount in mount_list.iter_mut() {
            if mount["name"] == "backup" {
                mount["readOnly"] = json!(false);
            }
        }
        mount_list.push(json!({
            "name": cog_core::topology::ENV_CONFIGMAP,
            "mountPath": cog_core::paths::CONFIG_DIR,
            "readOnly": true,
        }));
    }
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
                            "labels": pod_labels("backup-drill")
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
                                "env": env,
                                "volumeMounts": mounts,
                            }],
                            "volumes": volumes,
                        }
                    }
                }
            }
        }
    });
    let mut doc = doc;
    if multi {
        doc["spec"]["jobTemplate"]["spec"]["template"]["spec"]["affinity"] = json!({
            "podAffinity": {"requiredDuringSchedulingIgnoredDuringExecution": [{
                "labelSelector": {"matchLabels": labels_named(EVOLUTION, "evolution")},
                "topologyKey": "kubernetes.io/hostname",
            }]},
        });
        doc["spec"]["jobTemplate"]["spec"]["template"]["metadata"]["annotations"] =
            json!({"checksum/config": config_checksum});
    }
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
            "selector": {"matchLabels": labels_named("cogneva", "image-builder")},
            "template": {
                "metadata": {"labels": labels("image-builder", true)},
                "spec": {
                    "hostPID": true,
                    "containers": [{
                        "name": "buildah",
                        "image": BUILDAH_IMAGE,
                        "imagePullPolicy": "IfNotPresent",
                        "command": ["sleep", "infinity"],
                        "securityContext": {"privileged": true},
                        "resources": {
                            "requests": {"cpu": super::AUX_CPU_REQUEST_SEED, "memory": BUILD_MEMORY_REQUEST},
                            // A sleep-infinity holder: an omitted limit would
                            // inherit the LimitRange equal share per node and
                            // charge every node's quota for an idle container.
                            "limits": {"cpu": super::AUX_CPU_LIMIT_SEED, "memory": super::AUX_MEMORY_LIMIT_SEED},
                        },
                        "volumeMounts": [
                            {"name": "containers-storage", "mountPath": PODMAN_ROOT},
                            {"name": "containerd-socket", "mountPath": containerd},
                            {"name": "build-workspace", "mountPath": BUILD_WORKSPACE},
                        ],
                    }],
                    "volumes": [
                        {"name": "containers-storage", "hostPath": {"path": BUILDAH_ROOT, "type": "DirectoryOrCreate"}},
                        {"name": "containerd-socket", "hostPath": {"path": containerd, "type": "Directory"}},
                        {"name": "build-workspace", "emptyDir": {}},
                    ],
                    "tolerations": [{"operator": "Exists"}],
                }
            }
        }
    })
}

/// CronJob on the worker site that copies the latest uploaded backup package
/// onto the worker's local disk, after the nightly backup has run.
fn backup_worker_copy_job(inputs: &Inputs, config_checksum: &str) -> Value {
    let env = json!([
        value_env("TZ", CLUSTER_TIMEZONE),
        value_env(cog_core::paths::CONFIG_PATH_ENV, &super::config_file_path()),
        value_env(
            crate::pg_wal_archive::BACKUP_OBJECT_PREFIX_ENV,
            crate::pg_wal_archive::BACKUP_OBJECT_PREFIX,
        ),
        value_env(
            crate::pg_wal_archive::WORKER_OFFSITE_DIR_ENV,
            crate::pg_wal_archive::WORKER_OFFSITE_DIR,
        ),
        secret_env("S3_ACCESS_KEY", "s3-access-key", false),
        secret_env("S3_SECRET_KEY", "s3-secret-key", false),
    ]);
    let doc = json!({
        "apiVersion": "batch/v1",
        "kind": "CronJob",
        "metadata": {
            "name": "cogneva-backup-worker-copy",
            "namespace": inputs.namespace,
            "labels": labels("backup-worker-copy", false),
        },
        "spec": {
            "schedule": "47 4 * * *",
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
                            "labels": labels("backup-worker-copy", false),
                            "annotations": {"checksum/config": config_checksum},
                        },
                        "spec": {
                            "restartPolicy": "Never",
                            "securityContext": security_context(),
                            "nodeSelector": {PER_SITE_KEY: SITE_WORKER},
                            "initContainers": [tighten_init(
                                "chown -R 1001:1001 /worker-offsite",
                                &[("worker-offsite", "/worker-offsite")],
                            )],
                            "containers": [{
                                "name": "backup-worker-copy",
                                "image": "",
                                "imagePullPolicy": "Always",
                                "args": ["backup-worker-copy"],
                                "env": env,
                                "resources": {
                                    "requests": {"cpu": "50m", "memory": "64Mi"},
                                    "limits": {"cpu": "500m", "memory": "512Mi"},
                                },
                                "volumeMounts": [
                                    {"name": "worker-offsite", "mountPath": "/worker-offsite"},
                                    {"name": cog_core::topology::ENV_CONFIGMAP, "mountPath": cog_core::paths::CONFIG_DIR, "readOnly": true},
                                ],
                            }],
                            "volumes": [
                                {"name": "worker-offsite", "persistentVolumeClaim": {
                                    "claimName": BACKUP_CLAIM,
                                }},
                                {"name": cog_core::topology::ENV_CONFIGMAP, "configMap": {"name": cog_core::topology::CONFIG_CONFIGMAP}},
                            ],
                        },
                    },
                },
            },
        },
    });
    with_images(doc, &inputs.image)
}

/// CronJob on the worker site that incrementally copies append-only object-store
/// keys after its persisted cursor onto the worker's local disk. This is the
/// autonomous replication decision (`worker-incremental`): no second SeaweedFS
/// volume cluster, old objects stay on the worker, and the cursor/byte-rate
/// status is the replication readout.
fn object_replicator_job(inputs: &Inputs, config_checksum: &str) -> Value {
    let env = json!([
        value_env("TZ", CLUSTER_TIMEZONE),
        value_env(cog_core::paths::CONFIG_PATH_ENV, &super::config_file_path()),
        value_env(
            crate::object_replicator::OBJECT_REPLICATOR_DIR_ENV,
            crate::object_replicator::OBJECT_REPLICATOR_DEFAULT_DIR,
        ),
        secret_env("S3_ACCESS_KEY", "s3-access-key", false),
        secret_env("S3_SECRET_KEY", "s3-secret-key", false),
    ]);
    // cap: fixed — the CronJob schedule every fifteen minutes; the pass is
    // idempotent and cursor-driven, so a missed slot is caught up next tick.
    let schedule = "*/15 * * * *";
    let doc = json!({
        "apiVersion": "batch/v1",
        "kind": "CronJob",
        "metadata": {
            "name": "cogneva-object-replicator",
            "namespace": inputs.namespace,
            "labels": labels("object-replicator", false),
        },
        "spec": {
            "schedule": schedule,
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
                            "labels": labels("object-replicator", false),
                            "annotations": {"checksum/config": config_checksum},
                        },
                        "spec": {
                            "restartPolicy": "Never",
                            "securityContext": security_context(),
                            "nodeSelector": {PER_SITE_KEY: SITE_WORKER},
                            "initContainers": [tighten_init(
                                &format!("chown -R 1001:1001 {}", crate::object_replicator::OBJECT_REPLICATOR_DEFAULT_DIR),
                                &[("worker-objects", crate::object_replicator::OBJECT_REPLICATOR_DEFAULT_DIR)],
                            )],
                            "containers": [{
                                "name": "object-replicator",
                                "image": "",
                                "imagePullPolicy": "Always",
                                "args": ["object-replicator"],
                                "env": env,
                                "resources": {
                                    "requests": {"cpu": "50m", "memory": "128Mi"},
                                    "limits": {"cpu": "500m", "memory": "512Mi"},
                                },
                                "volumeMounts": [
                                    {"name": "worker-objects", "mountPath": crate::object_replicator::OBJECT_REPLICATOR_DEFAULT_DIR},
                                    {"name": cog_core::topology::ENV_CONFIGMAP, "mountPath": cog_core::paths::CONFIG_DIR, "readOnly": true},
                                ],
                            }],
                            "volumes": [
                                {"name": "worker-objects", "hostPath": {
                                    "path": "/var/lib/cogneva-worker-objects",
                                    "type": "DirectoryOrCreate",
                                }},
                                {"name": cog_core::topology::ENV_CONFIGMAP, "configMap": {"name": cog_core::topology::CONFIG_CONFIGMAP}},
                            ],
                        },
                    },
                },
            },
        },
    });
    with_images(doc, &inputs.image)
}

/// The batch objects of the delivery, in chart order: the bootstrap Job (where
/// the plain postgres backends are delivered), the backup and drill CronJobs,
/// and the buildah DaemonSet.
pub fn render(inputs: &Inputs) -> Result<Vec<Value>, super::RenderError> {
    let mut out = Vec::new();
    let config_checksum = super::configmaps::config_checksum(inputs)?;
    out.push(db_role_bootstrap_job(inputs));
    out.push(backup_job(inputs, &config_checksum));
    if inputs.profile == Profile::Multi {
        out.push(pg_basebackup_job(inputs, &config_checksum));
        out.push(backup_worker_copy_job(inputs, &config_checksum));
        out.push(object_replicator_job(inputs, &config_checksum));
    }
    out.push(backup_drill_job(inputs, &config_checksum));
    out.push(buildah_daemonset(inputs));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::fixture_inputs_delivery as inputs;
    use super::super::Profile;
    use super::*;

    fn by_kind<'a>(docs: &'a [Value], kind: &str, name: &str) -> &'a Value {
        docs.iter()
            .find(|d| d["kind"] == kind && d["metadata"]["name"] == name)
            .unwrap_or_else(|| panic!("no {kind}/{name}"))
    }

    #[test]
    fn the_bootstrap_job_exists_in_every_profile_with_that_profiles_superuser() {
        let single = render(&inputs(Profile::Single)).unwrap();
        let standard = render(&inputs(Profile::Standard)).unwrap();
        let multi = render(&inputs(Profile::Multi)).unwrap();
        for docs in [&single, &standard] {
            let job = by_kind(docs, "Job", "cogneva-db-role-bootstrap");
            assert!(job["spec"]["template"]["spec"]["containers"][0]["env"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["name"] == "PGUSER" && e["value"] == "cog_user"));
        }
        let job = by_kind(&multi, "Job", "cogneva-patroni-role-bootstrap");
        let env = job["spec"]["template"]["spec"]["containers"][0]["env"]
            .as_array()
            .unwrap();
        assert!(env
            .iter()
            .any(|e| e["name"] == "PGUSER" && e["value"] == "postgres"));
        assert!(env.iter().any(|e| {
            e["name"] == "PGPASSWORD"
                && e["valueFrom"]["secretKeyRef"]["name"] == "patroni-credentials"
                && e["valueFrom"]["secretKeyRef"]["key"] == "superuser-password"
        }));
    }

    #[test]
    fn the_background_containers_take_the_single_image_input() {
        for profile in [Profile::Single, Profile::Multi, Profile::Standard] {
            let docs = render(&inputs(profile)).unwrap();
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
            "83e4ab3dd9900544e8636e4b78a776a337ef510013b6d107acceb5c5b9163dde"
        );
        assert_eq!(
            coverage_hash(Profile::Standard),
            "83e4ab3dd9900544e8636e4b78a776a337ef510013b6d107acceb5c5b9163dde"
        );
        assert_eq!(
            coverage_hash(Profile::Multi),
            "1aa9e7c93314281bebbd635e21ff1323184b8c110e1eb3f576cc985b12ce63f8"
        );
    }

    #[test]
    fn the_multi_profile_keeps_its_own_claims_and_moves_offsite_work_to_workers() {
        let single = render(&inputs(Profile::Single)).unwrap();
        let multi = render(&inputs(Profile::Multi)).unwrap();
        let drill_single = by_kind(&single, "CronJob", "cogneva-backup-drill");
        let drill_multi = by_kind(&multi, "CronJob", "cogneva-backup-drill");
        assert!(
            drill_single["spec"]["jobTemplate"]["spec"]["template"]["spec"]["volumes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["persistentVolumeClaim"]["claimName"] == "cogneva-backup-pvc")
        );
        let drill_pod = &drill_multi["spec"]["jobTemplate"]["spec"]["template"]["spec"];
        let drill_volumes = drill_pod["volumes"].as_array().unwrap();
        assert!(drill_volumes
            .iter()
            .any(|v| v["name"] == "backup" && v["emptyDir"].is_object()));
        assert!(!drill_volumes
            .iter()
            .any(|v| v["persistentVolumeClaim"]["claimName"].is_string()));
        assert!(drill_pod["containers"][0]["env"]
            .as_array()
            .unwrap()
            .iter()
            .any(
                |e| e["name"] == crate::backup::BACKUP_DRILL_FETCH_OBJECT_ENV && e["value"] == "1"
            ));

        let backup_multi = by_kind(&multi, "CronJob", "cogneva-backup");
        let backup_pod = &backup_multi["spec"]["jobTemplate"]["spec"]["template"]["spec"];
        let claims: Vec<&str> = backup_pod["volumes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v["persistentVolumeClaim"]["claimName"].as_str())
            .collect();
        assert!(claims.contains(&"app-data-new"));
        assert!(claims.contains(&"cogneva-evolution-v2-data"));
        assert!(claims.contains(&"cogneva-git-remote-v2"));
        assert!(!claims.contains(&"cogneva-evolution-data-pvc"));
        assert!(!claims.contains(&"cogneva-git-remote-pvc"));
        assert!(
            !claims.contains(&"cogneva-backup-pvc"),
            "the backup pod cannot mount a worker-bound local-path claim"
        );
        assert!(
            !claims.contains(&"seaweedfs-pvc"),
            "the backup pod reads SeaweedFS through S3, not a node-local mount"
        );
        assert!(backup_pod["volumes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["name"] == "backup" && v["emptyDir"].is_object()));
        let env = backup_pod["containers"][0]["env"].as_array().unwrap();
        assert!(env.iter().any(
            |e| e["name"] == crate::backup::BACKUP_SEAWEEDFS_OBJECT_STORE_ENV && e["value"] == "1"
        ));
        assert!(!env
            .iter()
            .any(|e| e["name"] == cog_core::env::BACKUP_SEAWEEDFS_DIR));
    }

    #[test]
    fn backup_and_drill_never_mount_a_credential_volume_and_the_package_key_is_optional() {
        for profile in [Profile::Single, Profile::Standard, Profile::Multi] {
            let docs = render(&inputs(profile)).unwrap();
            for name in ["cogneva-backup", "cogneva-backup-drill"] {
                let job = by_kind(&docs, "CronJob", name);
                let pod = &job["spec"]["jobTemplate"]["spec"]["template"]["spec"];
                let volumes = pod["volumes"].as_array().unwrap();
                assert!(
                    volumes.iter().all(|v| v["secret"].is_null()),
                    "{name}/{profile:?} must not mount a Secret volume"
                );
                let mounts = pod["containers"][0]["volumeMounts"].as_array().unwrap();
                assert!(
                    mounts.iter().all(|m| !m["mountPath"]
                        .as_str()
                        .unwrap_or("")
                        .starts_with("/secrets")),
                    "{name}/{profile:?} must not mount a credential directory"
                );
                let env = pod["containers"][0]["env"].as_array().unwrap();
                let key = env
                    .iter()
                    .find(|e| e["name"] == crate::backup_crypto::KEY_ENV)
                    .unwrap_or_else(|| panic!("{name}/{profile:?} missing package key ref"));
                assert_eq!(
                    key["valueFrom"]["secretKeyRef"]["optional"], true,
                    "{name}/{profile:?} must treat the package key as optional"
                );
                assert_eq!(
                    pod["initContainers"][0]["resources"]["limits"]["cpu"],
                    crate::render::AUX_CPU_LIMIT_SEED,
                    "{name}/{profile:?} init container must not inherit the LimitRange default"
                );
            }
        }
    }

    #[test]
    fn the_backup_job_carries_the_wal_archive_prefix_and_the_object_store_config() {
        let docs = render(&inputs(Profile::Multi)).unwrap();
        let backup = by_kind(&docs, "CronJob", "cogneva-backup");
        let pod = &backup["spec"]["jobTemplate"]["spec"]["template"]["spec"];
        let env = pod["containers"][0]["env"].as_array().unwrap();
        let named: std::collections::HashMap<&str, &Value> = env
            .iter()
            .filter_map(|e| e["name"].as_str().map(|n| (n, e)))
            .collect();
        assert_eq!(
            named
                .get(crate::pg_wal_archive::WAL_ARCHIVE_PREFIX_ENV)
                .and_then(|e| e["value"].as_str()),
            Some(crate::pg_wal_archive::WAL_ARCHIVE_PREFIX)
        );
        assert_eq!(
            named["S3_ACCESS_KEY"]["valueFrom"]["secretKeyRef"]["key"],
            "s3-access-key"
        );
        assert_eq!(
            named["COGNEVA_CONFIG_PATH"]["value"],
            "/etc/cogneva/cogneva.json"
        );
        assert!(pod["volumes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["configMap"]["name"] == "cogneva-json"));
    }

    #[test]
    fn the_multi_profile_schedules_a_physical_pg_basebackup_before_the_package() {
        let multi = render(&inputs(Profile::Multi)).unwrap();
        let base = by_kind(&multi, "CronJob", "cogneva-pg-basebackup");
        assert_eq!(base["spec"]["schedule"], "47 2 * * *");
        assert_eq!(base["spec"]["concurrencyPolicy"], "Forbid");
        let pod = &base["spec"]["jobTemplate"]["spec"]["template"]["spec"];
        assert_eq!(pod["nodeSelector"][PLACEMENT_LABEL], SITE_SERVER);
        let env = pod["containers"][0]["env"].as_array().unwrap();
        let named: std::collections::HashMap<&str, &Value> = env
            .iter()
            .filter_map(|e| e["name"].as_str().map(|n| (n, e)))
            .collect();
        assert_eq!(
            named["PGPASSWORD"]["valueFrom"]["secretKeyRef"]["name"],
            "patroni-credentials"
        );
        assert_eq!(
            named["PGPASSWORD"]["valueFrom"]["secretKeyRef"]["key"],
            "replication-password"
        );
        assert_eq!(
            named[crate::pg_wal_archive::PG_BASEBACKUP_USER_ENV]["value"],
            "replicator"
        );
        assert_eq!(
            named[crate::pg_wal_archive::PG_BASEBACKUP_PREFIX_ENV]["value"],
            crate::pg_wal_archive::PG_BASEBACKUP_PREFIX
        );
        assert_eq!(
            named[crate::pg_wal_archive::PG_BASEBACKUP_DIR_ENV]["value"],
            crate::pg_wal_archive::PG_BASEBACKUP_SHARED_DIR
        );
        let init = &pod["initContainers"][0];
        assert_eq!(init["name"], "pg-basebackup-capture");
        assert_eq!(
            init["image"],
            crate::render::patroni::image(),
            "capture runs in the image that actually ships pg_basebackup"
        );
        assert_eq!(
            init["volumeMounts"][0]["mountPath"],
            crate::pg_wal_archive::PG_BASEBACKUP_SHARED_DIR
        );
        assert!(
            init["env"].as_array().unwrap().iter().any(|e| {
                e["name"] == "PGPASSWORD"
                    && e["valueFrom"]["secretKeyRef"]["name"] == "patroni-credentials"
            }),
            "capture must authenticate with the same replication credential"
        );
        assert!(pod["volumes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["name"] == "pg-basebackup" && v.get("emptyDir").is_some()));
        let single = render(&inputs(Profile::Single)).unwrap();
        assert!(!single
            .iter()
            .any(|d| d["metadata"]["name"] == "cogneva-pg-basebackup"));
    }

    #[test]
    fn the_multi_profile_schedules_the_worker_site_backup_copy() {
        let multi = render(&inputs(Profile::Multi)).unwrap();
        let copy = by_kind(&multi, "CronJob", "cogneva-backup-worker-copy");
        let pod = &copy["spec"]["jobTemplate"]["spec"]["template"]["spec"];
        assert_eq!(pod["nodeSelector"][PER_SITE_KEY], SITE_WORKER);
        let volumes = pod["volumes"].as_array().unwrap();
        assert!(volumes.iter().any(|v| {
            v["name"] == "worker-offsite"
                && v["persistentVolumeClaim"]["claimName"] == "cogneva-backup-pvc"
        }));
        let env = pod["containers"][0]["env"].as_array().unwrap();
        assert!(env
            .iter()
            .any(|e| e["name"] == crate::pg_wal_archive::BACKUP_OBJECT_PREFIX_ENV));
        let single = render(&inputs(Profile::Single)).unwrap();
        assert!(!single
            .iter()
            .any(|d| d["metadata"]["name"] == "cogneva-backup-worker-copy"));
    }

    #[test]
    fn the_multi_profile_schedules_the_incremental_object_replicator_on_workers() {
        let multi = render(&inputs(Profile::Multi)).unwrap();
        let job = by_kind(&multi, "CronJob", "cogneva-object-replicator");
        assert_eq!(
            job["metadata"]["namespace"],
            inputs(Profile::Multi).namespace
        );
        assert_eq!(
            job["metadata"]["labels"]["app.kubernetes.io/component"],
            "object-replicator"
        );
        assert_eq!(job["spec"]["schedule"], "*/15 * * * *");
        assert_eq!(job["spec"]["concurrencyPolicy"], "Forbid");
        let pod = &job["spec"]["jobTemplate"]["spec"]["template"]["spec"];
        assert_eq!(pod["nodeSelector"][PER_SITE_KEY], SITE_WORKER);
        assert_eq!(pod["restartPolicy"], "Never");
        assert_eq!(pod["containers"][0]["args"][0], "object-replicator");
        assert_eq!(pod["containers"][0]["name"], "object-replicator");
        assert_eq!(pod["containers"][0]["image"], inputs(Profile::Multi).image);
        assert!(pod["containers"][0]["env"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "S3_ACCESS_KEY"
                && e["valueFrom"]["secretKeyRef"]["key"] == "s3-access-key"));
        assert!(pod["containers"][0]["env"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "S3_SECRET_KEY"
                && e["valueFrom"]["secretKeyRef"]["key"] == "s3-secret-key"));
        assert_eq!(
            pod["containers"][0]["env"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["name"] == crate::object_replicator::OBJECT_REPLICATOR_DIR_ENV)
                .and_then(|e| e["value"].as_str()),
            Some(crate::object_replicator::OBJECT_REPLICATOR_DEFAULT_DIR)
        );
        assert!(pod["volumes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["hostPath"]["path"] == "/var/lib/cogneva-worker-objects"));
        assert!(pod["containers"][0]["volumeMounts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["mountPath"] == crate::object_replicator::OBJECT_REPLICATOR_DEFAULT_DIR));
        let single = render(&inputs(Profile::Single)).unwrap();
        assert!(!single
            .iter()
            .any(|d| d["metadata"]["name"] == "cogneva-object-replicator"));
        let standard = render(&inputs(Profile::Standard)).unwrap();
        assert!(!standard
            .iter()
            .any(|d| d["metadata"]["name"] == "cogneva-object-replicator"));
    }

    #[test]
    fn the_backup_job_carries_the_rpo_reading_and_derived_schedule() {
        let mut i = inputs(Profile::Single);
        i.topology.backup_rpo_seconds = 900;
        let job = backup_job(&i, "checksum");
        assert_eq!(job["spec"]["schedule"], "*/15 * * * *");
        let env = job["spec"]["jobTemplate"]["spec"]["template"]["spec"]["containers"][0]["env"]
            .as_array()
            .unwrap();
        assert!(env
            .iter()
            .any(|e| { e["name"] == cog_core::env::BACKUP_RPO_SECONDS && e["value"] == "900" }));
        let rendered_env = env
            .iter()
            .find(|e| e["name"] == crate::render::RENDER_INPUTS_JSON_ENV)
            .and_then(|e| e["value"].as_str())
            .expect("the backup Job carries the render inputs");
        let decoded = {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD
                .decode(rendered_env)
                .expect("render inputs are base64")
        };
        let carried: super::Inputs =
            serde_json::from_slice(&decoded).expect("render inputs decode to Inputs");
        assert_eq!(carried.profile, Profile::Single);
        assert_eq!(carried.ready_servers, i.ready_servers);
        assert_eq!(carried.image, i.image);
        assert_eq!(carried.namespace, i.namespace);
        assert_eq!(carried.secrets_create, i.secrets_create);
        assert_eq!(carried.raw, i.raw);
        assert_eq!(
            carried.limit_range.default_memory,
            i.limit_range.default_memory
        );
        assert_eq!(
            carried.limit_range.largest_source,
            i.limit_range.largest_source
        );
        assert_eq!(carried.topology.backup_rpo_seconds, 900);
        assert!(
            carried.config.cogneva_json.is_empty(),
            "the backup env must not carry cogneva.json; the pod reads the mounted ConfigMap file"
        );
        assert_eq!(
            carried.config.prompts, i.config.prompts,
            "prompts are small and still travel with the carried inputs"
        );
    }

    #[test]
    fn backup_schedule_follows_the_measured_rpo_reading() {
        let mut topology = super::super::TopologyReadings::default();
        assert_eq!(super::backup_schedule(&topology), "17 3 * * *");
        topology.backup_rpo_seconds = 900;
        assert_eq!(super::backup_schedule(&topology), "*/15 * * * *");
        topology.backup_rpo_seconds = 30;
        assert_eq!(super::backup_schedule(&topology), "* * * * *");
        topology.backup_rpo_seconds = 7200;
        assert_eq!(super::backup_schedule(&topology), "17 */2 * * *");
        topology.backup_rpo_seconds = 86_400;
        assert_eq!(super::backup_schedule(&topology), "17 3 * * *");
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
        assert_eq!(
            k3s["spec"]["template"]["spec"]["containers"][0]["resources"]["limits"]["cpu"],
            crate::render::AUX_CPU_LIMIT_SEED,
            "the idle builder holder must not inherit the cluster-wide LimitRange CPU share"
        );
    }
}
