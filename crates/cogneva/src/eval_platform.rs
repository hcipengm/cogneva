//! 评测台与平台之间那一段：端口在评测台那一侧声明，实现在这里落地。
//!
//! 只有组合根同时看得见平台类型（任务、执行器、事件流）与评测台类型（`AgentOutput`、
//! `Budget`），所以「投一题进平台、等它跑完、把带 trace 的答案取回来」这条链路只能
//! 写在这里。评测台不认识平台，平台也不认识评测台。
//!
//! 这个文件里同时住着**缺席**的表示：没有配置骨干上游时的 [`NoBackbone`]、没有接上
//! 平台时的 [`NoPlatform`]。它们不是替身——替身会交回一份看着像已接通的假结果，而这两
//! 个一律报错。少了它们，缺席会被读成「这一格答错了」，而「上游没配」与「答错」在表里
//! 都得是 0 分却完全是两件事。

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use cog_core::observability::TaskMetrics;
use cog_core::{
    AgentEvent, AgentTrace, AssistantMessageEventStream, ChatOptions, ChatResponse,
    CompleteOptions, HttpClient, HttpRequest, LlmClient, Message, SFError, SFResult, TaskStatus,
    Usage,
};
use cog_eval::metric::StepRecord;
use cog_eval::scaffold::{AgentOutput, FinishReason};
use cog_eval::scaffolds::nql::PlatformReply;
use cog_eval::scaffolds::{PlatformRequest, PlatformRunner};

/// 没有骨干上游时挂在 `LlmClient` 位置上的东西：每次调用都是一条明确的「没配上」。
///
/// 它存在的理由是评测台需要一个 `LlmClient` 才能建起来，而「没有上游」必须是**报错**
/// 而不是一个空答案——空答案会走进判分器，变成一格 0 分。
pub struct NoBackbone {
    reason: String,
}

impl NoBackbone {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }

    fn refuse(&self) -> SFError {
        SFError::Config(format!("no backbone upstream is wired: {}", self.reason))
    }
}

#[async_trait]
impl LlmClient for NoBackbone {
    async fn chat_stream(
        &self,
        _messages: &[Message],
        _options: &ChatOptions,
    ) -> SFResult<AssistantMessageEventStream> {
        Err(self.refuse())
    }

    async fn complete_stream(
        &self,
        _prompt: &str,
        _options: &CompleteOptions,
    ) -> SFResult<AssistantMessageEventStream> {
        Err(self.refuse())
    }

    async fn chat(&self, _messages: &[Message], _options: &ChatOptions) -> SFResult<ChatResponse> {
        Err(self.refuse())
    }

    async fn health_check(&self) -> bool {
        false
    }
}

/// 没有接上平台时的 [`PlatformRunner`]：投一题就报一次错，绝不交回一份假答案。
///
/// 表里 NQL 那一行若拿到的是替身返回的 `AgentOutput`，会显示成「跑通了」而其实是别的东西
/// 在答——这正是最需要防的形状。缺平台只能表现为这一行跑不起来。
pub struct NoPlatform {
    reason: String,
}

impl NoPlatform {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

#[async_trait]
impl PlatformRunner for NoPlatform {
    async fn run(&self, _request: PlatformRequest) -> anyhow::Result<PlatformReply> {
        anyhow::bail!("no platform endpoint is wired: {}", self.reason)
    }
}

// ─── 平台桥：把一题投进跑着的平台 ─────────────────────────────────────
//
// 这一段的形状是平台的实况给的，不是设计出来的：
//
// - 平台没有「收一题、当场交答案」的同步入口。运营面的任务路由是**异步受理**：
//   提交只回 202 与一个 goal id，任务被喂进 DAG 后由执行器跑。所以这里必须轮询到
//   终态，而不是等一个响应体。
// - 平台的 step 面按 task_id 是取不出来的：事件过滤对 `task_id` 只认
//   `TaskStatusChange`，其余变体一律不匹配。每一步的原文在**执行轨迹**
//   （`AgentTrace`，带 task_id 与完整事件数组）里，所以步数从轨迹取。
// - 计数也是另一套：平台按任务记账（`TaskMetrics`），评测台只认
//   `cog_core::Usage`。
//
// 三处对应关系都写在这个文件里，别处不再有一份。
//
// 还有一条前提，它不在这个文件里、但由这个文件的提交形态决定：**投进去的那一行必须
// 就是干活的那一行**。平台受理的是「意图」，默认会让规划器把它拆成一堆子任务、投进去
// 的那个 id 变成一个不可执行的父占位符，答案落在别处。所以这里按「一件已经决定好的活」
// 提交（`intent_kind: task` ＋ 自报 `verified`），平台直接把它交给一位员工。
//
// 老平台/网关仍可能拆解，那时答案靠占位行上的声明（`sink_task_id`）找回：读路径保留，
// 免得一次版本错位把这一行读成「complete 了却没存结果」。

/// 一题进平台时用的种类：**一件交给名册上任意员工的活**。
///
/// 不是平台不认识的 `benchmark_case`。那个名字落进平台之后走的是分解：题目被规划器
/// 拆成子任务，投进去的那一行变成不可执行的占位，答案得靠它在子任务上写下的声明
/// 找回——一道基准题被拆成几步去答，量的就不是「一个通用智能体答这道题」了。用
/// [`cog_core::contract::work_item::PLATFORM_AGENT_TASK`] 则直接落在接活分支：题面、
/// 做法、判据都在活里，谁接谁干，答案就是那一位员工的答复，账记在它自己的
/// `agent:<id>` 上。
const PLATFORM_TASK_KIND: &str = cog_core::contract::work_item::PLATFORM_AGENT_TASK;
/// 平台 API 的基址，例如 `http://127.0.0.1:8080`。未设置＝这个部署没有可投递的平台。
pub const PLATFORM_BASE_ENV: &str = "COG_EVAL_PLATFORM_BASE";
/// 平台 API 的 bearer token。平台的运营路由按角色判，多数部署要带一枚；未设置时
/// 按匿名发，收不收由服务侧的鉴权层决定。
pub const PLATFORM_TOKEN_ENV: &str = "COG_EVAL_PLATFORM_TOKEN";
/// 桥替一题申报的期望工期（秒）。过了它只说一句，不杀任何东西。
pub const PLATFORM_DEADLINE_ENV: &str = "COG_EVAL_PLATFORM_DEADLINE_SECS";
/// 行上声明的时长比桥申报的期望短多少秒。
///
/// 这一段的用途只有一个：桥对一道题的期望与它写进行的那条声明不该是同一个数——
/// 否则「桥开始说超期」与「这一行刚好到期」同时发生，读的人分不清是哪一方说的。
/// 两个数都不杀任何东西：判一条正在跑的活停没停，读的是租约与实测步间隔。
// cap: fixed — 两个申报值之间的余量；比 POLL_INTERVAL 大，才不会在同一拍上互相盖住
// keep: 删掉后回到「两个申报值之间的余量；比 POLL_INTERVAL 大，才不会在同一拍上互相盖住」所描述的情形；由这条约定兜住
const PLATFORM_DECLARED_MARGIN_SECS: u64 = 30;

/// 接活的人读到的做法：这道题要交回什么。
///
/// 判分器读的是答复正文，所以「答案放正文里」必须写在活里，不能指望接活的人从题面猜：
/// 把推理过程、markdown 围栏或一句「我查到了……」交回去，分数掉下去而原因不在题上。
const CASE_CONTRACT: &str = "Answer one benchmark question. The question is in \
    `task`; answer it. The text of your reply is what gets scored, so put the answer itself \
    there -- not a description of how you would find it, and no markdown fence around it.";

/// 一件基准活的验收判据。
///
/// 平台只派发自报 `verified` 却没有判据的行是**不派发**的（图里挂着，没人开工），
/// 而提交方读到的只是 202。所以这一条是这道桥能跑起来的一部分，不是装饰。
const CASE_ACCEPTANCE: &str =
    "The reply answers the question in `task`, in the form that question asks for.";
// cap: fixed — the expectation the bridge declares for one case; passing it only publishes a
// keep: 删掉后一格评测没有声明的期限，跑不出来的那格永远不说结论；由「过点只发布一个判词」兜住
// wall: 等=桥对单条用例声明的预期时长 / 等不到=过了只发布一行「比预期慢」，用例本身继续跑到它自己的结局 / 续跑=不适用：这一格只发布，不结束
// line, and a case that must stop is stopped by the platform's lease-and-motion verdict
const DEFAULT_DEADLINE_SECS: u64 = 3600;
// cap: fixed — polling period for a submitted platform case; the declared wall is DEFAULT_DEADLINE_SECS
// keep: 删掉后回到「polling period for a submitted platform case; the declared wall is DEFAULT_DEADLINE_SECS」所描述的情形；由这条约定兜住
const POLL_INTERVAL: Duration = Duration::from_secs(5);
/// 轨迹列表一次取多少条。按最近的排，刚跑完的那条在最前面。
// cap: fixed — 按最近的排，刚跑完的那条在最前；一页够翻，再多也没有人在看
// keep: 删掉后一页列全部 trace，刚跑完的那条混在历史里；由「一页够翻」兜住
const TRACE_LIST_LIMIT: usize = 200;

/// 桥的接入点。三样东西各有独立的判据：没有基址就是没有平台；令牌与时限有默认值。
#[derive(Debug, Clone, PartialEq)]
pub struct BridgeSettings {
    pub base: String,
    pub token: Option<String>,
    pub deadline_secs: u64,
}

impl BridgeSettings {
    /// 从三个输入值算接入点。纯函数，测试不用去改进程环境。
    pub fn from_parts(
        base: Option<&str>,
        token: Option<&str>,
        deadline: Option<&str>,
    ) -> Option<Self> {
        let base = base?.trim().trim_end_matches('/');
        if base.is_empty() {
            return None;
        }
        Some(Self {
            base: base.to_string(),
            token: token
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string),
            deadline_secs: deadline
                .and_then(|d| d.trim().parse::<u64>().ok())
                .filter(|secs| *secs > 0)
                .unwrap_or(DEFAULT_DEADLINE_SECS),
        })
    }

