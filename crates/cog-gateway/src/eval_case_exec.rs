//! A39：一道评测题在平台执行器的笼里跑一次——**专用**端点，不是通用 shell。
//!
//! 与 `/api/v1/sandbox/execute` 差的不是路径，是权威面。那一条是字节码执行面（只收
//! `wasm_bytes_b64`）；把它放宽成「任何已认证调用者可以提交任意命令」等于在执行器的笼上
//! 开一个 shell API。这一条只收一种载荷——**一条题面入口命令**——并且：
//!
//! - **资源上限由服务端给**，调用方不能声明：一道题拿到多少核与多少内存是平台按场地定的，
//!   不是题自带的（否则「这一格要更多机器」就成了可以自己答应自己的请求）；
//! - **时限须为正且有上界**：调用方给的是一个数，零与没有时限同形，服务端拒掉它，
//!   并把上界夹到 [`MAX_TIMEOUT_SECS`]；没有时限的题与没有上限的题在队列上是同一种坏形状；
//! - **工作目录只能是绝对路径**，默认 [`DEFAULT_WORKSPACE`]；它由平台物化，题不自己检出。
//!
//! 这条端点本身不做授权：它挂在网关的授权层后面，与 `/api/v1/eval/*` 同一层——调用者要能
//! 走到评测那一面。决策记录在 tasks/A39.md（B+C 路线，属主 2026-12-11）。

use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;

use cog_core::contract::sandbox::{ResourceLimits, SandboxPayload, SandboxRequest};

/// 题面入口默认落在哪。与 `cog_core::contract::eval_case_job::WORKSPACE_MOUNT_PATH` 同一个目录：
/// 笼路与 Job 路对同一道题说的是同一棵树。
pub const DEFAULT_WORKSPACE: &str = cog_core::contract::eval_case_job::WORKSPACE_MOUNT_PATH;

/// 时限的上界：一小时。更长的题该拆，而不是让一条许可被一道题按住。
// cap: fixed — 一道题一小时是这一面的界；更长的题要拆，不是把一条许可按更久
// wall: 一道评测题的一次命令执行 / 到点后这一跑以超时错误结束，不写成功事件 / 重跑是新的执行，不从中断点续跑
pub const MAX_TIMEOUT_SECS: u64 = 3600;

/// 一道题在笼里跑一次的请求。
#[derive(Debug, Clone, Deserialize)]
pub struct EvalCaseExecuteRequest {
    /// 队列上的任务号或题号：进执行器的任务标签，也是这一跑在日志里的名字。
    pub case_id: String,
    /// 题面入口的那条命令（一条，不拼第二个 shell）。
    pub entrypoint: String,
    /// 工作树在笼里的路径；缺省是 [`DEFAULT_WORKSPACE`]。
    #[serde(default)]
    pub workspace: Option<String>,
    /// 这道题的墙（秒）；服务端会夹在上下界之间。
    pub timeout_secs: u64,
}

/// 一跑的结果。与 `SandboxResult` 的同名字段一一对应，故意不把 `output`/`resource_usage`
/// 透出去：这一面只回答「这条命令跑出了什么」。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EvalCaseExecuteReply {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
    pub duration_ms: u64,
}

/// 工作目录是不是一条路径：绝对、无空白/引号/分号等 shell 字符、无 `..` 段。
fn workspace_allowed(workspace: &str) -> bool {
    workspace.starts_with('/')
        && !workspace.split('/').any(|seg| seg == "..")
        && workspace
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
}

/// 单引号包住一段文本（shell 转义：内部的 `'` 写成 `'\''`）。
fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// 这道题在笼里实际跑的那条命令。
///
/// 两处不是装饰：工作目录与入口**各自**单引号转义（入口里本来就有引号与管道，不能再套一层
/// `sh -c "…"`）；时限交给 `timeout`——只把秒数写进 `input` 是给执行器看的建议，这一条
/// 命令自己带的墙才在笼里真的收住它（超时退出码 124）。
pub fn cage_command(workspace: &str, entrypoint: &str, timeout_secs: u64) -> String {
    format!(
        "cd -- {} && exec timeout -k 5 {}s sh -c {}",
        shell_quote(workspace),
        timeout_secs,
        shell_quote(entrypoint)
    )
}

