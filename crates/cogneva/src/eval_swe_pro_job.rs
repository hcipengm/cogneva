//! SWE-bench Pro's platform Job backend.
//!
//! Each instance runs in its own platform Job with the case's image, a
//! workspace volume, input/output directories, resource limits and a wall
//! deadline. Tool calls and official test runs are executed inside that Job's
//! pod through `kubectl exec`; no host container runtime is used.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use cog_core::{SFError, SFResult, ToolExecutor};
use cog_eval::{
    parse_test_list, swe_pro_tool_definitions, tools_bound_to, CaseEnv, EvalCase, ExecOutcome,
    ExecRequest, ExecRunner, ExecSeam, FinishReason, SweProBackend, SweProTestReport, ToolFactory,
};

use crate::eval_toolathlon::{PodRuntime, RunOutcome};

// cap: fixed — filenames declared by the SWE-bench Pro harness contract
const RUN_SCRIPT: &str = "run_script.sh";
// cap: fixed — filenames declared by the SWE-bench Pro harness contract
const PARSER_SCRIPT: &str = "parser.py";
pub const SWE_PRO_RUN_SCRIPTS_DIR: &str = "swe-bench-pro-os/run_scripts";
// cap: fixed — the SWE-bench Pro case image's working directory contract
const WORK_DIR: &str = "/app";
// cap: fixed — upstream SWE-bench Pro image repository contract.
const IMAGE_REPO: &str = "scaleapi/swe-bench_pro-v2";
// cap: fixed — upstream registry host used when no mirror override is configured.
const IMAGE_HOST: &str = "ghcr.io";
const ENV_IMAGE_MIRROR: &str = "COGNEVA_EVAL_IMAGE_MIRROR";

/// Image reference for one SWE-bench Pro instance, honoring the configured
/// registry mirror.
/// Compose one SWE-bench Pro image reference from a host and instance id.
fn swe_pro_image_ref(host: &str, instance_id: &str) -> String {
    let host = host.trim().trim_end_matches('/');
    let host = if host.is_empty() { IMAGE_HOST } else { host };
    format!("{host}/{IMAGE_REPO}:{instance_id}")
}

pub(crate) fn swe_pro_image_for(instance_id: &str) -> String {
    let mirror = std::env::var(ENV_IMAGE_MIRROR)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let host = mirror.as_deref().unwrap_or(IMAGE_HOST);
    swe_pro_image_ref(host, instance_id)
}

/// SWE-bench Pro tools bound to whichever platform CaseEnv (Job pod or cage)
/// actually runs the case; no host container runtime is involved.
pub fn swe_pro_tools() -> Arc<ToolFactory> {
    Arc::new(|_case, env| tools_bound_to(env, &swe_pro_tool_definitions()))
}
const WORKSPACE_DIR: &str = cog_core::contract::eval_case_job::WORKSPACE_MOUNT_PATH;
const INPUT_DIR: &str = cog_core::contract::eval_case_job::INPUT_DIR_PATH;
const OUTPUT_DIR: &str = cog_core::contract::eval_case_job::OUTPUT_DIR_PATH;
// cap: fixed — one evaluation case's Job wall; a stuck case must not pin a pod forever
// wall: 等=一次评测题 Job 跑完或 Pod 就绪 / 等不到=Job 按 activeDeadlineSeconds 被杀并由调用方清理 / 续跑=重新提交该题
const JOB_ACTIVE_DEADLINE_SECS: u64 = 3600;
// The readiness wait uses the same wall the Job itself declares, so the client
// never waits past the Kubernetes activeDeadlineSeconds that ends the Job.
// wall: 等=评测 Pod 进入 Ready / 等不到=删除 Job 并返回等待超时错误 / 续跑=下一次 acquire 重新创建 Job
const JOB_READY_DEADLINE: Duration = Duration::from_secs(JOB_ACTIVE_DEADLINE_SECS);
// cap: fixed — same 2s pod-ready polling cadence as the other eval wait loops;
// only decides how often the deadline is checked, not the deadline itself.
const JOB_READY_POLL: Duration = Duration::from_secs(2);
// cap: fixed — container name used by the Job template and kubectl exec path
const CONTAINER_NAME: &str = "app";
// cap: fixed — Kubernetes DNS label limit (63) minus the `-xxxxx` suffix the
// Job controller appends to a pod name (5 random chars plus hyphen).
const POD_NAME_MAX_LEN: usize = 63 - 6;
// cap: fixed — deterministic Job name prefix for SWE-bench Pro eval Jobs.
const POD_NAME_PREFIX: &str = "swe-pro-";
// Label key naming the eval-case holder for platform Job selectors.
const EVAL_CASE_LABEL: &str = "cogneva.io/eval-case";
// cap: fixed — 4-byte (32-bit) SHA-256 prefix makes deterministic Job names
// collision-resistant across distinct case ids without approaching the DNS limit.
const POD_NAME_HASH_BYTES: usize = 4;
// cap: fixed — hex encoding yields two digits per hashed byte; derived from the hash width.
const POD_NAME_HASH_LEN: usize = POD_NAME_HASH_BYTES * 2;
// cap: fixed — diagnostic excerpt length for command stderr/stdout in error
// messages; only bounds the log line and never changes a verdict.
const ERROR_TAIL_BYTES: usize = 400;

