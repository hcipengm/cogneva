//! 集群内恢复的用户入口：分块上传备份包，然后起一趟自治恢复 Job。
//!
//! 网关只搬运字节并创建 Job，不自己停写者或灌数据库：恢复期间业务 Deployment
//! 会被缩到 0，网关进程也会一起退出。所有需要在断线后继续完成、并且必须幂等重跑
//! 的动作，都交给恢复 Job 二进制自己完成。

use std::path::{Path, PathBuf};

use axum::{
    body::Body,
    extract::{Path as AxumPath, Query},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use futures::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

use cog_core::{
    RestorePhase, RestoreState, RESTORE_JOB_LABEL_KEY, RESTORE_JOB_LABEL_VALUE,
    RESTORE_UPLOAD_CHUNK_BYTES,
};

use crate::backup_admin::{cronjob_name, is_package_name};
use crate::llm_admin::KubeClient;

const RESTORE_SERVICE_ACCOUNT: &str = "cogneva-restore";
const RESTORE_PATRONI_STATEFULSET: &str = "patroni";
const RESTORE_DATABASE_PASSWORD_ENV: &str = "RESTORE_PG_PASSWORD";
const RESTORE_DATABASE_URL_ENV: &str = cog_core::env::DATABASE_URL;

#[derive(Debug, Deserialize)]
pub struct UploadQuery {
    offset: u64,
    total: u64,
}

#[derive(Debug, Deserialize)]
pub struct StartRequest {
    name: String,
    #[serde(default)]
    overwrite: bool,
    #[serde(default)]
    accept_rev_mismatch: bool,
}

fn package_dir() -> PathBuf {
    RestoreState::dir()
}

fn package_path(name: &str) -> PathBuf {
    package_dir().join(name)
}

fn part_path(name: &str) -> PathBuf {
    package_dir().join(format!(".{name}.uploading"))
}

fn lock_path() -> PathBuf {
    package_dir().join(".lock")
}

struct RestoreLock {
    _file: std::fs::File,
}

fn acquire_restore_lock() -> Result<RestoreLock, String> {
    std::fs::create_dir_all(package_dir()).map_err(|e| format!("创建恢复目录失败: {e}"))?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path())
        .map_err(|e| format!("打开恢复锁失败: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            return Err("另一次上传或恢复正在进行；等它结束再试".into());
        }
    }
    Ok(RestoreLock { _file: file })
}

fn error_response(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    (
        status,
        Json(json!({ "code": code, "message": message.into() })),
    )
        .into_response()
}

/// 一个包允许的最大分块。协议固定值：浏览器与服务端共用同一个声明，避免任一边
/// 改成默认的 9 MiB 时被网关默认 10 MiB 请求体上限以另一种方式拒绝。
fn chunk_limit() -> u64 {
    RESTORE_UPLOAD_CHUNK_BYTES as u64
}

