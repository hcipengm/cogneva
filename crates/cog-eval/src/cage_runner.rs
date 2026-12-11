//! A39：外部流派在**平台执行器的笼里**跑，而不是在评测台的宿主上起一个容器。
//!
//! [`ExecRunner`] 的契约很短：题面进去，补丁与收工理由出来。容器实现（`eval_container.rs`）
//! 靠宿主上的一支运行时做这件事；这条实现把它换成平台已有的执行面——`SandboxBackend`，
//! 与变更验证同一条笼、同一份资源账。两条命令就够：
//!
//! 1. 把题面写到笼里的固定路径，跑这支流派的入口；
//! 2. 在**同一只笼**里读回它的工作树：`git add -A` 之后 `git diff --cached`，标准输出就是
//!    补丁。差分在树的那一侧做，不在调用方这边——树本来就在那儿，把它整个搬过来再比，
//!    搬的就是这道题的全部字节。
//!
//! 读不回补丁不等于「它没改东西」：那是一次测不出来，按错误返回（`Err`），与空补丁分开。

use std::sync::Arc;

use async_trait::async_trait;

use cog_core::contract::sandbox::{ResourceLimits, SandboxBackend, SandboxPayload, SandboxRequest};

use crate::exec_seam::{ExecLimits, ExecOutcome, ExecRequest, ExecRunner};
use crate::queue_case::default_limits;
use crate::scaffold::FinishReason;

/// 题面在笼里落到哪：外部流派自己怎么读它由它定，我们只承诺「这一段文字是这道题」。
pub const CAGE_PROBLEM_PATH: &str = "/tmp/foreign-problem.txt";

/// 工作树在笼里的挂载点。与 [`crate::queue_case::WORKSPACE_MOUNT_PATH`] 同一个目录：
/// 笼路与 Job 路对同一道题说的是同一棵树。
pub const CAGE_WORKSPACE_PATH: &str = crate::queue_case::WORKSPACE_MOUNT_PATH;

/// 读补丁的那条命令：把未跟踪的文件也收进来，再把整棵树的改动打出来。
///
/// `-c core.quotepath=false` 是给非 ASCII 路径的：默认的转义会让补丁里的路径变成
/// 一串 `\346\226\207` 之类的字节，判分器按路径对不上，而它看起来像「这道题没改那个文件」。
pub fn workspace_diff_command(workspace: &str) -> String {
    format!(
        "git -C {workspace} -c core.quotepath=false add -A && \
         git -C {workspace} -c core.quotepath=false diff --cached --binary"
    )
}

/// 在平台的笼里跑一支外部流派。
pub struct CageForeignRunner {
    backend: Arc<dyn SandboxBackend>,
    /// 这一道题的工作树在笼里的路径。
    workspace: String,
}

impl CageForeignRunner {
    pub fn new(backend: Arc<dyn SandboxBackend>, workspace: impl Into<String>) -> Self {
        Self {
            backend,
            workspace: workspace.into(),
        }
    }

    async fn call(
        &self,
        task_id: &str,
        payload: SandboxPayload,
    ) -> anyhow::Result<cog_core::contract::sandbox::SandboxResult> {
        self.backend
            .execute(&SandboxRequest {
                task_id: task_id.to_string(),
                agent_id: "eval".to_string(),
                payload,
                input: serde_json::json!({}),
                limits: cage_limits(ExecLimits::default()),
            })
            .await
            .map_err(|e| anyhow::anyhow!("the cage refused {task_id}: {e}"))
    }
}

/// 组合根给这支流派的上限 → 笼的资源上限。磁盘与网络不由这道题决定：沿用
/// [`default_limits`] 的那组界，只把 CPU 与内存换成这一行的。
fn cage_limits(limits: ExecLimits) -> ResourceLimits {
    let base = default_limits();
    ResourceLimits {
        max_cpu_millicores: (limits.cpus * 1000.0).round() as u32,
        max_memory_mb: (limits.memory_bytes / (1024 * 1024)) as u32,
        ..base
    }
}

fn finish_of(code: i32) -> FinishReason {
    match code {
        0 => FinishReason::Answered,
        137 => FinishReason::ResourceLimit,
        _ => FinishReason::Failed,
    }
}

