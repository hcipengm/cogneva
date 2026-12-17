//! A39：一道题的执行环境落在**平台的沙箱执行器**上，而不是评测台宿主上的一台容器。
//!
//! 评测的可信执行面改为平台已有的执行器笼，不再在宿主上起容器：
//! `SandboxBackend`——与变更验证同一条笼、同一份许可与资源账。三件事都走同一条路：
//!
//! - **模型的工具**：`bash` 是笼里的一条命令，`file_edit` 是笼里的一次精确替换（把整份文件
//!   搬过来再写回去的写法在笼边上最贵，执行器本来就握着那份字节）；
//! - **外部流派**：`exec_seam` 给的是同一个笼上的 runner（见 `cog_eval::CageForeignRunner`）；
//! - **回收**：空操作。笼是执行器那边的短生命周期对象，这道题结束它就没了；宿主容器那条路
//!   要 `remove`，因为那台容器是这道题自己起的。

use std::sync::Arc;

use async_trait::async_trait;

use cog_core::contract::sandbox::{SandboxBackend, SandboxPayload, SandboxRequest, SandboxResult};
use cog_core::{SFError, SFResult, ToolExecutor};
use cog_eval::scaffold::CaseEnv;
use cog_eval::{CageForeignRunner, ExecSeam};

/// 这道题在笼里的工作树：与 Job 路、与队列描述符里的常量是同一个目录。
pub const CAGE_WORKSPACE: &str = cog_eval::queue_case::WORKSPACE_MOUNT_PATH;

/// 一道题在笼里的环境。
pub struct CageCaseEnv {
    backend: Arc<dyn SandboxBackend>,
    /// 环境标识（题号或任务号）。进 trace，只为复现时找得回现场。
    id: String,
    workspace: String,
}

impl CageCaseEnv {
    pub fn new(backend: Arc<dyn SandboxBackend>, id: impl Into<String>) -> Self {
        Self {
            backend,
            id: id.into(),
            workspace: CAGE_WORKSPACE.to_string(),
        }
    }
}

#[async_trait]
impl CaseEnv for CageCaseEnv {
    fn id(&self) -> &str {
        &self.id
    }