/// 服务端给这道题的资源上限。
///
/// 与 `cog_core::contract::eval_case_job::default_limits()` 同一组数；平台 Job 清单直接复用
/// `cog_core::contract::eval_case_job::untrusted_job`，两条路共享同一份资源界定义。
pub fn eval_case_limits() -> ResourceLimits {
    cog_core::contract::eval_case_job::default_limits()
}

/// 跑一道题。`backend` 为 `None` 时 503——「这个部署没接执行器」不是一道题的失败。
pub async fn execute_case(
    backend: Option<&Arc<dyn cog_core::SandboxBackend>>,
    req: EvalCaseExecuteRequest,
) -> Response {
    let Some(backend) = backend else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "sandbox_backend_not_configured"})),
        )
            .into_response();
    };
    if req.case_id.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "empty_case_id"})),
        )
            .into_response();
    }
    if req.entrypoint.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "empty_entrypoint"})),
        )
            .into_response();
    }
    let workspace = req
        .workspace
        .unwrap_or_else(|| DEFAULT_WORKSPACE.to_string());
    if !workspace.starts_with('/') {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "workspace_not_absolute", "workspace": workspace})),
        )
            .into_response();
    }
    // 工作目录进的是 shell 命令行。只放行路径里本来就有的字符，且不许 `..` 段：
    // 一个带空格、分号或引号的「路径」在请求里看着像目录，拼进 `cd` 之后就是另一条命令。
    if !workspace_allowed(&workspace) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "workspace_not_a_path", "workspace": workspace})),
        )
            .into_response();
    }
    // Zero is not a wall: a request that names no timeout is refused, not clamped.
    if req.timeout_secs == 0 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "no_wall", "timeout_secs": req.timeout_secs})),
        )
            .into_response();
    }
    let timeout = req.timeout_secs.min(MAX_TIMEOUT_SECS);

    let run = backend
        .execute(&SandboxRequest {
            task_id: req.case_id.clone(),
            agent_id: "eval".to_string(),
            payload: SandboxPayload::Command {
                command: cage_command(&workspace, &req.entrypoint, timeout),
            },
            input: json!({ "case_id": req.case_id, "timeout_secs": timeout }),
            limits: eval_case_limits(),
        })
        .await;
    match run {
        Ok(result) => (
            StatusCode::OK,
            Json(json!({
                "stdout": result.stdout,
                "stderr": result.stderr,
                "exit_code": result.exit_code,
                "duration_ms": result.duration_ms,
            })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "execution_failed", "message": e.to_string()})),
        )
            .into_response(),
    }
}

