//! 恢复 Job 的集群内自治编排。
//!
//! 网关只负责分块上传与创建 Job；Job 一旦启动，就要在没有网关的情况下完成
//! 整趟恢复：先核代次和身份，再把本项目写者缩到 0、暂停 standby，恢复数据，
//! 最后把每个 Deployment 恢复回原始副本数并等到所有工作负载 Ready。失败时保持
//! 写者停止、把原因写进同一份持久状态，重跑从这份状态读原始副本数。

use std::path::{Component, Path};
use std::time::Duration;

use cog_core::{RestorePhase, RestoreState};
use cog_gateway::llm_admin::KubeClient;
use serde_json::{json, Value};

use crate::backup::{
    check_provenance, check_segment_skew, git_command, lossless_restore_refusal,
    run_restore_with_options, self_rebuilding_surface_plan, BackupManifest,
};

// cap: fixed — polling cadence for Kubernetes convergence; no total-time cap is applied here.
const POLL_INTERVAL: Duration = Duration::from_secs(2);
// cap: fixed — 一次写密钥短交换的上界：内部调用只写一个键，超时即失败重试，不是可调容量
// wall: 在等一次向安全网关写回实例指纹的内部 POST 往返 / 等不到返回 Err，让恢复 Job 失败并把原因写进恢复状态 / 不能续跑，重跑整趟恢复 Job 会重新写指纹
const GATEWAY_WRITE_TIMEOUT: Duration = Duration::from_secs(60);

pub async fn run_orchestrated(
    package: &Path,
    overwrite: bool,
    allow_lossy: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let result = run_outer(package, overwrite, allow_lossy).await;
    if let Err(error) = &result {
        if let Ok(Some(mut state)) = RestoreState::load() {
            state.phase = RestorePhase::Failed;
            state.error = Some(error.to_string());
            state.message = None;
            if let Err(save_error) = state.save() {
                tracing::error!(error = %save_error, "恢复失败状态写盘失败");
            }
        }
    }
    result
}