/// POST /api/v1/admin/backup/restore/upload/{name}?offset=N&total=M
///
/// 按顺序追加同一份包。`offset` 必须等于当前已收字节数；到 `total` 时核完
/// 整包 sha256 再原子改名发布。这样浏览器只需按块读本地文件，网关也不把整包
/// 放进内存。
pub async fn upload_handler(
    AxumPath(name): AxumPath<String>,
    Query(query): Query<UploadQuery>,
    body: Body,
) -> Response {
    if !is_package_name(&name) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "bad_name",
            "这不是一个备份包文件名",
        );
    }
    if query.total == 0 || query.offset > query.total {
        return error_response(
            StatusCode::BAD_REQUEST,
            "bad_range",
            "offset 必须不大于 total，且 total 不能为 0",
        );
    }

    let _lock = match acquire_restore_lock() {
        Ok(lock) => lock,
        Err(message) => return error_response(StatusCode::CONFLICT, "restore_busy", message),
    };

    let part = part_path(&name);
    let target = package_path(&name);
    let opened = if query.offset == 0 {
        tokio::fs::File::create(&part)
            .await
            .map_err(|e| e.to_string())
    } else {
        match tokio::fs::OpenOptions::new().write(true).open(&part).await {
            Ok(mut file) => {
                let len = file
                    .metadata()
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|m| {
                        if m.len() == query.offset {
                            Ok(())
                        } else {
                            Err(format!(
                                "上传偏移不连续：盘上已有 {} 字节，请求从 {} 开始",
                                m.len(),
                                query.offset
                            ))
                        }
                    });
                match len {
                    Ok(()) => {
                        if let Err(e) = file.seek(std::io::SeekFrom::Start(query.offset)).await {
                            Err(e.to_string())
                        } else {
                            Ok(file)
                        }
                    }
                    Err(e) => Err(e),
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err("还没有开始上传；第一块必须从 offset=0 开始".into())
            }
            Err(error) => Err(error.to_string()),
        }
    };
    let mut file = match opened {
        Ok(file) => file,
        Err(message) => {
            return error_response(StatusCode::CONFLICT, "upload_offset_mismatch", message);
        }
    };

    let mut received = 0u64;
    let mut stream = body.into_data_stream();
    let write_result: Result<(), String> = async {
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| format!("读取上传字节失败: {e}"))?;
            received = received.saturating_add(chunk.len() as u64);
            if received > chunk_limit() {
                return Err(format!("单块超过 {} 字节", RESTORE_UPLOAD_CHUNK_BYTES));
            }
            if query.offset.saturating_add(received) > query.total {
                return Err("上传字节超过了声明的 total".into());
            }
            file.write_all(&chunk)
                .await
                .map_err(|e| format!("写上传文件失败: {e}"))?;
        }
        file.flush()
            .await
            .map_err(|e| format!("刷新上传文件失败: {e}"))
    }
    .await;
    if let Err(message) = write_result {
        drop(file);
        if let Ok(file) = tokio::fs::OpenOptions::new().write(true).open(&part).await {
            cog_core::ignore_lost!(file.set_len(query.offset).await);
        }
        return error_response(StatusCode::BAD_REQUEST, "upload_failed", message);
    }

    let new_offset = match file.metadata().await {
        Ok(meta) => meta.len(),
        Err(error) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "upload_stat_failed",
                error.to_string(),
            );
        }
    };
    drop(file);

    if new_offset < query.total {
        return (
            StatusCode::OK,
            Json(json!({
                "complete": false,
                "offset": new_offset,
                "total": query.total,
            })),
        )
            .into_response();
    }

    let digest = match sha256_file(&part).await {
        Ok(digest) => digest,
        Err(message) => {
            cog_core::ignore_lost!(tokio::fs::remove_file(&part).await);
            return error_response(StatusCode::INTERNAL_SERVER_ERROR, "hash_failed", message);
        }
    };
    if let Err(error) = tokio::fs::rename(&part, &target).await {
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "publish_failed",
            error.to_string(),
        );
    }

    let mut state = RestoreState::new(name.clone(), query.total, Some(digest.clone()));
    if let Ok(Some(previous)) = RestoreState::load() {
        if previous.phase == RestorePhase::Failed {
            state.original_replicas = previous.original_replicas;
            state.standby_was_suspended = previous.standby_was_suspended;
        }
    }
    if let Err(error) = save_state_async(state).await {
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "state_write_failed",
            error,
        );
    }
    (
        StatusCode::OK,
        Json(json!({
            "complete": true,
            "offset": query.total,
            "total": query.total,
            "sha256": digest,
        })),
    )
        .into_response()
}

async fn sha256_file(path: &Path) -> Result<String, String> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 1 << 20];
        loop {
            let read = file.read(&mut buffer).map_err(|e| e.to_string())?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        Ok(hex::encode(hasher.finalize()))
    })
    .await
    .map_err(|e| format!("计算文件摘要任务失败: {e}"))?
}