    pub fn from_env() -> Option<Self> {
        Self::from_parts(
            std::env::var(PLATFORM_BASE_ENV).ok().as_deref(),
            std::env::var(PLATFORM_TOKEN_ENV).ok().as_deref(),
            std::env::var(PLATFORM_DEADLINE_ENV).ok().as_deref(),
        )
    }
}

/// 平台的任务视图里这一行要看的那几个字段。
///
/// 平台的 `TaskView` 只实现 `Serialize`（它是给客户端看的 DTO），收的一侧便要有自己的
/// 形状；两者的一致性由测试钉住——测试把**平台自己的** `TaskView` 序列化出来喂给这里，
/// 平台改了字段名，测试就红。
#[derive(Debug, serde::Deserialize)]
struct TaskFacts {
    status: String,
    #[serde(default)]
    result: Option<serde_json::Value>,
    #[serde(default)]
    error: Option<String>,
    /// 平台在占位行上写的声明：这道目标的答案落在哪一条上。平台没拆解投递时缺席，
    /// 那时自报的那一行就是干活的那一行。
    #[serde(default)]
    sink_task_id: Option<String>,
}

/// 平台侧跑完一题之后留下的东西，投影成评测台的 [`AgentOutput`]。
///
/// 投影不是搬运：平台的 step 是 ReAct 循环，评测台的 step 是一次动作；平台的账是
/// `TaskMetrics`，评测台的计数是 `Usage`。两边怎么对应写死在这一个函数里。
fn project(
    case_id: &str,
    facts: &TaskFacts,
    trace: &AgentTrace,
    metrics: &TaskMetrics,
) -> anyhow::Result<AgentOutput> {
    // 答案就是平台执行器交回的那份输出（平台存任务结果时存的是 `TaskResult.output`，
    // 成败则落在任务的终态上）。它是什么形状由平台定，这里不猜字段名：是字符串就用
    // 原文，是结构就原样序列化——猜错字段名会静默交出一个空答案。
    let result = facts.result.as_ref().ok_or_else(|| {
        anyhow::anyhow!("the platform completed task {case_id} and stored no result at all")
    })?;
    // 接活的人交回的是 `{"result": …}` 这个信封（工具调用与步骤已经在轨迹里了）。
    // 拆开它，判分器才读得到答案本身：把信封原样交回去，被评的是一段 JSON 包装，
    // 而分数掉下来时读表的人只会以为这一格答错了。信封的形状由交活的那一层定义，
    // 三处场景读同一个函数，免得谁先改了措辞就有一处悄悄读不到。
    let final_answer = cog_core::contract::work_item::answer_text(result);

    let steps = project_steps(&trace.events);
    if steps.is_empty() {
        anyhow::bail!(
            "the platform's trace for task {case_id} holds no step ({} events, none of them a \
             step): a row scored from this would read as the model failing the task rather than \
             as a task that never ran",
            trace.events.len()
        );
    }

    Ok(AgentOutput {
        final_answer,
        trace: steps,
        tokens: Usage {
            input: u32::try_from(metrics.prompt_tokens).unwrap_or(u32::MAX),
            output: u32::try_from(metrics.completion_tokens).unwrap_or(u32::MAX),
            total_tokens: u32::try_from(metrics.total_tokens).unwrap_or(u32::MAX),
            ..Default::default()
        },
        // 平台不通过这条路由报「为什么停下」。撞预算与答完在平台侧都是 Completed，
        // 所以这里只能报 Answered；真撞了预算的那种跑，平台会以失败终态出现，
        // 而那一路是报错，不是低分。
        finish: FinishReason::Answered,
    })
}