fn short_case_hash(seed: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(seed.as_bytes());
    hex::encode(&hasher.finalize()[..POD_NAME_HASH_BYTES])
}

fn remove_temp_manifest(path: &Path) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => tracing::warn!(
            "cannot remove temporary job manifest {}: {error}",
            path.display()
        ),
    }
}

async fn delete_job(runtime: &PodRuntime, job: &str) {
    let args = [
        "delete".to_string(),
        "job".to_string(),
        job.to_string(),
        "--ignore-not-found".to_string(),
    ];
    match runtime.exec(&args).await {
        Ok(out) if out.code == Some(0) => {}
        Ok(out) => tracing::warn!(
            "cannot delete eval Job {job}: {}",
            tail(&out.stderr, ERROR_TAIL_BYTES)
        ),
        Err(error) => tracing::warn!("cannot delete eval Job {job}: {error}"),
    }
}

fn pod_name(case_id: &str) -> String {
    let clean: String = case_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = clean.trim_matches('-');
    let budget = POD_NAME_MAX_LEN - POD_NAME_PREFIX.len() - 1 - POD_NAME_HASH_LEN;
    let clipped: String = trimmed.chars().take(budget).collect();
    let suffix = clipped.trim_end_matches('-');
    let base = if suffix.is_empty() { "case" } else { suffix };
    format!("{POD_NAME_PREFIX}{base}-{}", short_case_hash(case_id))
}

fn metadata<'a>(case: &'a EvalCase, key: &str) -> anyhow::Result<&'a str> {
    case.metadata
        .get(key)
        .map(String::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow::anyhow!("case {} carries no `{key}`", case.id))
}

fn valid_base_commit(value: &str) -> bool {
    !value.starts_with('-') && !value.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn instance_id(case: &EvalCase) -> anyhow::Result<&str> {
    let id = metadata(case, "instance_id")?;
    let components: Vec<_> = std::path::Path::new(id).components().collect();
    let plain_segment = matches!(components.as_slice(), [std::path::Component::Normal(_)]);
    let image_tag_safe = id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if !plain_segment || !image_tag_safe {
        anyhow::bail!(
            "case {} instance_id {:?} is not a plain image-tag-safe path segment",
            case.id,
            id
        );
    }
    Ok(id)
}

fn shq(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', r"'\''"))
}

fn tail(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        return text.to_string();
    }
    chars[chars.len() - max..].iter().collect()
}

fn resolve_placement_site(metadata_site: Option<&str>, env_site: Option<&str>) -> Option<String> {
    let clean = |value: Option<&str>| {
        value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    clean(metadata_site).or_else(|| clean(env_site))
}

/// Parse the case's retry metadata. Blank means zero retries; non-numeric or
/// negative values are errors, so invalid input cannot silently become a zero.
fn job_retries(case: &EvalCase) -> anyhow::Result<u32> {
    let Some(raw) = case
        .metadata
        .get("retries")
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(0);
    };
    raw.parse::<u32>().map_err(|_| {
        anyhow::anyhow!(
            "case {} retries {raw:?} is not a non-negative integer",
            case.id
        )
    })
}

fn job_placement_site(case: &EvalCase) -> Option<String> {
    let metadata_site = ["placement_site", "data_site"].iter().find_map(|key| {
        case.metadata
            .get(*key)
            .map(String::as_str)
            .filter(|value| !value.trim().is_empty())
    });
    let env_site = std::env::var(cog_core::contract::eval_case_job::EVAL_JOB_SITE_ENV).ok();
    resolve_placement_site(metadata_site, env_site.as_deref())
}

fn job_manifest(case: &EvalCase, name: &str, image: &str) -> serde_json::Value {
    let limits = cog_core::contract::eval_case_job::default_limits();
    let mut labels = serde_json::Map::new();
    labels.insert(
        cog_core::contract::eval_case_job::APP_LABEL.to_string(),
        "eval-table".into(),
    );
    labels.insert(
        cog_core::topology::LABEL_NAME.to_string(),
        cog_core::contract::eval_case_job::EVAL_CASE_WORKLOAD_NAME.into(),
    );
    labels.insert(
        cog_core::topology::LABEL_COMPONENT.to_string(),
        cog_core::contract::eval_case_job::EVAL_CASE_COMPONENT.into(),
    );
    labels.insert(EVAL_CASE_LABEL.into(), "swe-pro".into());
    let labels = serde_json::Value::Object(labels);
    let mut pod_spec = serde_json::json!({
        "restartPolicy": "Never",
        "automountServiceAccountToken": false,
        "containers": [{
            "name": CONTAINER_NAME,
            "image": image,
            "imagePullPolicy": "IfNotPresent",
            "workingDir": WORK_DIR,
            "command": ["sh", "-c", format!("mkdir -p {INPUT_DIR} {OUTPUT_DIR} && exec sleep infinity")],
            "env": [
                {"name": cog_core::contract::eval_case_job::EVAL_INPUT_DIR_ENV, "value": INPUT_DIR},
                {"name": cog_core::contract::eval_case_job::EVAL_OUTPUT_DIR_ENV, "value": OUTPUT_DIR},
            ],
            "resources": {"limits": {
                "cpu": format!("{}m", limits.max_cpu_millicores),
                "memory": format!("{}Mi", limits.max_memory_mb),
                "ephemeral-storage": format!("{}Mi", limits.max_disk_mb),
            }},
            "volumeMounts": [{"name": "workspace", "mountPath": WORKSPACE_DIR}],
        }],
        "volumes": [{"name": "workspace", "emptyDir": {}}],
    });
    if let Some(site) = job_placement_site(case) {
        pod_spec["nodeSelector"] = serde_json::json!({"cogneva.site": site});
    }
    serde_json::json!({
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {"name": name, "labels": labels.clone()},
        "spec": {
            "backoffLimit": match job_retries(case) {
                Ok(retries) => retries,
                Err(error) => {
                    tracing::warn!("{error}");
                    0
                }
            },
            "activeDeadlineSeconds": JOB_ACTIVE_DEADLINE_SECS,
            "ttlSecondsAfterFinished": cog_core::contract::eval_case_job::JOB_TTL_SECONDS,
            "template": {
                "metadata": {"labels": labels.clone()},
                "spec": pod_spec,
            }
        }
    })
}