/// Request to submit an untrusted/heterogeneous eval case as a platform Job.
#[derive(Debug, Clone, Deserialize)]
pub struct EvalCaseJobRequest {
    pub task_id: String,
    pub case: cog_core::contract::eval_case_job::QueuedCase,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub workspace_claim: Option<String>,
    #[serde(default)]
    pub service_account: Option<String>,
    /// Site where the case input lives / has capacity; the Job pod is placed
    /// there by nodeSelector instead of drifting across sites.
    #[serde(default)]
    pub placement_site: Option<String>,
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Build the batch Job manifest from the request and platform defaults.
pub fn untrusted_job_manifest(
    req: &EvalCaseJobRequest,
    namespace: &str,
) -> Result<serde_json::Value, String> {
    let image = req
        .image
        .clone()
        .or_else(|| env_nonempty(cog_core::env::IMAGE_REF))
        .ok_or_else(|| "eval Job image is not configured".to_string())?;
    let workspace_claim = req
        .workspace_claim
        .clone()
        .or_else(|| env_nonempty("COGNEVA_EVAL_WORKSPACE_CLAIM"))
        .ok_or_else(|| "eval Job workspace_claim is not configured".to_string())?;
    let service_account = req
        .service_account
        .clone()
        .or_else(|| env_nonempty("COGNEVA_EVAL_SERVICE_ACCOUNT"))
        .unwrap_or_else(|| "cogneva-eval".to_string());
    let spec = cog_core::contract::eval_case_job::JobSpec {
        namespace: namespace.to_string(),
        image,
        workspace_claim,
        service_account,
        placement_site: req
            .placement_site
            .clone()
            .or_else(|| env_nonempty(cog_core::contract::eval_case_job::EVAL_JOB_SITE_ENV)),
    };
    cog_core::contract::eval_case_job::untrusted_job(&req.case, &spec, &req.task_id)
        .map_err(|e| format!("invalid eval Job request: {e:?}"))
}

/// `POST /api/v1/eval/cases/job` — platform-created Job for untrusted cases.
pub async fn submit_case_job(req: EvalCaseJobRequest) -> Response {
    let client = match crate::llm_admin::KubeClient::in_cluster() {
        Ok(client) => client,
        Err(error) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error": "cluster_client_unavailable", "message": error})),
            )
                .into_response()
        }
    };
    let namespace = client.namespace().to_string();
    if req.task_id.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "empty_task_id"})),
        )
            .into_response();
    }
    let job = match untrusted_job_manifest(&req, &namespace) {
        Ok(job) => job,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "invalid_eval_job", "message": error})),
            )
                .into_response()
        }
    };
    match client
        .post_json(&format!("/apis/batch/v1/namespaces/{namespace}/jobs"), job)
        .await
    {
        Ok(created) => (StatusCode::CREATED, Json(json!({"job": created}))).into_response(),
        Err(error) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": "job_create_failed", "message": error})),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use cog_core::{SFError, SFResult};

    #[derive(Default)]
    struct Recording {
        seen: Mutex<Vec<SandboxRequest>>,
    }

    #[async_trait]
    impl cog_core::SandboxBackend for Recording {
        async fn execute(
            &self,
            req: &SandboxRequest,
        ) -> SFResult<cog_core::contract::sandbox::SandboxResult> {
            self.seen.lock().expect("seen").push(req.clone());
            Ok(cog_core::contract::sandbox::SandboxResult {
                stdout: "done".into(),
                exit_code: 0,
                ..Default::default()
            })
        }

        async fn precompile(&self, _bytes: &[u8]) -> SFResult<String> {
            Err(SFError::Agent("not wasm".into()))
        }
    }

    fn request(entry: &str) -> EvalCaseExecuteRequest {
        EvalCaseExecuteRequest {
            case_id: "case-1".into(),
            entrypoint: entry.into(),
            workspace: None,
            timeout_secs: 600,
        }
    }

    async fn read_body(response: Response) -> (StatusCode, serde_json::Value) {
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("body");
        (status, serde_json::from_slice(&bytes).expect("json"))
    }

    /// 正常一跑：命令带着工作目录，资源上限由服务端给（调用方没有这一位），回答是结果本身。
    #[tokio::test]
    async fn a_case_runs_with_the_server_chosen_limits_and_default_workspace() {
        let backend = Arc::new(Recording::default());
        let (status, reply) = read_body(
            execute_case(
                Some(&(backend.clone() as Arc<dyn cog_core::SandboxBackend>)),
                request("./run.sh"),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(reply["stdout"], "done");
        let seen = backend.seen.lock().expect("seen").clone();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].task_id, "case-1");
        assert_eq!(seen[0].agent_id, "eval");
        assert_eq!(
            seen[0].limits.max_cpu_millicores,
            eval_case_limits().max_cpu_millicores
        );
        match &seen[0].payload {
            SandboxPayload::Command { command } => {
                // 工作目录与入口各自单引号转义，墙由 timeout 真正带在命令上。
                assert_eq!(
                    command,
                    "cd -- '/workspace' && exec timeout -k 5 600s sh -c './run.sh'"
                );
            }
            other => panic!("a case runs as one command, got {other:?}"),
        }
        assert_eq!(seen[0].input["timeout_secs"], 600);
    }

    /// 时限夹在界里：给 0 是「没有墙」，拒；给一年是「把许可按一年」，夹到一小时。
    #[tokio::test]
    async fn the_wall_is_required_and_server_capped() {
        let backend = Arc::new(Recording::default());
        let b: Arc<dyn cog_core::SandboxBackend> = backend.clone();
        let (status, _) = read_body(
            execute_case(
                Some(&b),
                EvalCaseExecuteRequest {
                    timeout_secs: 0,
                    ..request("./run.sh")
                },
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let mut long = request("./run.sh");
        long.timeout_secs = 10_000_000;
        let (status, _) = read_body(execute_case(Some(&b), long).await).await;
        assert_eq!(status, StatusCode::OK);
        let seen = backend.seen.lock().expect("seen").clone();
        assert_eq!(
            seen.last().expect("ran").input["timeout_secs"],
            MAX_TIMEOUT_SECS
        );
    }

    /// 空入口与非绝对工作目录都拒；没有执行器是 503，不是一道题失败。
    #[tokio::test]
    async fn malformed_requests_and_a_missing_executor_have_their_own_answers() {
        let backend: Arc<dyn cog_core::SandboxBackend> = Arc::new(Recording::default());
        let (status, body) = read_body(execute_case(Some(&backend), request("  ")).await).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "empty_entrypoint");

        let mut no_case = request("./run.sh");
        no_case.case_id = "   ".into();
        let (status, body) = read_body(execute_case(Some(&backend), no_case).await).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "empty_case_id");

        let mut rel = request("./run.sh");
        rel.workspace = Some("relative/dir".into());
        let (status, body) = read_body(execute_case(Some(&backend), rel).await).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "workspace_not_absolute");

        let (status, body) = read_body(execute_case(None, request("./run.sh")).await).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"], "sandbox_backend_not_configured");
    }

    /// 工作目录只放行路径字符、不许 `..`；带分号/空格/引号的「路径」在请求里像目录，
    /// 拼进 `cd` 之后就是另一条命令。
    #[tokio::test]
    async fn a_workspace_that_is_not_a_plain_path_is_refused() {
        let backend: Arc<dyn cog_core::SandboxBackend> = Arc::new(Recording::default());
        for bad in [
            "/workspace; rm -rf /",
            "/a b",
            "/x/y\n",
            "/../../etc",
            "/ws'",
        ] {
            let mut req = request("./run.sh");
            req.workspace = Some(bad.into());
            let (status, body) = read_body(execute_case(Some(&backend), req).await).await;
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "workspace {bad:?} must be refused"
            );
            assert_eq!(body["error"], "workspace_not_a_path", "{bad:?}: {body}");
        }
        let mut good = request("./run.sh");
        good.workspace = Some("/var/lib/cogneva/work-1".into());
        let (status, _) = read_body(execute_case(Some(&backend), good).await).await;
        assert_eq!(status, StatusCode::OK);
    }

    /// 入口本身可以带引号与管道：它整段被单引号包住、内部的 `'` 被转义，仍是**一条**
    /// 题面入口，而不是第二条命令。
    #[test]
    fn the_entrypoint_is_quoted_as_one_command_with_its_wall() {
        let cmd = cage_command("/workspace", "echo 'hi' && ./run.sh | tee out", 30);
        assert_eq!(
            cmd,
            "cd -- '/workspace' && exec timeout -k 5 30s sh -c 'echo '\\''hi'\\'' && ./run.sh | tee out'"
        );
    }

    /// 两条执行路共享同一份契约上限：网关不另存一组数，改了契约两边一起变。
    #[test]
    fn the_server_limits_are_the_contract_eval_limits() {
        let l = eval_case_limits();
        let expected = cog_core::contract::eval_case_job::default_limits();
        assert_eq!(l.max_cpu_millicores, expected.max_cpu_millicores);
        assert_eq!(l.max_memory_mb, expected.max_memory_mb);
        assert_eq!(l.max_disk_mb, expected.max_disk_mb);
        assert_eq!(l.allow_network, expected.allow_network);
    }
    #[test]
    fn an_untrusted_eval_job_manifest_carries_platform_labels_limits_and_wall() {
        let case = cog_core::contract::eval_case_job::QueuedCase {
            dataset: "swe".into(),
            case_id: "case-9".into(),
            entrypoint: "./run.sh".into(),
            workspace: cog_core::contract::eval_case_job::WorkspaceRef {
                rev: "abc123".into(),
                paths: vec!["src/".into()],
            },
            isolation: cog_core::contract::eval_case_job::Isolation::Untrusted,
            timeout_secs: 900,
            retries: 2,
        };
        let req = EvalCaseJobRequest {
            task_id: "task-9".into(),
            case,
            image: Some("registry.example/cogneva:eval".into()),
            workspace_claim: Some("eval-workspace-claim".into()),
            service_account: Some("cogneva-eval".into()),
            placement_site: None,
        };
        let job = untrusted_job_manifest(&req, "cogneva").expect("manifest");
        assert_eq!(job["metadata"]["labels"]["app"], "eval-table");
        assert_eq!(job["spec"]["activeDeadlineSeconds"], 900);
        assert_eq!(job["spec"]["backoffLimit"], 2);
        let pod = &job["spec"]["template"]["spec"];
        assert_eq!(pod["serviceAccountName"], "cogneva-eval");
        assert_eq!(pod["automountServiceAccountToken"], false);
        assert_eq!(
            pod["volumes"][0]["persistentVolumeClaim"]["claimName"],
            "eval-workspace-claim"
        );
    }
}