/// 把平台的事件流收成步序列。
///
/// 平台对一题自报的步是 ReAct 循环（一次 think→act→observe），所以有它就用它：
/// 工具事件是这些步的零件，两样都收会把同一次动作数两遍。没有 ReAct 步的跑（例如
/// 直接答一句）退到工具事件，再退到消息事件。
///
/// 步里的 `duration_ms` 一律留 0：它只装墙上时钟，而这一份东西会随表一起被比对。
fn project_steps(events: &[AgentEvent]) -> Vec<StepRecord> {
    let react: Vec<StepRecord> = events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::ReActStepEnd {
                iteration,
                thought,
                tool_calls,
                observations,
                ..
            } => Some(StepRecord {
                step_index: *iteration as usize,
                action_type: "react_step".into(),
                action_params: serde_json::json!({ "observations": observations.len() }),
                thought: Some(thought.clone()),
                duration_ms: 0,
                success: true,
                tool_calls: tool_calls.iter().map(|c| c.name.clone()).collect(),
            }),
            _ => None,
        })
        .collect();
    if !react.is_empty() {
        return react;
    }

    // 工具的名字与成败落在两个事件上：`ToolExecutionStart` 带名字，`ToolExecutionEnd`
    // 带成败，两边只共用 `tool_call_id`。按 id 配起来读——只看其中一半会得到要么没有
    // 名字、要么没有成败的步。
    let mut names: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
    for event in events {
        if let AgentEvent::ToolExecutionStart {
            tool_call_id,
            tool_name,
            ..
        } = event
        {
            names.insert(tool_call_id.as_str(), tool_name.as_str());
        }
    }
    let tools: Vec<StepRecord> = events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::ToolExecutionEnd {
                tool_call_id,
                is_error,
                ..
            } => {
                // 没有配对的 start（轨迹截断、事件来自别的生产者）时用调用 id 顶上：
                // 名字缺失是可惜，凭空造一个名字是错。
                let name = names
                    .get(tool_call_id.as_str())
                    .copied()
                    .unwrap_or(tool_call_id.as_str());
                Some(StepRecord {
                    step_index: 0,
                    action_type: name.to_string(),
                    action_params: serde_json::Value::Null,
                    thought: None,
                    duration_ms: 0,
                    success: !is_error,
                    tool_calls: vec![name.to_string()],
                })
            }
            _ => None,
        })
        .collect();
    if !tools.is_empty() {
        return tools
            .into_iter()
            .enumerate()
            .map(|(i, mut step)| {
                step.step_index = i;
                step
            })
            .collect();
    }

    events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::MessageEnd { .. } => Some(StepRecord {
                step_index: 0,
                action_type: "message".into(),
                action_params: serde_json::Value::Null,
                thought: None,
                duration_ms: 0,
                success: true,
                tool_calls: vec![],
            }),
            _ => None,
        })
        .enumerate()
        .map(|(i, mut step)| {
            step.step_index = i;
            step
        })
        .collect()
}

/// 组合根那一侧的真平台：投一题进跑着的平台，把它的产物取回来。
///
/// 它不做任何「像已接通」的事——平台的每一种缺席（没基址、不答、票据不对、跑不完、
/// 没留轨迹、留了失败）都从这里变成 `Err`，由 NQL 那一行记成「跑不起来」。
pub struct PlatformApiRunner {
    http: Arc<dyn HttpClient>,
    settings: BridgeSettings,
}

impl PlatformApiRunner {
    pub fn new(http: Arc<dyn HttpClient>, settings: BridgeSettings) -> Self {
        Self { http, settings }
    }

    /// 从环境读接入点。没有基址返回 `None`——调用方据此挂上 [`NoPlatform`]。
    pub fn from_env(http: Arc<dyn HttpClient>) -> Option<Self> {
        BridgeSettings::from_env().map(|settings| Self::new(http, settings))
    }

    /// 这次跑投给了哪个平台。表里要写出来：一份不写平台的表，别人复现不到同一套。
    pub fn base(&self) -> &str {
        &self.settings.base
    }

    async fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> anyhow::Result<serde_json::Value> {
        let url = format!("{}{}", self.settings.base, path);
        let mut request = HttpRequest::new(method, &url);
        if let Some(token) = &self.settings.token {
            request
                .headers
                .insert("authorization".into(), format!("Bearer {token}"));
        }
        if let Some(body) = body {
            request
                .headers
                .insert("content-type".into(), cog_core::CONTENT_TYPE_JSON.into());
            request.body = Some(serde_json::to_vec(&body)?);
        }
        let response = self.http.execute(request).await.map_err(|e| {
            anyhow::anyhow!(
                "the platform at {} did not answer {method} {path}: {e}",
                self.settings.base
            )
        })?;
        if !(200..300).contains(&response.status) {
            let detail = String::from_utf8_lossy(&response.body).trim().to_string();
            anyhow::bail!(
                "the platform answered {} for {method} {path}: {detail}",
                response.status
            );
        }
        if response.body.is_empty() {
            return Ok(serde_json::Value::Null);
        }
        serde_json::from_slice(&response.body).map_err(|e| {
            anyhow::anyhow!("the platform's answer to {method} {path} is not JSON: {e}")
        })
    }

    /// 投一题。题面、种子与预算一起放进任务的 `input`：种子必须真的到达平台，
    /// 否则同一格的三个种子在平台侧是同一道题，那三个数就是一份拷贝。
    ///
    /// 提交形态是**一件已经决定好的活**（`intent_kind: task`）并自报 `verified`：
    /// 少了这两项，平台会把这道题当意图去分解，题面读的是顶层 `goal` 那句说明，
    /// 投进去的这一行变成占位符。带着这两项，这一行直接进图、由名册上的一位员工接走，
    /// 题面在 `input.task` 上（活的做法在 `input.contract`，判据在 `input.acceptance`）。
    ///
    /// 行上声明的时长比桥自己的等待短一段：桥的等待先到，这里才能把「平台没说话」
    /// 那段读成桥自己的界，而不是被平台那一路盖掉。
    async fn submit(&self, case_id: &str, request: &PlatformRequest) -> anyhow::Result<()> {
        // 键名从契约里取，不在这里各拼一遍：做法那一栏的键名由渲染它的运行时定，
        // 请求那一栏同理——两边各写一个字符串，改了一边另一边就把它读成普通材料。
        let mut input = serde_json::json!({
            "seed": request.seed,
            "max_steps": request.budget.max_steps,
            "max_context_tokens": request.budget.max_context_tokens,
            "temperature": request.budget.temperature,
            "acceptance": [CASE_ACCEPTANCE],
        });
        // A39：隔离等级与工作树随题走。等级总是有值（它决定谁执行：笼还是 Job）；
        // 工作树只有在题自带一棵时才有——`None` 是「平台按自己的账检出」，不是空树，
        // 两者在载荷上必须是两种形状。
        input["isolation"] = serde_json::json!(request.isolation);
        if let Some(workspace) = &request.workspace {
            workspace
                .validate()
                .map_err(|error| anyhow::anyhow!("eval workspace is invalid: {error:?}"))?;
            input["workspace"] = serde_json::to_value(workspace)?;
        }
        input[cog_core::contract::prompt::PROMPT_CONTRACT_KEY] =
            serde_json::Value::String(CASE_CONTRACT.into());
        input[cog_core::contract::prompt::REQUEST_KEYS[0]] =
            serde_json::Value::String(request.task.clone());
        let mut body = serde_json::json!({
            "goal": request.task,
            "workspace_id": "",
            "intent_kind": "task",
            "tasks": [{
                "id": case_id,
                "task_type": PLATFORM_TASK_KIND,
                // 这一题落在 eval 这个场地上：题面、做法、判据都在活里，但
                // 「在哪儿做」是另一列，场地读数靠它分组。
                "venue": "eval",
                "input": input,
                "declared_duration_seconds": self.settings.deadline_secs.saturating_sub(
                    PLATFORM_DECLARED_MARGIN_SECS
                ).max(1),
                "blocked_by": [],
                "priority": 0,
            }],
        });
        // The claim key is the role name, so it is read from the role's one
        // declaration: a second spelling here keeps working after a rename while
        // the orchestrator, reading the declared name, plans a row that already
        // says it is planned.
        body["tasks"][0][cog_core::roles::PLANNER] =
            serde_json::json!({ "verified": true, "source": "user_provided" });
        self.call("POST", "/api/v1/tasks", Some(body)).await?;
        Ok(())
    }