pub struct JobSweProBackend {
    runtime: Arc<PodRuntime>,
    scripts_root: PathBuf,
}

pub async fn swe_pro_job_backend(
    data_root: &Path,
) -> Result<Option<Arc<dyn SweProBackend>>, String> {
    let Some(runtime) = PodRuntime::detect().await.map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let scripts_root = data_root.join(SWE_PRO_RUN_SCRIPTS_DIR);
    if !scripts_root.is_dir() {
        return Err(format!(
            "SWE-bench Pro official run scripts are missing under {}",
            scripts_root.display()
        ));
    }
    Ok(Some(Arc::new(JobSweProBackend {
        runtime: Arc::new(runtime),
        scripts_root,
    })))
}

struct JobPod {
    runtime: Arc<PodRuntime>,
    job: String,
    pod: String,
    /// The case's base commit; new snapshot indexes start from this tree, not
    /// from whatever HEAD the instance image happens to carry.
    base_commit: String,
    identity: String,
}

impl JobPod {
    async fn shell(&self, script: &str) -> anyhow::Result<RunOutcome> {
        let body = format!("cd {WORK_DIR} && {{\n{script}\n}}");
        self.runtime
            .exec(&[
                "exec".into(),
                self.pod.clone(),
                "-c".into(),
                CONTAINER_NAME.into(),
                "--".into(),
                "bash".into(),
                "-c".into(),
                body,
            ])
            .await
    }

    async fn write_text(&self, path: &str, content: &str) -> anyhow::Result<()> {
        use base64::Engine;
        let encoded = base64::engine::general_purpose::STANDARD.encode(content.as_bytes());
        let script = format!(
            "mkdir -p $(dirname {path})\nprintf %s {enc} | base64 -d > {path}",
            path = shq(path),
            enc = shq(&encoded)
        );
        let out = self.shell(&script).await?;
        if out.code != Some(0) {
            anyhow::bail!(
                "cannot write {path} in pod {}: {}",
                self.pod,
                tail(&out.stderr, ERROR_TAIL_BYTES)
            );
        }
        Ok(())
    }

    async fn read_text(&self, path: &str) -> anyhow::Result<String> {
        let out = self.shell(&format!("cat {}", shq(path))).await?;
        if out.code != Some(0) {
            anyhow::bail!(
                "cannot read {path} in pod {}: {}",
                self.pod,
                tail(&out.stderr, ERROR_TAIL_BYTES)
            );
        }
        Ok(out.stdout)
    }

    async fn remove(&self) {
        delete_job(&self.runtime, &self.job).await;
    }

    async fn snapshot_tree(&self) -> anyhow::Result<String> {
        let out = self
            .shell(&format!(
                "export GIT_INDEX_FILE=/tmp/foreign.index\n\
                 [ -f /tmp/foreign.index ] || git read-tree {}\n\
                 git add -A -- .\n\
                 git write-tree",
                shq(&self.base_commit)
            ))
            .await?;
        if out.code != Some(0) {
            anyhow::bail!(
                "cannot snapshot the instance tree: {}",
                tail(&out.stderr, ERROR_TAIL_BYTES)
            );
        }
        let tree = out.stdout.lines().last().unwrap_or("").trim().to_string();
        let valid =
            (tree.len() == 40 || tree.len() == 64) && tree.chars().all(|c| c.is_ascii_hexdigit());
        if !valid {
            anyhow::bail!(
                "git write-tree did not return a tree id: {}",
                tail(&out.stdout, ERROR_TAIL_BYTES)
            );
        }
        Ok(tree)
    }

    async fn tree_patch(&self, before: &str, after: &str) -> anyhow::Result<String> {
        let out = self
            .shell(&format!("git diff --binary --no-color {before} {after}"))
            .await?;
        if out.code != Some(0) {
            anyhow::bail!(
                "cannot read tree patch: {}",
                tail(&out.stderr, ERROR_TAIL_BYTES)
            );
        }
        Ok(out.stdout)
    }
}

struct JobForeignRunner {
    pod: Arc<JobPod>,
}

fn foreign_finish(code: Option<i32>) -> FinishReason {
    match code {
        Some(0) => FinishReason::Answered,
        Some(137) => FinishReason::ResourceLimit,
        _ => FinishReason::Failed,
    }
}

