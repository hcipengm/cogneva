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

use async_trait::async_trait;
use cog_core::{
    AgentEvent, AssistantMessageEventStream, ChatOptions, ChatResponse, CompleteOptions,
    HttpClient, HttpRequest, LlmClient, Message, SFError, SFResult, Usage,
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
//   提交只回 202 与一个任务 id，任务被喂进 DAG 后由执行器跑。所以这里必须轮询到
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

/// 平台 API 的基址，例如 `http://127.0.0.1:8080`。未设置＝这个部署没有可投递的平台。
pub const PLATFORM_BASE_ENV: &str = "COG_EVAL_PLATFORM_BASE";
/// 平台 API 的 bearer token。平台的运营路由按角色判，多数部署要带一枚；未设置时
/// 按匿名发，收不收由服务侧的鉴权层决定。
pub const PLATFORM_TOKEN_ENV: &str = "COG_EVAL_PLATFORM_TOKEN";
/// 桥替一题申报的期望工期（秒）。过了它只说一句，不杀任何东西。
pub const PLATFORM_DEADLINE_ENV: &str = "COG_EVAL_PLATFORM_DEADLINE_SECS";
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

/// 平台侧直接问员工之后留下的回执，投影成评测台的 [`AgentOutput`]。
fn project_receipt(
    case_id: &str,
    receipt: &cog_core::contract::work_item::WorkItemReceipt,
) -> anyhow::Result<AgentOutput> {
    let final_answer = cog_core::contract::work_item::answer_text(&receipt.answer);
    let steps = project_steps(&receipt.events);
    if steps.is_empty() {
        anyhow::bail!(
            "the platform's receipt for case {case_id} holds no step ({} events, none of them a \
             step): a row scored from this would read as the model failing the task rather than \
             as a task that never ran",
            receipt.events.len()
        );
    }
    Ok(AgentOutput {
        final_answer,
        trace: steps,
        tokens: usage_from_events(&receipt.events),
        finish: FinishReason::Answered,
    })
}

/// 从员工事件里的助手消息汇总用量：有 `AgentEnd` 时只读它的消息表，避免与逐条
/// `MessageEnd` 重复计数。
fn usage_from_events(events: &[AgentEvent]) -> Usage {
    let mut input = 0u32;
    let mut output = 0u32;
    let mut total = 0u32;
    let mut from_messages = |messages: &[Message]| {
        for message in messages {
            if let Message::Assistant {
                usage: Some(usage), ..
            } = message
            {
                input = input.saturating_add(usage.input_tokens);
                output = output.saturating_add(usage.output_tokens);
                total = total.saturating_add(
                    usage
                        .total_tokens
                        .max(usage.input_tokens + usage.output_tokens),
                );
            }
        }
    };
    let mut saw_end = false;
    for event in events {
        if let AgentEvent::AgentEnd { messages, .. } = event {
            saw_end = true;
            from_messages(messages);
        }
    }
    if !saw_end {
        for event in events {
            if let AgentEvent::MessageEnd {
                message: message @ Message::Assistant { .. },
                ..
            } = event
            {
                from_messages(std::slice::from_ref(message));
            }
        }
    }
    Usage {
        input,
        output,
        total_tokens: total.max(input.saturating_add(output)),
        ..Default::default()
    }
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

    /// 构造这一题的材料：题面、种子、预算、隔离与工作树都在 `input` 里，做法与
    /// 请求挂在渲染约定的两格上，验收判据随单据。
    fn work_item(
        &self,
        case_id: &str,
        request: &PlatformRequest,
    ) -> anyhow::Result<cog_core::contract::work_item::WorkItem> {
        let mut input = serde_json::json!({
            "seed": request.seed,
            "max_steps": request.budget.max_steps,
            "max_context_tokens": request.budget.max_context_tokens,
            "temperature": request.budget.temperature,
        });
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
        Ok(cog_core::contract::work_item::WorkItem::new(case_id, input)
            .with_venue("eval")
            .with_acceptance(CASE_ACCEPTANCE))
    }

    /// 把这一题作为直接员工交接送出去并拿回带答复、员工与事件回执的结果。
    async fn answer(
        &self,
        case_id: &str,
        request: &PlatformRequest,
    ) -> anyhow::Result<cog_core::contract::work_item::WorkItemReceipt> {
        let item = self.work_item(case_id, request)?;
        let body = serde_json::to_value(item)?;
        let raw = self.call("POST", "/api/v1/work-items", Some(body)).await?;
        serde_json::from_value(raw)
            .map_err(|e| anyhow::anyhow!("the platform's work-item receipt changed shape: {e}"))
    }
}

#[async_trait]
impl PlatformRunner for PlatformApiRunner {
    async fn run(&self, request: PlatformRequest) -> anyhow::Result<PlatformReply> {
        let case_id = case_task_id(&request);
        let receipt = self.answer(&case_id, &request).await?;
        let output = project_receipt(&case_id, &receipt)?;
        Ok(PlatformReply {
            task_id: receipt.id,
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
    use cog_core::contract::eval_case_job::{Isolation, WorkspaceRef};
    use cog_eval::scaffold::Budget;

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
                isolation: Isolation::Trusted,
            })
            .await
            .expect_err("a missing platform must not answer");
        assert!(
            err.to_string().contains("nothing implemented the port"),
            "{err}"
        );
    }

    #[test]
    fn bridge_settings_keep_the_platform_and_the_token_in_one_place() {
        let parsed = BridgeSettings::from_parts(
            Some(" http://127.0.0.1:8080/ "),
            Some(" token "),
            Some("45"),
        )
        .expect("a base address is enough to configure the bridge");
        assert_eq!(parsed.base, "http://127.0.0.1:8080");
        assert_eq!(parsed.token.as_deref(), Some("token"));
        assert_eq!(parsed.deadline_secs, 45);
        assert!(BridgeSettings::from_parts(Some("  "), None, None).is_none());
    }

    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex as StdMutex;

    use axum::extract::State;
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use axum::routing::post as axum_post;
    use axum::{Json, Router};

    #[derive(Clone)]
    struct FakePlatform {
        receipt: serde_json::Value,
        status: u16,
        submitted: Arc<StdMutex<Vec<serde_json::Value>>>,
        ticks: Arc<AtomicU64>,
    }

    impl FakePlatform {
        fn new(receipt: serde_json::Value) -> Self {
            Self {
                receipt,
                status: 200,
                submitted: Arc::new(StdMutex::new(Vec::new())),
                ticks: Arc::new(AtomicU64::new(0)),
            }
        }

        fn tick(&self) -> u64 {
            self.ticks.fetch_add(1, Ordering::SeqCst) + 1
        }
    }

    async fn handle_work_item(State(f): State<FakePlatform>, body: String) -> impl IntoResponse {
        f.submitted
            .lock()
            .unwrap()
            .push(serde_json::from_str(&body).unwrap_or(serde_json::Value::Null));
        f.tick();
        let status = StatusCode::from_u16(f.status).unwrap_or(StatusCode::BAD_REQUEST);
        (status, Json(f.receipt.clone()))
    }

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
                .route("/api/v1/work-items", axum_post(handle_work_item))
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

    fn request(task: &str, seed: u64) -> PlatformRequest {
        PlatformRequest {
            task: task.into(),
            benchmark: "hle".into(),
            scaffold: "nql".into(),
            seed,
            budget: Budget::default(),
            workspace: None,
            isolation: Isolation::Trusted,
        }
    }

    fn assistant_line(usage: cog_core::TokenUsage) -> Message {
        Message::Assistant {
            content: vec![],
            tool_calls: None,
            usage: Some(usage),
            timestamp: chrono::Utc::now(),
        }
    }

    fn receipt_with(
        id: &str,
        answer: serde_json::Value,
        events: Vec<AgentEvent>,
    ) -> serde_json::Value {
        serde_json::to_value(cog_core::contract::work_item::WorkItemReceipt {
            id: id.to_string(),
            worker: "EMPLOYEE-1".to_string(),
            answer,
            elapsed_ms: 42,
            events,
        })
        .expect("a receipt serializes")
    }

    fn step_events(usage: cog_core::TokenUsage) -> Vec<AgentEvent> {
        vec![
            AgentEvent::ReActStepEnd {
                agent_id: "EMPLOYEE-1".into(),
                iteration: 0,
                thought: "answer the question".into(),
                tool_calls: Vec::new(),
                observations: Vec::new(),
                timestamp: chrono::Utc::now(),
            },
            AgentEvent::AgentEnd {
                agent_id: "EMPLOYEE-1".into(),
                messages: vec![assistant_line(usage)],
                crew_id: None,
                squad_id: None,
                timestamp: chrono::Utc::now(),
            },
        ]
    }

    fn case_id_for(request: &PlatformRequest) -> String {
        case_task_id(request)
    }

    #[tokio::test]
    async fn a_case_goes_in_as_one_work_item_and_comes_back_as_an_agent_output() {
        let req = request("what is 2 + 2?", 5);
        let case_id = case_id_for(&req);
        let usage = cog_core::TokenUsage {
            input_tokens: 20,
            output_tokens: 10,
            total_tokens: 30,
            ..Default::default()
        };
        let fake = FakePlatform::new(receipt_with(
            &case_id,
            serde_json::json!({ "result": "4" }),
            step_events(usage),
        ));
        let submitted = fake.submitted.clone();
        let served = Served::start(fake).await;
        let reply = served
            .runner(60)
            .run(req)
            .await
            .expect("a direct answer comes back");
        assert_eq!(reply.task_id, case_id);
        assert_eq!(reply.output.final_answer, "4");
        assert_eq!(reply.output.trace.len(), 1);
        assert_eq!(reply.output.tokens.total_tokens, 30);

        let sent = submitted.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["id"], case_id);
        assert_eq!(sent[0]["venue"], "eval");
        assert_eq!(sent[0]["acceptance"], serde_json::json!([CASE_ACCEPTANCE]));
        assert_eq!(
            sent[0]["input"][cog_core::contract::prompt::PROMPT_CONTRACT_KEY],
            CASE_CONTRACT
        );
        assert_eq!(
            sent[0]["input"][cog_core::contract::prompt::REQUEST_KEYS[0]],
            "what is 2 + 2?"
        );
        assert_eq!(sent[0]["input"]["seed"], 5);
        assert!(
            sent[0].get("task_type").is_none() && sent[0].get("tasks").is_none(),
            "a direct material call carries no task row: {}",
            sent[0]
        );
    }

    #[tokio::test]
    async fn a_case_that_carries_a_tree_sends_its_revision_and_paths() {
        let mut req = request("edit the tree", 7);
        req.workspace = Some(WorkspaceRef {
            rev: "rev-1".into(),
            paths: vec!["src/".into(), "tests/".into()],
        });
        let case_id = case_id_for(&req);
        let fake = FakePlatform::new(receipt_with(
            &case_id,
            serde_json::json!({ "result": "done" }),
            step_events(Default::default()),
        ));
        let submitted = fake.submitted.clone();
        let served = Served::start(fake).await;
        served.runner(60).run(req).await.expect("the case runs");
        let sent = submitted.lock().unwrap();
        assert_eq!(
            sent[0]["input"]["workspace"]["paths"],
            serde_json::json!(["src/", "tests/"])
        );
        assert_eq!(sent[0]["input"]["workspace"]["rev"], "rev-1");
    }

    #[tokio::test]
    async fn an_employee_answer_envelope_is_read_through() {
        let req = request("what is 2 + 2?", 5);
        let case_id = case_id_for(&req);
        let fake = FakePlatform::new(receipt_with(
            &case_id,
            serde_json::json!({ "result": "4" }),
            step_events(Default::default()),
        ));
        let served = Served::start(fake).await;
        let reply = served
            .runner(60)
            .run(req)
            .await
            .expect("a completing platform answers");
        assert_eq!(reply.output.final_answer, "4");
    }

    #[tokio::test]
    async fn a_receipt_without_a_step_is_an_error_not_a_low_score() {
        let req = request("a question", 1);
        let case_id = case_id_for(&req);
        let fake = FakePlatform::new(receipt_with(
            &case_id,
            serde_json::json!({ "result": "42" }),
            Vec::new(),
        ));
        let served = Served::start(fake).await;
        let err = served
            .runner(60)
            .run(req)
            .await
            .expect_err("a row without a process cannot be scored");
        assert!(err.to_string().contains("holds no step"), "{err}");
    }

    #[tokio::test]
    async fn a_platform_that_refuses_the_call_is_an_error_with_its_reason() {
        let req = request("a question", 2);
        let case_id = case_id_for(&req);
        let mut fake = FakePlatform::new(receipt_with(
            &case_id,
            serde_json::json!({ "result": "x" }),
            step_events(Default::default()),
        ));
        fake.status = 503;
        let served = Served::start(fake).await;
        let err = served
            .runner(60)
            .run(req)
            .await
            .expect_err("a refused call is not an answer");
        assert!(err.to_string().contains("503"), "{err}");
    }
}
