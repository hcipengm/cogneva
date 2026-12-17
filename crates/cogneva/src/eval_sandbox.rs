//! A39（B 路线客户端）：把一道题投到平台的**专用评测执行端点**，拿回它的结果。
//!
//! 这是 [`SandboxBackend`] 的 HTTP 实现——`cog_eval::CageCaseEnv` 与
//! `CageForeignRunner` 拿到它就能在平台的笼里跑，而不是在评测台宿主上起容器。它只走
//! `POST /api/v1/eval/cases/execute`（`crates/cog-gateway/src/eval_case_exec.rs`），
//! **不**走 `/api/v1/sandbox/execute`：那一条是字节码面，放宽成通用 shell 会违背最小权限
//! （A39 路线 A 已被否决）。
//!
//! 这条客户端只送得出**一条命令**：端点的权威面就是「一条题面入口」，`WriteFile`/`EditFile`
//! 一类的载荷在这里是「这个端点不收」，而不是静默变成一个空结果。资源上限也不在请求里：
//! 端点按场地给，客户端带了也会被忽略——两边各说一套只会让「这一格拿到多少机器」有两个答案。

use std::sync::Arc;

use async_trait::async_trait;

use cog_core::contract::sandbox::{
    ResourceLimits, SandboxBackend, SandboxPayload, SandboxRequest, SandboxResult,
};
use cog_core::{HttpClient, HttpRequest, SFError, SFResult};

/// 端点路径。与网关的路由表同一个字符串；改名要两边一起改（A39 的门钉着）。
pub const EVAL_CASE_EXECUTE_PATH: &str = "/api/v1/eval/cases/execute";

/// 投一道题到平台评测端点。
pub struct GatewaySandboxBackend {
    http: Arc<dyn HttpClient>,
    /// 网关基址（例如 `http://cogneva-security-gateway:8080`），末尾不带斜杠也接受。
    base: String,
    /// 可选的 bearer token：与网关其余 `/api/v1/eval/*` 路由同一套授权。
    token: Option<String>,
}

impl GatewaySandboxBackend {
    pub fn new(http: Arc<dyn HttpClient>, base: impl Into<String>, token: Option<String>) -> Self {
        let token = token
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .or_else(|| {
                std::env::var(crate::eval_platform::PLATFORM_TOKEN_ENV)
                    .ok()
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
            });
        Self {
            http,
            base: base.into().trim().trim_end_matches('/').to_string(),
            token,
        }
    }

    pub fn base(&self) -> &str {
        &self.base
    }
}