#[async_trait]
impl ExecRunner for JobForeignRunner {
    async fn run(&self, req: ExecRequest<'_>) -> anyhow::Result<ExecOutcome> {
        self.pod
            .write_text(cog_eval::cage_runner::CAGE_PROBLEM_PATH, req.problem)
            .await?;
        let before = self.pod.snapshot_tree().await?;
        let out = self.pod.shell(req.entrypoint).await?;
        let after = self.pod.snapshot_tree().await?;
        let patch = self.pod.tree_patch(&before, &after).await?;
        cog_eval::cage_runner::validate_patch(&patch).map_err(|e| anyhow::anyhow!(e))?;
        Ok(ExecOutcome {
            patch,
            finish: foreign_finish(out.code),
        })
    }
}

struct JobCaseEnv {
    pod: Arc<JobPod>,
}

#[async_trait]
impl CaseEnv for JobCaseEnv {
    fn id(&self) -> &str {
        &self.pod.job
    }

    fn executor(&self) -> Option<Arc<dyn ToolExecutor>> {
        Some(Arc::new(JobPodExecutor {
            pod: self.pod.clone(),
        }))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn exec_seam(&self) -> ExecSeam {
        ExecSeam::Ready(Arc::new(JobForeignRunner {
            pod: self.pod.clone(),
        }))
    }

    async fn teardown(&self) {
        self.pod.remove().await;
    }
}

fn parse_test_report(
    report: &serde_json::Value,
) -> anyhow::Result<(BTreeSet<String>, Vec<String>, Vec<String>)> {
    let tests = report
        .get("tests")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("parser output has no tests array"))?;
    let mut seen = BTreeSet::new();
    let mut passed = BTreeSet::new();
    let mut failed = Vec::new();
    let mut other = Vec::new();
    for test in tests {
        let name = test
            .get("name")
            .and_then(serde_json::Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .ok_or_else(|| anyhow::anyhow!("parser output has a test entry without a name"))?;
        if !seen.insert(name.to_string()) {
            anyhow::bail!("parser output reports test {name:?} more than once");
        }
        let status = test
            .get("status")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("parser output test {name:?} has no status"))?;
        match status {
            "PASSED" => {
                passed.insert(name.to_string());
            }
            "FAILED" => failed.push(name.to_string()),
            _ => other.push(name.to_string()),
        }
    }
    Ok((passed, failed, other))
}

struct JobPodExecutor {
    pod: Arc<JobPod>,
}

#[async_trait]
impl ToolExecutor for JobPodExecutor {
    async fn execute(
        &self,
        name: &str,
        arguments: serde_json::Value,
    ) -> SFResult<serde_json::Value> {
        let env = &self.pod;
        match name {
            cog_eval::SWE_PRO_TOOL_BASH => {
                let command = arguments
                    .get("command")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| SFError::Validation("bash wants a `command` string".into()))?;
                let out = env
                    .shell(command)
                    .await
                    .map_err(|e| SFError::Internal(format!("bash failed: {e}")))?;
                Ok(
                    serde_json::json!({"stdout": out.stdout, "stderr": out.stderr, "exit_code": out.code}),
                )
            }
            cog_eval::SWE_PRO_TOOL_FILE_EDIT => {
                let field = |key: &str| -> SFResult<String> {
                    arguments
                        .get(key)
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string)
                        .ok_or_else(|| {
                            SFError::Validation(format!("file_edit wants a `{key}` string"))
                        })
                };
                let path = field("path")?;
                let old = field("old_string")?;
                let new = field("new_string")?;
                if old.is_empty() {
                    return Err(SFError::Validation(
                        "file_edit wants a non-empty `old_string`".into(),
                    ));
                }
                if old == new {
                    return Err(SFError::Validation(
                        "file_edit old_string and new_string are identical; the file would not change"
                            .into(),
                    ));
                }
                let before = env
                    .read_text(&path)
                    .await
                    .map_err(|e| SFError::Internal(e.to_string()))?;
                let hits = before.matches(&old).count();
                if hits == 0 {
                    return Ok(
                        serde_json::json!({"error": format!("`old_string` does not occur in {path}")}),
                    );
                }
                if hits > 1 {
                    return Ok(
                        serde_json::json!({"error": format!("`old_string` occurs {hits} times in {path}")}),
                    );
                }
                env.write_text(&path, &before.replacen(&old, &new, 1))
                    .await
                    .map_err(|e| SFError::Internal(e.to_string()))?;
                Ok(serde_json::json!({"ok": true, "path": path}))
            }
            other => Err(SFError::Validation(format!("unknown tool `{other}`"))),
        }
    }
}