    fn executor(&self) -> Option<Arc<dyn ToolExecutor>> {
        Some(Arc::new(CageToolExecutor {
            backend: self.backend.clone(),
            id: self.id.clone(),
            workspace: self.workspace.clone(),
        }))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn exec_seam(&self) -> ExecSeam {
        ExecSeam::Ready(Arc::new(CageForeignRunner::new(
            self.backend.clone(),
            self.workspace.clone(),
        )))
    }

    async fn teardown(&self) {
        // 笼由执行器按任务回收：这一侧没有一台自己起的容器要删。空操作是**正确**的回收，
        // 不是「忘了回收」。
    }
}

/// 模型喊的工具落在这道题的那只笼里。
struct CageToolExecutor {
    backend: Arc<dyn SandboxBackend>,
    id: String,
    workspace: String,
}

impl CageToolExecutor {
    async fn call(&self, payload: SandboxPayload) -> SFResult<SandboxResult> {
        self.backend
            .execute(&SandboxRequest {
                task_id: self.id.clone(),
                agent_id: "eval".to_string(),
                payload,
                input: serde_json::json!({}),
                limits: cog_core::contract::eval_case_job::default_limits(),
            })
            .await
    }
}

#[async_trait]
impl ToolExecutor for CageToolExecutor {
    async fn execute(
        &self,
        name: &str,
        arguments: serde_json::Value,
    ) -> SFResult<serde_json::Value> {
        match name {
            cog_eval::SWE_PRO_TOOL_BASH => {
                let command = arguments
                    .get("command")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| SFError::Validation("bash wants a `command`".into()))?;
                // 工作目录由调用方说：笼的命令没有 cwd 这一位，路径写进命令里。
                let run = self
                    .call(SandboxPayload::Command {
                        command: format!("cd {ws} && {command}", ws = self.workspace),
                    })
                    .await?;
                Ok(serde_json::json!({
                    "stdout": run.stdout,
                    "stderr": run.stderr,
                    "exit_code": run.exit_code,
                }))
            }
            "file_edit" => {
                let path = arguments
                    .get("path")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| SFError::Validation("file_edit wants a `path`".into()))?;
                let old = arguments
                    .get("old_string")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| SFError::Validation("file_edit wants an `old_string`".into()))?;
                let new = arguments
                    .get("new_string")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| SFError::Validation("file_edit wants a `new_string`".into()))?;
                if old.is_empty() {
                    return Err(SFError::Validation(
                        "file_edit wants a non-empty `old_string`".into(),
                    ));
                }
                let out = self
                    .call(SandboxPayload::EditFile {
                        path: path.to_string(),
                        old_string: old.to_string(),
                        new_string: new.to_string(),
                        replace_all: false,
                    })
                    .await?;
                // 一次替换恰为一处：执行器的回答里带着它替了几处，零处是「没改」，不是成功。
                if out.exit_code != 0 {
                    return Err(SFError::Agent(format!(
                        "file_edit failed in the cage (exit {}): {}",
                        out.exit_code,
                        out.stderr.trim()
                    )));
                }
                Ok(serde_json::json!({ "ok": true, "path": path, "exit_code": out.exit_code }))
            }
            other => Err(SFError::Validation(format!(
                "unknown tool `{other}`: this environment's face is exactly [{}, file_edit]",
                cog_eval::SWE_PRO_TOOL_BASH
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Scripted {
        seen: Mutex<Vec<SandboxPayload>>,
        exit_code: i32,
    }

    #[async_trait]
    impl SandboxBackend for Scripted {
        async fn execute(&self, req: &SandboxRequest) -> SFResult<SandboxResult> {
            self.seen.lock().expect("seen").push(req.payload.clone());
            Ok(SandboxResult {
                stdout: "ok".into(),
                exit_code: self.exit_code,
                ..SandboxResult::default()
            })
        }

        async fn precompile(&self, _bytes: &[u8]) -> SFResult<String> {
            Err(SFError::Agent("not wasm".into()))
        }
    }

    /// 工具落在笼里：bash 是那条命令（带工作目录），file_edit 是一次精确替换。
    #[tokio::test]
    async fn the_tools_land_in_the_cage_as_commands_and_edits() {
        let backend = Arc::new(Scripted::default());
        let env = CageCaseEnv::new(backend.clone(), "case-7");
        let tools = env.executor().expect("a cage env offers tools");
        tools
            .execute(
                cog_eval::SWE_PRO_TOOL_BASH,
                serde_json::json!({ "command": "ls -la" }),
            )
            .await
            .expect("bash runs");
        tools
            .execute(
                "file_edit",
                serde_json::json!({ "path": "a.txt", "old_string": "x", "new_string": "y" }),
            )
            .await
            .expect("an edit applies");
        let seen = backend.seen.lock().expect("seen").clone();
        assert_eq!(seen.len(), 2);
        match &seen[0] {
            SandboxPayload::Command { command } => {
                assert!(command.starts_with("cd /workspace && "), "{command}");
                assert!(command.ends_with("ls -la"), "{command}");
            }
            other => panic!("bash must be a cage command, got {other:?}"),
        }
        match &seen[1] {
            SandboxPayload::EditFile {
                path,
                old_string,
                new_string,
                replace_all,
            } => {
                assert_eq!(
                    (path.as_str(), old_string.as_str(), new_string.as_str()),
                    ("a.txt", "x", "y")
                );
                assert!(!replace_all, "一次替换只替一处");
            }
            other => panic!("file_edit must be a cage edit, got {other:?}"),
        }
    }

    /// 外部流派的缝指向同一只笼；回收是空操作而不是错误。
    #[tokio::test]
    async fn the_foreign_seam_is_this_cages_runner_and_teardown_is_a_no_op() {
        let env = CageCaseEnv::new(Arc::new(Scripted::default()), "case-8");
        assert!(env.exec_seam().is_ready());
        assert_eq!(env.id(), "case-8");
        env.teardown().await;
        // 环境标识进 trace；`as_any` 回到自己，判分那一步才读得到具体类型。
        assert!(env.as_any().downcast_ref::<CageCaseEnv>().is_some());
    }

    /// 工具面之外的名字是错误，不是空结果。
    #[tokio::test]
    async fn a_failed_cage_edit_is_an_error_not_an_ok_reply() {
        let backend = Arc::new(Scripted {
            exit_code: 1,
            ..Scripted::default()
        });
        let env = CageCaseEnv::new(backend, "case-10");
        let tools = env.executor().expect("tools");
        let err = tools
            .execute(
                "file_edit",
                serde_json::json!({ "path": "a.txt", "old_string": "x", "new_string": "y" }),
            )
            .await
            .expect_err("a non-zero edit exit must not report ok");
        assert!(err.to_string().contains("file_edit failed"), "{err}");
    }

    #[tokio::test]
    async fn a_tool_outside_the_face_is_refused() {
        let env = CageCaseEnv::new(Arc::new(Scripted::default()), "case-9");
        let tools = env.executor().expect("tools");
        let err = tools
            .execute("web_search", serde_json::json!({}))
            .await
            .expect_err("not in this face");
        assert!(err.to_string().contains("unknown tool"), "{err}");
    }
}