    /// 取一条任务的视图。
    async fn fetch_facts(&self, task_id: &str) -> anyhow::Result<TaskFacts> {
        let raw = self
            .call("GET", &format!("/api/v1/tasks/{task_id}"), None)
            .await?;
        serde_json::from_value(raw)
            .map_err(|e| anyhow::anyhow!("the platform's task view changed shape: {e}"))
    }

    /// 轮询到自己投的那道题走到终态。平台上别的题走得快走得慢都不影响这里。
    ///
    /// 轮询的是**投进去的那一行**：平台把这道题拆了的话，它会是一条不可执行的占位行，
    /// 终态由它点出的那条任务带过来（见本段开头的两条约定）。返回时占位行上带着那条
    /// 声明，调用方据此去读真正干活的那一行。
    ///
    /// 等多久不是判据：这道题要停，由平台按租约与实测步间隔去判（回收判据在那一边），
    /// 桥只等它自己走到终态。过了申报的墙说一句、继续等。
    ///
    /// 这里**不**拿 `stall` 判停，理由是界量不到：那条律的界是「这份进程干活时最多
    /// 静默过多久」，样本来自一步一步的推进；而这一行的读数一次跑只变两三次
    /// （Pending → Running → 终态），拿进程级那枚界去比它，等于把「平台正常地算着
    /// 一道题」读成停住——界是为另一种节奏量的，套过来就是误杀。这道题自己有一份
    /// 回收判据（租约、实测步间隔），它判停、它把结论写回这一行；桥读到的终态或
    /// 者读失败（平台不答了）都是直接证据，两个里任何一个到了这里才收尾。
    async fn await_terminal(&self, case_id: &str) -> anyhow::Result<TaskFacts> {
        let declared = Duration::from_secs(self.settings.deadline_secs);
        let channel = format!("eval-case-{case_id}");
        cog_core::declared_wall::wait_past_wall(
            declared,
            "the platform case submitted for scoring",
            async {
                let mut last: Option<String> = None;
                loop {
                    let facts = self.fetch_facts(case_id).await?;
                    // 终态按声明判，不按拼法判：读面印的是 `TaskStatus::as_str` 的词，写死
                    // 另一种拼法的话这里一个终态都认不出来。
                    if TaskStatus::parse(&facts.status).is_some_and(|status| status.is_terminal()) {
                        return Ok(facts);
                    }
                    // 推进的证据只有这一行自己的读数：状态变了、错误出现了、拆解声明
                    // 落上来了，都是它在动。轮询本身不算——那会让判据永远不响。记这一拍
                    // 是为了容器外那个探针：它读进度文件的 mtime，等着的桥也得让那份文件
                    // 跟上平台的动静。
                    let reading = format!(
                        "{}|{}|{}",
                        facts.status,
                        facts.error.is_some(),
                        facts.sink_task_id.is_some()
                    );
                    if last.as_deref() != Some(reading.as_str()) {
                        last = Some(reading);
                        cog_core::progress::mark(&channel);
                    }
                    tokio::time::sleep(POLL_INTERVAL).await;
                }
            },
        )
        .await
    }

    /// 取这道题的执行轨迹。列表按最近排，刚跑完的那条在最前面。
    async fn fetch_trace(&self, case_id: &str) -> anyhow::Result<AgentTrace> {
        let list = self
            .call(
                "GET",
                &format!("/api/v1/traces?limit={TRACE_LIST_LIMIT}"),
                None,
            )
            .await?;
        let trace_id = list
            .get("traces")
            .and_then(serde_json::Value::as_array)
            .and_then(|traces| {
                traces.iter().find_map(|t| {
                    (t.get("task_id").and_then(serde_json::Value::as_str) == Some(case_id))
                        .then(|| t.get("trace_id").and_then(serde_json::Value::as_str))
                        .flatten()
                })
            })
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "the platform kept no execution trace for task {case_id}: a row without its \
                     process cannot be checked against anything"
                )
            })?;
        let raw = self
            .call("GET", &format!("/api/v1/traces/{trace_id}"), None)
            .await?;
        serde_json::from_value(raw)
            .map_err(|e| anyhow::anyhow!("the platform's trace changed shape: {e}"))
    }

    async fn fetch_metrics(&self, case_id: &str) -> anyhow::Result<TaskMetrics> {
        let raw = self
            .call("GET", &format!("/api/v1/tasks/{case_id}/metrics"), None)
            .await?;
        serde_json::from_value(raw)
            .map_err(|e| anyhow::anyhow!("the platform's per-task accounting changed shape: {e}"))
    }
}