#[async_trait]
impl ExecRunner for CageForeignRunner {
    async fn run(&self, req: ExecRequest<'_>) -> anyhow::Result<ExecOutcome> {
        let task_id = format!("eval-{}", req.flow);
        // 1. 题面落进笼里：题面与判分读的是同一份，外部流派看不到判分器与答案键。
        self.call(
            &task_id,
            SandboxPayload::WriteFile {
                path: CAGE_PROBLEM_PATH.to_string(),
                content: req.problem.to_string(),
            },
        )
        .await?;
        let run = self
            .call(
                &task_id,
                SandboxPayload::Command {
                    command: req.entrypoint.to_string(),
                },
            )
            .await?;
        // 2. 同一只笼里读回这棵树。读不回来是错误，不是空补丁。
        let diff = self
            .call(
                &task_id,
                SandboxPayload::Command {
                    command: workspace_diff_command(&self.workspace),
                },
            )
            .await
            .map_err(|e| anyhow::anyhow!("the workspace could not be read back: {e}"))?;
        if diff.exit_code != 0 {
            return Err(anyhow::anyhow!(
                "the workspace could not be diffed (exit {}): {}",
                diff.exit_code,
                diff.stderr.trim()
            ));
        }
        Ok(ExecOutcome {
            patch: diff.stdout,
            finish: finish_of(run.exit_code),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use cog_core::{SFError, SFResult};

    #[derive(Default)]
    struct Scripted {
        seen: Mutex<Vec<String>>,
        run_code: i32,
        diff_stdout: String,
        diff_code: i32,
        fail_write: bool,
    }

    #[async_trait]
    impl SandboxBackend for Scripted {
        async fn execute(
            &self,
            req: &SandboxRequest,
        ) -> SFResult<cog_core::contract::sandbox::SandboxResult> {
            let mut result = cog_core::contract::sandbox::SandboxResult::default();
            match &req.payload {
                SandboxPayload::WriteFile { path, .. } => {
                    self.seen
                        .lock()
                        .expect("seen")
                        .push(format!("write {path}"));
                    if self.fail_write {
                        return Err(SFError::Agent("no tmp".into()));
                    }
                }
                SandboxPayload::Command { command } => {
                    self.seen.lock().expect("seen").push(command.clone());
                    if command.contains("diff --cached") {
                        result.exit_code = self.diff_code;
                        result.stdout = self.diff_stdout.clone();
                        result.stderr = "diff failed".into();
                    } else {
                        result.exit_code = self.run_code;
                    }
                }
                other => return Err(SFError::Agent(format!("unexpected {other:?}"))),
            }
            Ok(result)
        }

        async fn precompile(&self, _bytes: &[u8]) -> SFResult<String> {
            Err(SFError::Agent("not a wasm path".into()))
        }
    }

    fn request<'a>(problem: &'a str, entry: &'a str) -> ExecRequest<'a> {
        ExecRequest {
            flow: "swe-pro",
            entrypoint: entry,
            problem,
            limits: ExecLimits::default(),
        }
    }

    /// 一趟跑三条调用：写题面、跑入口、同一只笼里读补丁；补丁就是差分那条命令的输出。
    #[tokio::test]
    async fn a_case_runs_in_the_cage_and_its_patch_is_the_tree_diff() {
        let backend = Arc::new(Scripted {
            diff_stdout: "diff --git a/x b/x\n+fixed\n".into(),
            ..Scripted::default()
        });
        let runner = CageForeignRunner::new(backend.clone(), CAGE_WORKSPACE_PATH);
        let out = runner
            .run(request!("fix the bug", "./run.sh"))
            .await
            .expect("a clean run reads its patch back");
        assert_eq!(out.patch, "diff --git a/x b/x\n+fixed\n");
        assert_eq!(out.finish, FinishReason::Answered);
        let seen = backend.seen.lock().expect("seen").clone();
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert!(seen[0].starts_with("write "), "{seen:?}");
        assert_eq!(seen[1], "./run.sh");
        assert!(seen[2].contains("git -C /workspace"), "{seen:?}");
        assert!(seen[2].contains("add -A"), "{seen:?}");
    }

    /// 入口撞上限或自己失败，补丁仍要读：它可能改了一半，而判分判的是那棵树。
    #[tokio::test]
    async fn a_failed_entrypoint_still_returns_what_it_changed() {
        let backend = Arc::new(Scripted {
            run_code: 137,
            diff_stdout: "partial".into(),
            ..Scripted::default()
        });
        let runner = CageForeignRunner::new(backend, CAGE_WORKSPACE_PATH);
        let out = runner
            .run(request!("hard problem", "./run.sh"))
            .await
            .expect("the patch is still read");
        assert_eq!(out.patch, "partial");
        assert_eq!(out.finish, FinishReason::ResourceLimit);
    }

    /// 读不回补丁是错误，不是空补丁：「它没改」与「我们没看到它改了什么」是两回事。
    #[tokio::test]
    async fn a_diff_that_cannot_be_read_is_an_error_not_an_empty_patch() {
        let backend = Arc::new(Scripted {
            diff_code: 128,
            ..Scripted::default()
        });
        let runner = CageForeignRunner::new(backend, CAGE_WORKSPACE_PATH);
        let err = runner
            .run(request!("q", "./run.sh"))
            .await
            .expect_err("an unreadable diff must not read as an empty one");
        assert!(err.to_string().contains("could not be diffed"), "{err}");
    }

    /// 上限由组合根给，换算进笼的请求：换一组数，请求里的值跟着换。
    #[test]
    fn the_cage_limits_follow_the_rows_limits() {
        let wide = cage_limits(ExecLimits {
            cpus: 4.0,
            memory_bytes: 8 * 1024 * 1024 * 1024,
        });
        assert_eq!(wide.max_cpu_millicores, 4000);
        assert_eq!(wide.max_memory_mb, 8192);
        let narrow = cage_limits(ExecLimits {
            cpus: 1.0,
            memory_bytes: 1024 * 1024 * 1024,
        });
        assert_ne!(wide.max_memory_mb, narrow.max_memory_mb);
        assert!(narrow.max_memory_mb < wide.max_memory_mb);
    }
}
