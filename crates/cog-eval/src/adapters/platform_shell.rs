//! `platform-shell` 一列（A39）：一道题＝一段题面 + 一条检查命令，环境是**平台执行器的笼**。
//!
//! 这一列存在的理由：A39 的笼路需要一列「环境就是平台执行器」的基准。swe-bench-pro 判分绑
//! 实例镜像（`SweProBackend::acquire/run_tests`），HLE 不要环境——都不行。这一列里：
//!
//! - **数据**：`<root>/platform-shell/cases.jsonl`，一行一题 `{id, prompt, check}`；
//! - **环境**：由组合根给（`CageCaseEnv`，跑在 `SandboxBackend` 上）；本模块不造环境，
//!   只接收 `EnvProvider` 的工厂，跟 `ExecRunner` 同一条分工；
//! - **工具**：与 swe-pro 同一张工具面（`bash` / `file_edit`），落在**这道题的笼**里；
//! - **判分**：在同一个笼里跑题目的 `check` 命令，退出码 0 记通过、其他记失败并把退出码与
//!   输出尾部写进判词。判分不看模型说了什么，看那棵树。
//!
//! 判据是「换环境/换检查命令，判词跟着变」，不是「这一列跑得起来」：`check` 的退出码
//! 是唯一的 0/1 来源，与 swe-pro 的 `fail_to_pass`/`pass_to_pass` 同一写法。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use cog_core::Tool;

use crate::bench::{Benchmark, CaseJudge, CaseSource, EnvProvider, ToolFactory, Toolkit, Verdict};
use crate::dataset::EvalCase;
use crate::scaffold::{AgentOutput, Budget, CaseEnv, ToolSet};

/// 数据文件相对 `root` 的位置。
pub const PLATFORM_SHELL_JSONL: &str = "platform-shell/cases.jsonl";
/// 这道题的检查命令放进 `metadata` 的键。题面（`input`）里看不见它。
pub const CHECK_COMMAND_KEY: &str = "check_command";
/// 验收这一列的工具面：swe-pro 的那两件（bash / file_edit）。
pub use crate::adapters::swe_pro::{
    swe_pro_tool_definitions as platform_shell_tool_definitions, SWE_PRO_TOOL_BASH,
    SWE_PRO_TOOL_FILE_EDIT,
};

#[derive(serde::Deserialize)]
struct Row {
    id: String,
    prompt: String,
    check: String,
}

/// 读 `platform-shell/cases.jsonl`。
pub struct PlatformShellCaseSource;

impl CaseSource for PlatformShellCaseSource {
    fn cases(&self, root: &Path) -> anyhow::Result<Vec<EvalCase>> {
        let path: PathBuf = root.join(PLATFORM_SHELL_JSONL);
        let content = std::fs::read_to_string(&path).map_err(|e| {
            anyhow::anyhow!(
                "cannot read {}: {e} (platform-shell cases are a text jsonl under the data root)",
                path.display()
            )
        })?;
        let mut cases = Vec::new();
        for (lineno, line) in content.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let row: Row = serde_json::from_str(line)
                .map_err(|e| anyhow::anyhow!("{} line {}: {e}", path.display(), lineno + 1))?;
            let mut metadata = std::collections::HashMap::new();
            metadata.insert(CHECK_COMMAND_KEY.to_string(), row.check);
            cases.push(EvalCase {
                id: row.id.clone(),
                name: row.id,
                input: serde_json::json!({ "prompt": row.prompt }),
                expected_output: None,
                expected_tools: None,
                tags: Vec::new(),
                metrics: Vec::new(),
                metadata,
            });
        }
        Ok(cases)
    }
}

/// 环境工厂：组合根按题造一个笼环境（`CageCaseEnv`）。
pub type EnvFactory = dyn Fn(&EvalCase) -> Arc<dyn CaseEnv> + Send + Sync;

/// 这一列的环境：交给组合根给的工厂。本模块不造环境。
pub struct PlatformShellEnvProvider {
    factory: Arc<EnvFactory>,
}

impl PlatformShellEnvProvider {
    pub fn new(factory: Arc<EnvFactory>) -> Self {
        Self { factory }
    }
}