#[async_trait]
impl PlatformRunner for PlatformApiRunner {
    async fn run(&self, request: PlatformRequest) -> anyhow::Result<PlatformReply> {
        // 同一格里的同一道题＝平台侧同一个任务。同一次跑重来会命中平台自己的「同 id
        // 幂等跳过」，那是平台对「同一个任务」的定义，不是缓存穿透；判成与计都读那一条
        // 已经落定的行。
        //
        // id 里必须**一个坐标都不少**：只有种子与题面的话，两个基准上题面相同的两道题、
        // 或者四行外壳跑同一道题，都会命中同一条行——而更贵的一种是「同一个外壳改了代码
        // 重跑」：id 不变，平台把上一次那条终态行交回来，读数看着完全正常，实际是新代码
        // 一次都没跑。所以这里带上代码自己的版本号。
        let case_id = case_task_id(&request);
        self.submit(&case_id, &request).await?;
        let facts = self.await_terminal(&case_id).await?;
        // 答案行 = 那道题被拆解时占位行点出的那条；没被拆解时两者是同一个 id。判成与计
        // 都读它**自己**那一份事实，不读占位行上抄来的那份：抄写漏掉一个字段时，读抄件
        // 会把「没存结果」报成平台的错，而真相是那一步没做完。
        let answer_row = facts
            .sink_task_id
            .clone()
            .unwrap_or_else(|| case_id.clone());
        let answer = if answer_row == case_id {
            facts
        } else {
            self.fetch_facts(&answer_row).await?
        };
        match TaskStatus::parse(&answer.status) {
            Some(TaskStatus::Completed) => {}
            _ => anyhow::bail!(
                "the platform ended task {answer_row} as {}: {}",
                answer.status,
                answer.error.as_deref().unwrap_or("it recorded no reason")
            ),
        }
        let trace = self.fetch_trace(&answer_row).await?;
        let metrics = self.fetch_metrics(&answer_row).await?;
        let output = project(&answer_row, &answer, &trace, &metrics)?;
        // 报出去的 id 是干活的那一行的：表里某一行对不上时要能回去看那一次跑，而轨迹与
        // 计数都挂在那一行上。投进去的那一个 id 是题面与种子的纯函数，随时能重算。
        Ok(PlatformReply {
            task_id: answer_row,
            output,
        })
    }
}

/// 平台侧的任务 id：一格里的一个例，加上**这份代码**是哪一份。
///
/// 四个坐标（基准、外壳、种子、题面指纹）缺一个就会让两件不同的活共用一个 id；代码版本
/// 那一段管的是另一件事——同一个外壳改了代码重跑时，id 必须跟着变，否则平台把上一次
/// 那条终态行交回来，读数看着完全正常，实际是新代码一次都没跑。
fn case_task_id(request: &PlatformRequest) -> String {
    format!(
        "eval-{}-{}-{}-{}-{}",
        request.benchmark,
        request.scaffold,
        request.seed,
        digest(&request.task),
        crate::build_info::VERSION_ID
    )
}