#[async_trait]
impl SweProBackend for JobSweProBackend {
    async fn acquire(&self, case: &EvalCase) -> anyhow::Result<Arc<dyn CaseEnv>> {
        job_retries(case)?;
        let instance = instance_id(case)?;
        let base = metadata(case, "base_commit")?;
        if !valid_base_commit(base) {
            anyhow::bail!(
                "case {} base_commit {:?} is not a safe git commit argument",
                case.id,
                base
            );
        }
        let image = swe_pro_image_for(instance);
        let job = pod_name(&case.id);
        // Remove a stale Job of the same name before creating this attempt's Job.
        delete_job(&self.runtime, &job).await;
        let path = std::env::temp_dir().join(format!("cogneva-{job}.json"));
        std::fs::write(&path, job_manifest(case, &job, &image).to_string())?;
        let applied = match self
            .runtime
            .exec(&["apply".into(), "-f".into(), path.display().to_string()])
            .await
        {
            Ok(out) => {
                remove_temp_manifest(&path);
                out
            }
            Err(error) => {
                remove_temp_manifest(&path);
                return Err(error);
            }
        };
        if applied.code != Some(0) {
            anyhow::bail!(
                "cannot create Job for {}: {}",
                case.id,
                tail(&applied.stderr, ERROR_TAIL_BYTES)
            );
        }
        // The Job's pod name is deterministic in the k3s default scheduler only after
        // creation; ask the API for the label-selected pod. Any failure after the Job
        // exists funnels through one cleanup so a failed read cannot leak the Job.
        let ready: anyhow::Result<String> = async {
            let deadline = tokio::time::Instant::now() + JOB_READY_DEADLINE;
            loop {
                let out = self
                    .runtime
                    .exec(&[
                        "get".into(),
                        "pods".into(),
                        "-l".into(),
                        format!("job-name={job}"),
                        "-o".into(),
                        "jsonpath={.items[0].metadata.name}".into(),
                    ])
                    .await?;
                if out.code != Some(0) {
                    anyhow::bail!(
                        "cannot read Job pod for {}: {}",
                        case.id,
                        tail(&out.stderr, ERROR_TAIL_BYTES)
                    );
                }
                let name = out.stdout.trim().to_string();
                if !name.is_empty() {
                    let status = self
                        .runtime
                        .exec(&[
                            "get".into(),
                            "pod".into(),
                            name.clone(),
                            "-o".into(),
                            "jsonpath={.status.phase}/{.status.containerStatuses[0].ready}".into(),
                        ])
                        .await?;
                    if status.code != Some(0) {
                        anyhow::bail!(
                            "cannot read Job pod {} status for {}: {}",
                            name,
                            case.id,
                            tail(&status.stderr, ERROR_TAIL_BYTES)
                        );
                    }
                    let state = status.stdout.trim();
                    if state == "Running/true" {
                        break Ok(name);
                    }
                    if state.starts_with("Failed/") {
                        anyhow::bail!("Job pod for {} failed before it became ready", case.id);
                    }
                }
                if tokio::time::Instant::now() >= deadline {
                    anyhow::bail!(
                        "Job for {} did not become ready within {}s",
                        case.id,
                        JOB_READY_DEADLINE.as_secs()
                    );
                }
                tokio::time::sleep(JOB_READY_POLL).await;
            }
        }
        .await;
        let pod = match ready {
            Ok(pod) => pod,
            Err(error) => {
                delete_job(&self.runtime, &job).await;
                return Err(error);
            }
        };
        let pod = Arc::new(JobPod {
            runtime: self.runtime.clone(),
            job: job.clone(),
            pod,
            base_commit: base.to_string(),
            identity: format!("image\t{image}\nbase-commit\t{base}\njob\t{job}"),
        });
        let reset = match pod
            .shell(&format!("git read-tree --reset -u {}", shq(base)))
            .await
        {
            Ok(out) => out,
            Err(error) => {
                pod.remove().await;
                return Err(error);
            }
        };
        if reset.code != Some(0) {
            pod.remove().await;
            anyhow::bail!(
                "cannot reset {} to {base}: {}",
                case.id,
                tail(&reset.stderr, ERROR_TAIL_BYTES)
            );
        }
        if let Some(setup) = case
            .metadata
            .get("before_repo_set_cmd")
            .map(String::as_str)
            .map(str::trim)
            .filter(|command| !command.is_empty())
        {
            let setup_run = match pod.shell(setup).await {
                Ok(out) => out,
                Err(error) => {
                    pod.remove().await;
                    return Err(error);
                }
            };
            if setup_run.code != Some(0) {
                pod.remove().await;
                anyhow::bail!(
                    "before_repo_set_cmd failed for {}: {}",
                    case.id,
                    tail(&setup_run.stderr, ERROR_TAIL_BYTES)
                );
            }
        }
        Ok(Arc::new(JobCaseEnv { pod }))
    }