#[async_trait]
impl EnvProvider for PlatformShellEnvProvider {
    async fn acquire(&self, case: &EvalCase) -> anyhow::Result<Arc<dyn CaseEnv>> {
        Ok((self.factory)(case))
    }
}

/// 工具包：与 swe-pro 同一张工具面，绑在这道题的笼上。
pub struct PlatformShellToolkit {
    factory: Option<Arc<ToolFactory>>,
}

impl PlatformShellToolkit {
    pub fn with_factory(factory: Arc<ToolFactory>) -> Self {
        Self {
            factory: Some(factory),
        }
    }

    pub fn without_tools() -> Self {
        Self { factory: None }
    }
}

impl Toolkit for PlatformShellToolkit {
    fn toolset(&self, case: &EvalCase, env: &Arc<dyn CaseEnv>) -> anyhow::Result<ToolSet> {
        match &self.factory {
            Some(factory) => {
                let tools: Vec<Tool> = factory(case, env)?;
                ToolSet::new(tools)
            }
            None => Ok(ToolSet::empty()),
        }
    }
}

/// 判分：在同一个笼里跑这道题的 `check` 命令，退出码 0 记通过。
pub struct PlatformShellJudge;

#[async_trait]
impl CaseJudge for PlatformShellJudge {
    async fn judge(
        &self,
        case: &EvalCase,
        env: &Arc<dyn CaseEnv>,
        _output: &AgentOutput,
    ) -> anyhow::Result<Verdict> {
        let check = case
            .metadata
            .get(CHECK_COMMAND_KEY)
            .ok_or_else(|| anyhow::anyhow!("case {} names no check command", case.id))?;
        let executor = env.executor().ok_or_else(|| {
            anyhow::anyhow!(
                "environment `{}` offers no execution face, so the check cannot run",
                env.id()
            )
        })?;
        let result = executor
            .execute(SWE_PRO_TOOL_BASH, serde_json::json!({ "command": check }))
            .await?;
        let exit_code = result
            .get("exit_code")
            .and_then(|v| v.as_i64())
            .unwrap_or(-1);
        let tail = |key: &str| -> String {
            result
                .get(key)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .lines()
                .rev()
                .take(3)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join(" | ")
        };
        let mut verdict = if exit_code == 0 {
            Verdict::pass(format!("check exited 0: {check}"))
        } else {
            Verdict::fail(format!(
                "check exited {exit_code}: {check} (stdout: {}; stderr: {})",
                tail("stdout"),
                tail("stderr")
            ))
        };
        verdict
            .readings
            .insert("check_exit_code".into(), exit_code.to_string());
        Ok(verdict)
    }
}

/// 这一列：`name` / 指标 / 四个适配器。
pub fn platform_shell_benchmark(
    env_factory: Arc<EnvFactory>,
    tools: PlatformShellToolkit,
) -> Benchmark {
    Benchmark {
        name: "platform-shell".into(),
        metric: "resolved@1".into(),
        cases: Arc::new(PlatformShellCaseSource),
        env: Arc::new(PlatformShellEnvProvider::new(env_factory)),
        tools: Arc::new(tools),
        judge: Arc::new(PlatformShellJudge),
        budget: Budget::default(),
        column_ceiling: None,
    }
}