async fn save_state_async(mut state: RestoreState) -> Result<(), String> {
    tokio::task::spawn_blocking(move || state.save().map_err(|e| e.to_string()))
        .await
        .map_err(|e| format!("保存恢复状态任务失败: {e}"))?
}

async fn load_state_async() -> Result<Option<RestoreState>, String> {
    tokio::task::spawn_blocking(RestoreState::load)
        .await
        .map_err(|e| format!("读取恢复状态任务失败: {e}"))?
        .map_err(|e| e.to_string())
}

fn restore_job(
    cronjob: &Value,
    package: &str,
    job_name: &str,
    patroni: bool,
    accept_rev_mismatch: bool,
    gateway_base: &str,
) -> Result<Value, String> {
    let mut spec = cronjob
        .pointer("/spec/jobTemplate/spec")
        .cloned()
        .ok_or("备份 CronJob 里没有 jobTemplate.spec，无法派生恢复 Job")?;
    spec["backoffLimit"] = json!(0);
    spec["ttlSecondsAfterFinished"] = json!(86_400);
    spec.as_object_mut()
        .ok_or("备份 Job spec 不是对象")?
        .remove("activeDeadlineSeconds");
    let backoff_limit = spec["backoffLimit"].clone();
    let ttl_seconds_after_finished = spec["ttlSecondsAfterFinished"].clone();

    let pod = spec
        .pointer_mut("/template/spec")
        .and_then(Value::as_object_mut)
        .ok_or("备份 Job 模板里没有 pod spec")?;
    // 备份 Job 为了与进化 Pod 同节点而挂了硬亲和；进化可能已经被上一趟失败的
    // 恢复缩到 0，此时再把这条亲和抄下来会让恢复 Job 永远调度不上。local-path
    // PVC 自身的节点亲和已经足够约束 RWO 卷落点。
    pod.remove("affinity");
    pod.insert("serviceAccountName".into(), json!(RESTORE_SERVICE_ACCOUNT));

    let container_image = pod
        .get("containers")
        .and_then(Value::as_array)
        .and_then(|containers| containers.first())
        .and_then(|container| container.get("image"))
        .and_then(Value::as_str)
        .filter(|image| !image.is_empty())
        .ok_or("备份 Job 模板里没有运行镜像")?
        .to_string();
    let uid = pod
        .get("securityContext")
        .and_then(|ctx| ctx.get("runAsUser"))
        .and_then(Value::as_u64)
        .unwrap_or(1001);

    let containers = pod
        .get_mut("containers")
        .and_then(Value::as_array_mut)
        .ok_or("备份 Job 模板里没有容器")?;
    let container = containers
        .first_mut()
        .and_then(Value::as_object_mut)
        .ok_or("备份 Job 模板里没有容器")?;
    container.remove("livenessProbe");
    container.insert("name".into(), json!("restore"));
    container.insert(
        "args".into(),
        json!([
            "restore",
            format!(
                "{}/{}/{package}",
                cog_core::paths::DATA_DIR,
                cog_core::RESTORE_DIR
            ),
            "--overwrite"
        ]),
    );

    let env = container
        .get_mut("env")
        .and_then(Value::as_array_mut)
        .ok_or("备份 Job 模板里没有 env")?;
    env.retain(|entry| {
        let name = entry.get("name").and_then(Value::as_str);
        !matches!(
            name,
            Some(cog_core::progress::PROGRESS_FILE_ENV)
                | Some("APP_PASSWORD")
                | Some(RESTORE_DATABASE_PASSWORD_ENV)
                | Some(cog_core::env::RESTORE_EXTRA_DATA_ROOTS)
                | Some(cog_core::env::RESTORE_GIT_REMOTE_DIR)
                | Some(cog_core::env::RESTORE_ORCHESTRATE)
                | Some(cog_core::env::RESTORE_ACCEPT_REV_MISMATCH)
        ) && name != Some(RESTORE_DATABASE_URL_ENV)
    });

    let database_url = database_url_from_template(cronjob)?;
    let expected_prefix = "postgres://cog_app:$(APP_PASSWORD)@";
    let rest = database_url
        .strip_prefix(expected_prefix)
        .ok_or_else(|| format!("备份模板的数据库地址形状不认识: {database_url}"))?;
    let (user, secret, key) = if patroni {
        ("postgres", "patroni-credentials", "superuser-password")
    } else {
        (
            "cog_user",
            cog_core::topology::SECRET_INTERNAL,
            "pg-password",
        )
    };
    if gateway_base.trim().is_empty() {
        return Err(
            "网关未配置 COGNEVA_SECURITY_GATEWAY_BASE，恢复 Job 无法写回实例指纹".to_string(),
        );
    }
    env.push(json!({
        "name": cog_core::env::WEBHOOK_INTERNAL_SECRET,
        "valueFrom": {"secretKeyRef": {
            "name": cog_core::topology::SECRET_INTERNAL,
            "key": "webhook-internal",
            "optional": true
        }}
    }));
    env.push(json!({
        "name": cog_core::env::SECURITY_GATEWAY_BASE,
        "value": gateway_base
    }));
    env.push(json!({
        "name": RESTORE_DATABASE_PASSWORD_ENV,
        "valueFrom": {"secretKeyRef": {"name": secret, "key": key}}
    }));
    env.push(json!({
        "name": RESTORE_DATABASE_URL_ENV,
        "value": format!("postgres://{user}:$({RESTORE_DATABASE_PASSWORD_ENV})@{rest}")
    }));
    env.push(json!({
        "name": cog_core::env::RESTORE_EXTRA_DATA_ROOTS,
        "value": format!("evolution=/var/lib/{}-data", cog_core::topology::EVOLUTION)
    }));
    env.push(json!({
        "name": cog_core::env::RESTORE_GIT_REMOTE_DIR,
        "value": "/git-remote"
    }));
    env.push(json!({
        "name": cog_core::env::RESTORE_ORCHESTRATE,
        "value": "1"
    }));
    env.push(json!({
        "name": cog_core::env::RESTORE_ACCEPT_REV_MISMATCH,
        "value": if accept_rev_mismatch { "1" } else { "0" }
    }));

    let mounts = container
        .get_mut("volumeMounts")
        .and_then(Value::as_array_mut)
        .ok_or("备份 Job 模板里没有 volumeMounts")?;
    mounts.retain(|mount| {
        matches!(
            mount.get("name").and_then(Value::as_str),
            Some("data" | "evolution-data" | "git-remote" | cog_core::topology::ENV_CONFIGMAP)
        )
    });
    for mount in mounts.iter_mut() {
        if matches!(
            mount.get("name").and_then(Value::as_str),
            Some("data" | "evolution-data" | "git-remote")
        ) {
            mount["readOnly"] = json!(false);
        }
    }
    for required in ["data", "evolution-data", "git-remote"] {
        if !mounts
            .iter()
            .any(|mount| mount.get("name").and_then(Value::as_str) == Some(required))
        {
            return Err(format!("备份 Job 模板缺少恢复需要的挂载 {required}"));
        }
    }

    let volumes = pod
        .get_mut("volumes")
        .and_then(Value::as_array_mut)
        .ok_or("备份 Job 模板里没有 volumes")?;
    volumes.retain(|volume| {
        matches!(
            volume.get("name").and_then(Value::as_str),
            Some("data" | "evolution-data" | "git-remote" | cog_core::topology::ENV_CONFIGMAP)
        )
    });

    let init_command = format!(
        "mkdir -p {data}/{restore} && chown {uid}:{uid} {data} {data}/exports {data}/{restore} /evolution-data && chown -R {uid}:{uid} /git-remote",
        data = cog_core::paths::DATA_DIR,
        restore = cog_core::RESTORE_DIR,
    );
    pod.insert(
        "initContainers".into(),
        json!([{
            "name": "prepare-restore-volumes",
            "image": container_image,
            "imagePullPolicy": "Always",
            "securityContext": {"runAsNonRoot": false, "runAsUser": 0},
            "command": ["sh", "-c", init_command],
            "volumeMounts": [
                {"name": "data", "mountPath": cog_core::paths::DATA_DIR},
                {"name": "evolution-data", "mountPath": "/evolution-data"},
                {"name": "git-remote", "mountPath": "/git-remote"}
            ]
        }]),
    );

    let labels = json!({
        RESTORE_JOB_LABEL_KEY: RESTORE_JOB_LABEL_VALUE
    });
    Ok(json!({
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {
            "name": job_name,
            "labels": labels,
        },
        "spec": {
            "backoffLimit": backoff_limit,
            "ttlSecondsAfterFinished": ttl_seconds_after_finished,
            "template": {
                "metadata": {"labels": labels},
                "spec": pod,
            }
        }
    }))
}