async fn run_outer(
    package: &Path,
    overwrite: bool,
    allow_lossy: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let manifest = manifest_from_package(package)?;
    if manifest.instance_fingerprint.trim().is_empty()
        || manifest.instance_fingerprint.trim() == "unknown"
    {
        return Err("manifest 没有可用的 instance_fingerprint，拒绝恢复".into());
    }
    if let Some(refusal) = lossless_restore_refusal(&manifest, allow_lossy) {
        return Err(refusal.into());
    }
    check_segment_skew(&manifest).map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
    self_rebuilding_surface_plan(&manifest)
        .map_err(|e| format!("可重建面没有可执行的重建路径: {e}"))?;
    prove_ancestry(&manifest)?;
    check_provenance(&manifest)?;

    let client = KubeClient::in_cluster().map_err(|e| format!("恢复 Job 不在集群内: {e}"))?;
    let namespace = client.namespace().to_string();
    let package_name = package
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("备份包文件名不是 UTF-8")?
        .to_string();

    let mut state = match RestoreState::load()? {
        Some(state) => state,
        None => RestoreState::new(
            package_name.clone(),
            std::fs::metadata(package)?.len(),
            None,
        ),
    };
    if state.package != package_name {
        return Err(format!(
            "恢复状态对应 {}，本次 Job 打开的是 {package_name}；拒绝混用两份包的状态",
            state.package
        )
        .into());
    }
    state.phase = RestorePhase::Quiescing;
    state.error = None;
    state.message = None;
    state.save()?;

    write_instance_fingerprint(&client, &namespace, &manifest.instance_fingerprint).await?;

    let app_deployments = discover_app_deployments(&client, &namespace).await?;
    if app_deployments.is_empty() {
        return Err("没有发现运行本项目镜像的 Deployment；恢复会把内存态写者留在旧状态".into());
    }
    for deployment in &app_deployments {
        let name = deployment["metadata"]["name"]
            .as_str()
            .ok_or("Deployment 没有名字")?;
        let replicas = deployment
            .pointer("/spec/replicas")
            .and_then(Value::as_u64)
            .unwrap_or(1) as u32;
        if replicas > 0 {
            state.original_replicas.insert(name.to_string(), replicas);
        }
    }
    if state.original_replicas.is_empty() {
        return Err(
            "所有本项目 Deployment 当前都是 0 副本，原始副本数未知；请先恢复集群正常运行态再重试"
                .into(),
        );
    }
    state.save()?;

    suspend_standby(&client, &namespace, &mut state).await?;

    for deployment in &app_deployments {
        let name = deployment["metadata"]["name"]
            .as_str()
            .ok_or("Deployment 没有名字")?;
        scale_deployment(&client, &namespace, name, 0).await?;
    }
    for deployment in &app_deployments {
        let name = deployment["metadata"]["name"]
            .as_str()
            .ok_or("Deployment 没有名字")?;
        wait_pods_gone(&client, &namespace, name, deployment).await?;
    }

    state.phase = RestorePhase::Restoring;
    state.save()?;
    run_restore_with_options(package, overwrite, allow_lossy).await?;

    state.phase = RestorePhase::Resuming;
    state.save()?;
    let originals = state.original_replicas.clone();
    for (name, replicas) in &originals {
        scale_deployment(&client, &namespace, name, *replicas).await?;
    }

    state.phase = RestorePhase::Verifying;
    state.save()?;
    wait_workloads_ready(&client, &namespace).await?;
    unsuspend_standby(&client, &namespace, &mut state).await?;

    state.phase = RestorePhase::Complete;
    state.error = None;
    state.message = Some(
        "数据已恢复且工作负载全部就绪；LLM API Key、GitHub/Gitee 凭证不在包内，需经现有管理入口重新注入"
            .to_string(),
    );
    state.save()?;
    tracing::info!(
        package = %package_name,
        deployments = originals.len(),
        "cluster restore completed and writers resumed"
    );
    Ok(())
}

fn manifest_from_package(path: &Path) -> Result<BackupManifest, Box<dyn std::error::Error>> {
    if path.is_dir() {
        let text = std::fs::read_to_string(path.join(crate::backup::MANIFEST_FILE))?;
        return Ok(serde_json::from_str(&text)?);
    }
    let file = std::fs::File::open(path)?;
    let decoder = zstd::Decoder::new(std::io::BufReader::new(file))?;
    let mut archive = tar::Archive::new(decoder);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let entry_path = entry.path()?.into_owned();
        let components: Vec<_> = entry_path
            .components()
            .filter(|component| !matches!(component, Component::CurDir))
            .collect();
        let is_root_manifest = components.len() == 2
            && components.last().is_some_and(|name| {
                name.as_os_str() == std::ffi::OsStr::new(crate::backup::MANIFEST_FILE)
            });
        if is_root_manifest {
            let mut text = String::new();
            std::io::Read::read_to_string(&mut entry, &mut text)?;
            return Ok(serde_json::from_str(&text)?);
        }
    }
    Err("备份包里找不到 manifest.json".into())
}