/// 把工具定义绑到这道题的环境执行面（与 swe-pro 同一条 `tools_bound_to`）。
pub fn platform_shell_tools(env: &Arc<dyn CaseEnv>) -> anyhow::Result<Vec<Tool>> {
    crate::bench::tools_bound_to(env, &platform_shell_tool_definitions())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use crate::scaffold::FinishReason;
    use cog_core::{ToolDefinition, ToolExecutor};

    #[derive(Default)]
    struct Seen {
        calls: Mutex<Vec<String>>,
    }

    struct StubEnv {
        exit_code: i64,
        seen: Arc<Seen>,
    }

    struct StubExecutor {
        exit_code: i64,
        seen: Arc<Seen>,
    }

    #[async_trait]
    impl ToolExecutor for StubExecutor {
        async fn execute(
            &self,
            name: &str,
            arguments: serde_json::Value,
        ) -> cog_core::SFResult<serde_json::Value> {
            let command = arguments
                .get("command")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            self.seen
                .calls
                .lock()
                .unwrap()
                .push(format!("{name}:{command}"));
            Ok(serde_json::json!({
                "stdout": "ok",
                "stderr": "",
                "exit_code": self.exit_code,
            }))
        }
    }

    #[async_trait]
    impl CaseEnv for StubEnv {
        fn id(&self) -> &str {
            "stub-cage"
        }
        fn executor(&self) -> Option<Arc<dyn ToolExecutor>> {
            Some(Arc::new(StubExecutor {
                exit_code: self.exit_code,
                seen: self.seen.clone(),
            }))
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        async fn teardown(&self) {}
    }

    fn output() -> AgentOutput {
        AgentOutput {
            final_answer: "done".into(),
            trace: Vec::new(),
            finish: FinishReason::Answered,
            tokens: Default::default(),
        }
    }

    /// 数据：一行一题 `{id, prompt, check}`；检查命令进 metadata，题面里看不见它。
    #[test]
    fn the_case_source_reads_prompt_and_check_command() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("platform-shell")).unwrap();
        std::fs::write(
            dir.path().join(PLATFORM_SHELL_JSONL),
            r#"{"id":"c1","prompt":"create a.txt","check":"test -f a.txt"}"#,
        )
        .unwrap();
        let cases = PlatformShellCaseSource.cases(dir.path()).expect("cases");
        assert_eq!(cases.len(), 1);
        assert_eq!(cases[0].id, "c1");
        assert!(cases[0].input.to_string().contains("create a.txt"));
        assert_eq!(
            cases[0].metadata.get(CHECK_COMMAND_KEY).map(String::as_str),
            Some("test -f a.txt")
        );
    }

    /// 判分：在同一个笼里跑 `check`，退出码 0 过、非 0 不过；换退出码判词跟着变。
    #[tokio::test]
    async fn the_judge_runs_the_check_in_the_cage_and_reads_its_exit_code() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("platform-shell")).unwrap();
        std::fs::write(
            dir.path().join(PLATFORM_SHELL_JSONL),
            r#"{"id":"c1","prompt":"p","check":"test -f a.txt"}"#,
        )
        .unwrap();
        let case = PlatformShellCaseSource.cases(dir.path()).unwrap().remove(0);

        let seen = Arc::new(Seen::default());
        let ok_env: Arc<dyn CaseEnv> = Arc::new(StubEnv {
            exit_code: 0,
            seen: seen.clone(),
        });
        let verdict = PlatformShellJudge
            .judge(&case, &ok_env, &output())
            .await
            .unwrap();
        assert!(verdict.resolved, "{verdict:?}");
        assert_eq!(
            verdict.readings.get("check_exit_code").map(String::as_str),
            Some("0")
        );

        let bad_env: Arc<dyn CaseEnv> = Arc::new(StubEnv {
            exit_code: 1,
            seen: seen.clone(),
        });
        let verdict = PlatformShellJudge
            .judge(&case, &bad_env, &output())
            .await
            .unwrap();
        assert!(!verdict.resolved, "{verdict:?}");
        assert!(verdict.detail.contains("exited 1"), "{}", verdict.detail);
        let calls = seen.calls.lock().unwrap().clone();
        assert!(calls.contains(&format!("{SWE_PRO_TOOL_BASH}:test -f a.txt")));
    }

    /// 工具定义与 swe-pro 同一张面（bash / file_edit），绑在这道题的环境执行面上。
    #[test]
    fn the_toolkit_binds_the_shell_face_to_this_case_environment() {
        let defs: Vec<ToolDefinition> = platform_shell_tool_definitions();
        let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, vec![SWE_PRO_TOOL_BASH, SWE_PRO_TOOL_FILE_EDIT]);
        let env: Arc<dyn CaseEnv> = Arc::new(StubEnv {
            exit_code: 0,
            seen: Arc::new(Seen::default()),
        });
        let tools = platform_shell_tools(&env).expect("tools bind to the env");
        assert_eq!(tools.len(), 2);
    }
}