fn database_url_from_template(cronjob: &Value) -> Result<String, String> {
    cronjob
        .pointer("/spec/jobTemplate/spec/template/spec/containers/0/env")
        .and_then(Value::as_array)
        .and_then(|env| {
            env.iter().find(|entry| {
                entry.get("name").and_then(Value::as_str) == Some(RESTORE_DATABASE_URL_ENV)
            })
        })
        .and_then(|entry| entry.get("value"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "备份 Job 模板没有数据库地址".to_string())
}

async fn active_restore(client: &KubeClient) -> Result<bool, String> {
    let namespace = client.namespace();
    let jobs = client
        .get_json(&format!(
            "/apis/batch/v1/namespaces/{namespace}/jobs?labelSelector={RESTORE_JOB_LABEL_KEY}%3D{RESTORE_JOB_LABEL_VALUE}"
        ))
        .await?;
    let items = jobs
        .get("items")
        .and_then(Value::as_array)
        .ok_or("apiserver 的 Job 列表里没有 items")?;
    Ok(items.iter().any(job_is_in_flight))
}

fn job_is_in_flight(job: &Value) -> bool {
    let status = job.get("status");
    let terminal_condition = status
        .and_then(|status| status.get("conditions"))
        .and_then(Value::as_array)
        .is_some_and(|conditions| {
            conditions.iter().any(|condition| {
                condition.get("status").and_then(Value::as_str) == Some("True")
                    && matches!(
                        condition.get("type").and_then(Value::as_str),
                        Some("Complete" | "Failed")
                    )
            })
        });
    let terminal_count = status.is_some_and(|status| {
        status.get("succeeded").and_then(Value::as_i64).unwrap_or(0) > 0
            || status.get("failed").and_then(Value::as_i64).unwrap_or(0) > 0
    });
    !terminal_condition && !terminal_count
}

/// POST /api/v1/admin/backup/restore/start
pub async fn start_handler(Json(request): Json<StartRequest>) -> Response {
    if !is_package_name(&request.name) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "bad_name",
            "这不是一个备份包文件名",
        );
    }
    if !request.overwrite {
        return error_response(
            StatusCode::BAD_REQUEST,
            "overwrite_unconfirmed",
            "恢复会覆盖已有数据库行；请求必须显式确认 overwrite=true",
        );
    }

    let _lock = match acquire_restore_lock() {
        Ok(lock) => lock,
        Err(message) => return error_response(StatusCode::CONFLICT, "restore_busy", message),
    };
    let client = match KubeClient::in_cluster() {
        Ok(client) => client,
        Err(error) => {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "not_in_cluster",
                format!("恢复 Job 只能在集群内创建: {error}"),
            );
        }
    };
    match active_restore(&client).await {
        Ok(true) => {
            return error_response(
                StatusCode::CONFLICT,
                "restore_running",
                "已经有一趟恢复在跑",
            );
        }
        Ok(false) => {}
        Err(error) => {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "restore_state_unreadable",
                error,
            );
        }
    }

    let package = package_path(&request.name);
    let bytes = match tokio::fs::metadata(&package).await {
        Ok(meta) if meta.is_file() => meta.len(),
        Ok(_) => {
            return error_response(StatusCode::BAD_REQUEST, "bad_package", "上传目标不是文件");
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return error_response(
                StatusCode::NOT_FOUND,
                "package_not_uploaded",
                "这个包还没有上传完成",
            );
        }
        Err(error) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "package_stat_failed",
                error.to_string(),
            );
        }
    };

    let previous = match load_state_async().await {
        Ok(state) => state,
        Err(error) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "state_read_failed",
                error,
            );
        }
    };
    let mut state = match previous {
        Some(previous)
            if previous.package == request.name && previous.phase == RestorePhase::Failed =>
        {
            previous
        }
        Some(previous) if previous.package == request.name => {
            let mut fresh = RestoreState::new(request.name.clone(), bytes, previous.package_sha256);
            fresh.job = None;
            fresh
        }
        Some(previous) if previous.phase == RestorePhase::Failed => {
            let mut fresh = RestoreState::new(request.name.clone(), bytes, None);
            fresh.original_replicas = previous.original_replicas;
            fresh.standby_was_suspended = previous.standby_was_suspended;
            fresh
        }
        _ => RestoreState::new(request.name.clone(), bytes, None),
    };
    state.phase = RestorePhase::Starting;
    state.error = None;
    state.message = None;
    state.package_bytes = bytes;

    let namespace = client.namespace().to_string();
    let cronjob = match client
        .get_json(&format!(
            "/apis/batch/v1/namespaces/{namespace}/cronjobs/{}",
            cronjob_name()
        ))
        .await
    {
        Ok(cronjob) => cronjob,
        Err(error) => {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "backup_template_unreadable",
                error,
            );
        }
    };
    let patroni = match client
        .get_optional_json(&format!(
            "/apis/apps/v1/namespaces/{namespace}/statefulsets/{RESTORE_PATRONI_STATEFULSET}"
        ))
        .await
    {
        Ok(found) => found.is_some(),
        Err(error) => {
            return error_response(StatusCode::SERVICE_UNAVAILABLE, "profile_unreadable", error);
        }
    };
    let job_name = format!(
        "cogneva-restore-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    );
    let gateway_base = std::env::var(cog_core::env::SECURITY_GATEWAY_BASE).unwrap_or_default();
    let job = match restore_job(
        &cronjob,
        &request.name,
        &job_name,
        patroni,
        request.accept_rev_mismatch,
        &gateway_base,
    ) {
        Ok(job) => job,
        Err(error) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "restore_job_invalid",
                error,
            );
        }
    };
    state.job = Some(job_name.clone());
    if let Err(error) = save_state_async(state.clone()).await {
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "state_write_failed",
            error,
        );
    }

    let created = client
        .post_json(&format!("/apis/batch/v1/namespaces/{namespace}/jobs"), job)
        .await;
    if let Err(error) = created {
        state.phase = RestorePhase::Failed;
        state.error = Some(error.clone());
        let _ = save_state_async(state).await;
        return error_response(StatusCode::CONFLICT, "restore_job_create_failed", error);
    }

    (
        StatusCode::ACCEPTED,
        Json(json!({ "job": job_name, "package": request.name })),
    )
        .into_response()
}