#[async_trait]
impl SandboxBackend for GatewaySandboxBackend {
    async fn execute(&self, req: &SandboxRequest) -> SFResult<SandboxResult> {
        if self.base.is_empty() {
            return Err(SFError::Validation(
                "the eval endpoint base URL is empty".into(),
            ));
        }
        if req.task_id.trim().is_empty() {
            return Err(SFError::Validation(
                "SandboxRequest task_id must not be empty; the eval endpoint records it as the case id"
                    .into(),
            ));
        }
        let SandboxPayload::Command { command } = &req.payload else {
            return Err(SFError::Validation(format!(
                "this endpoint runs one case command per call; got {:?}",
                req.payload
            )));
        };
        // 端点自己拼 `cd <workspace> && <entrypoint>`；客户端把整条命令交过去，工作目录由
        // 请求的默认值给。`timeout_secs` 取这道题在队列上的墙（执行器按它收住）。
        let timeout = req
            .input
            .get("timeout_secs")
            .and_then(|v| v.as_u64())
            .filter(|value| *value > 0)
            .ok_or_else(|| {
                SFError::Validation(
                    "SandboxRequest input.timeout_secs must be a positive wall; the eval endpoint refuses a case with no wall"
                        .into(),
                )
            })?;
        let body = serde_json::json!({
            "case_id": req.task_id,
            "entrypoint": command,
            "timeout_secs": timeout,
        });
        let mut http = HttpRequest::new("POST", format!("{}{}", self.base, EVAL_CASE_EXECUTE_PATH));
        http.headers
            .insert("content-type".into(), cog_core::CONTENT_TYPE_JSON.into());
        if let Some(token) = &self.token {
            http.headers
                .insert("authorization".into(), format!("Bearer {token}"));
        }
        http.body =
            Some(serde_json::to_vec(&body).map_err(|e| {
                SFError::Internal(format!("the case request does not serialize: {e}"))
            })?);
        let response = self.http.execute(http).await?;
        if !(200..300).contains(&response.status) {
            let detail = String::from_utf8_lossy(&response.body).trim().to_string();
            return Err(SFError::Internal(format!(
                "the eval endpoint answered {}: {detail}",
                response.status
            )));
        }
        let reply: serde_json::Value = serde_json::from_slice(&response.body).map_err(|e| {
            SFError::Internal(format!("the eval endpoint's answer is not JSON: {e}"))
        })?;
        let required = |field: &str| {
            reply.get(field).ok_or_else(|| {
                SFError::Internal(format!(
                    "the eval endpoint answer is missing `{field}`; refusing to invent a run result"
                ))
            })
        };
        let stdout = required("stdout")?.as_str().ok_or_else(|| {
            SFError::Internal("the eval endpoint `stdout` is not a string".into())
        })?;
        let stderr = required("stderr")?.as_str().ok_or_else(|| {
            SFError::Internal("the eval endpoint `stderr` is not a string".into())
        })?;
        let exit_code = required("exit_code")?.as_i64().ok_or_else(|| {
            SFError::Internal("the eval endpoint `exit_code` is not an integer".into())
        })?;
        let exit_code = i32::try_from(exit_code).map_err(|_| {
            SFError::Internal(format!(
                "the eval endpoint `exit_code` {exit_code} is outside the i32 exit-code range"
            ))
        })?;
        let duration_ms = required("duration_ms")?.as_u64().ok_or_else(|| {
            SFError::Internal("the eval endpoint `duration_ms` is not an integer".into())
        })?;
        Ok(SandboxResult {
            stdout: stdout.to_string(),
            stderr: stderr.to_string(),
            exit_code,
            duration_ms,
            // 这一面只回答「这条命令跑出了什么」：其余字段保持缺省，不编。
            ..SandboxResult::default()
        })
    }

    async fn precompile(&self, _bytes: &[u8]) -> SFResult<String> {
        Err(SFError::Validation(
            "the eval endpoint does not precompile wasm; it runs one case command".into(),
        ))
    }
}