    async fn run_tests(
        &self,
        env: &Arc<dyn CaseEnv>,
        case: &EvalCase,
    ) -> anyhow::Result<SweProTestReport> {
        let env = env
            .as_any()
            .downcast_ref::<JobCaseEnv>()
            .map(|c| c.pod.as_ref())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "case {} was judged against an environment this backend did not create",
                    case.id
                )
            })?;
        let instance = instance_id(case)?;
        let dir = self.scripts_root.join(instance);
        let run_script = dir.join(RUN_SCRIPT);
        let parser_script = dir.join(PARSER_SCRIPT);
        for path in [&run_script, &parser_script] {
            if !path.is_file() {
                env.remove().await;
                anyhow::bail!("{} is missing", path.display());
            }
        }
        if let Err(error) = env.shell(&format!("mkdir -p {WORKSPACE_DIR}")).await {
            env.remove().await;
            return Err(error);
        }
        // The test patch is judge-side input: apply it only here, immediately
        // before the official test script runs, so the solving agent never sees
        // the hidden tests in its workspace.
        let test_patch = case
            .metadata
            .get("test_patch")
            .map(String::as_str)
            .unwrap_or("");
        if !test_patch.trim().is_empty() {
            if let Err(error) = env.write_text("/tmp/test_patch.diff", test_patch).await {
                env.remove().await;
                return Err(error);
            }
            let applied = match env.shell("git apply -v /tmp/test_patch.diff").await {
                Ok(out) => out,
                Err(error) => {
                    env.remove().await;
                    return Err(error);
                }
            };
            if applied.code != Some(0) {
                env.remove().await;
                anyhow::bail!(
                    "test_patch does not apply to {}: {}",
                    case.id,
                    tail(&applied.stderr, ERROR_TAIL_BYTES)
                );
            }
        }
        for (name, source) in [(RUN_SCRIPT, &run_script), (PARSER_SCRIPT, &parser_script)] {
            let content = match std::fs::read_to_string(source) {
                Ok(content) => content,
                Err(error) => {
                    env.remove().await;
                    return Err(error.into());
                }
            };
            if let Err(error) = env
                .write_text(&format!("{WORKSPACE_DIR}/{name}"), &content)
                .await
            {
                env.remove().await;
                return Err(error);
            }
        }
        let files = match case
            .metadata
            .get("selected_test_files_to_run")
            .map(String::as_str)
            .map(parse_test_list)
            .transpose()
        {
            Ok(files) => files.unwrap_or_default(),
            Err(error) => {
                env.remove().await;
                return Err(error);
            }
        };
        let arg = if files.is_empty() {
            String::new()
        } else {
            format!(" {}", shq(&files.join(",")))
        };
        let ran = match env
            .shell(&format!(
                "bash {WORKSPACE_DIR}/{RUN_SCRIPT}{arg} > {WORKSPACE_DIR}/stdout.log 2> {WORKSPACE_DIR}/stderr.log"
            ))
            .await
        {
            Ok(out) => out,
            Err(error) => {
                env.remove().await;
                return Err(error);
            }
        };
        let parsed = match env
            .shell(&format!(
                "python3 {WORKSPACE_DIR}/{PARSER_SCRIPT} {WORKSPACE_DIR}/stdout.log {WORKSPACE_DIR}/stderr.log {WORKSPACE_DIR}/output.json"
            ))
            .await
        {
            Ok(out) => out,
            Err(error) => {
                env.remove().await;
                return Err(error);
            }
        };
        if parsed.code != Some(0) {
            env.remove().await;
            anyhow::bail!(
                "parser did not complete (run_script exit {:?}): {}",
                ran.code,
                tail(&parsed.stderr, ERROR_TAIL_BYTES)
            );
        }
        let raw_json = match env.read_text(&format!("{WORKSPACE_DIR}/output.json")).await {
            Ok(text) => text,
            Err(error) => {
                env.remove().await;
                return Err(error);
            }
        };
        let report: serde_json::Value = match serde_json::from_str(&raw_json) {
            Ok(value) => value,
            Err(error) => {
                env.remove().await;
                return Err(error.into());
            }
        };
        let (passed, failed, other) = match parse_test_report(&report) {
            Ok(parts) => parts,
            Err(error) => {
                env.remove().await;
                return Err(error);
            }
        };
        let raw = format!(
            "{}\nrun-script-exit\t{:?}\npassed\t{}\nfailed\t{}\nother\t{}\n",
            env.identity,
            ran.code,
            passed.len(),
            failed.len(),
            other.len()
        );
        if passed.is_empty() && failed.is_empty() && other.is_empty() {
            env.remove().await;
            anyhow::bail!("test run reported no tests at all");
        }
        Ok(SweProTestReport { passed, raw })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case() -> EvalCase {
        let mut metadata = std::collections::HashMap::new();
        metadata.insert("instance_id".into(), "repo__1".into());
        metadata.insert("base_commit".into(), "abc123".into());
        EvalCase {
            id: "swe-pro-repo__1".into(),
            name: "repo issue".into(),
            input: serde_json::json!({}),
            expected_output: None,
            expected_tools: None,
            tags: vec![],
            metrics: vec![],
            metadata,
        }
    }

    #[test]
    fn the_job_template_carries_workspace_io_limits_wall_and_retries() {
        let mut sample_case = case();
        sample_case.metadata.insert("retries".into(), " 2 ".into());
        let job = job_manifest(&sample_case, "swe-pro-repo-1", "example/image:1");
        assert_eq!(job["kind"], "Job");
        assert_eq!(job["metadata"]["labels"]["app"], "eval-table");
        assert_eq!(
            job["spec"]["template"]["metadata"]["labels"]["app.kubernetes.io/name"],
            "cogneva-eval-case"
        );
        assert_eq!(job["spec"]["backoffLimit"], 2);
        let no_retries = job_manifest(&case(), "swe-pro-repo-1b", "example/image:1");
        assert_eq!(no_retries["spec"]["backoffLimit"], 0);
        assert_eq!(
            job["spec"]["ttlSecondsAfterFinished"],
            cog_core::contract::eval_case_job::JOB_TTL_SECONDS,
            "finished Jobs must be reclaimed on the shared resource-account TTL"
        );
        assert_eq!(
            job["spec"]["activeDeadlineSeconds"],
            JOB_ACTIVE_DEADLINE_SECS
        );
        let pod = &job["spec"]["template"]["spec"];
        assert_eq!(pod["automountServiceAccountToken"], false);
        let container = &pod["containers"][0];
        assert_eq!(container["workingDir"], WORK_DIR);
        let env = container["env"].as_array().expect("env");
        assert!(env.iter().any(|e| {
            e["name"] == "COGNEVA_EVAL_INPUT_DIR"
                && e["value"] == cog_core::contract::eval_case_job::INPUT_DIR_PATH
        }));
        assert!(env.iter().any(|e| {
            e["name"] == "COGNEVA_EVAL_OUTPUT_DIR"
                && e["value"] == cog_core::contract::eval_case_job::OUTPUT_DIR_PATH
        }));
        let command = container["command"][2].as_str().expect("container command");
        assert!(
            command.contains("mkdir -p /workspace/input /workspace/output"),
            "the Job must materialize the contract input/output dirs: {command}"
        );
        assert_eq!(
            container["volumeMounts"][0]["mountPath"],
            cog_core::contract::eval_case_job::WORKSPACE_MOUNT_PATH
        );
        assert_eq!(
            container["resources"]["limits"]["ephemeral-storage"],
            format!(
                "{}Mi",
                cog_core::contract::eval_case_job::default_limits().max_disk_mb
            )
        );
        assert!(container["resources"]["limits"]["cpu"].is_string());
        assert_eq!(pod["volumes"][0]["emptyDir"], serde_json::json!({}));
        let mut placed = case();
        placed.metadata.insert("data_site".into(), "server".into());
        let located = job_manifest(&placed, "swe-pro-repo-2", "example/image:1");
        assert_eq!(
            located["spec"]["template"]["spec"]["nodeSelector"]["cogneva.site"], "server",
            "a case whose input lives on a site must stay on that site"
        );
    }

    #[test]
    fn foreign_exit_codes_map_to_finish_reasons() {
        assert_eq!(foreign_finish(Some(0)), FinishReason::Answered);
        assert_eq!(foreign_finish(Some(137)), FinishReason::ResourceLimit);
        assert_eq!(foreign_finish(Some(1)), FinishReason::Failed);
        assert_eq!(foreign_finish(None), FinishReason::Failed);
    }

    #[test]
    fn blank_data_site_does_not_pin_the_scheduler() {
        let mut blank = case();
        blank.metadata.insert("data_site".into(), "   ".into());
        let job = job_manifest(&blank, "swe-pro-repo-3", "example/image:1");
        assert!(
            job["spec"]["template"]["spec"]
                .get("nodeSelector")
                .is_none(),
            "a blank site is not a placement constraint"
        );
    }

    #[test]
    fn case_metadata_is_trimmed_before_building_a_job() {
        let mut sample = case();
        sample
            .metadata
            .insert("instance_id".into(), "  repo__1  ".into());
        sample
            .metadata
            .insert("base_commit".into(), "  abc123  ".into());
        assert_eq!(metadata(&sample, "instance_id").unwrap(), "repo__1");
        assert_eq!(metadata(&sample, "base_commit").unwrap(), "abc123");
    }

    #[test]
    fn image_reference_strips_mirror_trailing_slash() {
        assert_eq!(
            swe_pro_image_ref("mirror.example/", "repo__1"),
            "mirror.example/scaleapi/swe-bench_pro-v2:repo__1"
        );
        assert_eq!(
            swe_pro_image_ref(" /// ", "repo__1"),
            format!("{IMAGE_HOST}/{IMAGE_REPO}:repo__1")
        );
        assert_eq!(
            swe_pro_image_ref("  ghcr.io  ", "repo__1"),
            format!("{IMAGE_HOST}/{IMAGE_REPO}:repo__1")
        );
        assert_eq!(
            swe_pro_image_ref("mirror.example///", "repo__1"),
            "mirror.example/scaleapi/swe-bench_pro-v2:repo__1"
        );
    }

    #[test]
    fn a_non_numeric_retries_metadata_is_refused() {
        let mut sample = case();
        for invalid in ["two", "-1"] {
            sample.metadata.insert("retries".into(), invalid.into());
            let error = job_retries(&sample).expect_err("invalid retries must not become zero");
            assert!(error.to_string().contains("retries"), "{error}");
        }
        sample.metadata.insert("retries".into(), "  ".into());
        assert_eq!(job_retries(&sample).unwrap(), 0);
        sample.metadata.insert("retries".into(), "0".into());
        assert_eq!(job_retries(&sample).unwrap(), 0);
    }

    #[test]
    fn blank_placement_site_falls_back_to_data_site_before_env() {
        let mut sample = case();
        sample
            .metadata
            .insert("placement_site".into(), "   ".into());
        sample.metadata.insert("data_site".into(), "server".into());
        let job = job_manifest(&sample, "swe-pro-repo-4", "example/image:1");
        assert_eq!(
            job["spec"]["template"]["spec"]["nodeSelector"]["cogneva.site"],
            "server"
        );
    }

    #[test]
    fn placement_site_prefers_case_metadata_and_falls_back_to_env() {
        assert_eq!(
            resolve_placement_site(Some(" server "), Some("worker")),
            Some("server".into())
        );
        assert_eq!(
            resolve_placement_site(Some("   "), Some(" worker ")),
            Some("worker".into())
        );
        assert_eq!(resolve_placement_site(None, Some("  ")), None);
        assert_eq!(resolve_placement_site(None, None), None);
    }

    #[test]
    fn instance_ids_must_be_plain_path_segments() {
        let mut case = case();
        assert_eq!(instance_id(&case).unwrap(), "repo__1");
        case.metadata
            .insert("instance_id".into(), "../escape".into());
        assert!(instance_id(&case).is_err());
        case.metadata
            .insert("instance_id".into(), "repo/sub".into());
        assert!(instance_id(&case).is_err());
        case.metadata
            .insert("instance_id".into(), "repo:tag".into());
        assert!(instance_id(&case).is_err());
        case.metadata
            .insert("instance_id".into(), "repo@sha".into());
        assert!(instance_id(&case).is_err());
    }

    #[test]
    fn parser_output_requires_named_tests_and_statuses() {
        let report = serde_json::json!({"tests": [
            {"name": "t1", "status": "PASSED"},
            {"name": "t2", "status": "FAILED"},
            {"name": "t3", "status": "SKIPPED"}
        ]});
        let (passed, failed, other) = parse_test_report(&report).unwrap();
        assert!(passed.contains("t1"));
        assert_eq!(failed, vec!["t2".to_string()]);
        assert_eq!(other, vec!["t3".to_string()]);
        assert!(parse_test_report(&serde_json::json!({})).is_err());
        assert!(parse_test_report(&serde_json::json!({"tests": [{"status": "PASSED"}]})).is_err());
        assert!(parse_test_report(&serde_json::json!({"tests": [{"name": "t1"}]})).is_err());
        assert!(parse_test_report(&serde_json::json!({"tests": [
            {"name": "t1", "status": "PASSED"},
            {"name": "t1", "status": "FAILED"}
        ]}))
        .is_err());
    }

    #[test]
    fn base_commit_arguments_must_not_look_like_options_or_whitespace() {
        assert!(valid_base_commit("abc123"));
        assert!(!valid_base_commit("--upload-pack=evil"));
        assert!(!valid_base_commit("abc 123"));
        assert!(!valid_base_commit("abc\n123"));
    }

    #[test]
    fn pod_names_are_dns_safe_and_bounded() {
        let long_name = pod_name("swe-pro-Some_Repo/very_long_case_identifier_0123456789");
        assert!(long_name.starts_with("swe-pro-"));
        assert!(long_name.len() <= POD_NAME_MAX_LEN);
        assert!(long_name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'));
        assert!(pod_name("///").starts_with("swe-pro-case-"));
        assert_eq!(pod_name("Case_ID"), pod_name("Case_ID"));
        assert_ne!(pod_name("Case_ID"), pod_name("case_id"));
        assert_ne!(
            pod_name("swe-pro-Some_Repo/very_long_case_identifier_0123456789"),
            pod_name("swe-pro-Some_Repo/very_long_case_identifier_012345678x"),
            "distinct cases with the same prefix must not share a Job name"
        );
    }

    #[tokio::test]
    async fn acquire_does_not_expose_the_hidden_test_patch_to_the_solver() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("kubectl.log");
        let script = dir.path().join("kubectl.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{log}'\ncase \"$*\" in\n\
                 *'get pods'*) echo 'pod-1'; exit 0;;\n\
                 *'get pod pod-1'*) echo 'Running/true'; exit 0;;\n\
                 *) exit 0;;\nesac\n",
                log = log.display()
            ),
        )
        .unwrap();
        let mut c = case();
        c.metadata.insert(
            "test_patch".into(),
            "diff --git a/tests/x.py b/tests/x.py\n+hidden test\n".into(),
        );
        c.metadata.insert(
            "before_repo_set_cmd".into(),
            "echo before_repo_set_marker".into(),
        );
        let backend = JobSweProBackend {
            runtime: Arc::new(PodRuntime::for_test(
                vec!["/bin/sh".into(), script.display().to_string()],
                "cogneva",
            )),
            scripts_root: dir.path().to_path_buf(),
        };
        let env = backend.acquire(&c).await.expect("acquire succeeds");
        env.teardown().await;
        let calls = std::fs::read_to_string(&log).unwrap();
        assert!(
            !calls.contains("test_patch.diff") && !calls.contains("git apply"),
            "acquire must leave hidden tests out of the solving environment: {calls}"
        );
        assert!(
            calls.contains("before_repo_set_marker"),
            "acquire must run the row's before_repo_set_cmd before handing over the tree: {calls}"
        );
    }

    #[tokio::test]
    async fn a_failed_readiness_read_deletes_the_created_job() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("kubectl.log");
        let script = format!(
            "printf '%s\\n' \"$*\" >> '{}'; case \"$2\" in apply) exit 0;; get) echo 'connection refused' >&2; exit 1;; *) exit 0;; esac",
            log.display()
        );
        let backend = JobSweProBackend {
            runtime: Arc::new(PodRuntime::for_test(
                vec!["/bin/sh".into(), "-c".into(), script],
                "cogneva",
            )),
            scripts_root: dir.path().to_path_buf(),
        };
        let error = backend
            .acquire(&case())
            .await
            .err()
            .expect("an unreadable job pod must fail the acquire")
            .to_string();
        assert!(error.contains("cannot read Job pod"), "{error}");
        let calls = std::fs::read_to_string(&log).unwrap();
        assert!(
            calls.lines().any(|line| line.contains(" delete job ")),
            "the created Job was not cleaned up: {calls}"
        );
    }
}