/// GET /api/v1/admin/backup/restore/status
pub async fn status_handler() -> Response {
    match load_state_async().await {
        Ok(state) => (StatusCode::OK, Json(json!({ "state": state }))).into_response(),
        Err(error) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "state_read_failed",
            error,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cronjob() -> Value {
        json!({
            "spec": {"jobTemplate": {"spec": {
                "backoffLimit": 1,
                "activeDeadlineSeconds": 7200,
                "template": {"spec": {
                    "affinity": {"podAffinity": {"requiredDuringSchedulingIgnoredDuringExecution": []}},
                    "securityContext": {"runAsNonRoot": true, "runAsUser": 1001},
                    "containers": [{
                        "name": "backup",
                        "image": "localhost:30500/cogneva:local",
                        "args": ["backup"],
                        "livenessProbe": {"exec": {"command": ["true"]}},
                        "env": [
                            {"name": "APP_PASSWORD", "valueFrom": {"secretKeyRef": {"name": "cogneva-secrets", "key": "app-password"}}},
                            {"name": "COGNEVA_DATABASE_URL", "value": "postgres://cog_app:$(APP_PASSWORD)@postgres.cogneva.svc.cluster.local:5432/cogneva"},
                            {"name": "COGNEVA_BACKUP_EXTRA_DATA_ROOTS", "value": "evolution=/var/lib/cogneva-evolution-data"},
                            {"name": "S3_ACCESS_KEY", "valueFrom": {"secretKeyRef": {"name": "cogneva-secrets", "key": "s3-access-key"}}}
                        ],
                        "volumeMounts": [
                            {"name": "data", "mountPath": "/var/lib/cogneva-data", "readOnly": true},
                            {"name": "evolution-data", "mountPath": "/var/lib/cogneva-evolution-data", "readOnly": true},
                            {"name": "git-remote", "mountPath": "/git-remote", "readOnly": true},
                            {"name": "backup", "mountPath": "/backups"},
                            {"name": "offsite", "mountPath": "/offsite"},
                            {"name": "cogneva-json", "mountPath": "/etc/cogneva", "readOnly": true},
                            {"name": "progress", "mountPath": "/var/run/cogneva-progress"}
                        ]
                    }],
                    "volumes": [
                        {"name": "data", "persistentVolumeClaim": {"claimName": "app-data"}},
                        {"name": "evolution-data", "persistentVolumeClaim": {"claimName": "evolution-data"}},
                        {"name": "git-remote", "persistentVolumeClaim": {"claimName": "git-remote"}},
                        {"name": "backup", "emptyDir": {}},
                        {"name": "offsite", "hostPath": {"path": "/tmp/offsite"}},
                        {"name": "cogneva-json", "configMap": {"name": "cogneva-json"}},
                        {"name": "progress", "emptyDir": {}}
                    ]
                }}
            }}}
        })
    }

    #[test]
    fn a_restore_job_contains_the_restore_arguments_and_writable_volumes() {
        let job = restore_job(
            &cronjob(),
            "cogneva-backup-1.tar.zst",
            "cogneva-restore-test",
            false,
            false,
            "http://cogneva-security-gateway:8081",
        )
        .unwrap();
        assert_eq!(job["spec"]["backoffLimit"], 0);
        assert_eq!(
            job["spec"]["template"]["spec"]["serviceAccountName"],
            RESTORE_SERVICE_ACCOUNT
        );
        assert_eq!(
            job["spec"]["template"]["spec"]["containers"][0]["args"][0],
            "restore"
        );
        let pod = &job["spec"]["template"]["spec"];
        let mounts = pod["containers"][0]["volumeMounts"].as_array().unwrap();
        let names: Vec<&str> = mounts
            .iter()
            .filter_map(|mount| mount["name"].as_str())
            .collect();
        assert!(
            names.contains(&"data")
                && names.contains(&"evolution-data")
                && names.contains(&"git-remote")
        );
        assert!(!names.contains(&"backup") && !names.contains(&"progress"));
        assert_eq!(pod["containers"][0]["livenessProbe"], Value::Null);
        assert_eq!(pod["affinity"], Value::Null);
    }

    #[test]
    fn a_just_created_job_counts_as_in_flight_until_it_reaches_a_terminal_state() {
        assert!(job_is_in_flight(&json!({"metadata": {"name": "new"}})));
        assert!(job_is_in_flight(&json!({"status": {"active": 1}})));
        assert!(!job_is_in_flight(&json!({
            "status": {"conditions": [{"type": "Complete", "status": "True"}]}
        })));
        assert!(!job_is_in_flight(&json!({"status": {"failed": 1}})));
    }
}