/// 端点与客户端对这道题的资源上限的**唯一**一份：两边各写一组数，会让「这一格拿到多少
/// 机器」有两个答案。网关侧是 `cog_gateway::eval_case_exec::eval_case_limits`。
pub fn eval_case_limits() -> ResourceLimits {
    cog_core::contract::eval_case_job::default_limits()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use cog_core::HttpResponse;

    #[derive(Default, Debug)]
    struct Scripted {
        seen: Mutex<Vec<HttpRequest>>,
        status: u16,
        body: String,
    }

    #[async_trait]
    impl HttpClient for Scripted {
        async fn execute(&self, req: HttpRequest) -> SFResult<HttpResponse> {
            self.seen.lock().expect("seen").push(req);
            Ok(HttpResponse {
                status: self.status.max(1),
                headers: Default::default(),
                body: self.body.clone().into_bytes(),
            })
        }
    }

    fn request(workload: SandboxPayload) -> SandboxRequest {
        SandboxRequest {
            task_id: "case-7".into(),
            agent_id: "eval".into(),
            payload: workload,
            input: serde_json::json!({ "timeout_secs": 900 }),
            limits: eval_case_limits(),
        }
    }

    /// 一条命令进端点、四个字段回来；请求带 case_id、命令与墙，基址末尾的斜杠不重复。
    #[tokio::test]
    async fn a_case_command_goes_to_the_dedicated_endpoint_and_comes_back() {
        let http = Arc::new(Scripted {
            status: 200,
            body: serde_json::json!({
                "stdout": "ok", "stderr": "", "exit_code": 0, "duration_ms": 12
            })
            .to_string(),
            ..Scripted::default()
        });
        let backend = GatewaySandboxBackend::new(http.clone(), "  http://gw:8080/  ", None);
        let out = backend
            .execute(&request(SandboxPayload::Command {
                command: "./run.sh".into(),
            }))
            .await
            .expect("a 200 answers with the run");
        assert_eq!(out.stdout, "ok");
        assert_eq!(out.exit_code, 0);
        assert_eq!(out.duration_ms, 12);

        let seen = http.seen.lock().expect("seen").clone();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].url, "http://gw:8080/api/v1/eval/cases/execute");
        assert_eq!(seen[0].method, "POST");
        let sent: serde_json::Value =
            serde_json::from_slice(seen[0].body.as_ref().expect("body")).expect("json");
        assert_eq!(sent["case_id"], "case-7");
        assert_eq!(sent["entrypoint"], "./run.sh");
        assert_eq!(sent["timeout_secs"], 900);
    }

    #[tokio::test]
    async fn missing_explicit_token_falls_back_to_the_platform_token_env() {
        std::env::set_var(crate::eval_platform::PLATFORM_TOKEN_ENV, "platform-secret");
        let http = Arc::new(Scripted {
            status: 200,
            body: serde_json::json!({
                "stdout": "ok", "stderr": "", "exit_code": 0, "duration_ms": 1
            })
            .to_string(),
            ..Scripted::default()
        });
        let backend = GatewaySandboxBackend::new(http.clone(), "http://gw", None);
        let out = backend
            .execute(&request(SandboxPayload::Command {
                command: "./run.sh".into(),
            }))
            .await;
        let explicit_http = Arc::new(Scripted {
            status: 200,
            body: serde_json::json!({
                "stdout": "ok", "stderr": "", "exit_code": 0, "duration_ms": 1
            })
            .to_string(),
            ..Scripted::default()
        });
        let explicit = GatewaySandboxBackend::new(
            explicit_http.clone(),
            "http://gw",
            Some("explicit-token".into()),
        );
        let explicit_out = explicit
            .execute(&request(SandboxPayload::Command {
                command: "./run.sh".into(),
            }))
            .await;
        let blank_http = Arc::new(Scripted {
            status: 200,
            body: serde_json::json!({
                "stdout": "ok", "stderr": "", "exit_code": 0, "duration_ms": 1
            })
            .to_string(),
            ..Scripted::default()
        });
        let blank = GatewaySandboxBackend::new(blank_http.clone(), "http://gw", Some("   ".into()));
        let blank_out = blank
            .execute(&request(SandboxPayload::Command {
                command: "./run.sh".into(),
            }))
            .await;
        std::env::remove_var(crate::eval_platform::PLATFORM_TOKEN_ENV);
        out.expect("a 200 answers with the run");
        explicit_out.expect("explicit token also answers");
        blank_out.expect("a blank explicit token falls back to env");
        let blank_seen = blank_http.seen.lock().expect("seen").clone();
        assert_eq!(
            blank_seen[0]
                .headers
                .get("authorization")
                .map(String::as_str),
            Some("Bearer platform-secret")
        );
        let seen = http.seen.lock().expect("seen").clone();
        assert_eq!(
            seen[0].headers.get("authorization").map(String::as_str),
            Some("Bearer platform-secret")
        );
        let explicit_seen = explicit_http.seen.lock().expect("seen").clone();
        assert_eq!(
            explicit_seen[0]
                .headers
                .get("authorization")
                .map(String::as_str),
            Some("Bearer explicit-token"),
            "an explicit token must win over the environment fallback"
        );
    }

    #[tokio::test]
    async fn an_empty_endpoint_base_is_refused() {
        let backend = GatewaySandboxBackend::new(Arc::new(Scripted::default()), "   ", None);
        let err = backend
            .execute(&request(SandboxPayload::Command {
                command: "./run.sh".into(),
            }))
            .await
            .expect_err("empty base must not build a relative URL");
        assert!(err.to_string().contains("base URL"), "{err}");
    }

    #[tokio::test]
    async fn a_request_without_a_case_id_is_refused() {
        let backend = GatewaySandboxBackend::new(Arc::new(Scripted::default()), "http://gw", None);
        let mut req = request(SandboxPayload::Command {
            command: "./run.sh".into(),
        });
        req.task_id = "  ".into();
        let err = backend
            .execute(&req)
            .await
            .expect_err("an empty task id must be refused before posting");
        assert!(err.to_string().contains("task_id"), "{err}");
    }

    #[tokio::test]
    async fn a_request_without_a_positive_wall_is_refused() {
        let backend = GatewaySandboxBackend::new(Arc::new(Scripted::default()), "http://gw", None);
        for input in [
            serde_json::json!({}),
            serde_json::json!({ "timeout_secs": 0 }),
        ] {
            let mut req = request(SandboxPayload::Command {
                command: "./run.sh".into(),
            });
            req.input = input;
            let err = backend
                .execute(&req)
                .await
                .expect_err("a case without a wall must be refused");
            assert!(err.to_string().contains("timeout_secs"), "{err}");
        }
    }

    /// 不是一条命令的载荷在这里是「这个端点不收」，而不是变成一个空结果。
    #[tokio::test]
    async fn a_payload_the_endpoint_does_not_carry_is_refused() {
        let backend = GatewaySandboxBackend::new(Arc::new(Scripted::default()), "http://gw", None);
        let err = backend
            .execute(&request(SandboxPayload::WriteFile {
                path: "/workspace/x".into(),
                content: "y".into(),
            }))
            .await
            .expect_err("the endpoint runs commands only");
        assert!(err.to_string().contains("one case command"), "{err}");
    }

    #[tokio::test]
    async fn a_200_without_the_contract_fields_is_refused() {
        let http = Arc::new(Scripted {
            status: 200,
            body: serde_json::json!({
                "stdout": "ok", "stderr": "", "duration_ms": 1
            })
            .to_string(),
            ..Scripted::default()
        });
        let backend = GatewaySandboxBackend::new(http, "http://gw", None);
        let err = backend
            .execute(&request(SandboxPayload::Command {
                command: "./run.sh".into(),
            }))
            .await
            .expect_err("a 200 without exit_code must not invent -1");
        assert!(err.to_string().contains("exit_code"), "{err}");
        for missing in ["stdout", "stderr", "duration_ms"] {
            let mut body = serde_json::json!({
                "stdout": "ok", "stderr": "", "exit_code": 0, "duration_ms": 1
            });
            body.as_object_mut().unwrap().remove(missing);
            let http = Arc::new(Scripted {
                status: 200,
                body: body.to_string(),
                ..Scripted::default()
            });
            let backend = GatewaySandboxBackend::new(http, "http://gw", None);
            let err = backend
                .execute(&request(SandboxPayload::Command {
                    command: "./run.sh".into(),
                }))
                .await
                .expect_err("a response missing a contract field must fail");
            assert!(err.to_string().contains(missing), "{err}");
        }
    }

    #[tokio::test]
    async fn an_out_of_range_exit_code_is_refused() {
        let http = Arc::new(Scripted {
            status: 200,
            body: serde_json::json!({
                "stdout": "ok", "stderr": "", "exit_code": 9_000_000_000i64, "duration_ms": 1
            })
            .to_string(),
            ..Scripted::default()
        });
        let backend = GatewaySandboxBackend::new(http, "http://gw", None);
        let err = backend
            .execute(&request(SandboxPayload::Command {
                command: "./run.sh".into(),
            }))
            .await
            .expect_err("an exit code outside i32 must be refused");
        assert!(err.to_string().contains("exit_code"), "{err}");
    }

    #[tokio::test]
    async fn non_string_eval_output_fields_are_refused() {
        for field in ["stdout", "stderr", "duration_ms"] {
            let mut body = serde_json::json!({
                "stdout": "ok", "stderr": "", "exit_code": 0, "duration_ms": 1
            });
            body[field] = if field == "duration_ms" {
                serde_json::json!("fast")
            } else {
                serde_json::json!(42)
            };
            let http = Arc::new(Scripted {
                status: 200,
                body: body.to_string(),
                ..Scripted::default()
            });
            let backend = GatewaySandboxBackend::new(http, "http://gw", None);
            let err = backend
                .execute(&request(SandboxPayload::Command {
                    command: "./run.sh".into(),
                }))
                .await
                .expect_err("non-string output must be refused");
            assert!(err.to_string().contains(field), "{err}");
        }
    }

    /// 非 2xx 带原样正文回来：判读的人要知道端点说了什么，不是一个「失败」。
    #[tokio::test]
    async fn a_refusal_carries_the_endpoints_own_words() {
        let http = Arc::new(Scripted {
            status: 400,
            body: r#"{"error":"no_wall"}"#.into(),
            ..Scripted::default()
        });
        let backend = GatewaySandboxBackend::new(http, "http://gw", None);
        let err = backend
            .execute(&request(SandboxPayload::Command {
                command: "x".into(),
            }))
            .await
            .expect_err("400 is an error");
        let text = err.to_string();
        assert!(text.contains("400"), "{text}");
        assert!(text.contains("no_wall"), "{text}");
    }
}