fn prove_ancestry(manifest: &BackupManifest) -> Result<(), Box<dyn std::error::Error>> {
    let current = crate::build_info::GIT_REVISION;
    if manifest.revision.is_empty() || manifest.revision == current {
        return Ok(());
    }
    let explicit = std::env::var(cog_core::env::RESTORE_ACCEPT_REV_MISMATCH)
        .map(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes"))
        .unwrap_or(false);
    let repo = std::env::var(cog_core::env::RESTORE_GIT_REMOTE_DIR)
        .unwrap_or_else(|_| "/git-remote".to_string());
    let known = git_command(Path::new(&repo))
        .args(["cat-file", "-e", &format!("{current}^{{commit}}")])
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    let ancestor = known
        && git_command(Path::new(&repo))
            .args(["merge-base", "--is-ancestor", &manifest.revision, current])
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
    if ancestor {
        std::env::set_var(
            cog_core::env::RESTORE_ANCESTRY_PACKAGE_REV,
            &manifest.revision,
        );
        std::env::set_var(cog_core::env::RESTORE_ANCESTRY_SOURCE_REV, current);
        tracing::info!(
            package = %manifest.revision,
            source = current,
            "package revision is an ancestor of the running binary"
        );
        return Ok(());
    }
    if explicit {
        tracing::warn!(
            package = %manifest.revision,
            source = current,
            "cannot prove ancestry; cross-version restore explicitly accepted"
        );
        return Ok(());
    }
    Err(format!(
        "无法在 {repo} 中证明包 rev {} 是当前镜像 rev {current} 的祖先；\
         确认要恢复请显式接受跨代恢复",
        manifest.revision
    )
    .into())
}

async fn write_instance_fingerprint(
    _client: &KubeClient,
    _namespace: &str,
    fingerprint: &str,
) -> Result<(), String> {
    let base = std::env::var(cog_core::env::SECURITY_GATEWAY_BASE)
        .map_err(|_| "恢复 Job 未配置 COGNEVA_SECURITY_GATEWAY_BASE".to_string())?;
    let secret = std::env::var(cog_core::env::WEBHOOK_INTERNAL_SECRET)
        .map_err(|_| "恢复 Job 未配置 COGNEVA_WEBHOOK_INTERNAL_SECRET".to_string())?;
    let body = serde_json::to_vec(&json!({
        "fields": {"instance-fingerprint": fingerprint},
        "b64": false,
        "restart": false
    }))
    .map_err(|e| format!("实例指纹写入请求序列化失败: {e}"))?;
    let client = reqwest::Client::builder()
        .timeout(GATEWAY_WRITE_TIMEOUT)
        .build()
        .map_err(|e| format!("构造安全网关客户端失败: {e}"))?;
    let response = client
        .post(format!(
            "{}{}",
            base.trim_end_matches('/'),
            cog_gateway::secret_write::SECRET_PATCH_PATH
        ))
        .header("Content-Type", cog_core::CONTENT_TYPE_JSON)
        .header(
            cog_gateway::secret_write::SIGNATURE_HEADER,
            cog_gateway::secret_write::sign(&secret, &body),
        )
        .body(body)
        .send()
        .await
        .map_err(|e| format!("通知安全网关写实例指纹失败: {e}"))?;
    if !response.status().is_success() {
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        return Err(format!("安全网关拒绝写实例指纹（{status}）: {text}"));
    }
    Ok(())
}

async fn discover_app_deployments(
    client: &KubeClient,
    namespace: &str,
) -> Result<Vec<Value>, String> {
    let list = client
        .get_json(&format!("/apis/apps/v1/namespaces/{namespace}/deployments"))
        .await?;
    let items = list
        .get("items")
        .and_then(Value::as_array)
        .ok_or("apiserver 的 Deployment 列表里没有 items")?;

    let image = match std::env::var(cog_core::env::IMAGE_REF)
        .ok()
        .filter(|value| !value.trim().is_empty())
    {
        Some(image) => image,
        None => items
            .iter()
            .find(|deployment| deployment.pointer("/metadata/name") == Some(&json!("cogneva")))
            .and_then(|deployment| deployment.pointer("/spec/template/spec/containers/0/image"))
            .and_then(Value::as_str)
            .ok_or("读不到当前项目镜像引用")?
            .to_string(),
    };
    let repository = image_repository(&image);
    Ok(items
        .iter()
        .filter(|deployment| {
            deployment
                .pointer("/spec/template/spec/containers")
                .and_then(Value::as_array)
                .is_some_and(|containers| {
                    containers.iter().any(|container| {
                        container
                            .get("image")
                            .and_then(Value::as_str)
                            .is_some_and(|candidate| image_repository(candidate) == repository)
                    })
                })
        })
        .cloned()
        .collect())
}

fn image_repository(image: &str) -> &str {
    let without_digest = image.split('@').next().unwrap_or(image);
    let segment_start = without_digest.rfind('/').map(|at| at + 1).unwrap_or(0);
    match without_digest[segment_start..].rfind(':') {
        Some(colon) => &without_digest[..segment_start + colon],
        None => without_digest,
    }
}

async fn scale_deployment(
    client: &KubeClient,
    namespace: &str,
    name: &str,
    replicas: u32,
) -> Result<(), String> {
    client
        .patch(
            &format!("/apis/apps/v1/namespaces/{namespace}/deployments/{name}"),
            json!({"spec": {"replicas": replicas}}),
        )
        .await
}

async fn wait_pods_gone(
    client: &KubeClient,
    namespace: &str,
    deployment_name: &str,
    deployment: &Value,
) -> Result<(), String> {
    let labels = deployment
        .pointer("/spec/selector/matchLabels")
        .and_then(Value::as_object)
        .ok_or_else(|| format!("Deployment/{deployment_name} 没有 matchLabels"))?;
    if labels.is_empty() {
        return Err(format!("Deployment/{deployment_name} 的 matchLabels 为空"));
    }
    let selector = labels
        .iter()
        .map(|(key, value)| {
            format!(
                "{}={}",
                percent_encode(key),
                percent_encode(value.as_str().unwrap_or_default())
            )
        })
        .collect::<Vec<_>>()
        .join("%2C");
    let path = format!("/api/v1/namespaces/{namespace}/pods?labelSelector={selector}");
    let mut announced = false;
    loop {
        let pods = client.get_json(&path).await?;
        let remaining = pods
            .get("items")
            .and_then(Value::as_array)
            .map_or(1, Vec::len);
        if remaining == 0 {
            if announced {
                tracing::info!(deployment = %deployment_name, "writer pods exited");
            }
            return Ok(());
        }
        if !announced {
            tracing::info!(deployment = %deployment_name, remaining, "waiting for writer pods to exit");
            announced = true;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn suspend_standby(
    client: &KubeClient,
    namespace: &str,
    state: &mut RestoreState,
) -> Result<(), String> {
    let path = format!(
        "/apis/batch/v1/namespaces/{namespace}/cronjobs/{}",
        crate::render::evolution::RECONCILE_NAME
    );
    let Some(cronjob) = client.get_optional_json(&path).await? else {
        return Ok(());
    };
    if cronjob.pointer("/spec/suspend").and_then(Value::as_bool) == Some(true) {
        return Ok(());
    }
    client
        .patch(&path, json!({"spec": {"suspend": true}}))
        .await?;
    state.standby_was_suspended = true;
    state.save().map_err(|e| e.to_string())
}

async fn unsuspend_standby(
    client: &KubeClient,
    namespace: &str,
    state: &mut RestoreState,
) -> Result<(), String> {
    if !state.standby_was_suspended {
        return Ok(());
    }
    client
        .patch(
            &format!(
                "/apis/batch/v1/namespaces/{namespace}/cronjobs/{}",
                crate::render::evolution::RECONCILE_NAME
            ),
            json!({"spec": {"suspend": false}}),
        )
        .await?;
    state.standby_was_suspended = false;
    state.save().map_err(|e| e.to_string())
}

async fn wait_workloads_ready(client: &KubeClient, namespace: &str) -> Result<(), String> {
    let deployments_path = format!("/apis/apps/v1/namespaces/{namespace}/deployments");
    let statefulsets_path = format!("/apis/apps/v1/namespaces/{namespace}/statefulsets");
    let mut last_reading = String::new();
    loop {
        let deployments = client.get_json(&deployments_path).await?;
        let statefulsets = client.get_json(&statefulsets_path).await?;
        let mut waiting = Vec::new();
        for (kind, list) in [("Deployment", &deployments), ("StatefulSet", &statefulsets)] {
            let items = list
                .get("items")
                .and_then(Value::as_array)
                .ok_or_else(|| format!("{kind} 列表里没有 items"))?;
            for item in items {
                let name = item
                    .pointer("/metadata/name")
                    .and_then(Value::as_str)
                    .unwrap_or("<unnamed>");
                if let Some(reason) = workload_not_ready(kind, name, item) {
                    waiting.push(reason);
                }
            }
        }
        if waiting.is_empty() {
            tracing::info!("all deployments and statefulsets are ready");
            return Ok(());
        }
        let reading = waiting.join("; ");
        if reading != last_reading {
            tracing::info!(waiting = %reading, "waiting for workloads to become ready");
            last_reading = reading;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

fn workload_not_ready(kind: &str, name: &str, item: &Value) -> Option<String> {
    let desired = item
        .pointer("/spec/replicas")
        .and_then(Value::as_i64)
        .unwrap_or(1);
    if desired == 0 {
        return None;
    }
    if let Some(failed) = item
        .pointer("/status/conditions")
        .and_then(Value::as_array)
        .and_then(|conditions| {
            conditions.iter().find(|condition| {
                condition.get("type").and_then(Value::as_str) == Some("Progressing")
                    && condition.get("status").and_then(Value::as_str) == Some("False")
                    && condition.get("reason").and_then(Value::as_str)
                        == Some("ProgressDeadlineExceeded")
            })
        })
        .and_then(|condition| condition.get("message").and_then(Value::as_str))
    {
        return Some(format!("{kind}/{name}: rollout failed: {failed}"));
    }
    let generation = item
        .pointer("/metadata/generation")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let observed = item
        .pointer("/status/observedGeneration")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let ready = item
        .pointer("/status/readyReplicas")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let updated = item
        .pointer("/status/updatedReplicas")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if observed < generation || ready < desired || updated < desired {
        return Some(format!(
            "{kind}/{name}: ready {ready}/{desired}, updated {updated}/{desired}, generation {observed}/{generation}"
        ));
    }
    None
}

fn percent_encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_repository_strips_both_tag_and_digest() {
        assert_eq!(
            image_repository("localhost:30500/cogneva:local"),
            "localhost:30500/cogneva"
        );
        assert_eq!(image_repository("ghcr.io/a/b@sha256:abc"), "ghcr.io/a/b");
        assert_eq!(
            image_repository("registry:5000/ns/app:rev-1"),
            "registry:5000/ns/app"
        );
    }

    #[test]
    fn workload_waits_until_generation_and_replicas_are_observed() {
        let not_ready = json!({
            "metadata": {"generation": 2},
            "spec": {"replicas": 3},
            "status": {"observedGeneration": 2, "readyReplicas": 2, "updatedReplicas": 3}
        });
        assert!(workload_not_ready("Deployment", "cogneva", &not_ready).is_some());
        let ready = json!({
            "metadata": {"generation": 2},
            "spec": {"replicas": 3},
            "status": {"observedGeneration": 2, "readyReplicas": 3, "updatedReplicas": 3}
        });
        assert!(workload_not_ready("Deployment", "cogneva", &ready).is_none());
    }

    #[test]
    fn deployment_progress_deadline_is_a_failure_reading() {
        let failed = json!({
            "metadata": {"generation": 2},
            "spec": {"replicas": 1},
            "status": {
                "observedGeneration": 2,
                "readyReplicas": 0,
                "updatedReplicas": 1,
                "conditions": [{
                    "type": "Progressing",
                    "status": "False",
                    "reason": "ProgressDeadlineExceeded",
                    "message": "nope"
                }]
            }
        });
        assert!(workload_not_ready("Deployment", "cogneva", &failed)
            .unwrap()
            .contains("rollout failed"));
    }

    #[test]
    fn label_values_are_percent_encoded_for_selector_queries() {
        assert_eq!(
            percent_encode("app.kubernetes.io/name"),
            "app.kubernetes.io%2Fname"
        );
        assert_eq!(percent_encode("cogneva"), "cogneva");
    }
}