/// 题面的短指纹，用来拼任务 id。它只是让同一道题认得出是同一道题，不是安全边界。
fn digest(text: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(text.as_bytes()))[..12].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_eval::scaffold::Budget;

    /// 这道桥交给接活人的是题与答复形状，不是身份。身份设定由平台写死、随每一道
    /// 基准题原样复用，而判分看的是答复本身。
    #[test]
    fn the_case_contract_states_the_question_not_a_role() {
        for sentence in CASE_CONTRACT.split_inclusive(['.', '!', '?', '\n']) {
            assert!(
                !sentence.trim_start().to_lowercase().starts_with("you are "),
                "the case contract assigns the solver a role: {:?}",
                sentence.trim()
            );
        }
        assert!(
            CASE_CONTRACT.contains("`task`"),
            "the contract still has to say where the question is"
        );
    }

    #[tokio::test]
    async fn the_missing_backbone_refuses_every_call() {
        let llm = NoBackbone::new("no routing config");
        let err = llm
            .chat(&[], &ChatOptions::default())
            .await
            .expect_err("a missing backbone must not answer");
        assert!(err.to_string().contains("no routing config"), "{err}");
        assert!(!llm.health_check().await);
    }

    #[tokio::test]
    async fn the_missing_platform_refuses_the_task_instead_of_answering_it() {
        let platform = NoPlatform::new("nothing implemented the port");
        let err = platform
            .run(PlatformRequest {
                task: "a question".into(),
                benchmark: "hle".into(),
                scaffold: "nql".into(),
                seed: 0,
                budget: Budget::default(),
                workspace: None,
                isolation: cog_eval::queue_case::Isolation::Trusted,
            })
            .await
            .expect_err("a missing platform must not answer");
        assert!(
            err.to_string().contains("nothing implemented the port"),
            "{err}"
        );
    }

    // ─── 平台桥 ──────────────────────────────────────────────────────────
    //
    // 下面这个假平台不是「返回一份写死的 JSON」的替身：响应体一律由**平台自己的类型**
    // 序列化而来（`TaskView` 走它自己的 `From<Task>`、`AgentTrace`、`TaskMetrics`），
    // 收的一侧（这一侧）若与平台对不上，测试就红。列表那条路由是唯一手搭的，因为平台
    // 的处理函数也是手搭的 json；它的键按那个处理函数里的名字写，改了就一起改。

    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex as StdMutex;

    use axum::extract::{Path as AxumPath, State};
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use axum::routing::{get as axum_get, post as axum_post};
    use axum::{Json, Router};

    #[derive(Clone)]
    struct FakePlatform {
        view: serde_json::Value,
        /// 投进去那一行之外的那条任务的视图。平台把这道题拆了时，答案落在这一行上：
        /// 占位行上抄来的那份可能不全（这里就故意让它不全），权威的是这一行。
        answer_view: Option<serde_json::Value>,
        trace_ids: Vec<String>,
        /// 轨迹列表里挂的那条 task_id。缺省是提交时的那一个；平台把题拆了时是干活
        /// 那一行的。
        trace_task_id: Option<String>,
        trace: cog_core::AgentTrace,
        metrics: cog_core::TaskMetrics,
        submitted: Arc<StdMutex<Vec<serde_json::Value>>>,
        ticks: Arc<AtomicU64>,
    }

    impl FakePlatform {
        fn new(view: serde_json::Value, trace: cog_core::AgentTrace) -> Self {
            let task_id = trace.task_id.clone();
            Self {
                view,
                answer_view: None,
                trace_ids: vec![trace.trace_id.clone()],
                trace_task_id: None,
                trace,
                metrics: cog_core::TaskMetrics {
                    task_id,
                    total_tokens: 30,
                    prompt_tokens: 20,
                    completion_tokens: 10,
                    tool_calls: 1,
                    iterations: 2,
                    duration_ms: 0,
                    timestamp: chrono::Utc::now(),
                },
                submitted: Arc::new(StdMutex::new(Vec::new())),
                ticks: Arc::new(AtomicU64::new(0)),
            }
        }

        /// 每次应答都推进一格计数器与时间戳：平台侧的墙钟若被这一侧偷偷带进
        /// `AgentOutput`，两次同样的跑就不再逐字节相同。
        fn tick(&self) -> u64 {
            self.ticks.fetch_add(1, Ordering::SeqCst) + 1
        }
    }

    async fn handle_submit(State(f): State<FakePlatform>, body: String) -> impl IntoResponse {
        f.submitted
            .lock()
            .unwrap()
            .push(serde_json::from_str(&body).unwrap_or(serde_json::Value::Null));
        f.tick();
        (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({
                "goal": "", "task_count": 1, "task_ids": [], "message_id": "goal-1",
            })),
        )
    }

    async fn handle_task(
        State(f): State<FakePlatform>,
        AxumPath(id): AxumPath<String>,
    ) -> impl IntoResponse {
        f.tick();
        // 投进去的那一行与它点出的那一行各答各的：平台真把题拆了时，两条是不同的行。
        let submitted_id = f.submitted.lock().unwrap().first().and_then(|b| {
            b.pointer("/tasks/0/id")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        });
        match (&f.answer_view, submitted_id) {
            (Some(answer), Some(submitted)) if id != submitted => Json(answer.clone()),
            _ => Json(f.view.clone()),
        }
    }

    async fn handle_metrics(
        State(f): State<FakePlatform>,
        AxumPath(_id): AxumPath<String>,
    ) -> impl IntoResponse {
        let mut metrics = f.metrics.clone();
        metrics.duration_ms = f.tick();
        metrics.timestamp = chrono::Utc::now();
        Json(serde_json::to_value(metrics).unwrap())
    }

    async fn handle_trace_list(State(f): State<FakePlatform>) -> impl IntoResponse {
        let task_id = f
            .submitted
            .lock()
            .unwrap()
            .first()
            .and_then(|b| {
                b.pointer("/tasks/0/id")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
            })
            .unwrap_or_default();
        let task_id = f.trace_task_id.clone().unwrap_or(task_id);
        let items: Vec<serde_json::Value> = f
            .trace_ids
            .iter()
            .map(|trace_id| {
                serde_json::json!({
                    "trace_id": trace_id,
                    "agent_id": "agent-1",
                    "task_id": task_id,
                    "event_count": 2,
                    "created_at": chrono::Utc::now().to_rfc3339(),
                    "tier": "hot",
                })
            })
            .collect();
        f.tick();
        Json(serde_json::json!({ "traces": items }))
    }

    async fn handle_trace(
        State(f): State<FakePlatform>,
        AxumPath(_id): AxumPath<String>,
    ) -> impl IntoResponse {
        let mut trace = f.trace.clone();
        trace.created_at = chrono::Utc::now();
        f.tick();
        Json(serde_json::to_value(trace).unwrap())
    }

    /// 起一个只在本进程里听着的平台，跑完随测试结束。
    struct Served {
        base: String,
        http: Arc<dyn HttpClient>,
        handle: tokio::task::JoinHandle<()>,
    }

    impl Served {
        async fn start(fake: FakePlatform) -> Self {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let app = Router::new()
                .route("/api/v1/tasks", axum_post(handle_submit))
                .route("/api/v1/tasks/{id}", axum_get(handle_task))
                .route("/api/v1/tasks/{id}/metrics", axum_get(handle_metrics))
                .route("/api/v1/traces", axum_get(handle_trace_list))
                .route("/api/v1/traces/{id}", axum_get(handle_trace))
                .with_state(fake);
            let handle = tokio::spawn(async move {
                cog_core::ignore_lost!(axum::serve(listener, app).await);
            });
            Self {
                base: format!("http://{addr}"),
                http: Arc::new(cog_net::factory::ReqwestHttpClient::new(
                    reqwest::Client::new(),
                )),
                handle,
            }
        }

        fn runner(&self, deadline_secs: u64) -> PlatformApiRunner {
            PlatformApiRunner::new(
                self.http.clone(),
                BridgeSettings {
                    base: self.base.clone(),
                    token: None,
                    deadline_secs,
                },
            )
        }
    }

    impl Drop for Served {
        fn drop(&mut self) {
            self.handle.abort();
        }
    }

    fn task_of(id: &str, kind: &str) -> cog_core::Task {
        cog_core::Task::new(
            id,
            cog_core::TaskType::Custom(kind.into()),
            serde_json::json!({}),
        )
    }

    fn view_of(task: cog_core::Task) -> serde_json::Value {
        serde_json::to_value(task).unwrap()
    }

    fn task_view(
        id: &str,
        status: cog_core::TaskStatus,
        result: Option<serde_json::Value>,
        error: Option<String>,
    ) -> serde_json::Value {
        let mut task = task_of(id, PLATFORM_TASK_KIND);
        task.status = status;
        task.result = result;
        task.error = error;
        view_of(task)
    }

    fn trace_for(id: &str) -> cog_core::AgentTrace {
        let step =
            |iteration: u32, thought: &str, tools: &[&str]| cog_core::AgentEvent::ReActStepEnd {
                agent_id: "agent-1".into(),
                iteration,
                thought: thought.into(),
                tool_calls: tools
                    .iter()
                    .map(|name| cog_core::ToolCall {
                        id: format!("call-{name}"),
                        name: (*name).into(),
                        arguments: serde_json::Value::Null,
                    })
                    .collect(),
                observations: vec![serde_json::json!({ "ok": true })],
                timestamp: chrono::Utc::now(),
            };
        cog_core::AgentTrace {
            trace_id: format!("trace-{id}"),
            session_id: None,
            task_id: id.into(),
            agent_id: "agent-1".into(),
            created_at: chrono::Utc::now(),
            event_count: 2,
            byte_size: 0,
            version: "1".into(),
            tier: cog_core::StorageTier::Hot,
            compression: 0,
            checksum: String::new(),
            events: vec![
                step(0, "look the question up", &["web_search"]),
                step(1, "answer it", &[]),
            ],
            llm_requests: vec![],
            llm_responses: vec![],
            tool_calls: vec![],
        }
    }

    fn request(task: &str, seed: u64) -> PlatformRequest {
        PlatformRequest {
            task: task.into(),
            benchmark: "hle".into(),
            scaffold: "nql".into(),
            seed,
            budget: Budget {
                max_steps: 7,
                max_context_tokens: 2048,
                temperature: 0.5,
            },
            workspace: None,
            isolation: cog_eval::queue_case::Isolation::Trusted,
        }
    }

    /// 任务 id 的幂等单元必须吃全「这一格是哪一格」：换了外壳或换了基准，就是另一格，
    /// 不能被认成同一道题已经跑过而把上一格的终态当成本格的成绩交回来。
    #[test]
    fn the_task_id_carries_every_coordinate_of_the_case() {
        let base = case_task_id(&request("a question", 7));
        assert!(base.contains(crate::build_info::VERSION_ID), "{base}");

        let mut other = request("a question", 7);
        other.scaffold = "gepa".into();
        assert_ne!(base, case_task_id(&other), "换了外壳还是同一个 id：{base}");

        let mut other = request("a question", 7);
        other.benchmark = "toolathlon".into();
        assert_ne!(base, case_task_id(&other), "换了基准还是同一个 id：{base}");

        assert_ne!(
            base,
            case_task_id(&request("a question", 8)),
            "换了 seed 还是同一个 id：{base}"
        );
        assert_ne!(
            base,
            case_task_id(&request("another question", 7)),
            "换了题还是同一个 id：{base}"
        );
        // 同一格、同一构建，重复提交仍是同一件事——幂等性没被这几刀切掉。
        assert_eq!(base, case_task_id(&request("a question", 7)));
    }

    /// 平台的接入点解析是纯函数：没有基址就是没有平台，其余各有默认。
    #[test]
    fn the_bridge_endpoint_parses_without_touching_the_environment() {
        assert_eq!(BridgeSettings::from_parts(None, None, None), None);
        assert_eq!(BridgeSettings::from_parts(Some("   "), None, None), None);
        let settings = BridgeSettings::from_parts(
            Some("http://platform:8080/"),
            Some("  "),
            Some("not-a-number"),
        )
        .expect("a base is a platform");
        assert_eq!(settings.base, "http://platform:8080");
        assert_eq!(settings.token, None);
        assert_eq!(settings.deadline_secs, DEFAULT_DEADLINE_SECS);
        let settings =
            BridgeSettings::from_parts(Some("http://p"), Some(" t "), Some("30")).unwrap();
        assert_eq!(settings.token.as_deref(), Some("t"));
        assert_eq!(settings.deadline_secs, 30);
        assert_eq!(
            BridgeSettings::from_parts(Some("http://p"), None, Some("0"))
                .unwrap()
                .deadline_secs,
            DEFAULT_DEADLINE_SECS,
            "a zero or malformed deadline is unmeasured, not an immediate timeout"
        );
        assert_eq!(
            BridgeSettings::from_parts(Some("http://p"), None, Some("bogus"))
                .unwrap()
                .deadline_secs,
            DEFAULT_DEADLINE_SECS
        );
    }

    #[tokio::test]
    async fn a_case_goes_in_as_a_task_and_comes_back_as_an_agent_output() {
        // 先按 id 探一次，才能把响应体造成「这一次提交」的样子。
        let id_for_view = case_task_id(&request("2 + 2?", 3));
        let fake = FakePlatform::new(
            task_view(
                &id_for_view,
                cog_core::TaskStatus::Completed,
                Some(serde_json::json!("4")),
                None,
            ),
            trace_for(&id_for_view),
        );
        let served = Served::start(fake.clone()).await;
        let reply = served
            .runner(60)
            .run(request("2 + 2?", 3))
            .await
            .expect("a completing platform answers");

        assert_eq!(reply.task_id, id_for_view);
        assert_eq!(reply.output.final_answer, "4");
        assert_eq!(reply.output.finish, FinishReason::Answered);
        assert_eq!(reply.output.trace.len(), 2);
        assert_eq!(reply.output.trace[0].tool_calls, vec!["web_search"]);
        assert!(reply.output.trace[0]
            .thought
            .as_deref()
            .is_some_and(|t| t.contains("look the question up")));
        // 平台的账是 `TaskMetrics`，评测台认的是 `Usage`：这一格两边要对得上。
        assert_eq!(reply.output.tokens.input, 20);
        assert_eq!(reply.output.tokens.output, 10);
        assert_eq!(reply.output.tokens.total_tokens, 30);
        // 平台的墙钟不许进表：步里的时长一律为 0。
        assert!(reply.output.trace.iter().all(|s| s.duration_ms == 0));

        let submitted = fake.submitted.lock().unwrap().clone();
        let sent = submitted.first().expect("the case was submitted").clone();
        assert_eq!(sent["tasks"][0]["id"], id_for_view);
        assert_eq!(sent["tasks"][0]["task_type"], PLATFORM_TASK_KIND);
        // 场地是活上的标签：没有它，工作台的 eval 那一栏读不到这一题的待做数
        // 与写回量，只能靠种类名去猜它属于哪一栏。
        assert_eq!(sent["tasks"][0]["venue"], "eval");
        // 这是一件已经决定好的活：不带这两项，平台会把它当意图去拆解，投进去的这一行
        // 变成占位符，答案落在别处——量到的就不是「一个员工答这道题」了。
        assert_eq!(sent["intent_kind"], "task");
        assert_eq!(sent["tasks"][0]["planner"]["verified"], true);
        // 题面在活里的 `task` 上（`contract` 之外的那一半），也在顶层 `goal` 上：
        // 前者是接活的人读到的请求，后者是平台自己的那一路。种子与预算必须一起到。
        assert_eq!(sent["tasks"][0]["input"]["task"], "2 + 2?");
        assert_eq!(sent["goal"], "2 + 2?");
        // 自报 verified 的行没有判据就不派发，而提交方只看到 202。
        assert!(
            sent["tasks"][0]["input"]["acceptance"][0]
                .as_str()
                .is_some_and(|a| !a.trim().is_empty()),
            "a verified row must state what its answer has to look like"
        );
        // A39：等级随题走，没带工作树的题在载荷上没有 `workspace` 这一格——那是
        // 「平台自己检出」而不是「空树」。
        assert_eq!(sent["tasks"][0]["input"]["isolation"], "trusted");
        assert!(
            sent["tasks"][0]["input"].get("workspace").is_none(),
            "a case that carries no tree must not send an empty one"
        );
        assert!(sent["tasks"][0]["declared_duration_seconds"]
            .as_u64()
            .is_some_and(|s| s > 0));
        // 做法随活一起走：接活的人不知道这是评测，只有这一句告诉他答案要放在正文里。
        assert!(sent["tasks"][0]["input"]["contract"]
            .as_str()
            .is_some_and(|c| c.contains("benchmark question")));
        assert_eq!(sent["tasks"][0]["input"]["seed"], 3);
        assert_eq!(sent["tasks"][0]["input"]["max_steps"], 7);
        assert_eq!(sent["tasks"][0]["input"]["max_context_tokens"], 2048);
    }

    /// 题自带一棵树时，那一版与那几条路径随题一起到平台。
    ///
    /// A39：工作树是这道题的坐标。不带它，平台按自己的账检出——对今天那些行是
    /// 对的，对「这道题只在某个 rev 的那几条路径上成立」就是另一道题了。
    #[tokio::test]
    async fn a_case_that_carries_a_tree_sends_its_revision_and_paths() {
        let id = case_task_id(&request("fix the bug", 1));
        let fake = FakePlatform::new(
            task_view(
                &id,
                cog_core::TaskStatus::Completed,
                Some(serde_json::json!("done")),
                None,
            ),
            trace_for(&id),
        );
        let served = Served::start(fake.clone()).await;
        let mut req = request("fix the bug", 1);
        req.workspace = Some(cog_eval::queue_case::WorkspaceRef {
            rev: "abc123".into(),
            paths: vec!["src/".into(), "tests/".into()],
        });
        req.isolation = cog_eval::queue_case::Isolation::Untrusted;
        served
            .runner(60)
            .run(req)
            .await
            .expect("a completing platform answers");

        let submitted = fake.submitted.lock().unwrap().clone();
        let sent = submitted.first().expect("the case was submitted").clone();
        assert_eq!(sent["tasks"][0]["input"]["isolation"], "untrusted");
        assert_eq!(sent["tasks"][0]["input"]["workspace"]["rev"], "abc123");
        assert_eq!(
            sent["tasks"][0]["input"]["workspace"]["paths"],
            serde_json::json!(["src/", "tests/"])
        );
    }

    /// 接活的人交回的是 `{"result": …}` 信封：表里那一格要判的是信封里的正文。
    ///
    /// 把信封原样交回去，判分器评的是一段 JSON 包装，而分数掉下来时读表的人只会以为
    /// 这一格答错了。
    #[tokio::test]
    async fn an_employee_answer_envelope_is_read_through() {
        let id = case_task_id(&request("what is 2 + 2?", 5));
        let fake = FakePlatform::new(
            task_view(
                &id,
                cog_core::TaskStatus::Completed,
                Some(serde_json::json!({ "result": "4" })),
                None,
            ),
            trace_for(&id),
        );
        let served = Served::start(fake).await;
        let reply = served
            .runner(60)
            .run(request("what is 2 + 2?", 5))
            .await
            .expect("a completing platform answers");
        assert_eq!(reply.output.final_answer, "4");
    }

    /// 平台把投进去的题拆了：自报终态的那一行是不可执行的占位，答案落在它点出的那条上。
    /// 这道桥必须跟着那条声明走——判成、轨迹、计数都读干活的那一行。
    ///
    /// 占位行上抄来的那份结果在这里**故意是空的**（平台只抄了终态没抄结果），所以这条
    /// 测试只有在桥读那条被声明出来的行时才会绿：读抄件会得到「complete 了却没存结果」。
    #[tokio::test]
    async fn a_decomposed_case_is_read_through_the_declaration_the_platform_wrote() {
        let case_id = case_task_id(&request("a question the platform splits", 4));
        let answer_id = format!("{case_id}-answer");

        let mut goal_row = task_of(&case_id, PLATFORM_TASK_KIND);
        goal_row.is_executable = false;
        goal_row.status = cog_core::TaskStatus::Completed;
        goal_row.sink_task_id = Some(answer_id.clone());

        let mut answer_row = task_of(&answer_id, PLATFORM_TASK_KIND);
        answer_row.parent_task_id = Some(case_id.clone());
        answer_row.status = cog_core::TaskStatus::Completed;
        answer_row.result = Some(serde_json::json!("42"));

        let mut fake = FakePlatform::new(view_of(goal_row), trace_for(&answer_id));
        fake.answer_view = Some(view_of(answer_row));
        fake.trace_task_id = Some(answer_id.clone());
        let served = Served::start(fake.clone()).await;
        let reply = served
            .runner(60)
            .run(request("a question the platform splits", 4))
            .await
            .expect("a decomposed case still answers through the row it declares");

        assert_eq!(reply.task_id, answer_id);
        assert_eq!(reply.output.final_answer, "42");
        assert_eq!(reply.output.trace.len(), 2);
        assert_eq!(reply.output.tokens.total_tokens, 30);
    }

    #[tokio::test]
    async fn two_runs_of_one_case_come_back_identical() {
        let id = case_task_id(&request("same question", 1));
        let fake = FakePlatform::new(
            task_view(
                &id,
                cog_core::TaskStatus::Completed,
                Some(serde_json::json!({ "answer": "same" })),
                None,
            ),
            trace_for(&id),
        );
        let served = Served::start(fake).await;
        let runner = served.runner(60);
        let first = runner.run(request("same question", 1)).await.unwrap();
        let second = runner.run(request("same question", 1)).await.unwrap();
        assert_eq!(
            serde_json::to_vec(&first.output).unwrap(),
            serde_json::to_vec(&second.output).unwrap(),
            "the platform's own clock must not reach the projection"
        );
    }

    /// 平台没把这道题送进终态时，桥不替它下结论：这道题该不该停，由平台自己的
    /// 回收判据（租约、实测步间隔）给直接证据；桥这一侧量不到界，就继续等。
    ///
    /// 「等到申报的期限就记零分」是拿我们的钟换平台的心跳：它交出去的不是一个
    /// 没跑完的答案，而是一个假装跑完了的零分。反过来，申报的期限到点仍要说一句
    /// （`wait_past_wall`），只是不收尾。
    #[tokio::test]
    async fn a_case_that_never_finishes_is_waited_on_not_scored() {
        let id = case_task_id(&request("slow question", 0));
        let fake = FakePlatform::new(
            task_view(&id, cog_core::TaskStatus::Pending, None, None),
            trace_for(&id),
        );
        let served = Served::start(fake).await;
        // 申报期限 0：第一眼就过墙。过墙之后要么收尾、要么继续等——这条锁后一半。
        let observed = tokio::time::timeout(
            Duration::from_secs(12),
            served.runner(0).run(request("slow question", 0)),
        )
        .await;
        assert!(
            observed.is_err(),
            "a case the platform has not finished must not be turned into a score at the declared wall"
        );
    }

    #[tokio::test]
    async fn a_failed_case_carries_the_platforms_own_reason() {
        let id = case_task_id(&request("doomed question", 0));
        let fake = FakePlatform::new(
            task_view(
                &id,
                cog_core::TaskStatus::Failed,
                None,
                Some("the squad refused the goal".into()),
            ),
            trace_for(&id),
        );
        let served = Served::start(fake).await;
        let err = served
            .runner(60)
            .run(request("doomed question", 0))
            .await
            .expect_err("a failed case is not an answer");
        assert!(
            err.to_string().contains("the squad refused the goal"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn a_score_without_a_process_is_an_error() {
        let id = case_task_id(&request("untraceable question", 0));
        let mut fake = FakePlatform::new(
            task_view(
                &id,
                cog_core::TaskStatus::Completed,
                Some(serde_json::json!("42")),
                None,
            ),
            trace_for(&id),
        );
        fake.trace_ids.clear();
        let served = Served::start(fake).await;
        let err = served
            .runner(60)
            .run(request("untraceable question", 0))
            .await
            .expect_err("an answer with no trace cannot be checked against anything");
        assert!(err.to_string().contains("no execution trace"), "{err}");
    }

    #[tokio::test]
    async fn a_platform_that_does_not_answer_is_an_error() {
        // 没有平台在听的那个端口：连接失败必须变成一条错误，而不是一份空答案。
        let runner = PlatformApiRunner::new(
            Arc::new(cog_net::factory::ReqwestHttpClient::new(
                reqwest::Client::new(),
            )),
            BridgeSettings {
                base: "http://127.0.0.1:1".into(),
                token: None,
                deadline_secs: 1,
            },
        );
        let err = runner
            .run(request("anything", 0))
            .await
            .expect_err("a platform that is not there cannot answer");
        assert!(err.to_string().contains("did not answer"), "{err}");
    }
}
