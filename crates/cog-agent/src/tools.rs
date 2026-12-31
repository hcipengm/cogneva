use cog_core::metric_names::TOOL_OUTPUT_FETCH_BUDGET_EXHAUSTED_TOTAL;
use cog_core::{
    CommandEvent, HttpClient, HttpRequest, MetricsBackend, SFError, SFResult, SandboxBackend,
    SandboxPayload, SandboxRequest, DEFAULT_MEMORY_NAMESPACE, MEMORY_API_BASE_ENV,
    MEMORY_RAW_CONTENT_PATH, MEMORY_RAW_ITEM_PATH, MEMORY_RAW_PATH,
};
use cog_core::{Tool, ToolImplementation};
use futures::StreamExt;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// 子任务的事件管道有多深。
///
/// 这一侧不读子任务的进度，只雇了一个任务把它排空；所以深度只需要盖住「循环
/// 已经写了、排空的还在被调度」那一个间隙，与子任务跑多久、说多少无关。
// cap: fixed — 有人排空，深度只盖一个调度间隙；深浅都不改变行为，取一个够用的值
// keep: 删掉后子智能体事件缓冲无界或为零，前者占内存、后者挡住派发；由「一个调度间隙的深度」兜住
const SUBAGENT_EVENT_BUFFER: usize = 64;

/// 命令还没开跑时，隔多久问一次执行器「我在编译队里排第几」。
///
/// 队只在执行器那一侧排，编排侧不问就不知道；一次编译的等待以秒计，半秒的粒度
/// 够人看见「它在等」，又不至于让每一条排列着的编译多出几十次一问一答。
// cap: fixed — 问的间隔；它只决定界面上那一行「在等执行槽」多快出现，不决定谁等多久
// keep: 删掉后执行槽探问没有节拍，忙等占 CPU；由「只决定那一行多快出现」兜住
const LANE_PROBE: Duration = Duration::from_millis(500);

/// 这一问自己的上限：执行器不应答时，一句「在等」不能把调用拖住。
// cap: fixed — 一次读数的超时；比它短会让读数常常读不到，比它长会让一个不应答的执行器拖慢这一轮
// keep: 删掉后一个不应答的执行器会把这一轮拖住；由「一次读数的往返」兜住
// wall: 等=执行器对一次探活的答复 / 等不到=这一条读数这次读作「读不到」，**不是 0**——读不到与量到为 0 是两件事，读数面必须分得开 / 续跑=能，下一拍再问一次
const LANE_PROBE_TIMEOUT: Duration = Duration::from_millis(300);

/// 同一个名次最多多久重复说一次。
///
/// 这一句是给还在等的人看的一行字，不是日志：每半秒把同一句话再说一遍，工具的中途
/// 输出就会被同一条消息刷满。名次变了立刻再说——变了才是新的事实。
// cap: fixed — 同一名次的重复间隔；重复与否不改变排队，只改变这一行多久刷新一次
// keep: 删掉后同一行被每拍重印，把界面刷成噪声；由「重复不改变排队，只改变刷新」兜住
const LANE_NOTICE_EVERY: Duration = Duration::from_secs(5);

/// 毫秒与秒之间的换算。
///
/// 不是一个可调的界：等待窗口从工具一路传到服务端都是毫秒，只有 HTTP 客户端
/// 按秒记超时。换算本身没有第三个答案。
// cap: fixed — 单位换算；等待窗口一路是毫秒，只有 HTTP 客户端按秒
// keep: 删掉这个界：单位换算；等待窗口一路是毫秒，只有 HTTP 客户端按秒
// not-a-bound: 单位换算；等待窗口一路是毫秒，只有 HTTP 客户端按秒
// not-a-bound: 单位换算（定义性常量：改它只改单位，不改任何阈值行为）
const MILLIS_PER_SECOND: u64 = 1_000;

/// How long a filed work item declares it will take when the submitter names no
/// budget.
///
/// Nothing ends the row at this number: a held row is judged by whether its
/// holder is still stepping (the measured inter-step window), and an abandoned
/// one by its lease. The number is what a reader takes off the row when sizing
/// its own patience, so it is sized to the whole turn -- thinking, tool calls
/// and possibly a peer's answer -- rather than to one dispatched round, which
/// is what the executor's own row default covers.
// cap: fixed — 一件活声明自己会花多久：不再按它砍行，按一轮接活的形状（想、调工具、等同伴）定这个声明
// keep: 删掉后一件活没有申报工期，读的人分不出慢与卡；由「按接活形状定声明」兜住
const DEFAULT_WORK_ITEM_DECLARED_SECS: u64 = 3600;

/// 问执行器一句「我的编译排在第几」，问到了就说给人听。
///
/// 这一句只来自执行器：队在那儿排，编排侧自己没有这条队可读。问不到就不说——
/// 屏幕上少一行「在等」比多一行猜出来的位次好。
async fn announce_lane_wait(
    backend: &dyn cog_core::SandboxBackend,
    agent_id: &str,
    told: &mut Option<(usize, std::time::Instant)>,
    sink: &ToolUpdateSink,
) {
    // roundtrip: 一次执行槽读数（backend.lane()）
    let Ok(Ok(reading)) = tokio::time::timeout(LANE_PROBE_TIMEOUT, backend.lane()).await else {
        return;
    };
    let Some(waiting) = reading
        .waiting
        .iter()
        .find(|waiter| waiter.agent == agent_id)
    else {
        return;
    };
    let said_recently = told
        .as_ref()
        .is_some_and(|(place, at)| *place == waiting.place && at.elapsed() < LANE_NOTICE_EVERY);
    if said_recently {
        return;
    }
    *told = Some((waiting.place, std::time::Instant::now()));
    sink(&format!(
        "在等执行槽：排第 {} 位，已等 {}s\n",
        waiting.place,
        waiting.waited_ms / MILLIS_PER_SECOND
    ));
}

/// Real execution identity of one agent run. Carried explicitly from the
/// actor (which knows the DAG task) through the runtime into sandbox requests,
/// so the executor pod can attribute and route work per task.
#[derive(Debug, Clone)]
pub struct ToolScope {
    pub task_id: String,
    pub agent_id: String,
}

/// 一次还在跑的工具调用往哪儿说话。
///
/// 同步的回调而不是一路 channel：调用点在执行器的读循环里，它要的只是「把这
/// 一段交出去，别等我」。回调本身必须不阻塞——攒帧与节流是派发器的事，工具
/// 只负责把执行器说的原样说出来。
pub type ToolUpdateSink = Arc<dyn Fn(&str) + Send + Sync>;

tokio::task_local! {
    /// The agent whose run is making the tool call on this task.
    ///
    /// A tool is registered once per process and shared by every agent in it,
    /// so nothing in the handler's own state can say who is calling; the run
    /// loop is the only party that knows, and it is also the one that
    /// dispatches the call. It announces the id around the await, and a handler
    /// that needs an identity reads it back here rather than inventing one.
    ///
    /// Absent when the dispatcher never established one — a runtime created
    /// without an agent config, a handler called directly by a test. Tools that
    /// report an identity say `null` in that case: "nobody said who is calling"
    /// and "the caller has no id" are different facts, and a made-up name would
    /// read as the second when the truth is the first.
    pub static CALLER_AGENT_ID: String;
}

/// The id of the agent whose run is making this call, when the dispatcher
/// announced one. See [`CALLER_AGENT_ID`].
pub fn caller_agent_id() -> Option<String> {
    CALLER_AGENT_ID.try_with(|id| id.clone()).ok()
}

tokio::task_local! {
    /// 这一轮属于哪一段对话。
    ///
    /// 与 [`CALLER_AGENT_ID`] 同一个理由、同一个宣告者（运行循环）。工具要它是因为
    /// 有些事在这一次调用结束之后才有结论：后台命令跑完时，那条通知得找得到当初
    /// 把它放到后台的那一段对话，而那时工具调用早就不在了。
    ///
    /// 空的时候是「没人说这是哪一段」——嵌进别的进程里的运行、或没有会话号的那
    /// 一轮。不编一个会话号：编出来的那一段对话不存在，通知会落进一个空处。
    pub static CALLER_SESSION: String;
}

/// 这一轮所属的对话号，运行时宣告过才有。
pub fn caller_session() -> Option<String> {
    CALLER_SESSION
        .try_with(|id| id.clone())
        .ok()
        .filter(|id| !id.trim().is_empty())
}

/// The task id a tool call carries: the scoped task when there is one, and
/// otherwise the caller's own lane.
///
/// A call with no task scope used to get a fresh random id every time, and the
/// executor routes by it — so every call in a conversation was handed a
/// different checkout. Measured on the deployed chat path (2026-11-06): `pwd`
/// answered `/opt/cogneva/sandbox/workspaces/unscoped-shell-f294ca21-…`, and the
/// next call in the same conversation would have named a different directory.
/// That makes a conversation unable to finish any job that takes two calls —
/// `write_file` then `run_command` tests nothing, because the file was written
/// into a tree the next call never sees — which is exactly the "one call at a
/// time" ceiling the tools were meant to lift.
///
/// The id is routing now: [`cog_core::checkout_lane`] gives a call that names a
/// task that task's tree, and only a call that names none its caller's own. So
/// the placeholder below only has to be *stable within a conversation* for the
/// callers that have no task and no announcement; two unknown callers sharing
/// one directory would be worse than the churn.
fn sandbox_task_id(scope: Option<&ToolScope>) -> String {
    if let Some(scope) = scope {
        return scope.task_id.clone();
    }
    // A call with a caller and no task carries no task id: naming the caller's
    // own lane here would be a task id that reads "employee-...", and the
    // routing would pin the whole conversation into a tree called
    // `task-employee-...` that nobody asked for. The agent id alone is the
    // lane in this case.
    match caller_agent_id() {
        Some(_) => String::new(),
        None => format!("unscoped-shell-{}", uuid::Uuid::new_v4()),
    }
}

/// `read_file` 调用方给的是哪几个文件。
///
/// `paths` 与 `path` 都认：前者一次读多份，后者是原有的一次一份。两个一起给
/// 是调用方没说清要读什么，报错比猜一个更能省一轮——猜错的那一轮要付整份
/// 上下文的重发钱。`paths` 为空同样报错：空批量回一个空数组，读的人会把它
/// 当成「这些文件都不存在」。
fn batch_paths(arguments: &serde_json::Value) -> Result<Option<Vec<String>>, cog_core::SFError> {
    let Some(raw) = arguments.get("paths") else {
        return Ok(None);
    };
    if arguments.get("path").is_some() {
        return Err(cog_core::SFError::Validation(
            "give either path (one file) or paths (several), not both".into(),
        ));
    }
    let list = raw
        .as_array()
        .ok_or_else(|| cog_core::SFError::Validation("paths must be an array of strings".into()))?;
    if list.is_empty() {
        return Err(cog_core::SFError::Validation("paths is empty".into()));
    }
    list.iter()
        .map(|p| {
            p.as_str().map(str::to_string).ok_or_else(|| {
                cog_core::SFError::Validation("paths must be an array of strings".into())
            })
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// 按行切出 `read_file` 调用方要的那一段。
///
/// 整份读回来再整份塞进 tool_result 的代价不在磁盘上：这份正文进了上下文，
/// 之后每一轮都要重发一遍，还要再被上游缓存或不缓存各算一次钱。调用方大多
/// 只想要一段（某个函数、报错所在的那几行）。`offset` 与 `limit` 都不给时
/// 原样返回整份，老调用方与老断言不受影响；给了就带上文件的总行数与「后面
/// 还有没有」，只回切片不回总行数，读的人会以为文件到那里就结束了。
///
/// `page_chars` 是一页的字符预算。它不在这里取值：一页多大由读的人所在的
/// 上下文窗口导出（[`ToolRegistry::page_chars`]），与窗口进入同一条
/// [`cog_core` 的裁剪路径](crate::context::tool_result_budget_chars) 的是
/// 同一个数。工具这边另有一个「一页多少行」的常量时，同一件事就有两份来源，
/// 改窗口不会让页跟着变。
fn read_window(
    text: &str,
    offset: Option<u64>,
    limit: Option<u64>,
    page_chars: usize,
) -> serde_json::Value {
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    // 调用方没说要看多少行，而这份文件又比一页长：给一页。
    // 整份塞进上下文的代价不在这一次调用上——它之后每一轮都要重发，
    // 缓存命中率的分母就是每一轮新追加的字节，一次整文件读能把接下来
    // 整段对话的命中去掉一大块。`has_more` 与 `next_offset` 让读的人
    // 知道后面还有、从哪继续，而不是把「到这儿就结束了」当成结论。
    let too_long = text.chars().count() > page_chars;
    if offset.is_none() && limit.is_none() && !too_long {
        return serde_json::json!({ "content": text });
    }
    let start = offset.unwrap_or(1).max(1) as usize;
    let wanted = match limit {
        Some(want) => start
            .saturating_sub(1)
            .saturating_add(want as usize)
            .min(total),
        None => total,
    };
    // 只有一道界：字符预算。至少给一行——一行就超预算时如果不给，
    // `next_offset` 永远停在同一个位置，翻页就成了死循环。
    let mut end = start.saturating_sub(1).min(total);
    let mut chars = 0usize;
    while end < wanted {
        let line = lines[end].chars().count();
        if end > start.saturating_sub(1) && chars + line + 1 > page_chars {
            break;
        }
        chars += line + 1;
        end += 1;
    }
    let slice: Vec<&str> = if start > total {
        Vec::new()
    } else {
        lines[start - 1..end].to_vec()
    };
    let has_more = end < total;
    serde_json::json!({
        "content": slice.join("\n"),
        "start_line": start,
        "total_lines": total,
        "has_more": has_more,
        "next_offset": has_more.then_some(end + 1),
    })
}

/// Why a tool call produced no value.
///
/// A guardrail refusal is kept apart from a tool failure on purpose. A refusal is
/// a decision: the identical call cannot come out differently, so a loop that
/// retries it is not exploring, it is paying for the same answer again — each
/// retry a full round trip with the whole context. A tool failure may be worth
/// another attempt. Flattening both into one error made the refusal reach the
/// model as an ordinary tool failure, and ordinary failures are what an agent
/// loop is built to retry.
#[derive(Debug)]
pub enum ToolRunError {
    Blocked {
        tool: String,
        reason: String,
        rule: String,
    },
    Failed(SFError),
}

impl ToolRunError {
    /// The text this error carries when it is reported to a caller that has no
    /// way to tell the two cases apart. Worded exactly as before the split, so
    /// existing readers of the message (logs, traces) keep working.
    pub fn message(&self) -> String {
        match self {
            Self::Blocked { tool, reason, rule } => {
                format!(
                    "Guardrail blocked tool '{}': {} (rule: {})",
                    tool, reason, rule
                )
            }
            Self::Failed(e) => e.to_string(),
        }
    }
}

impl From<SFError> for ToolRunError {
    fn from(e: SFError) -> Self {
        Self::Failed(e)
    }
}

#[derive(Clone)]
pub struct ToolRegistry {
    tools: Arc<std::sync::RwLock<HashMap<String, Tool>>>,
    sandbox_backend: Option<Arc<dyn SandboxBackend>>,
    guardrail: Option<Arc<dyn cog_core::Guardrail>>,
    plugin_registry: Option<Arc<dyn cog_core::PluginRegistry>>,
    /// When true, shell-class tools reject calls that carry no identity at all
    /// -- neither a [`ToolScope`] nor an announced caller. Evolution pods turn
    /// this on so no command can reach the executor under a synthetic identity;
    /// default off keeps embedded/main-app behavior.
    require_identity: bool,
    /// 这张表服务的对话窗口有多大，`read_file` 一页的字符预算从这里导出。
    ///
    /// 页大小不是工具自己拍的数：它走
    /// [`crate::context::tool_result_budget_chars`]，与运行时把一条工具结果
    /// 裁进上下文用的是同一个函数。工具这边另存一个页大小，窗口调大时页不跟
    /// 着变，同一件事就在树里有了两份答案。这里放的是**这一段对话真正在用的
    /// 那只型号**的窗口：运行时每收到一条响应，就按回报的型号查出规格、叠上实测，
    /// 把那个决定交下来。`None` = 还没有任何一条读数（型号没回报过，或它没公布），
    /// 此时一页不设界——不拿池子里别的型号的窗口来顶（见 [`Self::page_chars`]）。
    context_window_size: Option<usize>,
    /// `page_chars()` 的当前值，交给在注册时已经造好的原生工具。
    ///
    /// 原生工具（`read_design_doc`）的闭包拿不到这张表，而它读的正文与
    /// `read_file` 进的是同一个上下文位置；这里把同一个页预算共享给它，免得
    /// 两处各导出一个界。
    page_budget_shared: Arc<AtomicUsize>,
    /// 上一次量出来的页大小是不是「不设界」。
    ///
    /// 读数面要把「量不到」与「量到就是这个值」分开：两边都没说窗口时一页是
    /// `usize::MAX`，那条读数不写出来，读的人看见整份文件回来只会以为窗口很大。
    /// 按状态翻转报一次，不是每读一页都报——同一条读数重复印不增加信息，而翻转
    /// 本身是事件。
    paging_unbounded: Arc<AtomicBool>,
    /// 每个工具在本进程里被点过几次。
    ///
    /// `fork()` 共用同一个 `Arc`，不各拿一份：这个数答的是
    /// 「这个平台在用这个工具吗」，那是关于进程的事实，不是关于某一轮工具表的事
    /// 实。每一轮各记一份的话，读的人只会看到最后一轮点过什么，而一个只在启动时
    /// 派过活的工具会读成「没人用」。
    calls: Arc<std::sync::Mutex<HashMap<String, u64>>>,
}

/// 一页多大，以及这个数背后有没有一条读数。
///
/// 第二项是判据面的东西：没人说过窗口时页大小是「不设界」，但「量不到」与
/// 「量到一个很大的值」必须是两件事——前者没有读数，后者有。把它并进返回值，
/// 调用点就不必各自再猜一次，报告也才有东西可报。
///
/// 窗口只认这张表服务的那个窗口（运行时按**这一段对话真正在用的型号**把决定
/// 交下来），不认池子里别的型号：池里最小的一只说了算，是在替一次可能根本不会
/// 落到它身上的调用设界，与「没人说过就瞎设」是同一个错。
fn page_budget(window: Option<usize>) -> (usize, bool) {
    (
        crate::context::tool_result_budget_chars(window),
        window.is_some(),
    )
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self {
            tools: Arc::new(std::sync::RwLock::new(HashMap::new())),
            sandbox_backend: None,
            guardrail: None,
            plugin_registry: None,
            require_identity: false,
            // 构造时没有任何读数：窗口由运行时收到响应后按答话的型号交下来。
            context_window_size: None,
            page_budget_shared: Arc::new(AtomicUsize::new(usize::MAX)),
            paging_unbounded: Arc::new(AtomicBool::new(false)),
            calls: Arc::new(std::sync::Mutex::new(HashMap::new())),
        }
    }

    /// 说明这张表服务的对话窗口，一页工具结果的预算由它导出。
    ///
    /// 不设时取 `agent_loop` 配置节的缺省窗口：嵌入运行与测试没有一份进程级
    /// 配置可读，缺省窗口正是它们实际在用的那个。
    pub fn with_context_window_size(mut self, tokens: Option<usize>) -> Self {
        self.context_window_size = tokens;
        self.page_budget_shared
            .store(page_budget(tokens).0, Ordering::Relaxed);
        self
    }

    /// 循环学到本轮的窗口之后交给这张表：一页的大小跟着同一个数走。
    ///
    /// 构造时这一格是空的（生产里没有任何配置写过它）；第一份响应回来之后，
    /// 窗口是答话那只型号公布的规格或实测的界，页大小按那个走。
    pub fn set_context_window_size(&mut self, tokens: Option<usize>) {
        self.context_window_size = tokens;
        self.page_budget_shared
            .store(page_budget(tokens).0, Ordering::Relaxed);
    }

    /// 交给在注册时就已构造好的原生工具共享的一页预算。
    pub fn page_budget_handle(&self) -> Arc<AtomicUsize> {
        self.page_budget_shared.clone()
    }

    /// 这张表眼下按多大的窗口导出一页（`None` = 没人说过）。
    pub fn context_window_size(&self) -> Option<usize> {
        self.context_window_size
    }

    /// 一条工具结果能占多少字符，与运行时裁剪用的是同一个函数。
    ///
    /// 只有 `read_file` 用它：分页是给调用方的把手（`offset` / `limit` /
    /// `has_more`），不是一次截断。搜索、glob、diff 不在工具里截，整份答案
    /// 交给运行时——那里会把超出的一页归档成引用再裁。
    ///
    /// 没有窗口（`None`）= 这一段对话用的那只型号还没被任何一条读数说出来：
    /// 返回「不设界」。不拿池子里**别的**型号的规格来顶——一次可能落到哪一家是
    /// 猜测，用它设界就是替一次没发生过的调用拍数。不设界的那条读数由
    /// [`Self::page_chars`] 报出来，结果进上下文时仍由运行时的裁剪与归档兜住。
    fn page_chars(&self) -> usize {
        let (chars, measured) = page_budget(self.context_window_size);
        let was_unbounded = self.paging_unbounded.swap(!measured, Ordering::Relaxed);
        match (was_unbounded, measured) {
            (false, false) => tracing::warn!(
                "no context window is known — the model in use has neither published a spec nor \
                 had one measured — so a read_file page is unbounded; the runtime's trimming \
                 still bounds what reaches the context"
            ),
            (true, true) => tracing::info!(chars, "read_file pages are bounded again"),
            _ => {}
        }
        chars
    }

    pub fn with_require_identity(mut self, require: bool) -> Self {
        self.require_identity = require;
        self
    }

    pub fn set_require_identity(&mut self, require: bool) {
        self.require_identity = require;
    }

    pub fn with_sandbox_backend(mut self, backend: Arc<dyn SandboxBackend>) -> Self {
        self.sandbox_backend = Some(backend);
        self
    }

    pub fn set_sandbox_backend(&mut self, backend: Arc<dyn SandboxBackend>) {
        self.sandbox_backend = Some(backend);
    }

    pub fn with_guardrail(mut self, guardrail: Arc<dyn cog_core::Guardrail>) -> Self {
        self.guardrail = Some(guardrail);
        self
    }

    pub fn set_guardrail(&mut self, guardrail: Arc<dyn cog_core::Guardrail>) {
        self.guardrail = Some(guardrail);
    }

    pub fn with_plugin_registry(mut self, registry: Arc<dyn cog_core::PluginRegistry>) -> Self {
        self.plugin_registry = Some(registry);
        self
    }

    pub fn set_plugin_registry(&mut self, registry: Arc<dyn cog_core::PluginRegistry>) {
        self.plugin_registry = Some(registry);
    }

    /// 同一套跑工具的能力，另起一张工具表。
    ///
    /// 注册表装的是两样东西：哪些工具存在，和一只工具**怎么跑**——沙箱后端、
    /// 护栏、插件源、两个超时、是否需要身份。把 `list()` 复制进一个空的
    /// `ToolRegistry::new()` 只搬走了前一样，后一样留在原处；搬过去的是一张
    /// 装得上却跑不动的名单：它报得出 `run_command`，每次调用却回
    /// `SandboxBackend not configured for shell tool`——智能体读到「这个进程有
    /// shell」，运行时说它没有。界面上的员工曾经就是这样：同一份工具表，
    /// 一只也执行不了。
    ///
    /// 工具表本身是复制的而不是共用的：调用方要往自己这张表上装只属于这一轮
    /// 的工具，那些工具不该跟着出现在每一条别的运行里。
    pub fn fork(&self) -> Self {
        let tools = self.tools.read().unwrap().clone();
        Self {
            tools: Arc::new(std::sync::RwLock::new(tools)),
            sandbox_backend: self.sandbox_backend.clone(),
            guardrail: self.guardrail.clone(),
            plugin_registry: self.plugin_registry.clone(),
            require_identity: self.require_identity,
            context_window_size: self.context_window_size,
            page_budget_shared: self.page_budget_shared.clone(),
            // 同一件事只报一次：复制出来这张表说的是一行同样的读数。
            paging_unbounded: self.paging_unbounded.clone(),
            calls: self.calls.clone(),
        }
    }

    pub fn get(&self, name: &str) -> Option<Tool> {
        self.tools.read().unwrap().get(name).cloned()
    }

    /// 同一套跑工具的能力，只留**读**的那几只。
    ///
    /// 判据审要读这一轮的树，不该顺手派活或改树：把一只写工具留在表里，
    /// 「另一次调用只判终态」这句话就不成立——那一次的手也能落下东西。
    /// 名单是闭集，加一只读工具要在这里点名；没点名的工具不进这张表。
    pub fn read_only(&self) -> Self {
        const READ_ONLY: &[&str] = &[
            "read_file",
            "read_evidence_body",
            "grep",
            "search_code",
            "glob",
            "git_status",
            "git_diff",
            "read_task_ledger",
            "command_output",
        ];
        let forked = self.fork();
        forked
            .tools
            .write()
            .unwrap()
            .retain(|name, _| READ_ONLY.contains(&name.as_str()));
        forked
    }

    /// The tool list in name order.
    ///
    /// The definitions live in a HashMap, whose iteration order is arbitrary:
    /// stable within one process, reshuffled by the next. This list is serialized
    /// into every LLM request, so a reshuffle re-sends a block that did not
    /// change and loses the upstream prefix cache for everything that follows it.
    /// Order is not part of what the tool set *is*, so it comes from the content
    /// (the names) rather than from the container.
    pub fn list(&self) -> Vec<Tool> {
        let mut tools: Vec<Tool> = self.tools.read().unwrap().values().cloned().collect();
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        tools
    }

    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.tools.read().unwrap().keys().cloned().collect();
        names.sort();
        names
    }

    /// Judge a finished reply with the same guardrail the tool calls meet.
    ///
    /// The registry is where the guardrail is attached, so this is the one
    /// place both entry points of the gate can reach: the call before it runs,
    /// and the answer before it leaves. Absent is a pass rather than a refusal:
    /// a run with no guardrail configured has no rule to apply, and inventing
    /// one here would refuse every reply in embedded runs.
    pub async fn check_output(&self, reply: &str) -> cog_core::GuardResult {
        match self.guardrail.as_ref() {
            Some(guardrail) => guardrail.check_output(reply).await,
            None => cog_core::GuardResult::Pass,
        }
    }

    pub async fn execute(
        &self,
        name: &str,
        arguments: serde_json::Value,
    ) -> SFResult<serde_json::Value> {
        self.execute_scoped(name, arguments, None).await
    }

    /// Execute a tool with the real run identity. `None` scope means the caller
    /// never established task identity (legacy/embedded path); the synthetic id
    /// gets an `unscoped-` prefix so logs can tell the two apart. With
    /// `require_identity` on, shell tools are rejected when there is neither a
    /// task scope nor an announced caller ([`CALLER_AGENT_ID`]): a task-less
    /// run of a named employee or squad member has the second, and refusing it
    /// would be refusing an identity it has.
    pub async fn execute_scoped(
        &self,
        name: &str,
        arguments: serde_json::Value,
        scope: Option<&ToolScope>,
    ) -> SFResult<serde_json::Value> {
        self.execute_scoped_checked(name, arguments, scope)
            .await
            .map_err(|e| match e {
                // The typed variant, not a string: callers outside this crate
                // decide whether to re-plan or stop, and they can only do that
                // by matching on the kind rather than on the wording.
                ToolRunError::Blocked { tool, reason, rule } => {
                    SFError::Blocked { tool, reason, rule }
                }
                ToolRunError::Failed(e) => e,
            })
    }

    /// The same execution, with a guardrail refusal kept distinguishable from a
    /// tool failure. Callers that decide whether to try again need the
    /// difference; callers that only report an error keep using
    /// [`Self::execute_scoped`], whose message is unchanged.
    pub async fn execute_scoped_checked(
        &self,
        name: &str,
        arguments: serde_json::Value,
        scope: Option<&ToolScope>,
    ) -> Result<serde_json::Value, ToolRunError> {
        self.execute_scoped_streaming(name, arguments, scope, None)
            .await
    }

    /// The same execution, with somewhere for a still-running tool to say how
    /// it is going.
    ///
    /// A command can run for minutes. Until it ends it has no result, and the
    /// caller that is watching it has nothing to watch — which is how a run that
    /// is working and a run that is stuck look the same. The sink is called with
    /// whatever the executor hands over, as it hands it over: the decision to
    /// coalesce, throttle or drop belongs to whoever dispatched the call, not to
    /// the tool, because only the dispatcher knows how expensive a frame is on
    /// its way to the reader.
    ///
    /// Only the shell path streams. A native tool's handler is a single future
    /// with no output until it resolves, and inventing progress for one would
    /// mean a tool reporting what it has not produced.
    pub async fn execute_scoped_streaming(
        &self,
        name: &str,
        arguments: serde_json::Value,
        scope: Option<&ToolScope>,
        updates: Option<&ToolUpdateSink>,
    ) -> Result<serde_json::Value, ToolRunError> {
        let tool = self
            .tools
            .read()
            .unwrap()
            .get(name)
            .cloned()
            .ok_or_else(|| cog_core::SFError::Agent(format!("Tool not found: {}", name)))?;

        // Counted here, before the guardrail and before the implementation: this
        // funnel is the only place that sees every call, and the reading answers
        // "does anyone dial this action", not "how often does it succeed". A
        // tool that is called and always refused is still being used — and the
        // refusal is then the thing to fix, which a count that only recorded
        // successes would hide.
        *self
            .calls
            .lock()
            .unwrap()
            .entry(name.to_string())
            .or_insert(0) += 1;

        // Guardrail check before tool execution
        if let Some(ref guardrail) = self.guardrail {
            let tool_call = cog_core::ToolCall {
                id: uuid::Uuid::new_v4().to_string(),
                name: name.into(),
                arguments: arguments.clone(),
            };
            match guardrail.check_tool_call(&tool_call).await {
                cog_core::GuardResult::Pass => {}
                cog_core::GuardResult::Block { reason, rule } => {
                    return Err(ToolRunError::Blocked {
                        tool: name.to_string(),
                        reason,
                        rule,
                    });
                }
                cog_core::GuardResult::Warn { reason, rule } => {
                    tracing::warn!(
                        "Guardrail warned on tool '{}': {} (rule: {})",
                        name,
                        reason,
                        rule
                    );
                }
            }
        }

        match &tool.implementation {
            ToolImplementation::Native(handler) => (handler)(arguments).await.map_err(Into::into),
            ToolImplementation::Wasm {
                plugin_id,
                export_name,
            } => {
                let backend = self.sandbox_backend.as_ref().ok_or_else(|| {
                    cog_core::SFError::Agent("SandboxBackend not configured for WASM tool".into())
                })?;
                let bytes = if let Some(ref registry) = self.plugin_registry {
                    match registry.fetch_by_id(plugin_id).await {
                        Ok(b) => b,
                        Err(e) => {
                            return Err(ToolRunError::Failed(cog_core::SFError::Agent(format!(
                                "Failed to fetch plugin '{}': {}",
                                plugin_id, e
                            ))));
                        }
                    }
                } else {
                    return Err(ToolRunError::Failed(cog_core::SFError::Agent(
                        "PluginRegistry not configured for WASM tool".into(),
                    )));
                };
                let req = SandboxRequest {
                    task_id: scope
                        .map(|s| s.task_id.clone())
                        .unwrap_or_else(|| format!("unscoped-tool-{}", name)),
                    agent_id: scope
                        .map(|s| s.agent_id.clone())
                        .unwrap_or_else(|| plugin_id.clone()),
                    payload: SandboxPayload::Wasm {
                        bytes,
                        entry: export_name.clone(),
                    },
                    input: arguments,
                    limits: Default::default(),
                };
                let result = backend.execute(&req).await?;
                Ok(result.into_json())
            }
            ToolImplementation::Shell(op) => {
                // 「这个调用是谁发的」有两个来源，不是一个：任务作用域，和派发器
                // 在调用前公布的本轮执行者（`CALLER_AGENT_ID`）。名册上的员工与
                // 小队成员跑的是没有任务的 prompt，它只有后者——只认前者会把它们
                // 的每一条 shell 都拒掉，而它们的身份并不缺。缺的是两者都没有：
                // 那种调用才无名可归，`sandbox_task_id` 也只会给它一个一次性目录。
                if scope.is_none() && self.require_identity && caller_agent_id().is_none() {
                    return Err(ToolRunError::Failed(cog_core::SFError::Agent(format!(
                        "tool '{name}' requires task identity (require_tool_identity=true); \
                         call through prompt_for_task"
                    ))));
                }
                let backend = self.sandbox_backend.as_ref().ok_or_else(|| {
                    cog_core::SFError::Agent("SandboxBackend not configured for shell tool".into())
                })?;
                // 一次调用读多个文件。
                //
                // 规划器每份计划要读近二十个文件，而每一次 `read_file` 是一整轮
                // 往返：集群实测（2026-11-06，24 小时）里规划器的 5,765 次往返
                // 有 4,721 次的工具调用就是 `read_file`，`run_command` 一次也没
                // 出现过——模型不会自己把多次读塞进一条 shell，它照着工具表一个
                // 文件一个文件地读。每多一轮，之前读到的全部正文都要重发一遍，
                // 这份代价不在磁盘上，在上下文的重发次数上。
                //
                // 批量读减少的是往返，不是正文：每份文件仍然只给一页，读进来的
                // 字节与逐个读一样多，只是被重发的次数从「每份一次」变成「每批
                // 一次」。单个文件读失败不拖垮整批——只写进它自己那一项。
                if matches!(op, cog_core::ShellOp::ReadFile) {
                    if let Some(paths) = batch_paths(&arguments).map_err(ToolRunError::Failed)? {
                        let offset = arguments.get("offset").and_then(|v| v.as_u64());
                        let limit = arguments.get("limit").and_then(|v| v.as_u64());
                        let task_id = sandbox_task_id(scope);
                        let agent_id = scope
                            .map(|s| s.agent_id.clone())
                            .or_else(caller_agent_id)
                            .unwrap_or_else(|| format!("unscoped-tool-{}", name));
                        // 整批共用一页的预算，不是每份文件各一页。进上下文的是
                        // 一条 tool_result，之后每一轮重发的也只有这一条：每份
                        // 文件各给一整页，十几份就把这一条推到几十万字符，运行时
                        // 只好按预算截断它，而截断的是 JSON 字符串的中间。预算
                        // 花完之后还没读的文件不猜、也不硬塞，在它自己那一项里
                        // 说清没读，调用方单独再要一次。
                        let page_chars = self.page_chars();
                        let mut spent = 0usize;
                        let mut files = Vec::with_capacity(paths.len());
                        for path in &paths {
                            // 预算已经花完：不再读这一份。读回来也装不下，只会
                            // 让执行器白跑一趟。
                            if spent >= page_chars {
                                files.push(serde_json::json!({
                                    "path": path,
                                    "error": "not read: this batch already used the turn's \
                                              tool-result budget; ask for this file in its \
                                              own call",
                                }));
                                continue;
                            }
                            let req = SandboxRequest {
                                task_id: task_id.clone(),
                                agent_id: agent_id.clone(),
                                payload: SandboxPayload::ReadFile { path: path.clone() },
                                input: serde_json::json!({ "path": path }),
                                limits: Default::default(),
                            };
                            let mut stream = match backend.execute_stream(&req).await {
                                Ok(stream) => stream,
                                Err(e) => {
                                    files.push(serde_json::json!({
                                        "path": path,
                                        "error": e.to_string(),
                                    }));
                                    continue;
                                }
                            };
                            let mut stdout = String::new();
                            let mut stderr = String::new();
                            let mut code = 0;
                            while let Some(event) = stream.next().await {
                                match event {
                                    CommandEvent::Stdout { data } => stdout.push_str(&data),
                                    CommandEvent::Stderr { data } => stderr.push_str(&data),
                                    CommandEvent::Exit { code: c } => code = c,
                                    // 这一批的每一份文件都在同一棵树上；条目里不带
                                    // 路径，模型已经用相对路径问的
                                    CommandEvent::Workdir { .. } => {}
                                }
                            }
                            if code == 0 {
                                let remaining = page_chars.saturating_sub(spent);
                                let whole = read_window(&stdout, offset, limit, usize::MAX);
                                let wanted = whole["content"]
                                    .as_str()
                                    .map(|content| content.chars().count())
                                    .unwrap_or(0);
                                // 半页不给：一份文件的正文若装不进剩下的预算，就在它自己
                                // 那一项里说清没读，让调用方单独再要一次。给半页读起来像
                                // 「这文件就这么长」，而调用方没有任何读性能分辨这两件事。
                                if wanted > remaining {
                                    files.push(serde_json::json!({
                                        "path": path,
                                        "error": "not read: this batch already used the turn's \
                                                  tool-result budget; ask for this file in its \
                                                  own call",
                                    }));
                                    continue;
                                }
                                let window = whole;
                                spent += wanted;
                                let mut entry = serde_json::Map::new();
                                entry.insert("path".into(), serde_json::json!(path));
                                if let Some(fields) = window.as_object() {
                                    for (k, v) in fields {
                                        entry.insert(k.clone(), v.clone());
                                    }
                                }
                                files.push(serde_json::Value::Object(entry));
                            } else {
                                files.push(serde_json::json!({
                                    "path": path,
                                    "error": stderr,
                                }));
                            }
                        }
                        return Ok(serde_json::json!({ "files": files }));
                    }
                }
                let payload =
                    match op {
                        cog_core::ShellOp::Command | cog_core::ShellOp::CommandBackground => {
                            let command = arguments
                                .get("command")
                                .and_then(|v| v.as_str())
                                .ok_or_else(|| {
                                    cog_core::SFError::Validation("command required".into())
                                })?;
                            if command.trim().is_empty() {
                                return Err(ToolRunError::Failed(cog_core::SFError::Validation(
                                    "empty command".into(),
                                )));
                            }
                            SandboxPayload::Command {
                                command: command.to_string(),
                            }
                        }
                        cog_core::ShellOp::ReadFile => {
                            let path = arguments.get("path").and_then(|v| v.as_str()).ok_or_else(
                                || cog_core::SFError::Validation("path required".into()),
                            )?;
                            SandboxPayload::ReadFile {
                                path: path.to_string(),
                            }
                        }
                        cog_core::ShellOp::WriteFile => {
                            let path = arguments.get("path").and_then(|v| v.as_str()).ok_or_else(
                                || cog_core::SFError::Validation("path required".into()),
                            )?;
                            let content = arguments
                                .get("content")
                                .and_then(|v| v.as_str())
                                .ok_or_else(|| {
                                    cog_core::SFError::Validation("content required".into())
                                })?;
                            SandboxPayload::WriteFile {
                                path: path.to_string(),
                                content: content.to_string(),
                            }
                        }
                        cog_core::ShellOp::EditFile => {
                            let path = arguments.get("path").and_then(|v| v.as_str()).ok_or_else(
                                || cog_core::SFError::Validation("path required".into()),
                            )?;
                            let old_string = arguments
                                .get("old_string")
                                .and_then(|v| v.as_str())
                                .ok_or_else(|| {
                                cog_core::SFError::Validation("old_string required".into())
                            })?;
                            let new_string = arguments
                                .get("new_string")
                                .and_then(|v| v.as_str())
                                .ok_or_else(|| {
                                cog_core::SFError::Validation("new_string required".into())
                            })?;
                            SandboxPayload::EditFile {
                                path: path.to_string(),
                                old_string: old_string.to_string(),
                                new_string: new_string.to_string(),
                                replace_all: arguments
                                    .get("replace_all")
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false),
                            }
                        }
                    };
                // 行范围在参数被交给沙箱之前取出来：`input` 会把整份参数搬走，
                // 而读回结果时还要用它切出调用方要的那一段。
                let read_offset = arguments.get("offset").and_then(|v| v.as_u64());
                let read_limit = arguments.get("limit").and_then(|v| v.as_u64());
                let req = SandboxRequest {
                    task_id: sandbox_task_id(scope),
                    // 没有任务作用域时，执行者就是派发器公布的那一个：沙箱里的
                    // 归属应当写谁发的这条命令，而 `unscoped-tool-<工具名>` 写的
                    // 是工具本身——同一台机器上两个人的 `run_command` 会共用这
                    // 个名字。
                    agent_id: scope
                        .map(|s| s.agent_id.clone())
                        .or_else(caller_agent_id)
                        .unwrap_or_else(|| format!("unscoped-tool-{}", name)),
                    payload,
                    input: arguments,
                    limits: Default::default(),
                };
                // 背景命令：把句柄先交出去，再把流接进那本账里。这一刻起读得到
                // 的只有「已开、还没输出」——这正是对的，读者要能知道命令已经
                // 发出去了，而不是等它说完第一句话才看见它存在。
                if matches!(op, cog_core::ShellOp::CommandBackground) {
                    let backend = backend.clone();
                    let command = crate::background::open();
                    let handle = command.handle().to_string();
                    tokio::spawn(async move {
                        match backend.execute_stream(&req).await {
                            Ok(mut stream) => {
                                let mut code = None;
                                while let Some(event) = stream.next().await {
                                    if let Some(status) = command.push(event) {
                                        code = Some(status);
                                    }
                                }
                                command.finish(match code {
                                    Some(code) => crate::background::Ending::Exited(code),
                                    // A stream that ends without a status says
                                    // nothing about how the command ended, and
                                    // reporting it as success would hide that.
                                    None => crate::background::Ending::Failed(
                                        "the executor's stream ended without an exit status".into(),
                                    ),
                                });
                            }
                            Err(e) => {
                                command.finish(crate::background::Ending::Failed(e.to_string()))
                            }
                        }
                    });
                    return Ok(serde_json::json!({
                        "handle": handle,
                        "state": "running",
                    }));
                }
                // 一条命令在跑的时候，它的话已经在往外走了：执行器每读到一段就
                // 交一段出来。这一段同时去两个地方——攒进最终结果，和交给派发器
                // 让还在等的人先看见。只有 `Command` 往外说：`read_file` 的正文
                // 本来就是结果本身，提前发一遍等于把同一份内容在总线上放两份。
                let updates = updates.filter(|_| matches!(op, cog_core::ShellOp::Command));
                // 流开出来之前这段空档是「排队」：编译类命令先在执行器的队里等位子，
                // 那一刻还没有孩子进程、也没有输出。不在这段空档里问一句，一次排队
                // 与一次正在跑的调用在界面上同形——都只是一行「进行中」。
                let mut told: Option<(usize, std::time::Instant)> = None;
                let mut opening = Box::pin(backend.execute_stream(&req));
                let mut stream = loop {
                    tokio::select! {
                        opened = &mut opening => break opened?,
                        // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
                        _ = tokio::time::sleep(LANE_PROBE), if updates.is_some() => {
                            if let Some(sink) = updates {
                                announce_lane_wait(
                                    backend.as_ref(),
                                    &req.agent_id,
                                    &mut told,
                                    sink,
                                )
                                .await;
                            }
                        }
                    }
                };
                let mut stdout = String::new();
                let mut stderr = String::new();
                let mut code = 0;
                // 执行器最先说的那句话是「这条命令落在哪个目录」的绝对路径。
                // 它不在提示词里，因为只有执行器那台机器知道车道名对应哪条路径；
                // 不回给模型，模型就得再跑一条 `pwd` 才知道自己在哪。
                let mut workdir = None;
                while let Some(event) = stream.next().await {
                    match event {
                        CommandEvent::Workdir { path, .. } => workdir = Some(path),
                        CommandEvent::Stdout { data } => {
                            stdout.push_str(&data);
                            if let Some(sink) = updates {
                                sink(&data);
                            }
                        }
                        CommandEvent::Stderr { data } => {
                            stderr.push_str(&data);
                            if let Some(sink) = updates {
                                sink(&data);
                            }
                        }
                        CommandEvent::Exit { code: c } => code = c,
                    }
                }
                match op {
                    cog_core::ShellOp::Command => {
                        let mut reply = serde_json::json!({
                            "stdout": stdout,
                            "stderr": stderr,
                            "code": code,
                        });
                        if let Some(workdir) = workdir {
                            reply["workdir"] = serde_json::Value::String(workdir);
                        }
                        Ok(reply)
                    }
                    cog_core::ShellOp::ReadFile => {
                        if code == 0 {
                            Ok(read_window(
                                &stdout,
                                read_offset,
                                read_limit,
                                self.page_chars(),
                            ))
                        } else {
                            Err(cog_core::SFError::IO(stderr).into())
                        }
                    }
                    cog_core::ShellOp::WriteFile => {
                        if code == 0 {
                            Ok(serde_json::json!({ "success": true }))
                        } else {
                            Err(cog_core::SFError::IO(stderr).into())
                        }
                    }
                    // The executor's sentence -- how many sites moved and at
                    // which lines -- is the whole result; repeating it in a
                    // field of our own would only give the model two spellings
                    // of the same fact to choose between.
                    cog_core::ShellOp::EditFile => {
                        if code == 0 {
                            Ok(serde_json::json!({ "success": true, "report": stdout }))
                        } else {
                            Err(cog_core::SFError::IO(stderr).into())
                        }
                    }
                    // Answered with a handle before this point; if that ever
                    // stops being true, the caller must hear that the tool is
                    // miswired rather than get an empty-looking success.
                    cog_core::ShellOp::CommandBackground => Err(cog_core::SFError::Agent(
                        "a background command is answered with a handle, not by waiting for its \
                         output"
                            .into(),
                    )
                    .into()),
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tools.read().unwrap().is_empty()
    }

    /// 每个工具在本进程里被点过几次，按名字排。
    ///
    /// 表里的每一个名字都在，没人点过的记 0：「这项没人用」与「这项不在这张表
    /// 上」是两件事，缺一个键会让人去猜自己读到的是哪一件。换一张新表（`fork`）
    /// 不会把这些数清零——见字段上的说明。
    pub fn call_counts(&self) -> BTreeMap<String, u64> {
        let counts = self.calls.lock().unwrap();
        let mut out: BTreeMap<String, u64> = self
            .tools
            .read()
            .unwrap()
            .keys()
            .map(|name| (name.clone(), 0))
            .collect();
        for (name, n) in counts.iter() {
            // 只报这张表此刻有的名字：一次 fork 里装过的临时工具不算这个平台会
            // 什么，把它列成「用过 N 次」会给出一个点不开的动作。
            if let Some(slot) = out.get_mut(name) {
                *slot = *n;
            }
        }
        out
    }
}

#[async_trait::async_trait]
impl cog_core::ToolExecutor for ToolRegistry {
    async fn execute(
        &self,
        name: &str,
        arguments: serde_json::Value,
    ) -> cog_core::SFResult<serde_json::Value> {
        self.execute(name, arguments).await
    }
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    /// 分页用例自己声明的窗口。
    ///
    /// 页大小由一个窗口导出，而「没人说过窗口」时它是**不设界**（`usize::MAX`，
    /// 见 [`crate::context::tool_result_budget_chars`]）：拿它当份量去造正文，就是
    /// 按无穷大分配——2026-11-19 00:53 实测正是这一条把 3.3 GB 吃满、
    /// 内核 OOM 杀掉了整个测试二进制。用例量的是分页行为，窗口就该由用例自己说，
    /// 而不是继承进程里别的用例留下的那张全局表。
    const TEST_WINDOW_TOKENS: usize = 8_000;

    #[derive(Debug)]
    struct StubHttp;

    #[async_trait::async_trait]
    impl cog_core::HttpClient for StubHttp {
        async fn execute(&self, req: cog_core::HttpRequest) -> SFResult<cog_core::HttpResponse> {
            Ok(cog_core::HttpResponse {
                status: 200,
                headers: Default::default(),
                body: format!("{} {}", req.method, req.url).into_bytes(),
            })
        }
    }

    /// Refuses every tool call under one rule, so the refusal path can be
    /// exercised without a real policy.
    #[derive(Debug)]
    struct BlockAll;

    #[async_trait::async_trait]
    impl cog_core::Guardrail for BlockAll {
        async fn check_input(&self, _messages: &[cog_core::Message]) -> cog_core::GuardResult {
            cog_core::GuardResult::Pass
        }
        async fn check_output(&self, _response: &str) -> cog_core::GuardResult {
            cog_core::GuardResult::Pass
        }
        async fn check_tool_call(&self, tool: &cog_core::ToolCall) -> cog_core::GuardResult {
            cog_core::GuardResult::Block {
                reason: format!("{} is on the list", tool.name),
                rule: "test-rule".into(),
            }
        }
    }

    /// 网页抓取这条工具必须接上那条后备出口。
    ///
    /// 判据在**注册表**这一层，不在 `web_fetch_with_fallback` 里：函数自己再
    /// 正确，注册时传的是 `None` 就等于这个部署没有抓取后备，而症状是「本地的
    /// crawl4ai 一挂，抓取就整个不可用」——那看起来像 crawl4ai 的问题，不像一行
    /// 漏传的参数。所以这里从一个真的注册表里把工具取出来调用。
    #[tokio::test]
    async fn the_registered_fetch_tool_consults_the_fallback_outlet() {
        #[derive(Debug, Default)]
        struct Scripted {
            asked: std::sync::Mutex<Vec<(String, String)>>,
        }

        #[async_trait::async_trait]
        impl cog_core::HttpClient for Scripted {
            async fn execute(
                &self,
                req: cog_core::HttpRequest,
            ) -> SFResult<cog_core::HttpResponse> {
                self.asked
                    .lock()
                    .unwrap()
                    .push((req.method.clone(), req.url.clone()));
                // 第一次（本地渲染后端）失败，第二次（后备出口）给出正文。
                if req.url.contains("/search-fallback/") {
                    Ok(cog_core::HttpResponse {
                        status: 200,
                        headers: Default::default(),
                        body: br#"{"url":"https://example.com/a","title":"A","content":"the fallback text"}"#
                            .to_vec(),
                    })
                } else {
                    Ok(cog_core::HttpResponse {
                        status: 502,
                        headers: Default::default(),
                        body: b"renderer down".to_vec(),
                    })
                }
            }
        }

        let scripted = Arc::new(Scripted::default());
        let registry = ToolRegistry::new();
        builtins::register_builtins(
            &registry,
            builtins::BuiltinInputs {
                http_client: Some(scripted.clone() as Arc<dyn cog_core::HttpClient>),
                metrics: None,
                memory_api_base: None,
                external_archive_threshold_chars: 4096,
                message_backend: None,
                agent_registry: None,
                web_search_base: None,
                web_search_fallback_base: Some("http://gateway:8081/search-fallback".into()),
                web_fetch_base: Some("http://render:11235".into()),
                sandbox_backend: None,
                message_events: None,
                intent_events: None,
                object_backend: None,
                body_store: None,
                page_budget: None,
            },
        );
        let tool = registry.get("web_fetch").expect("web_fetch is a built-in");
        let cog_core::ToolImplementation::Native(run) = &tool.implementation else {
            panic!("web_fetch is native");
        };
        let out = run(serde_json::json!({"url": "https://example.com/a"}))
            .await
            .expect("the fallback outlet answered");
        assert_eq!(out["text"], "the fallback text");
        assert_eq!(out["extraction"], "fallback");
        assert!(
            out["fallback_because"]
                .as_str()
                .unwrap_or_default()
                .contains("502"),
            "答案里要留下本地那层为什么没答：{out}"
        );
        let asked = scripted.asked.lock().unwrap().clone();
        // 本地那层自己会重试，次数不是这条测试的判据；判据是最后那一次问的是谁。
        let (last_method, last_url) = asked.last().cloned().expect("至少问过一次");
        assert_eq!(last_url, "http://gateway:8081/search-fallback/fetch");
        assert_eq!(last_method, "POST");
        assert!(asked.len() > 1, "能走到后备，说明本地那层先问过：{asked:?}");
    }

    /// A refusal must be readable as a refusal. Flattened into an ordinary
    /// error it is indistinguishable from a tool that failed, and an agent
    /// loop retries failures — the retries are what cost money for nothing.
    #[tokio::test]
    async fn a_guardrail_refusal_is_not_a_tool_failure() {
        let ran = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hit = ran.clone();
        let mut registry = ToolRegistry::new();
        registry.set_guardrail(Arc::new(BlockAll));
        cog_core::ToolRegistry::register(
            &registry,
            Tool {
                name: "counted".into(),
                description: "counts its own executions".into(),
                parameters: serde_json::json!({"type": "object"}),
                implementation: ToolImplementation::Native(Arc::new(move |_args| {
                    let hit = hit.clone();
                    Box::pin(async move {
                        hit.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        Ok(serde_json::json!({ "ran": true }))
                    })
                })),
            },
        );

        match registry
            .execute_scoped_checked("counted", serde_json::json!({}), None)
            .await
        {
            Err(ToolRunError::Blocked { tool, rule, .. }) => {
                assert_eq!(tool, "counted");
                assert_eq!(rule, "test-rule");
            }
            other => panic!("expected a Blocked refusal, got {other:?}"),
        }
        assert_eq!(
            ran.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "the tool body must not run behind a refusal"
        );

        // Callers that only report an error keep the message they had before
        // the split, so existing log and trace readers are unaffected.
        let flat = registry
            .execute("counted", serde_json::json!({}))
            .await
            .unwrap_err()
            .to_string();
        assert!(
            flat.contains("Guardrail blocked tool 'counted': counted is on the list"),
            "unexpected message: {flat}"
        );
        assert!(flat.contains("test-rule"), "unexpected message: {flat}");
    }

    #[tokio::test]
    async fn http_request_tool_executes_via_client() {
        let registry = ToolRegistry::new();
        cog_core::ToolRegistry::register(
            &registry,
            builtins::http_request(Arc::new(StubHttp), None, 8192),
        );
        let out = registry
            .execute(
                "http_request",
                serde_json::json!({"url": "http://example/x", "method": "post"}),
            )
            .await
            .unwrap();
        assert_eq!(out["status"], 200);
        assert_eq!(out["body"], "POST http://example/x");
    }

    /// Answers the fetch with a body of a chosen size, and the memory API's
    /// ingest endpoint with a chosen status, so both the store-accepted and the
    /// store-refused branch of `http_request` can be exercised off one double.
    #[derive(Debug)]
    struct FetchStub {
        body_chars: usize,
        ingest_status: u16,
    }

    #[async_trait::async_trait]
    impl cog_core::HttpClient for FetchStub {
        async fn execute(&self, req: cog_core::HttpRequest) -> SFResult<cog_core::HttpResponse> {
            if req.url.contains(cog_core::MEMORY_INGEST_PATH) {
                return Ok(cog_core::HttpResponse {
                    status: self.ingest_status,
                    headers: Default::default(),
                    body: b"{}".to_vec(),
                });
            }
            Ok(cog_core::HttpResponse {
                status: 200,
                headers: Default::default(),
                body: "x".repeat(self.body_chars).into_bytes(),
            })
        }
    }

    fn fetch_registry(stub: FetchStub, threshold: usize) -> ToolRegistry {
        let registry = ToolRegistry::new();
        cog_core::ToolRegistry::register(
            &registry,
            builtins::http_request(Arc::new(stub), Some("http://mem:8080".into()), threshold),
        );
        registry
    }

    #[tokio::test]
    async fn http_request_keeps_a_small_body_inline() {
        let registry = fetch_registry(
            FetchStub {
                body_chars: 64,
                ingest_status: 200,
            },
            8192,
        );
        let out = registry
            .execute("http_request", serde_json::json!({"url": "http://api/x"}))
            .await
            .unwrap();
        assert_eq!(out["status"], 200);
        assert_eq!(out["body"].as_str().unwrap().chars().count(), 64);
        assert!(out.get("artifact").is_none());
    }

    #[tokio::test]
    async fn http_request_stores_a_large_body_and_references_it() {
        let registry = fetch_registry(
            FetchStub {
                body_chars: 10_000,
                ingest_status: 200,
            },
            100,
        );
        let out = registry
            .execute(
                "http_request",
                serde_json::json!({"url": "http://host.example/page"}),
            )
            .await
            .unwrap();
        assert_eq!(out["status"], 200);
        assert_eq!(out["body_chars"], 10_000);
        // The body is gone from the turn; only the head of it survives as a
        // preview, and the reference is what the rest is fetched back through.
        assert!(out.get("body").is_none());
        assert_eq!(out["preview"].as_str().unwrap().chars().count(), 100);
        let artifact = out["artifact"].as_str().unwrap();
        assert!(
            artifact.starts_with("artifact://default/external-host.example-"),
            "{artifact}"
        );
    }

    #[tokio::test]
    async fn http_request_falls_back_to_inline_when_the_store_refuses() {
        let registry = fetch_registry(
            FetchStub {
                body_chars: 10_000,
                ingest_status: 500,
            },
            100,
        );
        let out = registry
            .execute(
                "http_request",
                serde_json::json!({"url": "http://host.example/page"}),
            )
            .await
            .unwrap();
        // Refused store, no cut: the document comes back whole, which is the
        // behaviour this tool had before there was a threshold at all.
        assert_eq!(out["status"], 200);
        assert_eq!(out["body"].as_str().unwrap().chars().count(), 10_000);
        assert!(out.get("artifact").is_none());
    }

    #[test]
    fn url_host_drops_scheme_userinfo_port_and_path() {
        assert_eq!(
            super::builtins::url_host("http://example.com/a?b#c"),
            "example.com"
        );
        assert_eq!(
            super::builtins::url_host("https://user:pw@host.example:8443/x"),
            "host.example"
        );
        assert_eq!(super::builtins::url_host("example.com"), "example.com");
        assert_eq!(
            super::builtins::url_host("http://[2001:db8::1]:80/x"),
            "2001:db8::1"
        );
        assert_eq!(super::builtins::url_host(""), "unknown");
    }

    fn raw_source(
        id: &str,
        namespace: &str,
        content_type: &str,
        payload: &[u8],
    ) -> cog_core::RawSource {
        let now = chrono::Utc::now();
        cog_core::RawSource {
            id: id.into(),
            namespace: namespace.into(),
            content_type: content_type.into(),
            payload: payload.to_vec(),
            tags: Vec::new(),
            created_at: now,
            archived_at: now,
        }
    }

    /// Stands in for the platform memory API's raw routes: the listing, the
    /// metadata read, and the content read, answered off the path the tool
    /// asked for. The content read encodes the payload the same way the API
    /// does, so the tool's pass-through is exercised end to end.
    #[derive(Debug, Default)]
    struct MemoryApiStub {
        raws: Vec<cog_core::RawSource>,
        /// 用例挑的坏回话：清单里省掉 `items`。
        omit_listing_items: bool,
        /// 用例挑的坏回话：元数据里省掉 `payload_length`。
        omit_payload_length: bool,
    }

    #[async_trait::async_trait]
    impl cog_core::HttpClient for MemoryApiStub {
        async fn execute(&self, req: cog_core::HttpRequest) -> SFResult<cog_core::HttpResponse> {
            let not_found = || cog_core::HttpResponse {
                status: 404,
                headers: Default::default(),
                body: b"{\"error\":\"not found\"}".to_vec(),
            };
            // Keep only the API-relative path, dropping any scheme/host and query.
            let path = req
                .url
                .split_once("/api/v1/memory")
                .map(|(_, rest)| format!("/api/v1/memory{rest}"))
                .unwrap_or_default();
            let path_only = path.split_once('?').map(|(p, _)| p).unwrap_or(&path);
            let find = |id: &str| self.raws.iter().find(|r| r.id == id);

            let body = if path_only == "/api/v1/memory/raw" {
                if self.omit_listing_items {
                    return Ok(cog_core::HttpResponse {
                        status: 200,
                        headers: Default::default(),
                        body: serde_json::json!({ "total": self.raws.len() })
                            .to_string()
                            .into_bytes(),
                    });
                }
                let items: Vec<serde_json::Value> = self
                    .raws
                    .iter()
                    .map(|r| {
                        serde_json::json!({
                            "id": r.id,
                            "content_type": r.content_type,
                            "payload_length": r.payload.len(),
                            "created_at": r.created_at,
                        })
                    })
                    .collect();
                serde_json::json!({ "items": items })
            } else if let Some(id) = path_only
                .strip_prefix("/api/v1/memory/raw/")
                .and_then(|rest| rest.strip_suffix("/content"))
            {
                let Some(r) = find(id) else {
                    return Ok(not_found());
                };
                let (encoding, payload) = match std::str::from_utf8(&r.payload) {
                    Ok(text) => ("utf8", text.to_string()),
                    Err(_) => (
                        "base64",
                        base64::engine::general_purpose::STANDARD.encode(&r.payload),
                    ),
                };
                serde_json::json!({
                    "id": r.id,
                    "namespace": r.namespace,
                    "content_type": r.content_type,
                    "payload_length": r.payload.len(),
                    "encoding": encoding,
                    "payload": payload,
                    "created_at": r.created_at,
                })
            } else if let Some(id) = path_only.strip_prefix("/api/v1/memory/raw/") {
                let Some(r) = find(id) else {
                    return Ok(not_found());
                };
                let mut meta = serde_json::json!({
                    "id": r.id,
                    "content_type": r.content_type,
                    "payload_length": r.payload.len(),
                    "created_at": r.created_at,
                });
                if self.omit_payload_length {
                    meta.as_object_mut()
                        .expect("an object")
                        .remove("payload_length");
                }
                meta
            } else {
                return Ok(not_found());
            };
            Ok(cog_core::HttpResponse {
                status: 200,
                headers: Default::default(),
                body: serde_json::to_vec(&body).unwrap(),
            })
        }
    }

    #[derive(Debug, Default)]
    struct Counters(std::sync::Mutex<Vec<(cog_core::MetricName, HashMap<String, String>)>>);

    #[async_trait::async_trait]
    impl cog_core::MetricsBackend for Counters {
        async fn record_gauge(
            &self,
            _name: cog_core::MetricName,
            _value: f64,
            _labels: HashMap<String, String>,
        ) -> SFResult<()> {
            Ok(())
        }
        async fn record_counter(
            &self,
            name: cog_core::MetricName,
            _value: f64,
            labels: HashMap<String, String>,
        ) -> SFResult<()> {
            self.0.lock().unwrap().push((name, labels));
            Ok(())
        }
        async fn record_histogram(
            &self,
            _name: cog_core::MetricName,
            _value: f64,
            _labels: HashMap<String, String>,
        ) -> SFResult<()> {
            Ok(())
        }
        async fn query_gauge_range(
            &self,
            _name: &str,
            _start: chrono::DateTime<chrono::Utc>,
            _end: chrono::DateTime<chrono::Utc>,
        ) -> SFResult<Vec<cog_core::MetricSample>> {
            Ok(Vec::new())
        }
        async fn query_gauge_latest(&self, _name: &str) -> SFResult<Vec<cog_core::MetricSample>> {
            Ok(Vec::new())
        }
        async fn query_counter_range(
            &self,
            _name: &str,
            _start: chrono::DateTime<chrono::Utc>,
            _end: chrono::DateTime<chrono::Utc>,
        ) -> SFResult<Vec<cog_core::MetricSample>> {
            Ok(Vec::new())
        }
        async fn query_counter_totals(&self, _name: &str) -> SFResult<Vec<cog_core::MetricSample>> {
            Ok(Vec::new())
        }
        async fn query_histogram_totals(
            &self,
            _name: &str,
        ) -> SFResult<Vec<cog_core::HistogramTotals>> {
            Ok(Vec::new())
        }
        async fn query_histogram_range(
            &self,
            _name: &str,
            _start: chrono::DateTime<chrono::Utc>,
            _end: chrono::DateTime<chrono::Utc>,
        ) -> SFResult<Vec<cog_core::MetricSample>> {
            Ok(Vec::new())
        }
        async fn list_metric_names(
            &self,
            _metric_type: cog_core::MetricType,
        ) -> SFResult<Vec<String>> {
            Ok(Vec::new())
        }
        async fn health_check(&self) -> SFResult<()> {
            Ok(())
        }
    }

    fn memory_registry(
        base: Option<&str>,
        raws: Vec<cog_core::RawSource>,
        metrics: Option<Arc<dyn cog_core::MetricsBackend>>,
    ) -> ToolRegistry {
        memory_registry_for(
            base,
            MemoryApiStub {
                raws,
                ..Default::default()
            },
            metrics,
        )
    }

    /// 同一份注册表，但由一个用例挑好的桩来答（省掉哪一格、回什么状态码）。
    fn memory_registry_for(
        base: Option<&str>,
        stub: MemoryApiStub,
        metrics: Option<Arc<dyn cog_core::MetricsBackend>>,
    ) -> ToolRegistry {
        let client: Arc<dyn cog_core::HttpClient> = Arc::new(stub);
        let registry = ToolRegistry::new();
        cog_core::ToolRegistry::register(
            &registry,
            builtins::raw_list(Some(client.clone()), base.map(str::to_string)),
        );
        cog_core::ToolRegistry::register(
            &registry,
            builtins::raw_fetch(Some(client), base.map(str::to_string), metrics),
        );
        registry
    }

    /// The read path the whole raw layer had no caller for: a tool that asks for
    /// an id gets the archived bytes back.
    #[tokio::test]
    async fn raw_fetch_returns_the_archived_bytes() {
        let registry = memory_registry(
            Some("http://mem"),
            vec![
                raw_source("notes", "default", "text/plain", b"hello raw"),
                raw_source(
                    "blob",
                    "default",
                    "application/octet-stream",
                    &[0xff, 0x00, 0xfe],
                ),
            ],
            None,
        );

        let listed = registry
            .execute("raw_list", serde_json::json!({}))
            .await
            .unwrap();
        assert_eq!(listed["namespace"], cog_core::DEFAULT_MEMORY_NAMESPACE);
        assert_eq!(listed["count"], 2);
        // The listing carries each source's shape, so a caller can pick what to
        // read without first paying for a read per candidate.
        assert_eq!(listed["items"][0]["id"], "notes");
        assert_eq!(listed["items"][0]["content_type"], "text/plain");
        assert_eq!(listed["items"][0]["payload_length"], 9);

        let fetched = registry
            .execute("raw_fetch", serde_json::json!({"id": "notes"}))
            .await
            .unwrap();
        assert_eq!(fetched["encoding"], "utf8");
        assert_eq!(fetched["payload"], "hello raw");
        assert_eq!(fetched["content_type"], "text/plain");
        assert_eq!(fetched["payload_length"], 9);

        // A payload that is not text still comes back whole, with the encoding
        // named so the caller never has to guess which form it holds.
        let blob = registry
            .execute("raw_fetch", serde_json::json!({"id": "blob"}))
            .await
            .unwrap();
        assert_eq!(blob["encoding"], "base64");
        assert_eq!(blob["payload"], "/wD+");
        assert_eq!(blob["payload_length"], 3);
    }

    /// An unconfigured memory API must fail the call, not return an empty
    /// listing. "Nowhere to ask" and "this namespace holds nothing" are
    /// different facts, and a caller that cannot tell them apart reads the first
    /// as the second.
    #[tokio::test]
    async fn raw_tools_report_an_unconfigured_api_instead_of_an_empty_one() {
        let registry = memory_registry(None, Vec::new(), None);
        let list_err = registry
            .execute("raw_list", serde_json::json!({}))
            .await
            .expect_err("an unconfigured API must not answer with an empty listing");
        let fetch_err = registry
            .execute("raw_fetch", serde_json::json!({"id": "x"}))
            .await
            .expect_err("an unconfigured API must not answer with a not-found");
        for err in [list_err, fetch_err] {
            let text = err.to_string();
            assert!(
                text.contains(MEMORY_API_BASE_ENV),
                "the error must name the unset base, got: {text}"
            );
        }
    }

    /// 清单缺了 `items`：这不是「这个命名空间里什么都没有」，是这份清单没读成。
    /// 旧代码折成空表，调用方会照着一个空命名空间行事。
    #[tokio::test]
    async fn a_listing_without_items_is_not_an_empty_namespace() {
        let registry = memory_registry_for(
            Some("http://mem"),
            MemoryApiStub {
                raws: vec![raw_source("notes", "default", "text/plain", b"hello raw")],
                omit_listing_items: true,
                ..Default::default()
            },
            None,
        );
        let error = registry
            .execute("raw_list", serde_json::json!({}))
            .await
            .expect_err("没有 items 不是空命名空间");
        assert!(error.to_string().contains("items"), "{error}");
    }

    /// 反例：真的没有归档时，空数组是一份读到的答案。
    #[tokio::test]
    async fn a_listing_of_nothing_is_still_an_empty_listing() {
        let registry = memory_registry(Some("http://mem"), Vec::new(), None);
        let listed = registry
            .execute("raw_list", serde_json::json!({}))
            .await
            .unwrap();
        assert_eq!(listed["count"], 0);
        assert_eq!(listed["items"], serde_json::json!([]));
    }

    /// 元数据没有 `payload_length`：名额无从判起。折成 0 会让预算整段失效——结果
    /// 里写着「没超预算」，拿回来的是没有上限的一整段。
    #[tokio::test]
    async fn metadata_without_a_payload_length_does_not_disable_the_budget() {
        let registry = memory_registry_for(
            Some("http://mem"),
            MemoryApiStub {
                raws: vec![raw_source("notes", "default", "text/plain", b"hello raw")],
                omit_payload_length: true,
                ..Default::default()
            },
            None,
        );
        let error = registry
            .execute("raw_fetch", serde_json::json!({"id": "notes", "budget": 3}))
            .await
            .expect_err("没有长度就判不了名额，不许当 0 长度读下去");
        assert!(error.to_string().contains("payload_length"), "{error}");
    }

    /// The id is checked before it reaches the URL: an id carrying a separator
    /// becomes a subtree at the store and the object quietly stops being listed,
    /// so the caller is told at the call that caused it.
    #[tokio::test]
    async fn raw_fetch_rejects_an_id_that_cannot_be_a_key() {
        let registry = memory_registry(Some("http://mem"), Vec::new(), None);
        let err = registry
            .execute("raw_fetch", serde_json::json!({"id": "a/b"}))
            .await
            .expect_err("a separator in the id must be rejected");
        assert!(err.to_string().contains("not addressable"), "got: {err}");
    }

    /// A payload over budget is an explicit outcome, not a silent truncation
    /// and not an error: the caller set the budget, so it is told the source is
    /// larger and no bytes are moved -- and the event is counted, so a bounded
    /// read is visible outside the tool result.
    #[tokio::test]
    async fn raw_fetch_reports_budget_exhaustion_rather_than_truncating() {
        let counters = Arc::new(Counters::default());
        let registry = memory_registry(
            Some("http://mem"),
            vec![raw_source("big", "default", "text/plain", b"0123456789")],
            Some(counters.clone()),
        );

        let out = registry
            .execute("raw_fetch", serde_json::json!({"id": "big", "budget": 4}))
            .await
            .unwrap();
        assert_eq!(out["budget_exhausted"], true);
        assert_eq!(out["payload_length"], 10);
        assert_eq!(out["budget"], 4);
        assert!(
            out.get("payload").is_none(),
            "a bounded read must not hand back bytes it did not move: {out}"
        );

        let recorded = counters.0.lock().unwrap().clone();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].0, TOOL_OUTPUT_FETCH_BUDGET_EXHAUSTED_TOTAL);
        assert_eq!(
            recorded[0].1.get(crate::LABEL_TOOL).map(String::as_str),
            Some("raw_fetch")
        );
    }

    /// A budget large enough for the payload moves the bytes: the bound is a
    /// ceiling, not a filter that drops everything.
    #[tokio::test]
    async fn raw_fetch_moves_the_bytes_when_the_budget_allows() {
        let registry = memory_registry(
            Some("http://mem"),
            vec![raw_source("small", "default", "text/plain", b"hello")],
            None,
        );
        let out = registry
            .execute(
                "raw_fetch",
                serde_json::json!({"id": "small", "budget": 16}),
            )
            .await
            .unwrap();
        assert_eq!(out["payload"], "hello");
        assert!(out.get("budget_exhausted").is_none());
    }

    #[tokio::test]
    async fn file_tools_roundtrip() {
        let dir = std::env::temp_dir().join(format!("cog-tools-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.txt");
        let path = path.to_str().unwrap();

        let registry = ToolRegistry::new().with_sandbox_backend(Arc::new(LocalShellBackend));
        cog_core::ToolRegistry::register(&registry, builtins::read_file());
        cog_core::ToolRegistry::register(&registry, builtins::write_file());

        registry
            .execute(
                "write_file",
                serde_json::json!({"path": path, "content": "hello"}),
            )
            .await
            .unwrap();
        let out = registry
            .execute("read_file", serde_json::json!({"path": path}))
            .await
            .unwrap();
        assert_eq!(out["content"], "hello");
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }

    /// 一次调用读多个文件。
    ///
    /// 迁移前每个文件一次往返：集群实测（2026-11-06，24 小时）规划器 5,765
    /// 次往返里 4,721 次就是逐个 `read_file`，而每次往返都要把之前读到的全部
    /// 正文重发一遍。批量读必须按调用方给的顺序回，否则调用方要自己按 path
    /// 去对，等于把省下的那几轮又花回去找。
    #[tokio::test]
    async fn read_file_reads_several_paths_in_one_call_and_keeps_their_order() {
        let dir = std::env::temp_dir().join(format!("cog-tools-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let b = dir.join("b.txt");
        let a = dir.join("a.txt");
        std::fs::write(&a, "alpha").unwrap();
        std::fs::write(&b, "beta").unwrap();
        let missing = dir.join("missing.txt");
        let (a, b, missing) = (
            a.to_str().unwrap(),
            b.to_str().unwrap(),
            missing.to_str().unwrap(),
        );

        let registry = ToolRegistry::new().with_sandbox_backend(Arc::new(LocalShellBackend));
        cog_core::ToolRegistry::register(&registry, builtins::read_file());

        let out = registry
            .execute("read_file", serde_json::json!({"paths": [b, a, missing]}))
            .await
            .unwrap();
        let files = out["files"].as_array().expect("files array");
        assert_eq!(files.len(), 3);
        assert_eq!(files[0]["path"], b);
        assert_eq!(files[0]["content"], "beta");
        assert_eq!(files[1]["path"], a);
        assert_eq!(files[1]["content"], "alpha");
        assert_eq!(files[2]["path"], missing);
        assert!(
            files[2]["error"].is_string(),
            "one unreadable path must be reported on its own entry, not sink the batch: {out}"
        );
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }

    /// 整批共用一页的预算：进上下文的是一条 tool_result，之后每轮重发的也是
    /// 这一条。每份文件各给一整页，十几份就是几十万字符挤在一条结果里，运行
    /// 时只好按预算把它截断——截的是 JSON 字符串的中间。预算花完后还没读的
    /// 文件不硬塞，在自己那一项里说清没读，调用方单独再要一次。
    #[tokio::test]
    async fn a_batch_spends_only_one_page_of_the_budget() {
        let dir = std::env::temp_dir().join(format!("cog-tools-batch-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let registry = ToolRegistry::new()
            .with_context_window_size(Some(TEST_WINDOW_TOKENS))
            .with_sandbox_backend(Arc::new(LocalShellBackend));
        cog_core::ToolRegistry::register(&registry, builtins::read_file());
        cog_core::ToolRegistry::register(&registry, builtins::write_file());
        let page_chars = registry.page_chars();
        // 每份按「一页的三分之二」造：两份就把预算吃光，第三份进不来。份量从
        // 预算算，不写死一个字符数——预算随窗口走，写死的那个数迟早不再是「远
        // 超一页」，于是这条用例会在某次窗口调整后变成一条什么也没测的绿。
        let per_file = page_chars;
        let line = 200;
        let body: String = (0..(per_file / line).max(1))
            .map(|i| format!("{} {i}\n", "y".repeat(line - 8)))
            .collect();
        let paths: Vec<String> = (0..3)
            .map(|i| {
                let path = dir.join(format!("f{i}.txt"));
                std::fs::write(&path, &body).unwrap();
                path.to_str().unwrap().to_string()
            })
            .collect();

        let out = registry
            .execute("read_file", serde_json::json!({ "paths": paths }))
            .await
            .unwrap();
        let files = out["files"].as_array().expect("files array");
        assert_eq!(files.len(), 3, "每一份都要有一项: {out}");
        assert!(files[0]["content"].is_string(), "第一份必须读出来: {out}");
        let used: usize = files
            .iter()
            .filter_map(|file| file["content"].as_str())
            .map(|content| content.chars().count())
            .sum();
        assert!(
            used <= page_chars + 256,
            "整批正文 {used} 字符超过了一页 {page_chars}：多出来的部分会被运行时截在 JSON 中间"
        );
        assert!(
            files[2]["error"]
                .as_str()
                .is_some_and(|error| error.contains("not read")),
            "预算花完后剩下的文件必须说清没读，不能悄悄给半页: {out}"
        );

        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }

    /// `path` 与 `paths` 同时给是没说清要读什么：猜一个能省一轮往返，但猜错
    /// 那一轮要付整份上下文的重发钱。这里没有条数上限——条数不花上下文，花
    /// 上下文的是正文，而正文由整批共用的那一页预算管。
    #[tokio::test]
    async fn read_file_refuses_an_ambiguous_batch() {
        let registry = ToolRegistry::new().with_sandbox_backend(Arc::new(LocalShellBackend));
        cog_core::ToolRegistry::register(&registry, builtins::read_file());

        let both = registry
            .execute(
                "read_file",
                serde_json::json!({"path": "a.txt", "paths": ["b.txt"]}),
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(both.contains("not both"), "unexpected message: {both}");
    }

    /// 工具面发给模型的字节数。这是模型每一回合都要付的固定成本，所以它只降不升：
    /// 删掉一段散文，这个数跟着降，把它写进预算；要往上抬，得先说清新增的这段
    /// 凭什么非有不可——而那句话在这里比在评审里更难糊弄过去。
    #[test]
    fn the_tool_payload_only_grows_when_someone_says_why() {
        let registry = ToolRegistry::new();
        builtins::register_builtins(
            &registry,
            builtins::BuiltinInputs {
                http_client: None,
                metrics: None,
                memory_api_base: None,
                external_archive_threshold_chars: 4096,
                message_backend: None,
                agent_registry: None,
                web_search_base: None,
                web_search_fallback_base: None,
                web_fetch_base: None,
                sandbox_backend: None,
                message_events: None,
                intent_events: None,
                object_backend: None,
                body_store: None,
                page_budget: None,
            },
        );
        let measured = tool_payload_bytes(&registry.list());
        // cap: derived — 由树上的工具面现算（2026-11-17 实测 13647）；删除时跟着降，
        // keep: 删掉这个界：由树上的工具面现算（2026-11-17 实测 13647）；删除时跟着降，
        // 往上抬要在提交信息里说明新增的是哪一段、凭什么非有不可。13767 → 13729
        // 是删掉了搜索、抓取、raw_fetch、await_task 在本地的默认值和上限（四句话里
        // 各有一个数）；13729 → 13716 是批量读的条数上限随 `maxItems` 一起消失；
        // 13716 → 13713 是搜索与 diff 的截断改由「一页」导出，说明里那句
        // 「the cap」换成了它实际是哪个界；13713 → 13647 是工具侧不再截断，
        // 搜索与 diff 说明里那两句「一页装不下就回 truncated」随之一并删掉。
        // 13647 → 14463 是 start_task 的四个格子（terminal/now/gap 与「平台从
        // 这一轮补」那一格）：它们把「一条活要做到什么、现在差什么」变成模型
        // 必须读到的形状，没有这四句模型仍会只交一句话，五格就无从落账。
        // 14463 → 14675 是 read_design_doc 的 offset/limit 与分页说明：整份设计文档
        // 塞进一条 tool_result 会撞上下文上限，按行读是唯一的读法。
        // 14675 → 14677 是 task filing 的工具面把提交身份定名为 `event_id`
        // （属性名与说明各长一字节）：一个身份只有 `event_id` 这个拼法。
        const BUDGET: usize = 14_677;
        assert!(
            measured <= BUDGET,
            "the model now pays {measured} bytes per turn for tool signatures; the budget \
             was {BUDGET}. Either delete what grew or raise BUDGET with the reason"
        );
        eprintln!(
            "tool payload: {measured} bytes in {} tools",
            registry.list().len()
        );
    }

    /// 这个数确实来自树，不是写死的：换一份工具，读数跟着变。
    #[test]
    fn the_payload_reading_follows_what_the_tools_actually_carry() {
        fn tool(name: &str, description: &str) -> Tool {
            Tool {
                name: name.into(),
                description: description.into(),
                parameters: serde_json::json!({ "type": "object" }),
                implementation: ToolImplementation::Native(Arc::new(|_| {
                    Box::pin(async { Ok(serde_json::json!({})) })
                })),
            }
        }
        let short = tool_payload_bytes(&[tool("a", "reads a file")]);
        let long = tool_payload_bytes(&[tool("a", "reads a file, and says what it left out")]);
        assert!(long > short, "the reading ignored the description text");
        let two = tool_payload_bytes(&[tool("a", "reads a file"), tool("b", "writes a file")]);
        assert!(two > short, "the reading ignored a second tool");
    }

    /// 判据审那张表只留读的工具：写、派活、发消息都不在。留下任何一只写工具，
    /// 「另一次调用只判终态」这句话就不成立——那一次的手也能落下东西。
    #[test]
    fn the_judge_registry_carries_readers_and_no_hands() {
        fn tool(name: &str) -> Tool {
            Tool {
                name: name.into(),
                description: String::new(),
                parameters: serde_json::json!({ "type": "object" }),
                implementation: ToolImplementation::Native(Arc::new(|_| {
                    Box::pin(async { Ok(serde_json::json!({})) })
                })),
            }
        }
        let registry = ToolRegistry::new();
        for name in [
            "read_file",
            "grep",
            "write_file",
            "edit_file",
            "start_task",
            "send_to_agent",
            "run_command",
        ] {
            cog_core::ToolRegistry::register(&registry, tool(name));
        }
        let read = registry.read_only();
        assert_eq!(
            read.names(),
            vec!["grep".to_string(), "read_file".to_string()],
            "判据审的表里混进了不是读的工具：{:?}",
            read.names()
        );
        assert!(read.get("write_file").is_none());
        assert!(read.get("start_task").is_none());
    }

    /// 名字、描述、参数 schema 的字节和——就是模型看到的那份东西。
    fn tool_payload_bytes(tools: &[Tool]) -> usize {
        tools
            .iter()
            .map(|tool| {
                tool.name.len() + tool.description.len() + tool.parameters.to_string().len()
            })
            .sum()
    }

    /// 带行范围读时只回那一段，但必须同时说清文件有多长、后面还有没有：
    /// 只回切片，读到的人会以为文件到那里就结束了；不回这一段，整份正文就
    /// 要进上下文，并且之后每一轮都跟着重发。
    #[tokio::test]
    async fn read_file_returns_the_requested_line_window_and_says_what_it_left() {
        let dir = std::env::temp_dir().join(format!("cog-tools-window-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("lines.txt");
        let path = path.to_str().unwrap();
        let body: String = (1..=10).map(|i| format!("line {i}\n")).collect();

        let registry = ToolRegistry::new().with_sandbox_backend(Arc::new(LocalShellBackend));
        cog_core::ToolRegistry::register(&registry, builtins::read_file());
        cog_core::ToolRegistry::register(&registry, builtins::write_file());
        registry
            .execute(
                "write_file",
                serde_json::json!({"path": path, "content": body}),
            )
            .await
            .unwrap();

        let part = registry
            .execute(
                "read_file",
                serde_json::json!({"path": path, "offset": 3, "limit": 4}),
            )
            .await
            .unwrap();
        assert_eq!(part["content"], "line 3\nline 4\nline 5\nline 6");
        assert_eq!(part["total_lines"], 10);
        assert_eq!(part["has_more"], true);

        let tail = registry
            .execute("read_file", serde_json::json!({"path": path, "offset": 9}))
            .await
            .unwrap();
        assert_eq!(tail["content"], "line 9\nline 10");
        assert_eq!(tail["has_more"], false);

        let whole = registry
            .execute("read_file", serde_json::json!({"path": path}))
            .await
            .unwrap();
        assert_eq!(whole["content"], body.as_str());
        assert!(
            whole.get("total_lines").is_none(),
            "不带范围的老调用形状不变"
        );

        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }

    /// 页大小要么背后有一条读数，要么就不是一个数——两种状态分得开。
    ///
    /// 不设界的页与「窗口很大」的页在结果上长得一样（整份文件都回来了），
    /// 所以「这个数是量不出来」必须在决定的地方就是单独一个事实，不能等读的人
    /// 从 `usize::MAX` 里倒推。
    #[test]
    fn a_page_nobody_measured_is_not_a_page_of_max_chars() {
        assert_eq!(
            page_budget(None),
            (usize::MAX, false),
            "这一段对话用的型号没有任何一条读数：不设界，并且这个数没有读数"
        );
        let (chars, measured) = page_budget(Some(32_000));
        assert!(
            measured && chars < usize::MAX,
            "运行时交下来一个窗口：页大小由它导出，这是量出来的"
        );
    }

    /// 池子里别的型号报了窗口，这一段对话的页大小不跟着变。
    ///
    /// 以前这里是「取池里最小的一只」：一次调用可能落到任何一家，于是拿最小的
    /// 那个当界。可是页大小是给**这一段对话**用的，它的型号由运行时按回报的
    /// 型号查出来交下来；用别的型号的窗口顶，就是给没量过的那只拍一个数。
    #[test]
    fn another_models_window_does_not_size_this_page() {
        // 表是进程级的：写进去的那一行要在断言之后还回去，别的用例不该继承。
        let before = cog_core::model_windows::all();
        cog_core::model_windows::replace([("some-other-model".to_string(), 8_000)]);
        let registry = ToolRegistry::new().with_context_window_size(None);
        let page = registry.page_chars();
        cog_core::model_windows::replace(before);
        assert_eq!(
            page,
            usize::MAX,
            "池里别的型号说了 8k，不等于这一段的型号说了 8k"
        );
    }

    /// 不带范围地读一份长文件，拿到的是一页，不是整份。
    ///
    /// 这份正文要在之后每一轮重发：一轮读出几千行，会把这一整段对话的输入
    /// 全部推高，而上游前缀缓存只认「与上一轮相同的字节」——新追加的那一坨
    /// 越大，命中率越低。所以默认给一页，并让读的人从 `next_offset` 接着读；
    /// 文件本来就短时行为不变，老调用方看到的一直是 `content`。
    #[tokio::test]
    async fn a_long_file_comes_back_one_page_at_a_time() {
        let dir = std::env::temp_dir().join(format!("cog-tools-page-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("long.txt");
        let path = path.to_str().unwrap();
        let registry = ToolRegistry::new()
            .with_context_window_size(Some(TEST_WINDOW_TOKENS))
            .with_sandbox_backend(Arc::new(LocalShellBackend));
        // 一页多大由这张表服务的窗口导出，测试不另抄一个数。
        let page_chars = registry.page_chars();
        let body: String = (1..=8000).map(|i| format!("line {i}\n")).collect();
        assert!(
            body.chars().count() > page_chars,
            "这份文件必须比一页长，否则读不出分页：{} 字符对一页 {page_chars}",
            body.chars().count()
        );
        cog_core::ToolRegistry::register(&registry, builtins::read_file());
        cog_core::ToolRegistry::register(&registry, builtins::write_file());
        registry
            .execute(
                "write_file",
                serde_json::json!({"path": path, "content": body}),
            )
            .await
            .unwrap();

        let first = registry
            .execute("read_file", serde_json::json!({"path": path}))
            .await
            .unwrap();
        assert_eq!(first["total_lines"], 8000);
        assert_eq!(first["start_line"], 1);
        assert_eq!(first["has_more"], true);
        assert!(
            first["content"].as_str().unwrap().chars().count() <= page_chars,
            "一页超过了窗口导出的预算 {page_chars}: {first}"
        );
        assert!(
            first["content"]
                .as_str()
                .unwrap()
                .starts_with("line 1\nline 2\n"),
            "一页从文件头开始"
        );

        let next = first["next_offset"].as_u64().unwrap();
        let second = registry
            .execute(
                "read_file",
                serde_json::json!({"path": path, "offset": next}),
            )
            .await
            .unwrap();
        assert_eq!(second["start_line"], next);
        assert!(
            second["content"]
                .as_str()
                .unwrap()
                .starts_with(&format!("line {next}")),
            "续读必须从上一页的下一行开始，不重不漏"
        );

        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }

    /// 一页多大只有窗口一个来源：换窗口，页跟着变。
    ///
    /// 同一份文件，宽窗口一次读完，窄窗口要分页。页大小若还是工具里写死的
    /// 一个数，这条会在窄窗口那一半红——而树里那两份答案正是这么来的。
    #[tokio::test]
    async fn the_page_size_follows_the_window_the_registry_serves() {
        let dir = std::env::temp_dir().join(format!("cog-tools-derive-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("medium.txt");
        let path = path.to_str().unwrap();
        let body: String = (1..=100).map(|i| format!("line {i}\n")).collect();

        for (window, paged) in [(32_000usize, false), (50, true)] {
            let registry = ToolRegistry::new()
                .with_context_window_size(Some(window))
                .with_sandbox_backend(Arc::new(LocalShellBackend));
            cog_core::ToolRegistry::register(&registry, builtins::read_file());
            cog_core::ToolRegistry::register(&registry, builtins::write_file());
            registry
                .execute(
                    "write_file",
                    serde_json::json!({ "path": path, "content": body }),
                )
                .await
                .unwrap();

            let got = registry
                .execute("read_file", serde_json::json!({ "path": path }))
                .await
                .unwrap();
            if paged {
                assert_eq!(
                    got["has_more"],
                    true,
                    "窗口 {window} token 只要 {} 字符一页，这份文件必须分页: {got}",
                    registry.page_chars()
                );
                assert!(
                    got["content"].as_str().unwrap().chars().count() <= registry.page_chars(),
                    "一页超过了窗口 {window} 导出的预算: {got}"
                );
            } else {
                assert_eq!(got["content"], body.as_str(), "宽窗口里这份文件一页装得下");
                assert!(got.get("total_lines").is_none(), "装得下就不该切: {got}");
            }
        }

        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }

    /// 一页的界是字符，不是行数：超长行照样要分页。
    ///
    /// 一页是给上下文的一笔预算，只按字符算。压缩过的 JSON、一行几十万字符
    /// 的日志，行数再少也能有几兆——那样一页和整份读没有区别，翻页也就白加了。
    #[tokio::test]
    async fn a_page_stops_on_characters_even_when_the_line_count_is_small() {
        let dir = std::env::temp_dir().join(format!("cog-tools-chars-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wide.txt");
        let path = path.to_str().unwrap();
        // 8 行、每行 10000 字符：行数很少，字符数是 80000。
        let body: String = (1..=8)
            .map(|i| format!("{}{i}\n", "x".repeat(9999)))
            .collect();

        let registry = ToolRegistry::new()
            .with_context_window_size(Some(TEST_WINDOW_TOKENS))
            .with_sandbox_backend(Arc::new(LocalShellBackend));
        cog_core::ToolRegistry::register(&registry, builtins::read_file());
        cog_core::ToolRegistry::register(&registry, builtins::write_file());
        registry
            .execute(
                "write_file",
                serde_json::json!({"path": path, "content": body}),
            )
            .await
            .unwrap();

        let first = registry
            .execute("read_file", serde_json::json!({"path": path}))
            .await
            .unwrap();
        assert_eq!(first["total_lines"], 8);
        assert_eq!(first["has_more"], true);
        // 一页能装几行由预算算出来，不写死：预算随窗口走，而这条用例问的是
        // 「按字符停」这件事本身，不是某个特定窗口下的页大小。
        let page_chars = registry.page_chars();
        let page = first["content"].as_str().unwrap();
        let lines = page.lines().count();
        assert!(
            page.chars().count() <= page_chars,
            "一页 {} 字符超过了预算 {page_chars}",
            page.chars().count()
        );
        assert!(
            lines * 10_000 > page_chars - 10_000,
            "这一页应当装到「再加一行就超」为止：{lines} 行、预算 {page_chars}"
        );
        assert_eq!(first["next_offset"], lines + 1);

        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }

    /// 被字符界截断的一页不能读成「文件到这儿就完了」。
    ///
    /// 一条读接上 `head` 之后再从里面数行，数出来的是这一页，不是文件：截断处
    /// 之后的那些，与「本来就不存在」在盘面上同形。所以被字符界停下的那一页
    /// 必须自己说清它停在哪——`total_lines` 是整份文件的行数，`has_more` 与
    /// `next_offset` 让读的人走到最后一行，而不许把余下的部分当成不存在就此收
    /// 尾。这里顺着 `next_offset` 一直翻到 `has_more: false`，把每一页的正文按
    /// 序接起来，要求它一字不差地还原整份文件：少一行、重一行、或者把某一页
    /// 的余下部分截掉，都会在这里对不上。
    ///
    /// principle: feedback_a_read_cut_with_head_reads_as_if_the_rest_were_absent
    #[tokio::test]
    async fn read_file_pages_cut_by_the_character_bound_walk_to_the_end() {
        let dir = std::env::temp_dir().join(format!("cog-tools-cut-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wide.txt");
        let path = path.to_str().unwrap();
        let registry = ToolRegistry::new()
            .with_context_window_size(Some(TEST_WINDOW_TOKENS))
            .with_sandbox_backend(Arc::new(LocalShellBackend));
        let page_chars = registry.page_chars();
        // 六行，每行都比一页的字符预算还长：一页装不下一行，翻页只能靠「至少给
        // 一行」这条兜底往前走——走不动是死循环，走快了是漏行。
        const LINES: usize = 6;
        let body: String = (1..=LINES)
            .map(|i| format!("line {i} {} {i}\n", "x".repeat(page_chars + 1024)))
            .collect();
        let expected: Vec<String> = body.lines().map(str::to_string).collect();
        assert_eq!(expected.len(), LINES);

        cog_core::ToolRegistry::register(&registry, builtins::read_file());
        cog_core::ToolRegistry::register(&registry, builtins::write_file());
        registry
            .execute(
                "write_file",
                serde_json::json!({ "path": path, "content": body }),
            )
            .await
            .unwrap();

        let mut offset: Option<u64> = None;
        let mut collected: Vec<String> = Vec::new();
        let mut pages = 0usize;
        loop {
            let arguments = match offset {
                Some(from) => serde_json::json!({ "path": path, "offset": from }),
                None => serde_json::json!({ "path": path }),
            };
            let page = registry.execute("read_file", arguments).await.unwrap();
            pages += 1;
            assert!(
                pages <= LINES,
                "翻了 {pages} 页还没读到末尾，offset 停在 {offset:?}：这一页没有往前走"
            );
            assert_eq!(
                page["total_lines"], LINES as u64,
                "第 {pages} 页只说自己这一页有多长，读的人会把截断处当成文件末尾: {page}"
            );
            let content = page["content"].as_str().expect("content 是一段字符串");
            assert!(
                !content.is_empty(),
                "第 {pages} 页是空的：翻页停在了文件中间"
            );
            collected.extend(content.lines().map(str::to_string));
            assert_eq!(
                page["has_more"].as_bool(),
                Some(page["next_offset"].is_u64()),
                "has_more 与 next_offset 必须说的是同一件事: {page}"
            );
            match page["next_offset"].as_u64() {
                Some(next) => {
                    assert_eq!(
                        next as usize,
                        collected.len() + 1,
                        "next_offset 不是上一页之后的第一行: {page}"
                    );
                    offset = Some(next);
                }
                None => break,
            }
        }
        assert!(pages > 1, "六行超长行必须分页读，一页读完说明字符界没生效");
        assert_eq!(
            collected, expected,
            "把所有页接起来必须还原整份文件：少一行、重一行，或者把一页的余下部分当成不存在，都会对不上"
        );

        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }

    /// The tool list a request carries must come out in name order, whatever
    /// order the definitions were registered in.
    ///
    /// The definitions live in a HashMap, so the order it yields is arbitrary and
    /// changes with the process. This list is serialized into every LLM request:
    /// a reshuffle re-sends a block that did not change and costs the upstream
    /// prefix cache for everything after it. A small set of names can hash into
    /// alphabetical order by luck, which would make this test pass without the
    /// ordering; enough names makes that coincidence negligible.
    #[test]
    fn the_tool_list_is_in_name_order_whatever_the_registration_order() {
        const COUNT: usize = 32;
        let names = |i: usize| format!("tool_{i:02}");
        let tool = |i: usize| {
            let mut tool = builtins::read_file();
            tool.name = names(i);
            tool.description = format!("synthetic tool {i}");
            tool
        };

        let registry = ToolRegistry::new();
        // Registered in a scrambled order, so the result cannot be right by
        // matching the insertion order either.
        for step in 0..COUNT {
            cog_core::ToolRegistry::register(&registry, tool((step * 7) % COUNT));
        }

        let listed: Vec<String> = registry.list().iter().map(|t| t.name.clone()).collect();
        let expected: Vec<String> = (0..COUNT).map(names).collect();
        assert_eq!(
            listed, expected,
            "the serialized tool definitions must be in name order"
        );
    }

    /// In-process backend for tests: mirrors the production executor for all
    /// environment payloads (commands via `sh -c`, file IO via tokio::fs).
    struct LocalShellBackend;

    #[async_trait::async_trait]
    impl SandboxBackend for LocalShellBackend {
        async fn execute(&self, req: &SandboxRequest) -> SFResult<cog_core::SandboxResult> {
            let result = match &req.payload {
                SandboxPayload::Command { command } => {
                    let output = tokio::process::Command::new("sh")
                        .arg("-c")
                        .arg(command)
                        .output()
                        .await
                        .map_err(|e| cog_core::SFError::IO(e.to_string()))?;
                    cog_core::SandboxResult {
                        stdout: String::from_utf8_lossy(&output.stdout).into(),
                        stderr: String::from_utf8_lossy(&output.stderr).into(),
                        exit_code: output.status.code().unwrap_or(-1),
                        output: None,
                        duration_ms: 0,
                        resource_usage: Default::default(),
                        workdir: None,
                    }
                }
                SandboxPayload::ReadFile { path } => match tokio::fs::read_to_string(path).await {
                    Ok(content) => cog_core::SandboxResult {
                        stdout: content,
                        exit_code: 0,
                        ..Default::default()
                    },
                    Err(e) => cog_core::SandboxResult {
                        stderr: e.to_string(),
                        exit_code: 1,
                        ..Default::default()
                    },
                },
                SandboxPayload::WriteFile { path, content } => {
                    match tokio::fs::write(path, content).await {
                        Ok(()) => cog_core::SandboxResult {
                            exit_code: 0,
                            ..Default::default()
                        },
                        Err(e) => cog_core::SandboxResult {
                            stderr: e.to_string(),
                            exit_code: 1,
                            ..Default::default()
                        },
                    }
                }
                // Editing happens where the file is; this double has no story
                // for it, and says so rather than answering as if it worked.
                // The replacement itself is covered by `cog_extension::edit`.
                SandboxPayload::EditFile { .. } => {
                    return Err(cog_core::SFError::Agent(
                        "LocalShellBackend does not edit files".into(),
                    ));
                }
                SandboxPayload::Wasm { .. } => {
                    return Err(cog_core::SFError::Agent("unsupported payload".into()));
                }
                // 检查点是「那棵工作树」的属性：它由持有文件的那一侧（执行器）
                // 拍下来，这个进程内的双人替身没有树可拍，说出来而不是答成功。
                SandboxPayload::CaptureCheckpoint { .. }
                | SandboxPayload::PlanCheckpoint { .. }
                | SandboxPayload::RestoreCheckpoint { .. } => {
                    return Err(cog_core::SFError::Agent(
                        "LocalShellBackend has no worktree to check point".into(),
                    ));
                }
            };
            Ok(result)
        }

        async fn precompile(&self, _bytes: &[u8]) -> SFResult<String> {
            Err(cog_core::SFError::Agent("unsupported".into()))
        }
    }

    /// 复制一张工具表，搬过去的是能跑的工具，不只是名单。
    ///
    /// 判据是「调用真的执行了」：`fork()` 之后 `run_command` 回的是命令的读数，
    /// 不是 `SandboxBackend not configured`。只比名单不会红——那份名单本来就
    /// 一样，差别全在跑不跑得动。界面上的员工曾经就是拿着这样一张名单：它看得见
    /// shell，一调就被告知这个进程没有沙箱。
    #[tokio::test]
    async fn a_forked_registry_carries_the_ability_to_run_its_tools() {
        let shared = ToolRegistry::new().with_sandbox_backend(Arc::new(LocalShellBackend));
        cog_core::ToolRegistry::register(&shared, builtins::run_command());

        let mine = shared.fork();
        assert_eq!(mine.names(), shared.names(), "复制表时工具本身要跟着过去");
        let out = mine
            .execute("run_command", serde_json::json!({"command": "echo forked"}))
            .await
            .expect("复制出来的表要跑得动它自己报出来的工具");
        assert_eq!(out["code"], 0);
        assert_eq!(out["stdout"].as_str().unwrap().trim(), "forked");

        // 另一张表：装进去的工具只属于这一张。
        cog_core::ToolRegistry::register(&mine, builtins::read_file());
        assert!(
            !shared.names().iter().any(|name| name == "read_file"),
            "装在这张表上的工具漏进了共用的那张：一条运行的工具会变成每个 agent 的工具"
        );
    }

    /// 执行器报的目录要落到模型的回复里，而不是只落在事件流里。
    ///
    /// 车道名是调用方拼的，目录只有执行器知道：它按名字把树解出来，语言里
    /// 没有第二条路能让模型拿到那个绝对路径。所以回复里带一格 `workdir`；
    /// 落在任何树之外的调用（本机执行、无名无任务）反过来不许凭空报出一条
    /// 路径——那会让模型以为自己在某棵树里。
    #[tokio::test]
    async fn a_command_reply_names_the_checkout_it_ran_in() {
        let (backend, tx) = OpenStream::pair();
        let registry = ToolRegistry::new().with_sandbox_backend(backend as Arc<dyn SandboxBackend>);
        cog_core::ToolRegistry::register(&registry, builtins::run_command());

        tx.send(CommandEvent::Workdir {
            path: "/srv/workspaces/employee-kai-a9ab11fc".into(),
            origin: cog_core::WorktreeOrigin::Created,
        })
        .unwrap();
        tx.send(CommandEvent::Stdout {
            data: "/srv/workspaces/employee-kai-a9ab11fc\n".into(),
        })
        .unwrap();
        tx.send(CommandEvent::Exit { code: 0 }).unwrap();
        drop(tx);

        let out = registry
            .execute("run_command", serde_json::json!({"command": "pwd"}))
            .await
            .unwrap();
        assert_eq!(
            out["workdir"], "/srv/workspaces/employee-kai-a9ab11fc",
            "执行器报出的目录没有回给模型：它只能再跑一条 pwd 去问一个回复里本就有的答案"
        );

        let (backend, tx) = OpenStream::pair();
        let bare = ToolRegistry::new().with_sandbox_backend(backend as Arc<dyn SandboxBackend>);
        cog_core::ToolRegistry::register(&bare, builtins::run_command());
        tx.send(CommandEvent::Stdout {
            data: "hi\n".into(),
        })
        .unwrap();
        tx.send(CommandEvent::Exit { code: 0 }).unwrap();
        drop(tx);
        let out = bare
            .execute("run_command", serde_json::json!({"command": "echo hi"}))
            .await
            .unwrap();
        assert!(
            out.get("workdir").is_none(),
            "没有车道的调用凭空报了一个工作目录：{out}"
        );
    }

    #[tokio::test]
    async fn run_command_supports_full_shell_syntax() {
        let registry = ToolRegistry::new().with_sandbox_backend(Arc::new(LocalShellBackend));
        cog_core::ToolRegistry::register(&registry, builtins::run_command());
        let out = registry
            .execute(
                "run_command",
                serde_json::json!({"command": "echo hello world | tr 'a-z' 'A-Z'"}),
            )
            .await
            .unwrap();
        assert_eq!(out["code"], 0);
        assert_eq!(out["stdout"].as_str().unwrap().trim(), "HELLO WORLD");

        let dir = std::env::temp_dir().join(format!("cog-tool-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("task.py");
        std::fs::write(&script, "print(sum(range(10)))").unwrap();
        let out = registry
            .execute(
                "run_command",
                serde_json::json!({"command": format!("python3 {}", script.display())}),
            )
            .await
            .unwrap();
        assert_eq!(out["stdout"].as_str().unwrap().trim(), "45");
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));

        assert!(registry
            .execute("run_command", serde_json::json!({"command": "   "}))
            .await
            .is_err());
    }

    #[tokio::test]
    async fn run_command_requires_sandbox_backend() {
        let registry = ToolRegistry::new();
        cog_core::ToolRegistry::register(&registry, builtins::run_command());
        let err = registry
            .execute("run_command", serde_json::json!({"command": "echo hi"}))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("SandboxBackend not configured"));
    }

    /// Records the identity and budget stamped on every request so tests can
    /// assert what the sandbox plane actually sees.
    #[derive(Default)]
    struct RecordingBackend {
        seen: tokio::sync::Mutex<Vec<(String, String)>>,
    }

    #[async_trait::async_trait]
    impl SandboxBackend for RecordingBackend {
        async fn execute(&self, req: &SandboxRequest) -> SFResult<cog_core::SandboxResult> {
            self.seen
                .lock()
                .await
                .push((req.task_id.clone(), req.agent_id.clone()));
            Ok(cog_core::SandboxResult {
                exit_code: 0,
                ..Default::default()
            })
        }

        async fn precompile(&self, _bytes: &[u8]) -> SFResult<String> {
            Err(cog_core::SFError::Agent("unsupported".into()))
        }
    }

    struct StubPluginRegistry;

    #[async_trait::async_trait]
    impl cog_core::PluginRegistry for StubPluginRegistry {
        async fn discover(&self, _source: &str) -> SFResult<Vec<cog_core::PluginManifest>> {
            Ok(vec![])
        }
        async fn fetch(&self, _manifest: &cog_core::PluginManifest) -> SFResult<Vec<u8>> {
            Ok(vec![])
        }
        async fn fetch_by_id(&self, _plugin_id: &str) -> SFResult<Vec<u8>> {
            Ok(vec![])
        }
    }

    fn scope(task_id: &str, agent_id: &str) -> ToolScope {
        ToolScope {
            task_id: task_id.into(),
            agent_id: agent_id.into(),
        }
    }

    #[tokio::test]
    async fn scoped_shell_carries_real_task_identity() {
        let backend = Arc::new(RecordingBackend::default());
        let registry =
            ToolRegistry::new().with_sandbox_backend(backend.clone() as Arc<dyn SandboxBackend>);
        cog_core::ToolRegistry::register(&registry, builtins::run_command());

        registry
            .execute_scoped(
                "run_command",
                serde_json::json!({"command": "echo hi"}),
                Some(&scope("dag-task-7", "worker-3")),
            )
            .await
            .unwrap();

        let seen = backend.seen.lock().await.clone();
        assert_eq!(seen, vec![("dag-task-7".into(), "worker-3".into())]);
    }

    /// 一件活没有「调用方声明它能跑多久」这一格了：判据是它还在不在动。
    ///
    /// 这条盯的是**入口**——工具表里那个 `timeout_seconds` 参数已删，模型照着
    /// 旧习惯写进来时，沙箱收到的仍然只是命令本身，不会有第二个人按秒数决定
    /// 它什么时候作废。
    #[tokio::test]
    async fn a_command_carries_no_declared_wall() {
        let backend = Arc::new(RecordingBackend::default());
        let registry =
            ToolRegistry::new().with_sandbox_backend(backend.clone() as Arc<dyn SandboxBackend>);
        cog_core::ToolRegistry::register(&registry, builtins::run_command());

        let schema = serde_json::to_string(&builtins::run_command().parameters).unwrap();
        assert!(
            !schema.contains("timeout_seconds"),
            "工具表里不该再有一格按秒数的墙：{schema}"
        );

        registry
            .execute(
                "run_command",
                serde_json::json!({"command": "echo hi", "timeout_seconds": 45}),
            )
            .await
            .unwrap();
        let seen = backend.seen.lock().await;
        assert_eq!(seen.len(), 1);
        assert_eq!(
            seen[0].1, "unscoped-tool-run_command",
            "这次调用仍然是一次普通的命令请求：多写进来的秒数没有变成第二个判它死活的人"
        );
    }

    /// Records the payload an edit hands the executor and answers with what the
    /// test scripted. What the agent side has to get right is the shape it
    /// sends and how it carries the answer back; the replacement itself runs
    /// next to the file and is covered by `cog_extension::edit`.
    #[derive(Default)]
    struct EditBackend {
        seen: tokio::sync::Mutex<Vec<SandboxPayload>>,
        /// exit code, stdout, stderr.
        reply: std::sync::Mutex<(i32, String, String)>,
    }

    #[async_trait::async_trait]
    impl SandboxBackend for EditBackend {
        async fn execute(&self, req: &SandboxRequest) -> SFResult<cog_core::SandboxResult> {
            self.seen.lock().await.push(req.payload.clone());
            let (exit_code, stdout, stderr) = self.reply.lock().unwrap().clone();
            Ok(cog_core::SandboxResult {
                stdout,
                stderr,
                exit_code,
                ..Default::default()
            })
        }

        async fn precompile(&self, _bytes: &[u8]) -> SFResult<String> {
            Err(cog_core::SFError::Agent("unsupported".into()))
        }
    }

    fn edit_registry(backend: Arc<EditBackend>) -> ToolRegistry {
        let registry = ToolRegistry::new().with_sandbox_backend(backend as Arc<dyn SandboxBackend>);
        cog_core::ToolRegistry::register(&registry, builtins::edit_file());
        registry
    }

    /// 一次编辑只送两段文本：要换掉的、换成的。整份文件不在这条路上走。
    #[tokio::test]
    async fn an_edit_names_the_text_to_replace_and_where_it_is() {
        let backend = Arc::new(EditBackend::default());
        *backend.reply.lock().unwrap() = (
            0,
            "edited src/lib.rs: 1 replacement at line 12".into(),
            String::new(),
        );
        let registry = edit_registry(backend.clone());

        let out = registry
            .execute(
                "edit_file",
                serde_json::json!({
                    "path": "src/lib.rs",
                    "old_string": "let a = 1;",
                    "new_string": "let a = 2;",
                }),
            )
            .await
            .unwrap();

        assert_eq!(out["success"], true);
        assert_eq!(out["report"], "edited src/lib.rs: 1 replacement at line 12");
        let seen = backend.seen.lock().await;
        assert_eq!(seen.len(), 1);
        match &seen[0] {
            SandboxPayload::EditFile {
                path,
                old_string,
                new_string,
                replace_all,
            } => {
                assert_eq!(path, "src/lib.rs");
                assert_eq!(old_string, "let a = 1;");
                assert_eq!(new_string, "let a = 2;");
                assert!(!*replace_all, "没写 replace_all 就是只改一处");
            }
            other => panic!("edit_file 应当发 EditFile 载荷，实际是 {other:?}"),
        }
    }

    #[tokio::test]
    async fn an_edit_can_ask_to_change_every_site() {
        let backend = Arc::new(EditBackend::default());
        let registry = edit_registry(backend.clone());

        registry
            .execute(
                "edit_file",
                serde_json::json!({
                    "path": "f.rs",
                    "old_string": "x = 1;",
                    "new_string": "x = 2;",
                    "replace_all": true,
                }),
            )
            .await
            .unwrap();

        let seen = backend.seen.lock().await;
        match &seen[0] {
            SandboxPayload::EditFile { replace_all, .. } => assert!(*replace_all),
            other => panic!("应当发 EditFile 载荷，实际是 {other:?}"),
        }
    }

    /// 执行器为什么拒绝，原话要原样到调用方手上：它要拿这句话里的行号决定补多少下文。
    #[tokio::test]
    async fn an_edit_the_executor_refuses_reaches_the_caller_with_its_reason() {
        let backend = Arc::new(EditBackend::default());
        *backend.reply.lock().unwrap() = (
            1,
            String::new(),
            "`old_string` appears 2 times in f.rs (at lines 2, 4)".into(),
        );
        let registry = edit_registry(backend.clone());

        let err = registry
            .execute(
                "edit_file",
                serde_json::json!({
                    "path": "f.rs",
                    "old_string": "x = 1;",
                    "new_string": "x = 2;",
                }),
            )
            .await
            .expect_err("执行器返回非零退出码时工具应当是失败，不是空成功");
        let text = err.to_string();
        assert!(text.contains("appears 2 times"), "{text}");
        assert!(text.contains("at lines 2, 4"), "{text}");
    }

    /// 缺了要换的那段文本，在交给执行器之前就该拒绝：跑一趟只知道文件没变，
    /// 而调用方会以为是锚点没对上。
    #[tokio::test]
    async fn an_edit_without_the_text_to_replace_is_refused_before_the_executor_sees_it() {
        let backend = Arc::new(EditBackend::default());
        let registry = edit_registry(backend.clone());

        let err = registry
            .execute(
                "edit_file",
                serde_json::json!({ "path": "f.rs", "new_string": "y" }),
            )
            .await
            .expect_err("缺 old_string 应当拒绝");
        assert!(err.to_string().contains("old_string"), "{err}");
        assert!(
            backend.seen.lock().await.is_empty(),
            "被拒绝的调用不该已经交给执行器"
        );
    }

    /// A backend whose stream stays open until the test closes it.
    ///
    /// The point of the background path is what the caller gets while the
    /// command is still running, and a stream that ends immediately cannot
    /// show that: the answer and the end arrive together in either case.
    struct OpenStream {
        seen: tokio::sync::Mutex<Vec<SandboxPayload>>,
        rx: tokio::sync::Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<CommandEvent>>>,
    }

    impl OpenStream {
        fn pair() -> (Arc<Self>, tokio::sync::mpsc::UnboundedSender<CommandEvent>) {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            (
                Arc::new(Self {
                    seen: tokio::sync::Mutex::new(Vec::new()),
                    rx: tokio::sync::Mutex::new(Some(rx)),
                }),
                tx,
            )
        }
    }

    #[async_trait::async_trait]
    impl SandboxBackend for OpenStream {
        async fn execute(&self, _req: &SandboxRequest) -> SFResult<cog_core::SandboxResult> {
            Err(SFError::Agent(
                "this backend answers as a stream; buffering it would hide the difference \
                 the background path is about"
                    .into(),
            ))
        }

        async fn execute_stream(
            &self,
            req: &SandboxRequest,
        ) -> SFResult<cog_core::CommandEventStream> {
            self.seen.lock().await.push(req.payload.clone());
            let rx = self.rx.lock().await.take().expect("one stream per backend");
            Ok(Box::pin(futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|event| (event, rx))
            })))
        }

        async fn precompile(&self, _bytes: &[u8]) -> SFResult<String> {
            Err(SFError::Agent("unsupported".into()))
        }
    }

    fn background_registry() -> (
        ToolRegistry,
        Arc<OpenStream>,
        tokio::sync::mpsc::UnboundedSender<CommandEvent>,
    ) {
        let (backend, tx) = OpenStream::pair();
        let registry =
            ToolRegistry::new().with_sandbox_backend(backend.clone() as Arc<dyn SandboxBackend>);
        cog_core::ToolRegistry::register(&registry, builtins::run_command_background());
        cog_core::ToolRegistry::register(&registry, builtins::command_output());
        (registry, backend, tx)
    }

    /// 发出去的长命令当场回句柄，然后边跑边读得到。
    #[tokio::test]
    async fn a_background_command_answers_with_a_handle_while_the_stream_is_still_open() {
        let (registry, backend, tx) = background_registry();

        let out = tokio::time::timeout(
            Duration::from_secs(5),
            registry.execute(
                "run_command_background",
                serde_json::json!({"command": "cargo test --all"}),
            ),
        )
        .await
        .expect("流还开着时这次调用也必须已经回来：它要交的是句柄，不是输出")
        .unwrap();

        let handle = out["handle"].as_str().expect("回答里要带句柄").to_string();
        assert_eq!(out["state"], "running");

        // 命令还在跑，已经写出来的那一截读得到。
        tx.send(CommandEvent::Workdir {
            path: "/srv/worktrees/employee-kai-a9ab11fc".into(),
            origin: cog_core::WorktreeOrigin::Created,
        })
        .unwrap();
        tx.send(CommandEvent::Stdout {
            data: "compiling crate A\n".into(),
        })
        .unwrap();
        let command = crate::background::get(&handle).expect("句柄一交出去就在账上");
        tokio::time::timeout(Duration::from_secs(5), async {
            while command.snapshot(0)["stdout"] == "" {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("执行器写出来的东西要接进账里");

        // 句柄先交出去，命令随后才真的送到执行器：账上有字的时候那条载荷
        // 一定已经发过了。所以这条断言放在这里而不是上面。
        {
            let seen = backend.seen.lock().await;
            assert!(
                matches!(seen[0], SandboxPayload::Command { .. }),
                "背景命令发的仍是 Command 载荷，差别只在调用方这侧"
            );
        }

        let mid = registry
            .execute("command_output", serde_json::json!({ "handle": handle }))
            .await
            .unwrap();
        assert_eq!(mid["state"], "running");
        assert_eq!(mid["stdout"], "compiling crate A\n");

        // 结束之后取回退出码，游标之后没有新东西。
        tx.send(CommandEvent::Stderr {
            data: "warning: unused import\n".into(),
        })
        .unwrap();
        tx.send(CommandEvent::Exit { code: 3 }).unwrap();
        drop(tx);

        let done = registry
            .execute(
                "command_output",
                serde_json::json!({ "handle": handle, "wait_seconds": 5 }),
            )
            .await
            .unwrap();
        assert_eq!(done["state"], "exited");
        assert_eq!(done["exit_code"], 3);
        assert_eq!(done["stderr"], "warning: unused import\n");
        assert_eq!(
            done["workdir"], "/srv/worktrees/employee-kai-a9ab11fc",
            "执行器报出的工作目录要跟着输出一起回给模型：否则长命令跑完，读者仍不知道自己刚才在哪编译"
        );

        let cursor = done["next_offset"].as_u64().unwrap();
        let again = registry
            .execute(
                "command_output",
                serde_json::json!({ "handle": handle, "offset": cursor }),
            )
            .await
            .unwrap();
        assert_eq!(again["stdout"], "", "游标之后没有新输出");
    }

    /// 没人开过的句柄按名字拒绝：空输出读起来像「命令什么都没说」。
    #[tokio::test]
    async fn a_read_of_a_handle_nobody_opened_is_refused_by_name() {
        let registry = ToolRegistry::new();
        cog_core::ToolRegistry::register(&registry, builtins::command_output());

        let err = registry
            .execute(
                "command_output",
                serde_json::json!({ "handle": "cmd-doesnotexist" }),
            )
            .await
            .expect_err("没有这条命令，读它应当是失败而不是空输出");
        assert!(err.to_string().contains("cmd-doesnotexist"), "{err}");
    }

    #[tokio::test]
    async fn unscoped_shell_gets_distinct_synthetic_identity() {
        let backend = Arc::new(RecordingBackend::default());
        let registry =
            ToolRegistry::new().with_sandbox_backend(backend.clone() as Arc<dyn SandboxBackend>);
        cog_core::ToolRegistry::register(&registry, builtins::run_command());

        registry
            .execute("run_command", serde_json::json!({"command": "echo hi"}))
            .await
            .unwrap();

        let seen = backend.seen.lock().await.clone();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].0.starts_with("unscoped-shell-"));
        assert_eq!(seen[0].1, "unscoped-tool-run_command");
    }

    /// Every call an announced agent makes lands in one workspace.
    ///
    /// A conversation has no DAG task, so its calls reach the executor
    /// unscoped — and each one used to carry a fresh random id, which the
    /// executor routes to a separate checkout. Measured on the deployed chat
    /// path (2026-11-06): `pwd` answered
    /// `/opt/cogneva/sandbox/workspaces/unscoped-shell-f294ca21-…`, and the
    /// next call in the same conversation would have been given another
    /// directory. So a write and a read two calls apart could never see the
    /// same file, and the only work a conversation could finish was work that
    /// fits in one call. The caller's id is stable for the whole conversation,
    /// which is what makes it the workspace's name.
    ///
    /// Without an announced caller the random id stays: two unknown callers
    /// sharing one directory would be a worse failure than the churn.
    #[tokio::test]
    async fn calls_from_one_announced_agent_share_one_workspace() {
        let backend = Arc::new(RecordingBackend::default());
        let registry =
            ToolRegistry::new().with_sandbox_backend(backend.clone() as Arc<dyn SandboxBackend>);
        cog_core::ToolRegistry::register(&registry, builtins::write_file());
        cog_core::ToolRegistry::register(&registry, builtins::run_command());

        CALLER_AGENT_ID
            .scope("ralph-3be244e0".to_string(), async {
                registry
                    .execute(
                        "write_file",
                        serde_json::json!({"path": "a.txt", "content": "x"}),
                    )
                    .await
                    .unwrap();
                registry
                    .execute("run_command", serde_json::json!({"command": "cat a.txt"}))
                    .await
                    .unwrap();
                registry
                    .execute("run_command", serde_json::json!({"command": "ls"}))
                    .await
                    .unwrap();
            })
            .await;

        let seen = backend.seen.lock().await.clone();
        assert_eq!(seen.len(), 3, "{seen:?}");
        // The call names no task and its caller is announced, so routing falls
        // back to the agent id: the lane is the caller's own checkout. The tool
        // does not spell that lane itself — naming it here would be a task id
        // reading `employee-...`, and the call would be pinned into a tree
        // called `task-employee-...` that nobody asked for.
        assert_eq!(
            cog_core::checkout_lane(Some(seen[0].0.as_str()), Some(seen[0].1.as_str())),
            Some(cog_core::worktree_lane("ralph-3be244e0")),
            "an unscoped call lands in the calling agent's own checkout: {seen:?}"
        );
        assert!(
            seen.iter().all(|call| call.0 == seen[0].0),
            "every call one agent makes has to land in one workspace, or a write \
             is invisible to the read after it: {seen:?}"
        );
    }

    #[tokio::test]
    async fn require_identity_rejects_unscoped_shell_but_allows_scoped() {
        let backend = Arc::new(RecordingBackend::default());
        let registry = ToolRegistry::new()
            .with_sandbox_backend(backend.clone() as Arc<dyn SandboxBackend>)
            .with_require_identity(true);
        cog_core::ToolRegistry::register(&registry, builtins::run_command());

        let err = registry
            .execute("run_command", serde_json::json!({"command": "echo hi"}))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("requires task identity"));
        assert!(backend.seen.lock().await.is_empty());

        registry
            .execute_scoped(
                "run_command",
                serde_json::json!({"command": "echo hi"}),
                Some(&scope("dag-task-9", "worker-1")),
            )
            .await
            .unwrap();
        let seen = backend.seen.lock().await.clone();
        assert_eq!(seen, vec![("dag-task-9".into(), "worker-1".into())]);
    }

    /// An announced caller is an identity, and it is the only one a task-less
    /// run has.
    ///
    /// The roster's employees and squad members run prompts with no task; the
    /// dispatcher announces who they are through [`CALLER_AGENT_ID`]. Judging
    /// "has a task scope" as "has an identity" refused every shell call they
    /// made as `requires task identity` even though the answer was right there
    /// -- measured 2026-11-07 on the deployed chat path. The second half is the
    /// other reason the caller matters: the workspace a task-less call lands in
    /// is keyed by the caller, so two calls from one agent share it, and two
    /// agents do not.
    #[tokio::test]
    async fn require_identity_accepts_an_announced_caller_and_keeps_one_workspace() {
        let backend = Arc::new(RecordingBackend::default());
        let registry = ToolRegistry::new()
            .with_sandbox_backend(backend.clone() as Arc<dyn SandboxBackend>)
            .with_require_identity(true);
        cog_core::ToolRegistry::register(&registry, builtins::run_command());

        for _ in 0..2 {
            CALLER_AGENT_ID
                .scope("squad:DSC-1A2B-generator".to_string(), async {
                    registry
                        .execute("run_command", serde_json::json!({"command": "pwd"}))
                        .await
                        .unwrap();
                })
                .await;
        }

        let seen = backend.seen.lock().await.clone();
        assert_eq!(
            seen.len(),
            2,
            "an announced caller is not refused: {seen:?}"
        );
        assert_eq!(
            cog_core::checkout_lane(Some(seen[0].0.as_str()), Some(seen[0].1.as_str())),
            Some(cog_core::worktree_lane("squad:DSC-1A2B-generator")),
            "an announced caller with no task keeps one checkout: {seen:?}"
        );
        assert_eq!(
            seen[1].0, seen[0].0,
            "the second call landed in another workspace: {seen:?}"
        );
        assert_eq!(
            seen[0].1, "squad:DSC-1A2B-generator",
            "the sandbox records the tool's name as the agent, not the caller: {seen:?}"
        );
    }

    #[tokio::test]
    async fn scope_does_not_leak_between_runs() {
        let backend = Arc::new(RecordingBackend::default());
        let registry =
            ToolRegistry::new().with_sandbox_backend(backend.clone() as Arc<dyn SandboxBackend>);
        cog_core::ToolRegistry::register(&registry, builtins::run_command());

        for (task, agent) in [("dag-a", "w-1"), ("dag-b", "w-2")] {
            registry
                .execute_scoped(
                    "run_command",
                    serde_json::json!({"command": "echo hi"}),
                    Some(&scope(task, agent)),
                )
                .await
                .unwrap();
        }

        let seen = backend.seen.lock().await.clone();
        assert_eq!(
            seen,
            vec![
                ("dag-a".into(), "w-1".into()),
                ("dag-b".into(), "w-2".into())
            ]
        );
    }

    #[tokio::test]
    async fn require_identity_does_not_reject_unscoped_wasm() {
        let backend = Arc::new(RecordingBackend::default());
        let registry = ToolRegistry::new()
            .with_sandbox_backend(backend.clone() as Arc<dyn SandboxBackend>)
            .with_plugin_registry(Arc::new(StubPluginRegistry))
            .with_require_identity(true);
        cog_core::ToolRegistry::register(
            &registry,
            Tool {
                name: "wasm_echo".into(),
                description: "test wasm tool".into(),
                parameters: serde_json::json!({"type": "object"}),
                implementation: ToolImplementation::Wasm {
                    plugin_id: "plugin-42".into(),
                    export_name: "run".into(),
                },
            },
        );

        registry
            .execute("wasm_echo", serde_json::json!({}))
            .await
            .unwrap();

        let seen = backend.seen.lock().await.clone();
        assert_eq!(
            seen,
            vec![("unscoped-tool-wasm_echo".into(), "plugin-42".into())]
        );
    }
}

impl cog_core::ToolRegistry for ToolRegistry {
    fn register(&self, tool: cog_core::Tool) {
        self.tools.write().unwrap().insert(tool.name.clone(), tool);
    }

    /// The contract face of the inherent `names()` above — one listing, not a
    /// second one that could drift from it. Spelled with the type path so the
    /// call cannot be read as an alias for this method: an inherent method
    /// outranks a trait method of the same name, so `self.names()` here means
    /// the one above, but only a reader who already knows that rule can tell.
    fn names(&self) -> Vec<String> {
        ToolRegistry::names(self)
    }

    /// The same listing as the inherent `list()`, not a second one: a caller
    /// that reads the boundary of a tool and a caller that serializes the tool
    /// table into an LLM request must see one description, or the platform
    /// advertises one shape and runs another.
    fn definitions(&self) -> Vec<Tool> {
        ToolRegistry::list(self)
    }

    fn calls(&self) -> BTreeMap<String, u64> {
        ToolRegistry::call_counts(self)
    }
}

/// 内置工具工厂。
pub mod builtins {
    // 网页检索与抓取实现放在 `crate::web`（自带测试与地址守卫），这里只把它们
    // 并进同一张注册表：工具的**清单**仍然只有 `register_builtins` 一处。
    use super::*;
    pub use crate::web::{
        web_fetch, web_fetch_with_fallback, web_search, web_search_with_fallback,
    };

    pub fn read_file() -> Tool {
        Tool {
            name: "read_file".into(),
            description: "Read the contents of a file. Relative paths resolve against \
                          the task's working directory, which is the repository root \
                          when a checkout is provisioned. Pass offset and/or limit to \
                          read one line range; the result then also reports the file's \
                          total line count and whether more remains. To read several \
                          files, pass paths instead of path."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path" },
                    "paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Several file paths to read in this one call; the result is an array of entries in the same order, each with path and either content or error"
                    },
                    "offset": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "1-based line to start at; omit to start at the first line"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "How many lines to return; omit to read one page or the rest of the file if shorter. The reply carries total_lines, has_more and next_offset"
                    }
                },
                "anyOf": [{ "required": ["path"] }, { "required": ["paths"] }]
            }),
            implementation: ToolImplementation::Shell(cog_core::ShellOp::ReadFile),
        }
    }

    pub fn write_file() -> Tool {
        Tool {
            name: "write_file".into(),
            description: "Write content to a file, replacing whatever it held. Relative paths \
                          resolve against the task's working directory."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["path", "content"]
            }),
            implementation: ToolImplementation::Shell(cog_core::ShellOp::WriteFile),
        }
    }

    pub fn edit_file() -> Tool {
        Tool {
            name: "edit_file".into(),
            description: "Replace an exact string in a file with new text, without rewriting \
                          the whole file. `old_string` is the text to find, copied exactly \
                          from the file including indentation; `new_string` replaces it. The \
                          reply says how many replacements were made and at which lines."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path" },
                    "old_string": {
                        "type": "string",
                        "description": "The exact text to replace, copied from the file"
                    },
                    "new_string": {
                        "type": "string",
                        "description": "The text to put in its place"
                    },
                    "replace_all": {
                        "type": "boolean",
                        "description": "Replace every occurrence instead of insisting on exactly one; defaults to false"
                    }
                },
                "required": ["path", "old_string", "new_string"]
            }),
            implementation: ToolImplementation::Shell(cog_core::ShellOp::EditFile),
        }
    }

    pub fn run_command() -> Tool {
        Tool {
            name: "run_command".into(),
            description: "Run a shell command with full shell syntax: pipes, redirects, \
                          variable expansion, and scripts written via write_file are all \
                          supported. The command runs in the task's working directory; when \
                          a repository checkout is provisioned it is already rooted there."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Command to run" }
                },
                "required": ["command"]
            }),
            implementation: ToolImplementation::Shell(cog_core::ShellOp::Command),
        }
    }

    pub fn run_command_background() -> Tool {
        Tool {
            name: "run_command_background".into(),
            description: "Start a shell command in the task's working directory and answer at \
                          once with a handle, instead of waiting for it to finish. Read its \
                          output and exit status with command_output."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Command to run" }
                },
                "required": ["command"]
            }),
            implementation: ToolImplementation::Shell(cog_core::ShellOp::CommandBackground),
        }
    }

    pub fn command_output() -> Tool {
        Tool {
            name: "command_output".into(),
            description: "Read what a background command started by run_command_background has \
                          written, and how it ended. Leave `offset` out on the first read; after \
                          that pass back the `next_offset` from the previous answer and you get \
                          only what is new. `wait_seconds` waits that long for the command to \
                          finish before answering -- without it the call answers immediately."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "handle": {
                        "type": "string",
                        "description": "The handle run_command_background returned"
                    },
                    "offset": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Byte cursor from a previous answer's next_offset; omit to read from the start"
                    },
                    "wait_seconds": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "How long to wait for the command to finish before answering; omit or 0 to answer now"
                    }
                },
                "required": ["handle"]
            }),
            implementation: ToolImplementation::Native(Arc::new(|args| {
                Box::pin(async move {
                    let handle = args
                        .get("handle")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| cog_core::SFError::Validation("handle required".into()))?;
                    let offset = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                    let wait = args
                        .get("wait_seconds")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    let command = crate::background::get(handle).ok_or_else(|| {
                        cog_core::SFError::Validation(format!(
                            "no background command named {handle}: it was never started, or it \
                             finished long enough ago that its output was let go"
                        ))
                    })?;
                    command.wait(wait).await;
                    Ok(command.snapshot(offset))
                })
            })),
        }
    }

    /// What the built-in set is built from when the two outside-world inputs
    /// are available.
    ///
    /// Every field is optional, and none of them is required to keep the list
    /// whole: a process with no HTTP client registers the same tools, and the
    /// ones that need a client then fail with a message naming what is
    /// missing. A caller that could tell "this layer is absent" from "this
    /// namespace is empty" through the tool result loses that ability the
    /// moment the tool is left out of the list instead.
    #[derive(Clone, Default)]
    pub struct BuiltinInputs {
        pub http_client: Option<Arc<dyn HttpClient>>,
        pub metrics: Option<Arc<dyn MetricsBackend>>,
        pub memory_api_base: Option<String>,
        pub external_archive_threshold_chars: usize,
        /// The queue an agent's commands travel on, and the roster that says
        /// which names are live. Both are needed to hand one agent the ability
        /// to address another: the first carries the message, the second is
        /// what keeps it from being written into a stream no consumer will ever
        /// read.
        pub message_backend: Option<Arc<dyn cog_core::MessageBackend>>,
        pub agent_registry: Option<Arc<dyn cog_core::AgentRegistry>>,
        /// Where the free web search backend lives. `None` means the
        /// deployment wired none: `web_search` is registered anyway and names
        /// the missing setting when called, because a caller has to be able to
        /// tell "this deployment has no web access" from "this tool does not
        /// exist".
        pub web_search_base: Option<String>,
        /// A second search backend, consulted only when the first put the query
        /// to nobody. `None` means this deployment keeps every query inside its
        /// own tree, which is the default and not a degradation: the fallback
        /// only ever answers a query that was never asked of anything here.
        pub web_search_fallback_base: Option<String>,
        /// Where the page-rendering backend lives. `None` means the fetch reads
        /// the page in process; `Some` means every fetch is rendered in a
        /// browser, and a backend that does not answer is reported as such
        /// rather than quietly replaced by the path that cannot run scripts.
        pub web_fetch_base: Option<String>,
        /// The executor whose checkouts the tree-reading tools (search, glob,
        /// git, patch) run in. `None` is a process that holds no executor:
        /// those tools still register and name the missing layer when called,
        /// because "this process has no checkout" and "there is no search"
        /// call for different repairs.
        pub sandbox_backend: Option<Arc<dyn SandboxBackend>>,
        /// 消息事实的写者：`send_to_agent` 发布成功之后写一条 `message_sent`。
        /// 缺席时只少这一条账，工具照常投递——「没有落点」与「没发出去」不同。
        pub message_events: Option<Arc<dyn cog_core::EventStore>>,
        /// 意图落点：`send_to_agent` 投出去的那一句同时是一条意图
        /// （来源 `agent`，说给谁就是那个收件人）。缺席时那一条不写，只留
        /// 一条具名日志——消息已经投出去了，缺的是把它记成「有人说过」的那行。
        pub intent_events: Option<Arc<dyn cog_core::EventStore>>,
        /// Projected design-document bytes live in the object store under
        /// `wiki/design-docs/<doc_path>`; the read tool fetches one on demand.
        pub object_backend: Option<Arc<dyn cog_core::ObjectBackend>>,
        /// Lossless material bodies referenced by `BodyRef` pointers in task
        /// evidence. The tool is registered even when this is absent so a
        /// caller can distinguish a missing body layer from a missing tool.
        pub body_store: Option<Arc<dyn cog_core::BodyStore>>,
        /// 共享的一页字符预算；与注册表 `page_chars()` 同一格。`None` 表示
        /// 还没有窗口读数，设计文档不设界（同 `read_file` 的 None 口径）。
        pub page_budget: Option<Arc<AtomicUsize>>,
    }

    /// Register every built-in tool into `registry`.
    ///
    /// One list, in one place. The same built-ins are served to two callers --
    /// the agent loops in this process, and an external MCP client over stdio
    /// -- and both mean the same thing by "this platform's tools". A list laid
    /// out a second time at the second caller is a second answer to which
    /// tools exist, and the two answers drift in the direction that is hard to
    /// see: the shorter list looks fine, works, and is quietly weaker than
    /// what the process claims to offer. So the factories above have exactly
    /// one caller and it is this one.
    pub fn register_builtins(registry: &dyn cog_core::ToolRegistry, inputs: BuiltinInputs) {
        cog_core::ToolRegistry::register(registry, read_file());
        cog_core::ToolRegistry::register(
            registry,
            read_design_doc(inputs.object_backend.clone(), inputs.page_budget.clone()),
        );
        cog_core::ToolRegistry::register(
            registry,
            read_evidence_body(inputs.body_store.clone(), inputs.page_budget.clone()),
        );
        cog_core::ToolRegistry::register(registry, write_file());
        cog_core::ToolRegistry::register(registry, edit_file());
        cog_core::ToolRegistry::register(registry, run_command());
        cog_core::ToolRegistry::register(registry, run_command_background());
        cog_core::ToolRegistry::register(registry, command_output());
        // 读树与改树的工具：它们与 `run_command` 共用同一个执行器与同一份身份
        // （agent id 选树），所以答案来自调用者自己那棵树，而不是本进程脚下的
        // 一份源码。后端缺席时照常注册、调用时报出缺的那一层。
        let sandbox = SandboxTools::new(inputs.sandbox_backend.clone());
        cog_core::ToolRegistry::register(registry, search_code(sandbox.clone()));
        cog_core::ToolRegistry::register(registry, grep(sandbox.clone()));
        cog_core::ToolRegistry::register(registry, glob(sandbox.clone()));
        cog_core::ToolRegistry::register(registry, git_status(sandbox.clone()));
        cog_core::ToolRegistry::register(registry, git_diff(sandbox.clone()));
        cog_core::ToolRegistry::register(
            registry,
            git_commit(sandbox.clone(), inputs.agent_registry.clone()),
        );
        cog_core::ToolRegistry::register(registry, apply_patch(sandbox.clone()));
        cog_core::ToolRegistry::register(registry, todo());
        match inputs.http_client.clone() {
            Some(client) => cog_core::ToolRegistry::register(
                registry,
                http_request(
                    client,
                    inputs.memory_api_base.clone(),
                    inputs.external_archive_threshold_chars,
                ),
            ),
            // Not a silent omission: the caller that wanted it can read why it
            // is absent off this line, and the rest of the list is unaffected.
            None => tracing::warn!(
                "no HttpClient available; the http_request built-in is not registered"
            ),
        }
        cog_core::ToolRegistry::register(
            registry,
            raw_list(inputs.http_client.clone(), inputs.memory_api_base.clone()),
        );
        cog_core::ToolRegistry::register(
            registry,
            raw_fetch(
                inputs.http_client.clone(),
                inputs.memory_api_base.clone(),
                inputs.metrics.clone(),
            ),
        );
        // 网页检索与抓取：都用同一个 HTTP 客户端。搜索后端地址缺失时工具照常注册，
        // 调用时报出缺的那个设置——这样「这个部署没接网页检索」与「没有这个工具」
        // 在调用者眼里不是同一个答案。
        cog_core::ToolRegistry::register(
            registry,
            web_search_with_fallback(
                inputs.http_client.clone(),
                inputs.web_search_base.clone(),
                inputs.web_search_fallback_base.clone(),
            ),
        );
        // 抓取与检索走同一条后备：本地那层答不上时，问的是同一个出口（第三方池，
        // 池也答不上才轮到现网在用的 LLM）。`web_search_fallback_base` 这个地址
        // 同时服务两个动作，路由自己分辨 `/search` 与 `/fetch`——一个部署里
        // 「允许查询出门」只有一次决定，不该被拆成两次。
        cog_core::ToolRegistry::register(
            registry,
            web_fetch_with_fallback(
                inputs.http_client.clone(),
                inputs.web_fetch_base.clone(),
                inputs.web_search_fallback_base.clone(),
            ),
        );
        match (
            inputs.message_backend.clone(),
            inputs.agent_registry.clone(),
        ) {
            (Some(backend), Some(registry_handle)) => cog_core::ToolRegistry::register(
                registry,
                send_to_agent(
                    backend,
                    registry_handle,
                    inputs.message_events.clone(),
                    inputs.intent_events.clone(),
                    inputs.http_client.clone(),
                    inputs.memory_api_base.clone(),
                    inputs.external_archive_threshold_chars,
                ),
            ),
            // Both halves are needed, so the tool is absent when either is: a
            // message with no roster check goes into a stream nobody reads, and
            // a roster with no queue has nowhere to put it. Registered but
            // failing would look the same from the model's side, and this way
            // the process says which half is missing.
            _ => tracing::warn!(
                "no message backend or agent registry; the send_to_agent built-in is not registered"
            ),
        }
        match inputs.agent_registry.clone() {
            // Listing needs only the roster, so it stays when the queue is
            // absent: discovery is still true, and the caller finds out which
            // half is missing when it tries to send rather than by finding the
            // directory gone.
            Some(registry_handle) => {
                cog_core::ToolRegistry::register(registry, list_agents(registry_handle))
            }
            None => tracing::warn!("no agent registry; the list_agents built-in is not registered"),
        }
        // Filing work needs the same two halves the memory reads need -- a
        // client and an API base -- and the roster only to check a named
        // assignee. Registered whether or not they are present, so a caller
        // gets "this process cannot file work" rather than "there is no such
        // tool"; a missing roster still files, it just cannot check the name
        // first, and says so by not being able to promise delivery to it.
        cog_core::ToolRegistry::register(
            registry,
            start_task(
                inputs.http_client.clone(),
                inputs.memory_api_base.clone(),
                inputs.agent_registry.clone(),
            ),
        );
        // 读账与派活是同一面的一对。只给派活、不给读账，智能体就只能在心里数
        // 自己派过几件——而它看不见的正是别人派的那几千件，也就是「现在还有
        // 什么可做」这个问题的全部答案。
        cog_core::ToolRegistry::register(
            registry,
            read_task_ledger(inputs.http_client.clone(), inputs.memory_api_base.clone()),
        );
        // 派活之后要答案：`start_task` 的回执只有「已排队」，没有结局。没有这
        // 一只，调用方要么再派一件、要么自己反复读账——两件都是在拿「没等到」
        // 当答案。它读的是服务端那一刻的终局，不是客户端里的轮询。
        cog_core::ToolRegistry::register(
            registry,
            await_task(inputs.http_client.clone(), inputs.memory_api_base.clone()),
        );
    }

    /// Names the live agents, so a caller has something to address.
    ///
    /// Without this the send tool has no address to send to: an agent id is
    /// derived from the task and the role, and a squad member knows neither for
    /// its peers. Reading it off the roster is the same lookup the send path
    /// performs before publishing, so the two cannot disagree about who exists.
    ///
    /// The entries are the ones the roster calls live — a registration whose
    /// expiry has passed is not returned, which is what makes "listed here" and
    /// "will be delivered to" the same set.
    pub fn list_agents(registry: Arc<dyn cog_core::AgentRegistry>) -> Tool {
        Tool {
            name: "list_agents".into(),
            description: "List the live agents this platform has registered, optionally \
                          filtered by role. Only live agents appear: a registration \
                          that has expired is not listed. Every entry carries the \
                          agent's `display_name` -- the name the workbench shows, \
                          derived from the id. When the run established an identity, \
                          your own entry carries `is_me: true` and the result repeats \
                          your id as `caller`."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "role": {
                        "type": "string",
                        "description": "Only agents playing this role"
                    }
                }
            }),
            implementation: ToolImplementation::Native(Arc::new(move |args| {
                let registry = registry.clone();
                Box::pin(async move {
                    let role = args["role"].as_str();
                    // The caller's own row is marked, because an id derived
                    // from a task and a role is not something an agent can
                    // reconstruct from its prompt: without the mark the only
                    // way to find yourself in the directory is to guess which
                    // of several peers you are.
                    let me = caller_agent_id();
                    let live = registry.list().await?;
                    // 名字来自名册行（工号＋姓名）。读不到名册时留下的是一句
                    // 「待编」而不是退回机器码：目录里出现一串十六进制，读的
                    // 人只会把它当成名字，于是没人去补那一次编号。
                    let roster: std::collections::HashMap<String, cog_core::EmployeeRecord> =
                        match registry.employees().await {
                            Ok(rows) => rows
                                .into_iter()
                                .map(|row| (row.agent_id.clone(), row))
                                .collect(),
                            Err(e) => {
                                tracing::warn!(
                                    error = %e,
                                    "the employee roster could not be read; the directory \
                                     lists ids without names this pass"
                                );
                                std::collections::HashMap::new()
                            }
                        };
                    let agents: Vec<serde_json::Value> = live
                        .into_iter()
                        .filter(|r| role.is_none_or(|role| r.role == role))
                        .map(|r| {
                            let is_me = me.as_deref() == Some(r.agent_id.as_str());
                            // 与员工页同一个来源：名册行。目录和名单读到的是
                            // 同一个名字，没有第二条拼法。
                            let entry = roster.get(&r.agent_id);
                            let display_name = match entry {
                                Some(row) => row.label(),
                                None => cog_core::unregistered_label(&r.agent_id),
                            };
                            // 由工号推出的唯一身份只有一处拼法（`agent_id`），
                            // 目录不在这里再拼一遍。
                            let number = entry
                                .and_then(|row| row.number)
                                .map(cog_core::agent_identity);
                            serde_json::json!({
                                "agent_id": r.agent_id,
                                "display_name": display_name,
                                "number": number,
                                "role": r.role,
                                "workspace_id": r.workspace_id,
                                "last_heartbeat": r.last_heartbeat.to_rfc3339(),
                                "is_me": is_me,
                            })
                        })
                        .collect();
                    Ok(serde_json::json!({
                        "count": agents.len(),
                        "caller": me,
                        "agents": agents,
                    }))
                })
            })),
        }
    }

    /// Hand one agent's instruction to another agent's inbox.
    ///
    /// This is the only route between agents. The HTTP face of the same
    /// operation sits behind the gateway's credentials, and the processes that
    /// run agent loops hold none on purpose, so a tool that dialed the API
    /// would be a tool that never works in the deployment it ships in. The
    /// queue is already in this process, and the wire form is the one the
    /// inbox consumer reads.
    ///
    /// The roster check is part of the delivery, not a courtesy: publishing to
    /// an agent id nobody holds writes a stream no consumer group will ever
    /// read, which is indistinguishable at this call site from a successful
    /// delivery and leaves a key behind for good. A miss is therefore an error
    /// naming the id, and nothing is published. Both miss forms are counted
    /// under their own reason: the caller gets the error, but a producer that
    /// keeps addressing agents nobody holds publishes nothing, so no queue
    /// depth or lag reading anywhere would show it.
    ///
    /// Delivery is at-least-once — the target acks after running the command,
    /// and a target that dies mid-run sees it again — so the instruction has to
    /// be one that tolerates being applied twice. There is no reply channel:
    /// the run's events reach the event plane as any other run's do, but a
    /// caller waiting on an answer waits forever. `reply_stream` exists on the
    /// wire for callers that can read a stream; a tool call cannot.
    ///
    /// The caller's own id comes from the run loop, which is the only party
    /// that knows it: the handler is shared by every agent in the process and
    /// its signature carries arguments only. It rides into the log line and
    /// into the result, so a message can be traced to its sender and an agent
    /// that was never told its own id can read it off the receipt.
    pub fn send_to_agent(
        backend: Arc<dyn cog_core::MessageBackend>,
        registry: Arc<dyn cog_core::AgentRegistry>,
        message_events: Option<Arc<dyn cog_core::EventStore>>,
        intent_events: Option<Arc<dyn cog_core::EventStore>>,
        http_client: Option<Arc<dyn HttpClient>>,
        memory_api_base: Option<String>,
        archive_threshold_chars: usize,
    ) -> Tool {
        Tool {
            name: "send_to_agent".into(),
            description: "Send an instruction to another live agent's inbox. Delivery is \
                          at-least-once and the target acks only after it has run the \
                          command. With expect_reply the call waits for the target's answer \
                          and returns it under `reply`; without it the call returns as soon \
                          as the instruction is queued and nothing comes back. The result \
                          repeats your own agent id as `from` when the run established one, \
                          and `null` when it did not. kind=prompt starts a run on the \
                          target, kind=steering injects into a run already in progress, \
                          kind=continue appends to the target's conversation; only \
                          kind=prompt can carry expect_reply."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "agent_id": {
                        "type": "string",
                        "description": "Exact agent id as it appears in the roster"
                    },
                    "message": {
                        "type": "string",
                        "description": "The instruction the target agent receives"
                    },
                    "kind": {
                        "type": "string",
                        "enum": ["prompt", "steering", "continue"],
                        "description": "How the target should take it (default prompt)"
                    },
                    "expect_reply": {
                        "type": "boolean",
                        "description": "Wait for the target's answer and return it. Blocks \
                                        this turn for up to timeout_ms, so ask only for an \
                                        answer you need in this turn (default false)"
                    },
                    "timeout_ms": {
                        "type": "integer",
                        "description": "Wait limit when expect_reply is set; required with it"
                    }
                },
                "required": ["agent_id", "message"]
            }),
            implementation: ToolImplementation::Native(Arc::new(move |args| {
                let backend = backend.clone();
                let registry = registry.clone();
                let message_events = message_events.clone();
                let intent_events = intent_events.clone();
                let archive_client = http_client.clone();
                let archive_base = memory_api_base.clone();
                Box::pin(async move {
                    let agent_id = args["agent_id"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| SFError::Validation("agent_id required".into()))?;
                    let message = args["message"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .ok_or_else(|| SFError::Validation("message required".into()))?;
                    let kind = args["kind"].as_str().unwrap_or("prompt");
                    let expect_reply = args["expect_reply"].as_bool().unwrap_or(false);
                    let timeout_ms = args["timeout_ms"].as_u64().filter(|ms| *ms > 0);
                    // Refused before anything is written: the other two commands
                    // do not start a run, so there is no answer to wait for and
                    // a wait would spend the whole timeout learning that.
                    if expect_reply && kind != "prompt" {
                        return Err(SFError::Validation(format!(
                            "expect_reply needs kind=prompt; a {kind} command runs nothing, \
                             so no answer can come back"
                        )));
                    }
                    // 等多久是调用方自己的决定：不说等多久就不等，没有替它挑的
                    // 默认值，也没有替它封的顶。
                    if expect_reply && timeout_ms.is_none() {
                        return Err(SFError::Validation(
                            "expect_reply needs timeout_ms: how long this turn will hold \
                             for the answer"
                                .into(),
                        ));
                    }
                    // The stream this call will read, named before the request
                    // exists so the target can be told where to answer.
                    let ask = if expect_reply {
                        Some(ask_reply_stream())
                    } else {
                        None
                    };

                    // 发信人随消息走：收件人只拿到这一条，他自己查不到是谁写的。
                    // 一次没公布身份的运行照样发得出去，只是那一格为空。
                    let from_agent = caller_agent_id();
                    // 事件要写「谁发的」，而构建收件箱那一步会把它移进去；先留一份。
                    let sender = from_agent.clone();
                    // 这一句的到达事件 id：随消息走，收件人那一轮用它当因果。
                    // steering / continue 也在发信人这里落一条到达，收件人沿用
                    // 同一个 id，而不是再写第二条到达。
                    let arrival = intent_events.as_ref().map(|events| events.next_event_id());
                    let inbox = match kind {
                        "prompt" => cog_core::InboxMessage::Prompt {
                            goal: serde_json::Value::String(message.to_string()),
                            reply_stream: ask.clone(),
                            from_agent,
                            intent: arrival.clone(),
                        },
                        "steering" => cog_core::InboxMessage::Steering {
                            instruction: message.to_string(),
                            from_agent,
                            intent: arrival.clone(),
                        },
                        "continue" => cog_core::InboxMessage::Continue {
                            instruction: message.to_string(),
                            from_agent,
                            intent: arrival.clone(),
                        },
                        other => {
                            return Err(SFError::Validation(format!(
                                "kind {other:?} is not one of prompt, steering, continue"
                            )))
                        }
                    };

                    // Asked before the write, because the two answers a missing
                    // name produces are not the same: an error here, or a key
                    // that outlives every process and never delivers anything.
                    match registry.get(agent_id).await {
                        Ok(Some(_)) => {}
                        Ok(None) => {
                            // Counted, not only returned: the caller sees the
                            // error, but a producer that keeps naming agents
                            // nobody holds looks like a working one from every
                            // other reading -- it publishes nothing, so there
                            // is no queue depth anywhere to notice either.
                            crate::observable::global_observable()
                                .record_inbox_refused("no_live_agent");
                            return Err(SFError::Validation(format!(
                                "no live agent named {agent_id:?}; a message to it would be \
                                 written to an inbox no process reads"
                            )));
                        }
                        Err(e) => {
                            crate::observable::global_observable()
                                .record_inbox_refused("roster_unreadable");
                            return Err(SFError::Agent(format!(
                                "cannot read the agent roster, so whether {agent_id:?} is live \
                                 is unknown: {e}"
                            )));
                        }
                    }

                    let inbox_stream = cog_core::agent_inbox_stream(agent_id);
                    let payload = serde_json::to_vec(&inbox).map_err(SFError::Serialization)?;

                    // Opened *before* the request goes out, because a consumer
                    // group starts at the stream's current end: an answer
                    // published between the two would sit behind the reader's
                    // start position and never be delivered, and the wait would
                    // run to its timeout with the answer already on the wire.
                    //
                    // The group is created first, and it is what creates the
                    // key: every `?` between here and the wait's own cleanup
                    // can return with the stream already in the backend. The
                    // guard is armed at that moment, so a failed publish, a
                    // dropped future or a cancelled turn all end the same way
                    // as an answer does -- with the stream deleted and the ask
                    // counted under the outcome it actually met.
                    let mut reply_guard = match ask.as_deref() {
                        Some(stream) => {
                            backend.create_consumer_group(stream, ASK_GROUP).await?;
                            Some(ReplyStreamGuard::new(backend.clone(), stream))
                        }
                        None => None,
                    };
                    let mut reply_reader = match ask.as_deref() {
                        Some(stream) => Some(backend.subscribe(stream, ASK_GROUP).await?),
                        None => None,
                    };

                    backend.publish(&inbox_stream, &payload).await?;
                    // 发布成功之后立刻写一条 `message_sent`：正文原样、两端、渠道。
                    // 写不进去只说一句——消息已经投出去了，缺的是那一条账；把这件事
                    // 变成发送失败会让人重发一条已经发出去的话。
                    // 正文外置：超过门限就先落一份内容寻址的副本，事实里只留引用。
                    // 存不下时退回内联——投递已经发生，缺了副本不该让这一条事实消失。
                    let mut event_text = message;
                    let mut event_artifact: Option<String> = None;
                    if message.chars().count() > archive_threshold_chars {
                        let id = cog_core::bounded_raw_id("message", agent_id, chrono::Utc::now());
                        match archive_client.as_deref() {
                            Some(client) => match crate::archive::post_raw(
                                client,
                                archive_base.as_deref(),
                                &id,
                                "message/text",
                                message,
                            )
                            .await
                            {
                                Ok(uri) => {
                                    event_text = "";
                                    event_artifact = Some(uri);
                                }
                                Err(failure) => tracing::warn!(
                                    to = agent_id,
                                    error = %failure.into_error(),
                                    "the message body could not be archived; the fact carries it inline"
                                ),
                            },
                            None => tracing::warn!(
                                to = agent_id,
                                "the message body could not be archived; no archive client is wired"
                            ),
                        }
                    }
                    if let Some(events) = message_events.as_ref() {
                        if let Err(e) = events
                            .append(cog_core::message_event(
                                sender.as_deref().unwrap_or(""),
                                agent_id,
                                kind,
                                event_text,
                                None,
                                None,
                                event_artifact.as_deref(),
                                chrono::Utc::now(),
                            ))
                            .await
                        {
                            tracing::warn!(
                                to = agent_id,
                                error = %e,
                                "the message was delivered but its fact was not written to the stream"
                            );
                        }
                    }
                    // 同一句话同时是一条意图：发信人、收件人与原话一起落进意图账，
                    // 收件人那一侧跑起来派出的活因此找得到「这是谁让我做的」。
                    // 写在投递成功之后——没有投出去的话不是一次到达。
                    if let Some(events) = intent_events.as_ref() {
                        let from = sender.as_deref().unwrap_or("");
                        let row = cog_core::IntentRow::new("agent", from, agent_id, message, None);
                        let event_id = arrival.clone().unwrap_or_else(|| events.next_event_id());
                        if let Err(e) = events
                            .append(cog_core::intent_received_event(&row, &event_id))
                            .await
                        {
                            tracing::warn!(
                                to = agent_id,
                                error = %e,
                                "the colleague message was delivered but its intent row was not written"
                            );
                        }
                    }
                    // One line per message, naming both ends: the queue keeps
                    // no sender anywhere — the wire form carries the command
                    // and nothing about who wrote it — so without this the only
                    // party who could ever say who asked is the caller's own
                    // transcript. What the line says is what happened at this
                    // point: published, not delivered, because delivery is the
                    // target's ack and this process does not see it.
                    let from = caller_agent_id();
                    tracing::info!(
                        from = from.as_deref().unwrap_or("-"),
                        to = agent_id,
                        kind,
                        stream = %inbox_stream,
                        awaiting_reply = ask.is_some(),
                        "inter-agent message published to an inbox"
                    );

                    let mut receipt = serde_json::json!({
                        "delivered": true,
                        "from": from,
                        "agent_id": agent_id,
                        "kind": kind,
                        "stream": inbox_stream,
                    });

                    if let (Some(stream), Some(reader)) = (ask.as_deref(), reply_reader.as_mut()) {
                        if let Some(guard) = reply_guard.as_mut() {
                            guard.begin_wait();
                        }
                        let waited = wait_for_reply(
                            backend.as_ref(),
                            stream,
                            reader,
                            timeout_ms.unwrap_or_default(),
                        )
                        .await;
                        // The wait deletes the stream on every path it reaches,
                        // so from here on the guard has nothing left to clean.
                        if let Some(guard) = reply_guard.as_mut() {
                            guard.disarm();
                        }
                        let observable = crate::observable::global_observable();
                        observable.record_inbox_ask(waited.outcome);
                        let waited_ms = waited.waited.as_millis() as u64;
                        match waited.reply {
                            Some(reply) => {
                                receipt["replied"] = serde_json::json!(true);
                                receipt["reply"] = reply;
                            }
                            None => {
                                receipt["replied"] = serde_json::json!(false);
                                receipt["reason"] = serde_json::json!(waited.outcome);
                                receipt["hint"] = serde_json::json!(match waited.outcome {
                                    "timeout" =>
                                        "the target did not answer in time; it may \
                                                  still be running the instruction, or its \
                                                  handler failed and left it pending",
                                    _ => "the reply channel closed before an answer arrived",
                                });
                            }
                        }
                        receipt["waited_ms"] = serde_json::json!(waited_ms);
                    }

                    Ok(receipt)
                })
            })),
        }
    }

    /// Put a piece of work on the shared graph, and name who carries it.
    ///
    /// This is how an agent starts something the platform owns rather than
    /// something its own turn owns. The row is a work item — the same kind the
    /// scenes file — so the answer is produced by an employee on the roster,
    /// judged against the row's acceptance criteria, and read back from the
    /// task's result by whoever asked for it. Two agents coordinating over the
    /// inbox reach each other, but nothing they say survives the turn; a row
    /// does, and it is what the workbench shows.
    ///
    /// The filing goes through the platform's own submission door rather than
    /// an in-process graph handle, because the door is where the rules live:
    /// credential-shaped input is refused, a verified row without acceptance
    /// criteria is refused, the workspace's quota is evaluated, and the venue
    /// is recorded on the row. A second write path here would be a second
    /// answer to all four, and the deployment's business processes hold no
    /// credentials precisely so they reach this face instead.
    ///
    /// A name nobody holds is refused before anything is filed: the row would
    /// otherwise be handed to the rotation, and the caller would read a queued
    /// submission as "my colleague is on it".
    pub fn start_task(
        client: Option<Arc<dyn HttpClient>>,
        api_base: Option<String>,
        registry: Option<Arc<dyn cog_core::AgentRegistry>>,
    ) -> Tool {
        Tool {
            name: "start_task".into(),
            description: "File a piece of work on the shared task graph, optionally naming the \
                          person who should carry it. The row appears on the workbench under the \
                          venue you give it, and its acceptance criteria are what the answer is \
                          judged by. The call returns as soon as the row is queued; the answer \
                          comes back in the task's result, not in this turn. Call it again with \
                          the returned event_id to add more items to the same goal. \
                          For a request from the owner that asks for work, pass terminal, now \
                          and gap together: terminal is what the world looks like after this is \
                          done, now is what the tree shows at this moment, and gap is exactly \
                          what is still missing between them."
                .into(),
            parameters: {
                let parameters = serde_json::json!({
                "type": "object",
                "properties": {
                    "goal": {
                        "type": "string",
                        "description": "What to do, stated so whoever picks it up can act on it. \
                                        The first line reads as the title."
                    },
                    "terminal": {
                        "type": "string",
                        "description": "The world after this is done: a precise natural-language \
                                        state, not a reading, a checklist or a sample."
                    },
                    "now": {
                        "type": "string",
                        "description": "The tree as it is now, read from the tree and written in \
                                        the same natural language as terminal."
                    },
                    "gap": {
                        "type": "string",
                        "description": "Terminal minus now, written as what is missing. Empty only \
                                        when the terminal already holds."
                    },
                    "venue": {
                        "type": "string",
                        "description": "Which column of the board this work belongs in — memory, \
                                        wiki, eval … Omit for work that belongs to no venue."
                    },
                    "assign_to": {
                        "type": "string",
                        "description": "Agent id of the person who should carry it, as it appears \
                                        in list_agents. Omit to leave it to rotation over the \
                                        standing employees."
                    },
                    "event_id": {
                        "type": "string",
                        "description": "Returned by an earlier call: add this item to that goal \
                                        instead of starting a new one."
                    },
                    "declared_duration_seconds": {
                        "type": "integer",
                        "description": "How long the work declares it will take (default 3600). \
                                        Nothing ends the row at this number: the holder's lease \
                                        and the measured inter-step window decide when it stops."
                    }
                },
                "required": ["goal"]
                });
                parameters
            },
            implementation: ToolImplementation::Native(Arc::new(move |args| {
                let client = client.clone();
                let api_base = api_base.clone();
                let registry = registry.clone();
                Box::pin(async move {
                    let base = memory_base(api_base.as_deref())?;
                    let client = memory_client(client)?;
                    let filed = start_task_filing(&args, caller_agent_id().as_deref())?;

                    // Asked before the write, for the same reason the send tool
                    // asks: a name nobody holds would be handed to the rotation
                    // instead, and the caller would read "queued" as "my
                    // colleague has it".
                    if let (Some(assignee), Some(registry)) = (filed.assignee(), registry.as_ref())
                    {
                        match registry.get(assignee).await {
                            Ok(Some(_)) => {}
                            Ok(None) => {
                                return Err(SFError::Validation(format!(
                                    "no live agent named {assignee:?}, so the work would fall \
                                     to rotation rather than to the person you named"
                                )))
                            }
                            Err(e) => {
                                return Err(SFError::Agent(format!(
                                    "cannot read the agent roster, so whether {assignee:?} is \
                                     live is unknown: {e}"
                                )))
                            }
                        }
                    }

                    let url = format!("{base}/api/v1/tasks");
                    let mut request = cog_core::HttpRequest::new("POST", &url);
                    request.headers.insert(
                        "content-type".into(),
                        cog_core::contract::net::CONTENT_TYPE_JSON.into(),
                    );
                    request.body =
                        Some(serde_json::to_vec(&filed.body).map_err(SFError::Serialization)?);
                    let response = client.execute(request).await?;
                    let text = String::from_utf8_lossy(&response.body).to_string();
                    if !response.is_success() {
                        return Err(SFError::Validation(format!(
                            "the task door refused this filing (HTTP {}): {}",
                            response.status,
                            text.trim()
                        )));
                    }
                    let door_reply = serde_json::from_str::<serde_json::Value>(&text)
                        .unwrap_or_else(|e| {
                            tracing::warn!(
                                error = %e,
                                "the door's receipt is not JSON; the filed event id is the fallback"
                            );
                            serde_json::Value::Null
                        });
                    let event_id = door_reply
                        .get("event_id")
                        .and_then(|value| value.as_str())
                        .map(str::to_string)
                        .unwrap_or_else(|| filed.event_id.clone());
                    tracing::info!(
                        caller = filed.filed_by.as_deref().unwrap_or("-"),
                        event_id = %event_id,
                        task_id = %filed.task_id,
                        assignee = filed.assignee().unwrap_or("-"),
                        venue = filed.venue.as_deref().unwrap_or("-"),
                        "work item filed on the shared graph"
                    );
                    let mut receipt = serde_json::json!({
                        "filed": true,
                        "task_id": filed.task_id,
                        "event_id": event_id,
                        "venue": filed.venue,
                        "assigned_to": filed.assignee(),
                        "filed_by": filed.filed_by,
                        "door_response": serde_json::from_str::<serde_json::Value>(&text)
                            .unwrap_or(serde_json::Value::String(text)),
                    });
                    // The door answers 202: the row is queued and the graph
                    // decomposes or dispatches it from here. Saying so keeps a
                    // caller from reading "filed" as "done".
                    receipt["queued"] = serde_json::json!(true);
                    Ok(receipt)
                })
            })),
        }
    }

    /// Read the shared task ledger: what is on the board, folded into readings.
    ///
    /// `start_task` puts work on the graph; without this, an agent that filed
    /// work has no way to find out what is already queued for it, what came
    /// back, or which of its own rows nobody has picked up. Nothing else on
    /// this face answers that: the operator face's `/api/v1/tasks/list` returns
    /// the whole table in one body -- nine thousand rows and thirty-eight
    /// megabytes on 2026-11-06 -- which reads as noise rather than as a state.
    ///
    /// The answer is a folded reading, not an enumeration: counts by status, by
    /// kind crossed with status, by venue and by owner; the oldest open rows;
    /// and how many of those a worker has already taken. Reading it is how an
    /// agent decides what to do next without guessing, and how it notices that
    /// the row it filed hours ago is still sitting there.
    pub fn read_task_ledger(client: Option<Arc<dyn HttpClient>>, api_base: Option<String>) -> Tool {
        Tool {
            name: "read_task_ledger".into(),
            description: "Read the shared task ledger: how much work is on the board, in what \
                          states, in which venues, and on whose hands. The reading is folded: \
                          counts plus the oldest open rows, never the whole table. Narrow it \
                          with any of the filters; leave them out to read the whole board. \
                          `open` rows that were never taken are queue depth, rows with a \
                          `started_at` are work in flight, and `truncated` says the row list \
                          was cut to `limit` rather than being complete."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "venue": {
                        "type": "string",
                        "description": "Only work whose row carries this venue label (memory, \
                                        wiki, eval …), matched exactly."
                    },
                    "owner": {
                        "type": "string",
                        "description": "Only work on this person's hands: rows assigned to them, \
                                        or rows whose result they submitted."
                    },
                    "status": {
                        "type": "string",
                        "description": "Only rows in this state: pending, scheduled, running, \
                                        completed, failed, cancelled."
                    },
                    "kind": {
                        "type": "string",
                        "description": "Only rows of this task kind, as the ledger spells it in \
                                        by_kind_status."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "How many of the oldest open rows to bring back"
                    }
                }
            }),
            implementation: ToolImplementation::Native(Arc::new(move |args| {
                let client = client.clone();
                let api_base = api_base.clone();
                Box::pin(async move {
                    let base = memory_base(api_base.as_deref())?;
                    let client = memory_client(client)?;
                    // 条件名原样传给服务端，由那一条读自己解释：在这里先把筛选做一遍
                    // 就成了第二个定义，两处迟早对不上。
                    let mut query: Vec<String> = Vec::new();
                    for key in ["venue", "owner", "status", "kind"] {
                        if let Some(value) = optional_label(&args, key) {
                            query.push(format!("{key}={}", encode_url_component(&value)));
                        }
                    }
                    if let Some(limit) = args.get("limit").and_then(serde_json::Value::as_u64) {
                        query.push(format!("limit={limit}"));
                    }
                    let mut url = format!("{base}/api/v1/tasks/ledger");
                    if !query.is_empty() {
                        url.push('?');
                        url.push_str(&query.join("&"));
                    }
                    get_json(&client, &url).await
                })
            })),
        }
    }

    /// 等一件已经派出去的活走到终局。
    ///
    /// 与 `start_task` 成对：派活的回执里只有「已排队」，没有答案。要答案就得
    /// 等，而「等」不该是调用方自己反复读——那是调用方把一份服务端已经在维护的
    /// 状态再轮询一遍，每一次轮询之间它什么也没做成。这里发一次请求，服务端订
    /// 阅同一份任务事件流（`TaskEvent`），走到终态（完成 / 失败 / 取消）才回答；
    /// 到点也回答，但说的是「没在时限内等到」。
    ///
    /// 到点不等于对方没做完：那一行可能还在跑，也可能排在一长串活后面。所以超时
    /// 的回执里 `task_completed` 是假、`reason` 是 `timeout`，还带着此刻读到的
    /// 状态；把「没等到」读成「没做完」，等的人就会去重派一件已经在做的事。
    ///
    /// 回执不替调用方判断成败：`status` 原样交回（完成的拼法由服务端那一列定），
    /// `task_completed` 只在真走完时才真——一条失败的行不是「完成了」。
    pub fn await_task(client: Option<Arc<dyn HttpClient>>, api_base: Option<String>) -> Tool {
        Tool {
            name: "await_task".into(),
            description: "Wait for a task you filed to reach its end, and return what it \
                          ended with. The call blocks this turn for up to timeout_ms; the \
                          server subscribes to the task's lifecycle rather than being polled. \
                          On timeout `task_completed` is false and `reason` is `timeout`: no \
                          end arrived within the limit, not that the work failed."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "task_id": {
                        "type": "string",
                        "description": "The `task_id` from start_task's receipt"
                    },
                    "timeout_ms": {
                        "type": "integer",
                        "description": "Wait limit while the task runs; without it reads \
                                        the status now"
                    }
                },
                "required": ["task_id"]
            }),
            implementation: ToolImplementation::Native(Arc::new(move |args| {
                let client = client.clone();
                let api_base = api_base.clone();
                Box::pin(async move {
                    let base = memory_base(api_base.as_deref())?;
                    let client = memory_client(client)?;
                    let task_id = args["task_id"]
                        .as_str()
                        .map(str::trim)
                        .filter(|id| !id.is_empty())
                        .ok_or_else(|| {
                            SFError::Validation(
                                "await_task needs the `task_id` from start_task's receipt; \
                                 without it there is no row to wait on"
                                    .into(),
                            )
                        })?;
                    // 不说等多久就不等：请求里没有 `wait_ms`，服务端据它自己的
                    // 约定立刻回当前状态。客户端不替调用方挑默认值，也不封顶——
                    // 服务端那侧本来就有自己的上限。
                    let wait_ms = args
                        .get("timeout_ms")
                        .and_then(serde_json::Value::as_u64)
                        .filter(|ms| *ms > 0);
                    let mut url = format!("{base}/api/v1/tasks/{}", encode_url_component(task_id));
                    if let Some(wait_ms) = wait_ms {
                        url.push_str(&format!("?wait_ms={wait_ms}"));
                    }
                    let mut request = cog_core::HttpRequest::new("GET", &url);
                    // 客户端自己的超时跟调用方给的等待窗口一样长：到点时先由服务端
                    // 回答「没等到」，客户端这边跟着断开只会把同一句话读成一次网络
                    // 失败。没说等多久时，请求按普通读的时限走。
                    request.timeout_secs =
                        wait_ms.map(|wait_ms| wait_ms.div_ceil(MILLIS_PER_SECOND));
                    let response = client.execute(request).await?;
                    let text = String::from_utf8_lossy(&response.body).to_string();
                    if !response.is_success() {
                        return Err(SFError::Validation(format!(
                            "the task read refused this wait (HTTP {}): {}",
                            response.status,
                            text.trim()
                        )));
                    }
                    let view: serde_json::Value =
                        serde_json::from_str(&text).map_err(SFError::Serialization)?;
                    let status_word = view.get("status").and_then(serde_json::Value::as_str);
                    let status = status_word.and_then(cog_core::TaskStatus::parse);
                    let completed = task_completed(status);
                    let ended = completed || task_reached_an_end(status);
                    let mut receipt = serde_json::json!({
                        "task_id": task_id,
                        "status": status_word,
                        "task_completed": completed,
                        "result": view.get("result").cloned().unwrap_or(serde_json::Value::Null),
                        "error": view.get("error").cloned().unwrap_or(serde_json::Value::Null),
                        "agent_id": view.get("agent_id").cloned().unwrap_or(serde_json::Value::Null),
                        "waited_ms": wait_ms,
                    });
                    if !ended {
                        receipt["reason"] = serde_json::json!("timeout");
                        receipt["hint"] = serde_json::json!(
                            "no end arrived within the limit; the row may still be running \
                             or still queued. Ask again, or read the ledger, rather than \
                             filing the same work a second time"
                        );
                    }
                    Ok(receipt)
                })
            })),
        }
    }

    /// 这一行走完了吗。失败与取消也是终局，但它们不是「完成」——两句话分开，
    /// 因为等的人拿到之后要做的事不同：完成是去用结果，失败是去看原因。
    fn task_completed(status: Option<cog_core::TaskStatus>) -> bool {
        status == Some(cog_core::TaskStatus::Completed)
    }

    /// 这一行还有没有可能再变：完成、失败、取消都不会再变。
    fn task_reached_an_end(status: Option<cog_core::TaskStatus>) -> bool {
        matches!(
            status,
            Some(cog_core::TaskStatus::Completed)
                | Some(cog_core::TaskStatus::Failed)
                | Some(cog_core::TaskStatus::Cancelled)
        )
    }

    /// 子任务要用的那一组东西：模型、配置、工具表、权限、名册、身份与账。
    ///
    /// 打成一条结构而不是七个参数：这七样是同一个决定——「这条分解在谁名下、
    /// 按什么规矩跑」。分行传的话，某一个构造点漏掉其中一样也不会报错，它只是
    /// 让子任务的花销记不进这段会话、或者让它在一个名册上没有的 id 下动手。
    pub struct SubagentWiring {
        /// 子任务答话用的模型。`None` 是「这个部署没有可交给子任务的客户端」。
        pub llm: Option<Arc<dyn cog_core::LlmClient>>,
        /// 父这一轮的配置（窗口、轮次天花板）：一对父子在同一个窗口上想事。
        pub template: cog_core::RuntimeConfig,
        /// 父表在这只工具装进来**之前**的那一份副本。
        pub tools: Option<Arc<ToolRegistry>>,
        /// 父这一轮的名册：子任务读到的是父那一行，不是新的人。
        pub roster: Option<Arc<dyn cog_core::AgentRegistry>>,
        /// 这一轮记在谁头上；空串是「这条连接没有身份」。
        pub owner: String,
        /// 这一段会话的号：子任务的花销按它折叠进会话合计。
        pub session: String,
        /// 按 `unit_of_work` 取「看过哪些文件」的读口。`None` 时不报清单——
        /// 不报与报空在读数上要分得开，所以交回值里那一格是 `null` 而不是 `[]`。
        pub files_seen: Option<Arc<dyn crate::subagent_files::FilesSeen>>,
    }

    /// 一个独立上下文的子任务：把一句话交给一条新的循环，拿回它的最终产出。
    ///
    /// 与另外两条路分开：
    ///
    /// - `send_to_agent` 是给**平级同事**发消息：对方是另一个人，有自己的收件箱与
    ///   生命周期，回不回、什么时候回都不由这一次调用决定；
    /// - `start_task` 是往**共享任务图**上挂活：那一行从此属于所有人，结果落在图
    ///   上，要等就得等那条边；
    /// - `spawn_subagent` 是**这一次调用的内部分解**：子任务只看见你交给它那一句
    ///   话（父会话的历史一条也不进去），它的产出以这一次工具调用的结果直接回来。
    ///   父与子的上下文因此是隔离的：子任务读了几十万 token 的中间过程不会挤占
    ///   父会话的窗口，父会话只收到最后那一份。
    ///
    /// 子任务的工具表是**父表在这一刻的副本**（`fork`：沙箱后端、护栏、插件源都
    /// 跟着走），而且是在装上这只工具**之前**复制的——子任务手上没有
    /// `spawn_subagent`，所以父子深度就是一。这是刻意的界：没有它，一层写错的
    /// 递归就能把一个进程的所有并发与预算都吃进去，而失败的那一侧只会看见「很慢」。
    ///
    /// 配置（窗口、轮次天花板）取自父这一轮的配置，不在这里另写一组数：一对父子
    /// 在同一个窗口上想事，读的人不需要再问「子任务为什么只看到一半」。
    pub fn spawn_subagent(wiring: SubagentWiring) -> Tool {
        Tool {
            name: "spawn_subagent".into(),
            description: "Hand one self-contained piece of work to a fresh context and get its \
                          answer back as this call's result. The child sees only the task text \
                          you pass here -- none of this conversation's history, none of what \
                          you have read so far. The child answers once, and that answer is what \
                          comes back. It cannot spawn children of its own."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "task": {
                        "type": "string",
                        "description": "Everything the child needs to know, stated in full: it \
                                        cannot see what you have seen. End it with what to \
                                        return -- the answer, the finding, the file and lines."
                    }
                },
                "required": ["task"]
            }),
            implementation: ToolImplementation::Native(Arc::new(move |args| {
                let llm = wiring.llm.clone();
                let template = wiring.template.clone();
                let tools = wiring.tools.clone();
                let roster = wiring.roster.clone();
                let owner = wiring.owner.clone();
                let session = wiring.session.clone();
                let files_seen = wiring.files_seen.clone();
                Box::pin(async move {
                    let task = args
                        .get("task")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if task.is_empty() {
                        return Err(SFError::Validation(
                            "a subagent needs the task stated in full; it sees nothing else".into(),
                        ));
                    }
                    let Some(llm) = llm else {
                        return Err(SFError::Agent(
                            "this deployment has no model client for a child run".into(),
                        ));
                    };
                    let Some(tools) = tools else {
                        return Err(SFError::Agent(
                            "this run has no tool table to hand a child".into(),
                        ));
                    };
                    // 子任务的事件这一侧不读：它说的是子任务内部的进度，父会话要的
                    // 是最后那一份。管道仍要有人排空——循环往一条没人读的管道里写，
                    // 写满之后就会停在那里，而屏幕上只会显示「很慢」。
                    let (events, mut received) = tokio::sync::mpsc::channel(SUBAGENT_EVENT_BUFFER);
                    let drain =
                        tokio::spawn(async move { while received.recv().await.is_some() {} });
                    // 子任务有自己的一趟工作身份：文件清单按它取。多个子任务共用一个
                    // 身份会把彼此的清单混在一起，而那是「谁看过什么」最不该含糊的一格。
                    // 身份在建循环之前定：工具调用写事件时用的就是这个 agent_id。
                    let unit = format!(
                        "{}-sub-{}",
                        template.agent_id,
                        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
                    );
                    let mut child_template = template.clone();
                    child_template.agent_id = unit.clone();
                    let mut child = crate::AgentRuntime::new(child_template, events)
                        .with_tools(tools.fork())
                        // 这一发的钱记在同一段会话名下：会话合计是按这一列折叠出来
                        // 的，子任务不挂这一格，那几发只数得进按人 / 按环境的总数，
                        // 屏幕上「这段会话花了多少」就会比它下面每一轮加起来少。
                        .with_call_session(session)
                        // 没有身份的连接不声明人：编一个名字会读成真有人花过这笔钱。
                        .with_call_identity(owner, cog_core::LlmOrigin::Interactive.as_str());
                    // 名册交给子任务：它要读到自己那一行（工号与名字）才答得出
                    // 「我是谁」，而这一行属于父这一轮持有的租约，不是新的人。
                    if let Some(roster) = roster {
                        child = child.with_roster(roster);
                    }
                    let outcome = child
                        .run_conversation(vec![cog_core::Message::user(task)], llm.as_ref())
                        .await;
                    drain.abort();
                    let value = outcome?;
                    // 子任务的交付物与父的一轮同形：`reply` 是它说出口的那一句。
                    // 拿不到 `reply` 时整份交回去——一个有结构的答案比丢掉它好。
                    let answer = value.get("reply").cloned().unwrap_or_else(|| value.clone());
                    // 「看过哪些文件」从子任务自己的 tool_call 事实里取；没接读口时是
                    // `null` 而不是 `[]`——「这个部署没接读口」与「这一趟没看过文件」
                    // 是两件事，用 `[]` 写前者会让后者永远读成零。
                    let files = match files_seen.as_ref() {
                        Some(port) => match port.files_for(&unit).await {
                            Ok(list) => serde_json::json!(list),
                            Err(e) => {
                                tracing::warn!(
                                    unit = %unit,
                                    error = %e,
                                    "子任务看过哪些文件读不出来；交回值里这一格留空"
                                );
                                serde_json::Value::Null
                            }
                        },
                        None => serde_json::Value::Null,
                    };
                    Ok(serde_json::json!({
                        "subagent": true,
                        "result": answer,
                        "files": files,
                        "usage": value.get("usage").cloned().unwrap_or(serde_json::Value::Null),
                    }))
                })
            })),
        }
    }

    /// What a `start_task` call turns into, decided without an HTTP client.
    ///
    /// Kept apart from the tool body so the shape of a filing is assertable:
    /// one row, its type, the acceptance copied into the input at the key the
    /// door reads, and the venue when the caller named one. These are the
    /// properties that decide whether the row can run at all, and they should
    /// be testable before anything is on a wire.
    struct StartTaskFiling {
        body: serde_json::Value,
        event_id: String,
        task_id: String,
        venue: Option<String>,
        filed_by: Option<String>,
        assignee: Option<String>,
    }

    impl StartTaskFiling {
        fn assignee(&self) -> Option<&str> {
            self.assignee.as_deref()
        }
    }

    /// Read one optional label off the arguments: trimmed, and a blank one is
    /// the absence it looks like rather than a value made of spaces.
    fn optional_label(args: &serde_json::Value, key: &str) -> Option<String> {
        args.get(key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }

    fn start_task_filing(
        args: &serde_json::Value,
        caller: Option<&str>,
    ) -> SFResult<StartTaskFiling> {
        let goal = args
            .get("goal")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|goal| !goal.is_empty())
            .ok_or_else(|| {
                SFError::Validation(
                    "start_task needs a `goal`: whoever takes the row reads it as the work".into(),
                )
            })?;
        let venue = optional_label(args, "venue");
        let assignee = optional_label(args, "assign_to");
        // 一次提交的根任务就是它的目标：没有第四个 id。续交时用调用方给的
        // 根任务 id；新交时根任务就是这一行自己的 id。
        let task_id = format!("work-{}", uuid::Uuid::new_v4());
        let event_id = optional_label(args, "event_id").unwrap_or_else(|| task_id.clone());
        // Zero is refused rather than read as "no limit": the number is the
        // declaration a reader sizes its own patience from, so a zero would
        // hand every reader the smallest budget there is while the caller read
        // a success.
        let declared_duration_seconds = match args.get("declared_duration_seconds") {
            Some(value) => value.as_u64().filter(|secs| *secs > 0).ok_or_else(|| {
                SFError::Validation(
                    "`declared_duration_seconds` has to be a positive whole number of seconds"
                        .into(),
                )
            })?,
            None => DEFAULT_WORK_ITEM_DECLARED_SECS,
        };
        // The row has to land in the workspace the platform reads, and the
        // loops run in a process that is not told it by any config section it
        // owns. The deployment sets nothing, which is why the fallback is the
        // same name the memory namespace defaults to rather than an empty
        // string: an empty workspace is a row no listing matches.
        let workspace = std::env::var(cog_core::env::WORKSPACE_ID)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_MEMORY_NAMESPACE.to_string());

        let mut input = serde_json::json!({
            "goal": goal,
            "task": goal,
        });
        if let Some(assignee) = assignee.as_deref() {
            input["agent_id"] = serde_json::json!(assignee);
        }
        // 谁提的：与 A2A 同一种写法（`origin`），读面不必按入口分叉。空串是
        // 「这条连接没有身份」，不是编一个匿名的人。
        input["origin"] = serde_json::json!({
            "source": "internal_tool",
            "said_by": caller.unwrap_or_default(),
            "addressed_to": assignee.clone().unwrap_or_default(),
        });
        // 三格是这次的活的终态、现在、差距。缺一格就不写：把两格写进去，
        // 读的人会以为第三格是「没有差距」，而它只是没人写。
        let mut cells: Option<(String, String, String)> = None;
        match (
            optional_label(args, "terminal"),
            optional_label(args, "now"),
            optional_label(args, "gap"),
        ) {
            (None, None, None) => {}
            (Some(terminal), Some(now), Some(gap)) => {
                cells = Some((terminal, now, gap));
            }
            _ => {
                return Err(SFError::Validation(
                    "terminal, now and gap must be supplied together: two cells cannot say what \
                     the third would have said"
                        .into(),
                ))
            }
        }
        // 交上去的就是 `Task` 自己：行的形状与请求体只在契约层拼一次，
        // 三个入口交出同一个结构体，读的人不必按入口分叉。
        let mut task =
            cog_core::Task::new(&task_id, cog_core::TaskType::Custom("work".into()), input);
        if let Some((terminal, now, gap)) = cells {
            task = task.with_cells(terminal, now, gap);
        } else {
            // 宁多毋漏：说不清终态也照交，行上留一句缺什么，发现环来接手。
            task.note_missing_terminal();
        }
        task.declared_duration_seconds = declared_duration_seconds;
        task.agent_id = assignee.clone();
        task.venue = venue.clone();
        task.action_planner_meta = Some(cog_core::ActionPlannerMeta {
            verified: true,
            version: None,
            note: None,
            source: Some(cog_core::ActionPlannerSource::UserProvided),
            confidence: None,
            timestamp: Some(chrono::Utc::now()),
        });
        let body = cog_core::contract::task_door::task_door_body(&workspace, vec![task]);
        Ok(StartTaskFiling {
            body,
            event_id,
            task_id,
            venue,
            filed_by: caller.map(str::to_string),
            assignee,
        })
    }

    /// The consumer group a waiting ask reads its reply with.
    ///
    /// One name for every ask, because each ask owns its own stream: the group
    /// is the reader, and a stream with exactly one reader in the whole
    /// deployment does not need a second identity.
    const ASK_GROUP: &str = "asker";

    /// The stream one ask waits on, named by the ask itself.
    ///
    /// The name *is* the correlation. A reply carries nothing that says which
    /// question it answers, so two questions sharing a stream would leave the
    /// reader unable to tell the answers apart. Giving each ask its own stream
    /// makes the correlation a property of the address instead of a field the
    /// reply must carry and every producer must remember to fill in.
    ///
    /// Process id, wall clock and a counter together, because no one of them
    /// is unique alone: the counter restarts at zero with the process, the
    /// clock collides inside a tick, and the process id is reused.
    fn ask_reply_stream() -> String {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        format!(
            "orchestrator:reply:{}:{:x}:{}",
            std::process::id(),
            nanos,
            NEXT.fetch_add(1, Ordering::Relaxed)
        )
    }

    /// Ends a reply stream the wait never got to end, and counts the ask.
    ///
    /// `wait_for_reply` closes the stream on every path it *reaches*. A
    /// cancelled turn reaches none of them: the future is dropped at whatever
    /// `.await` it was parked on, so the `close_reply_stream` at the end never
    /// runs and the key stays in the backend with its consumer group and
    /// nothing left to read it. The same is true of the `?` returns between
    /// the group's creation and the wait — a publish that fails leaves the
    /// stream behind just as surely.
    ///
    /// A guard is the only construct that runs on both. It is armed when the
    /// key starts existing and disarmed when the wait has done its own
    /// cleanup, so its `Drop` fires exactly on the paths that skip that
    /// cleanup. The delete is spawned rather than awaited because `Drop`
    /// cannot wait: the runtime is still up (a drop only happens inside one),
    /// and a delete that fails is the same orphaned key the wait itself
    /// tolerates and logs.
    ///
    /// The ask is counted as `abandoned` here, not by the wait: the wait's
    /// outcomes all mean the caller got an answer or ran out of patience, and
    /// neither is what happened. Only a drop *after* the wait began is booked
    /// that way: a publish that failed never became an ask, so its caller has
    /// an error in hand and there is no question to count -- the stream it had
    /// already opened is cleaned up all the same.
    struct ReplyStreamGuard {
        backend: std::sync::Arc<dyn cog_core::MessageBackend>,
        stream: String,
        armed: bool,
        waiting: bool,
    }

    impl ReplyStreamGuard {
        fn new(backend: std::sync::Arc<dyn cog_core::MessageBackend>, stream: &str) -> Self {
            Self {
                backend,
                stream: stream.to_string(),
                armed: true,
                waiting: false,
            }
        }

        /// The question is on the wire and the caller is now waiting for it.
        fn begin_wait(&mut self) {
            self.waiting = true;
        }

        /// The wait has already deleted the stream; do not delete it twice.
        fn disarm(&mut self) {
            self.armed = false;
        }
    }

    impl Drop for ReplyStreamGuard {
        fn drop(&mut self) {
            if !self.armed {
                return;
            }
            if self.waiting {
                crate::observable::global_observable().record_inbox_ask("abandoned");
            }
            let backend = self.backend.clone();
            let stream = self.stream.clone();
            match tokio::runtime::Handle::try_current() {
                Ok(handle) => {
                    handle.spawn(async move {
                        backend.stop_stream(&stream, ASK_GROUP).await;
                        if let Err(e) = backend.delete_stream(&stream).await {
                            tracing::warn!(
                                stream = %stream,
                                error = %e,
                                "an abandoned ask left its reply stream behind: this \
                                 backend cannot delete streams"
                            );
                        }
                    });
                }
                Err(_) => tracing::warn!(
                    stream = %self.stream,
                    "an abandoned ask could not be reaped: no runtime to close its reply stream"
                ),
            }
        }
    }

    /// What one wait produced: how it ended, what came back, and how long it
    /// held the caller's turn.
    struct Waited {
        outcome: &'static str,
        reply: Option<serde_json::Value>,
        waited: Duration,
    }

    /// Wait for the first frame on a reply stream opened for this ask, then
    /// give the stream back.
    ///
    /// The stream is deleted on every path — answered, timed out, closed — so
    /// a request-scoped stream is bounded by the asks in flight rather than by
    /// every ask ever made. Nothing else in the backend contract removes an
    /// entry, which is what makes this the only cleanup there is.
    ///
    /// A timeout is reported, not raised. The instruction was published and
    /// the target may still be running it, so turning the wait into a tool
    /// error would tell the caller its send failed when what ran out was only
    /// the waiting.
    async fn wait_for_reply(
        backend: &dyn cog_core::MessageBackend,
        stream: &str,
        reader: &mut cog_core::MessageStream,
        timeout_ms: u64,
    ) -> Waited {
        let started = std::time::Instant::now();
        let timeout = Duration::from_millis(timeout_ms);
        // wall: 等=子智能体的下一段答复 / 等不到=按超时收尾，这一问放弃 / 续跑=能，调用方再问一次
        let first = tokio::time::timeout(timeout, reader.next()).await;
        let waited = started.elapsed();

        let mut outcome = "timeout";
        let mut reply = None;
        match first {
            Ok(Some(Ok((id, payload)))) => {
                if let Err(e) = backend
                    .ack(stream, ASK_GROUP, std::slice::from_ref(&id))
                    .await
                {
                    tracing::warn!(stream = %stream, error = %e, "reply acked with an error");
                }
                // The target's answer is the result of its run, which is JSON
                // by construction; a backend or build that published something
                // else still answered, so the bytes are returned rather than
                // the whole ask being called a failure.
                reply = Some(serde_json::from_slice(&payload).unwrap_or_else(|_| {
                    serde_json::Value::String(String::from_utf8_lossy(&payload).into_owned())
                }));
                outcome = "replied";
            }
            Ok(Some(Err(e))) => {
                outcome = "stream_error";
                tracing::warn!(stream = %stream, error = %e, "reply stream failed while waiting");
            }
            Ok(None) => {
                // Closed before an answer arrived. Not a timeout: the wait did
                // not run out, the channel went away under it.
                outcome = "stream_error";
            }
            Err(_elapsed) => {}
        }

        close_reply_stream(backend, stream).await;
        Waited {
            outcome,
            reply,
            waited,
        }
    }

    /// End the read loop and drop the stream, best effort.
    ///
    /// The delete error is logged and swallowed: the caller already has its
    /// answer or its timeout, and cleanup that failed is a key left behind,
    /// not a reason to turn a completed ask into an error.
    async fn close_reply_stream(backend: &dyn cog_core::MessageBackend, stream: &str) {
        backend.stop_stream(stream, ASK_GROUP).await;
        if let Err(e) = backend.delete_stream(stream).await {
            tracing::warn!(
                stream = %stream,
                error = %e,
                "reply stream left behind: this backend cannot delete streams"
            );
        }
    }

    /// 这些工具的答案取决于「我脚下的那棵树现在长什么样」，所以它们在员工自己
    /// 的工作树里执行，不在主进程的树上。
    ///
    /// 搜索、`git status/diff`、打补丁若在本进程跑，读到的是一份与调用者无关的
    /// 源码，而结果看起来完全正常——这是最坏的一种错：它对得上问题，只是对不上
    /// 那棵树。所以它们与 `run_command` 走同一个后端、同一份身份：这一轮接的活
    /// 选树，没有活时才是 agent id 自己那棵（见 [`cog_core::checkout_lane`]）。
    ///
    /// 后端缺席时工具照常注册、调用时报出缺的那一层。把工具从表里拿掉，「这个
    /// 进程没有执行器」就会读成「没有搜索」——两者该做的补救完全不同。
    #[derive(Clone)]
    pub struct SandboxTools {
        backend: Option<Arc<dyn SandboxBackend>>,
    }

    impl SandboxTools {
        pub fn new(backend: Option<Arc<dyn SandboxBackend>>) -> Self {
            Self { backend }
        }
    }

    /// 一条命令在员工树下跑完的完整结果。
    struct ShellReply {
        stdout: String,
        stderr: String,
        code: i32,
        workdir: Option<String>,
    }

    /// 在员工自己的工作树里跑一条命令。
    ///
    /// 与 `run_command` 的差别只在命令由工具自己拼：身份那一侧两者一样，否则
    /// 同一次运行里 `grep` 搜的树和 `run_command` 写进去的树会是两棵。
    async fn run_in_checkout(
        tools: &SandboxTools,
        tool: &str,
        command: String,
    ) -> SFResult<ShellReply> {
        let backend = tools.backend.clone().ok_or_else(|| {
            SFError::Agent(format!(
                "SandboxBackend not configured for {tool}: this process holds no executor, so \
                 there is no checkout to run it in"
            ))
        })?;
        let caller = caller_agent_id();
        // 归属与选树各取一处已有的派生：任务号用 `sandbox_task_id`（与 shell
        // 工具同一个口径：有调用者就是它的车道，没有就是一次性的无主名字），
        // agent id 决定落在哪棵树。两边各拼一遍会让同一次运行里搜索与命令报出
        // 两个不同的归属。
        let task_id = sandbox_task_id(None);
        let agent_id = caller.unwrap_or_else(|| format!("unscoped-tool-{tool}"));
        let req = SandboxRequest {
            task_id,
            agent_id,
            payload: SandboxPayload::Command { command },
            input: serde_json::Value::Null,
            limits: Default::default(),
        };
        let result = backend.execute(&req).await?;
        Ok(ShellReply {
            stdout: result.stdout,
            stderr: result.stderr,
            code: result.exit_code,
            workdir: result.workdir,
        })
    }

    /// 把一段文本安全地放进 `sh -c` 的命令行：单引号里什么都不展开，文本里
    /// 的单引号自己闭合再打开。
    ///
    /// 不用双引号：`$`、反引号、反斜杠在双引号里仍然有含义，而调用方给的
    /// 是搜索词的原文，不是 shell 程序。
    fn sh_quote(text: &str) -> String {
        format!("'{}'", text.replace('\'', r"'\''"))
    }

    /// 一张待办清单最多几行。
    // cap: fixed — 清单是给这一轮运行看的；再长就不是清单而是账，而账在别处
    // keep: 删掉后清单无界，一次运行把整本账塞进提示，白花 token；由「清单只给这一轮看」兜住
    const TODO_MAX_ITEMS: usize = 50;

    /// 进程里同时留几张清单。
    // cap: fixed — 清单的寿命是一轮运行；留着不再动的那几张只是内存，不服务任何人
    // keep: 删掉后不再动的清单一直占内存；由「清单寿命是一轮运行」兜住
    const TODO_MAX_LISTS: usize = 64;

    /// 调用方自己说的一次要几条；没说就是不设条数界。
    ///
    /// 平台不替它拍一个条数上限：能回多少由运行时把整条结果裁进窗口那一步
    /// 决定（并归档全文、给出引用）。调用方说「只要这么多」时照办——那是一个
    /// 具体的请求，不是平台替它做的决定。
    fn asked_entries(args: &serde_json::Value) -> Option<usize> {
        args.get("max_results")
            .and_then(|v| v.as_u64())
            .map(|n| (n as usize).max(1))
    }

    /// 拼一条 `grep -rnI` 命令。
    ///
    /// 命令里不接 `head`：截断只有一个地方做——运行时把结果裁进上下文那一
    /// 步，它同时把全文归档成一条引用。工具这边先截一刀，被截掉的尾部就
    /// 再也没人见过，归档到的也只是截过的那份。
    fn grep_command(
        pattern: &str,
        path: &str,
        include: Option<&str>,
        fixed: bool,
        ignore_case: bool,
    ) -> String {
        // `.git` 是仓库自己的账本，不是这棵树的内容：搜进去只会把配置、日志
        // 与最近一次提交说明混进结果里。
        let mut command = String::from("grep -rnI --exclude-dir=.git");
        if fixed {
            command.push_str(" -F");
        }
        if ignore_case {
            command.push_str(" -i");
        }
        if let Some(include) = include {
            command.push_str(&format!(" --include={}", sh_quote(include)));
        }
        command.push_str(&format!(" -e {} -- {}", sh_quote(pattern), sh_quote(path)));
        command
    }

    /// 把 `path:line:text` 拆成三段。路径里可能带冒号，所以找的是「冒号后面
    /// 全是数字再接一个冒号」的那个位置，而不是第一个冒号。
    ///
    /// `grep -r ... .` 回的是以 `./` 开头的路径；去掉它，因为模型拿到的路径
    /// 是相对检出根的，而 `./src/a.rs` 与 `src/a.rs` 在它眼里是两个字符串。
    fn split_grep_line(line: &str) -> Option<(String, u64, String)> {
        for (index, ch) in line.char_indices() {
            if ch != ':' {
                continue;
            }
            let rest = &line[index + 1..];
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if digits.is_empty() {
                continue;
            }
            if let Some(text) = rest[digits.len()..].strip_prefix(':') {
                let number = digits.parse().ok()?;
                let path = &line[..index];
                let path = path.strip_prefix("./").unwrap_or(path);
                return Some((path.to_string(), number, text.to_string()));
            }
        }
        None
    }

    pub fn grep(tools: SandboxTools) -> Tool {
        Tool {
            name: "grep".into(),
            description: "Search the files under the checkout for a regular expression and get \
                          the matching lines back as `path:line:text`, the shape `grep -rn` \
                          prints. Binary files and `.git` are skipped. `max_results` caps the \
                          lines; without it the whole result comes back."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "pattern": {
                        "type": "string",
                        "description": "Extended regular expression, as grep reads it; set fixed to search for the literal text instead"
                    },
                    "path": {
                        "type": "string",
                        "description": "Directory or file to search, relative to the checkout root; defaults to the whole checkout"
                    },
                    "include": {
                        "type": "string",
                        "description": "Only search files whose name matches this glob, e.g. \"*.rs\""
                    },
                    "fixed": {
                        "type": "boolean",
                        "description": "Treat the pattern as literal text rather than a regular expression"
                    },
                    "ignore_case": {
                        "type": "boolean",
                        "description": "Match case-insensitively"
                    },
                    "max_results": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "How many matching lines to return at most"
                    }
                },
                "required": ["pattern"]
            }),
            implementation: ToolImplementation::Native(Arc::new(move |args| {
                let tools = tools.clone();
                Box::pin(async move {
                    let pattern = args["pattern"]
                        .as_str()
                        .ok_or_else(|| SFError::Validation("pattern required".into()))?;
                    let path = args["path"].as_str().unwrap_or(".");
                    let include = args["include"].as_str();
                    let fixed = args["fixed"].as_bool().unwrap_or(false);
                    let ignore_case = args["ignore_case"].as_bool().unwrap_or(false);
                    let command = grep_command(pattern, path, include, fixed, ignore_case);
                    let reply = run_in_checkout(&tools, "grep", command).await?;
                    let mut lines: Vec<&str> = reply.stdout.lines().collect();
                    // 工具不截：整份答案原样交出去。超出一页的部分由运行时
                    // 裁进上下文，先把全文归档、再在标记里给出引用——在工具这
                    // 里先截一刀，被截掉的尾部就再也没人见过。
                    let mut truncated = false;
                    if let Some(asked) = asked_entries(&args) {
                        if lines.len() > asked {
                            lines.truncate(asked);
                            truncated = true;
                        }
                    }
                    let mut out = serde_json::json!({
                        "matches": lines,
                        "truncated": truncated,
                    });
                    if !reply.stderr.trim().is_empty() {
                        out["stderr"] = serde_json::json!(reply.stderr);
                    }
                    if let Some(workdir) = reply.workdir {
                        out["workdir"] = serde_json::json!(workdir);
                    }
                    Ok(out)
                })
            })),
        }
    }

    pub fn search_code(tools: SandboxTools) -> Tool {
        Tool {
            name: "search_code".into(),
            description: "Search the checkout for a regular expression and get the matches as \
                          structured entries: one per match, each with the file, the line number \
                          and the line's text. Files are searched from the checkout root; binary \
                          files and `.git` are skipped."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Extended regular expression to search for"
                    },
                    "path": {
                        "type": "string",
                        "description": "Directory or file to search, relative to the checkout root; defaults to the whole checkout"
                    },
                    "include": {
                        "type": "string",
                        "description": "Only search files whose name matches this glob, e.g. \"*.rs\""
                    },
                    "max_results": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "How many matches to return at most"
                    }
                },
                "required": ["query"]
            }),
            implementation: ToolImplementation::Native(Arc::new(move |args| {
                let tools = tools.clone();
                Box::pin(async move {
                    let query = args["query"]
                        .as_str()
                        .ok_or_else(|| SFError::Validation("query required".into()))?;
                    let path = args["path"].as_str().unwrap_or(".");
                    let include = args["include"].as_str();
                    let command = grep_command(query, path, include, false, false);
                    let reply = run_in_checkout(&tools, "search_code", command).await?;
                    let lines: Vec<&str> = reply.stdout.lines().collect();
                    // 同上：整份答案原样交出去，截断只由运行时那一步做。
                    let mut truncated = false;
                    let mut matches: Vec<serde_json::Value> = lines
                        .iter()
                        .filter_map(|line| {
                            let (path, line_number, text) = split_grep_line(line)?;
                            Some(serde_json::json!({
                                "path": path,
                                "line": line_number,
                                "text": text,
                            }))
                        })
                        .collect();
                    if let Some(asked) = asked_entries(&args) {
                        if matches.len() > asked {
                            matches.truncate(asked);
                            truncated = true;
                        }
                    }
                    let mut out = serde_json::json!({
                        "matches": matches,
                        "truncated": truncated,
                    });
                    if !reply.stderr.trim().is_empty() {
                        out["stderr"] = serde_json::json!(reply.stderr);
                    }
                    if let Some(workdir) = reply.workdir {
                        out["workdir"] = serde_json::json!(workdir);
                    }
                    Ok(out)
                })
            })),
        }
    }

    /// 一个路径是不是匹配这条 glob。
    ///
    /// 只有三种通配：`?` 一个非 `/` 字符、`*` 一段非 `/` 字符、`**` 任意字符
    /// （含 `/`），`**/` 还可以匹配零个目录——所以 `**/*.rs` 既匹配 `a.rs` 也
    /// 匹配 `src/a.rs`。模式对的是从检出根算起的整条路径，`*.rs` 只匹配根下的
    /// 文件；这是 glob 的通行语义，也是「为什么它没找到 src 里的文件」最常见的
    /// 那个误解，所以工具描述里写明。
    fn glob_matches(pattern: &str, path: &str) -> bool {
        let pattern: Vec<char> = pattern.chars().collect();
        let path: Vec<char> = path.chars().collect();
        let mut memo: HashMap<(usize, usize), bool> = HashMap::new();
        fn walk(
            pattern: &[char],
            path: &[char],
            i: usize,
            j: usize,
            memo: &mut HashMap<(usize, usize), bool>,
        ) -> bool {
            if let Some(hit) = memo.get(&(i, j)) {
                return *hit;
            }
            let answer = if i == pattern.len() {
                j == path.len()
            } else if pattern[i] == '*' && pattern.get(i + 1) == Some(&'*') {
                if pattern.get(i + 2) == Some(&'/') {
                    // `**/`：零个目录，或者吃掉任意一段直到某个 `/`（含它）。
                    walk(pattern, path, i + 3, j, memo)
                        || (j..path.len())
                            .any(|k| path[k] == '/' && walk(pattern, path, i + 3, k + 1, memo))
                } else {
                    walk(pattern, path, i + 2, j, memo)
                        || (j < path.len() && walk(pattern, path, i, j + 1, memo))
                }
            } else if pattern[i] == '*' {
                walk(pattern, path, i + 1, j, memo)
                    || (j < path.len() && path[j] != '/' && walk(pattern, path, i, j + 1, memo))
            } else if pattern[i] == '?' {
                j < path.len() && path[j] != '/' && walk(pattern, path, i + 1, j + 1, memo)
            } else {
                j < path.len() && path[j] == pattern[i] && walk(pattern, path, i + 1, j + 1, memo)
            };
            memo.insert((i, j), answer);
            answer
        }
        walk(&pattern, &path, 0, 0, &mut memo)
    }

    pub fn glob(tools: SandboxTools) -> Tool {
        Tool {
            name: "glob".into(),
            description: "List the files in the checkout whose path matches a glob: `?` is one \
                          character, `*` is any run of characters within one path segment, and \
                          `**` crosses directories (`**/*.rs` matches `a.rs` and `src/a.rs`). \
                          Patterns are matched against the whole path from the checkout root, so \
                          `*.rs` names only files at the top. Tracked files and untracked files \
                          that git does not ignore are both listed; ignored ones are not."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "pattern": {
                        "type": "string",
                        "description": "Glob to match against paths relative to the checkout root, e.g. \"crates/**/tests/*.rs\""
                    },
                    "max_results": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "How many paths to return at most"
                    }
                },
                "required": ["pattern"]
            }),
            implementation: ToolImplementation::Native(Arc::new(move |args| {
                let tools = tools.clone();
                Box::pin(async move {
                    let pattern = args["pattern"]
                        .as_str()
                        .ok_or_else(|| SFError::Validation("pattern required".into()))?;
                    let reply = run_in_checkout(
                        &tools,
                        "glob",
                        "git ls-files --cached --others --exclude-standard".to_string(),
                    )
                    .await?;
                    if reply.code != 0 {
                        return Err(SFError::Agent(format!(
                            "listing the checkout failed: {}",
                            reply.stderr.trim()
                        )));
                    }
                    let mut paths: Vec<&str> = reply
                        .stdout
                        .lines()
                        .filter(|path| glob_matches(pattern, path))
                        .collect();
                    paths.sort_unstable();
                    let mut truncated = false;
                    if let Some(asked) = asked_entries(&args) {
                        if paths.len() > asked {
                            paths.truncate(asked);
                            truncated = true;
                        }
                    }
                    let mut out = serde_json::json!({
                        "paths": paths,
                        "truncated": truncated,
                    });
                    if let Some(workdir) = reply.workdir {
                        out["workdir"] = serde_json::json!(workdir);
                    }
                    Ok(out)
                })
            })),
        }
    }

    pub fn git_status(tools: SandboxTools) -> Tool {
        Tool {
            name: "git_status".into(),
            description: "Show the checkout's branch and what has changed in it, in the short \
                          form: one line per changed path, `??` for files git is not tracking, \
                          and the first line names the branch."
                .into(),
            parameters: serde_json::json!({ "type": "object", "properties": {} }),
            implementation: ToolImplementation::Native(Arc::new(move |_args| {
                let tools = tools.clone();
                Box::pin(async move {
                    let reply = run_in_checkout(
                        &tools,
                        "git_status",
                        "git status --short --branch".to_string(),
                    )
                    .await?;
                    if reply.code != 0 {
                        return Err(SFError::Agent(format!(
                            "git status failed: {}",
                            reply.stderr.trim()
                        )));
                    }
                    let mut out = serde_json::json!({ "status": reply.stdout });
                    if let Some(workdir) = reply.workdir {
                        out["workdir"] = serde_json::json!(workdir);
                    }
                    Ok(out)
                })
            })),
        }
    }

    pub fn git_diff(tools: SandboxTools) -> Tool {
        Tool {
            name: "git_diff".into(),
            description: "Show what changed in the checkout as a unified diff. By default it \
                          compares the working tree to the last commit; set staged to show \
                          what a commit would record instead, and stat for the one-line-per-file \
                          summary."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "staged": {
                        "type": "boolean",
                        "description": "Show the changes staged for the next commit rather than the working tree"
                    },
                    "stat": {
                        "type": "boolean",
                        "description": "Show only the summary of files changed, with line counts"
                    },
                    "path": {
                        "type": "string",
                        "description": "Limit the diff to this file or directory, relative to the checkout root"
                    }
                }
            }),
            implementation: ToolImplementation::Native(Arc::new(move |args| {
                let tools = tools.clone();
                Box::pin(async move {
                    let mut command = String::from("git diff");
                    if args["staged"].as_bool().unwrap_or(false) {
                        command.push_str(" --staged");
                    }
                    if args["stat"].as_bool().unwrap_or(false) {
                        command.push_str(" --stat");
                    }
                    if let Some(path) = args["path"].as_str() {
                        command.push_str(&format!(" -- {}", sh_quote(path)));
                    }
                    let reply = run_in_checkout(&tools, "git_diff", command).await?;
                    if reply.code != 0 {
                        return Err(SFError::Agent(format!(
                            "git diff failed: {}",
                            reply.stderr.trim()
                        )));
                    }
                    // 整份 diff 原样交出去，不在工具里截：运行时会把超出一页
                    // 的部分先归档成一条引用，再裁进上下文。工具先截一刀，被
                    // 截掉的尾部就没有第二个人见过。
                    let mut out = serde_json::json!({ "diff": reply.stdout });
                    if let Some(workdir) = reply.workdir {
                        out["workdir"] = serde_json::json!(workdir);
                    }
                    Ok(out)
                })
            })),
        }
    }

    pub fn git_commit(
        tools: SandboxTools,
        roster: Option<Arc<dyn cog_core::AgentRegistry>>,
    ) -> Tool {
        Tool {
            name: "git_commit".into(),
            description: "Commit the checkout's changes on the branch it is on. Pass paths to \
                          stage them first; without paths, what is already staged is committed. \
                          The commit is signed by you -- your employee name and id are the \
                          author -- so the history says who made the change. It answers with the \
                          new commit's id."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "message": {
                        "type": "string",
                        "description": "The commit message; state what changed and why it had to"
                    },
                    "paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Paths to stage before committing, relative to the checkout root; omit to commit what is already staged"
                    }
                },
                "required": ["message"]
            }),
            implementation: ToolImplementation::Native(Arc::new(move |args| {
                let tools = tools.clone();
                let roster = roster.clone();
                Box::pin(async move {
                    let message = args["message"]
                        .as_str()
                        .map(str::trim)
                        .filter(|m| !m.is_empty())
                        .ok_or_else(|| SFError::Validation("message required".into()))?;
                    let caller = caller_agent_id();
                    let id = caller.clone().unwrap_or_else(|| "unattributed".to_string());
                    // 署名取自主名册的那一行（`E0412 林清和`）：提交历史里该出现
                    // 的是这个人，而不是一串节点名。名册读不到时退回 id——写上
                    // id 仍然指得出是谁，编一个名字则指到一个不存在的人。
                    let name = match (caller.as_deref(), roster.as_ref()) {
                        (Some(caller), Some(roster)) => roster
                            .employee(caller)
                            .await
                            .ok()
                            .flatten()
                            .map(|record| record.label())
                            .filter(|label| !label.trim().is_empty())
                            .unwrap_or_else(|| caller.to_string()),
                        (Some(caller), None) => caller.to_string(),
                        (None, _) => id.clone(),
                    };
                    let mut command = String::new();
                    if let Some(paths) = args["paths"].as_array() {
                        let quoted: Vec<String> = paths
                            .iter()
                            .filter_map(|p| p.as_str().map(sh_quote))
                            .collect();
                        if !quoted.is_empty() {
                            command.push_str(&format!("git add -- {} && ", quoted.join(" ")));
                        }
                    }
                    command.push_str(&format!(
                        "git -c user.name={} -c user.email={} commit -m {} && git rev-parse HEAD",
                        sh_quote(&name),
                        sh_quote(&format!("{id}@cogneva.invalid")),
                        sh_quote(message)
                    ));
                    let reply = run_in_checkout(&tools, "git_commit", command).await?;
                    if reply.code != 0 {
                        return Err(SFError::Agent(format!(
                            "the commit did not happen: {}",
                            reply.stderr.trim()
                        )));
                    }
                    let commit = reply.stdout.lines().last().unwrap_or("").trim().to_string();
                    Ok(serde_json::json!({
                        "commit": commit,
                        "author": name,
                        "output": reply.stdout,
                    }))
                })
            })),
        }
    }

    pub fn apply_patch(tools: SandboxTools) -> Tool {
        Tool {
            name: "apply_patch".into(),
            description: "Apply a unified diff to the checkout, the way `git apply` does: the \
                          patch has to name the files it changes with `---`/`+++` headers and \
                          apply cleanly to what is on disk. A patch that does not apply is \
                          refused whole -- nothing is half-applied."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "patch": {
                        "type": "string",
                        "description": "The unified diff to apply, exactly as git format-patch or git diff prints it"
                    }
                },
                "required": ["patch"]
            }),
            implementation: ToolImplementation::Native(Arc::new(move |args| {
                let tools = tools.clone();
                Box::pin(async move {
                    let patch = args["patch"]
                        .as_str()
                        .filter(|p| !p.trim().is_empty())
                        .ok_or_else(|| SFError::Validation("patch required".into()))?;
                    // 补丁走标准输入，不落盘：写进来再删会让它在 `git status` 里
                    // 出现一瞬间，而那一刻正好可能被另一次调用读到。分隔符带随机
                    // 串，补丁正文里不可能有一行与它相同。
                    let delimiter = format!("COGNEVA_PATCH_{}", uuid::Uuid::new_v4().simple());
                    let body = if patch.ends_with('\n') {
                        patch.to_string()
                    } else {
                        format!("{patch}\n")
                    };
                    let command =
                        format!("git apply --whitespace=nowarn <<'{delimiter}'\n{body}{delimiter}");
                    let reply = run_in_checkout(&tools, "apply_patch", command).await?;
                    if reply.code != 0 {
                        return Err(SFError::Agent(format!(
                            "the patch did not apply: {}",
                            reply.stderr.trim()
                        )));
                    }
                    Ok(serde_json::json!({ "applied": true }))
                })
            })),
        }
    }

    /// 一位调用者的一行待办。
    #[derive(Clone)]
    struct TodoItem {
        content: String,
        status: String,
    }

    /// 一本账：每位调用者一张清单，各带最后一次写入的时刻——满了要丢的时候，
    /// 丢的是最久没人动的那张，而不是随便一张。
    type TodoBook = HashMap<String, (std::time::Instant, Vec<TodoItem>)>;

    fn todo_book() -> &'static std::sync::Mutex<TodoBook> {
        static BOOK: std::sync::OnceLock<std::sync::Mutex<TodoBook>> = std::sync::OnceLock::new();
        BOOK.get_or_init(Default::default)
    }

    pub fn todo() -> Tool {
        Tool {
            name: "todo".into(),
            description: "Record the plan for this piece of work as a list of items with a \
                          status each (`pending`, `in_progress`, `done`), replacing the list \
                          wholesale. The answer repeats the list with the counts, so the state \
                          is read back rather than remembered. It lives with this process, not \
                          in the checkout -- a restart forgets it, and nothing is committed."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "items": {
                        "type": "array",
                        "maxItems": TODO_MAX_ITEMS,
                        "items": {
                            "type": "object",
                            "properties": {
                                "content": { "type": "string" },
                                "status": {
                                    "type": "string",
                                    "enum": ["pending", "in_progress", "done"]
                                }
                            },
                            "required": ["content", "status"]
                        }
                    }
                },
                "required": ["items"]
            }),
            implementation: ToolImplementation::Native(Arc::new(|args| {
                Box::pin(async move {
                    let items = args["items"].as_array().ok_or_else(|| {
                        SFError::Validation("items required: an array of {content, status}".into())
                    })?;
                    if items.len() > TODO_MAX_ITEMS {
                        return Err(SFError::Validation(format!(
                            "the list has {} items and this process keeps at most {TODO_MAX_ITEMS}: \
                             a list longer than that is a ledger, and the ledger is elsewhere",
                            items.len()
                        )));
                    }
                    let mut parsed = Vec::with_capacity(items.len());
                    for item in items {
                        let content = item["content"]
                            .as_str()
                            .map(str::trim)
                            .filter(|c| !c.is_empty())
                            .ok_or_else(|| {
                                SFError::Validation("every item needs content".into())
                            })?;
                        let status = item["status"].as_str().unwrap_or("pending");
                        if !matches!(status, "pending" | "in_progress" | "done") {
                            return Err(SFError::Validation(format!(
                                "unknown status {status:?}: use pending, in_progress or done"
                            )));
                        }
                        parsed.push(TodoItem {
                            content: content.to_string(),
                            status: status.to_string(),
                        });
                    }
                    let key = caller_agent_id().unwrap_or_else(|| "unattributed".to_string());
                    let book = todo_book();
                    let mut book = book.lock().unwrap_or_else(|e| e.into_inner());
                    if book.len() >= TODO_MAX_LISTS && !book.contains_key(&key) {
                        // 满了就丢掉最久没人写的那张：清单的寿命是这一轮运行，留着
                        // 一张已经没人写的，也只是内存。
                        if let Some(oldest) = book
                            .iter()
                            .min_by_key(|(_, (written, _))| *written)
                            .map(|(owner, _)| owner.clone())
                        {
                            book.remove(&oldest);
                        }
                    }
                    book.insert(key, (std::time::Instant::now(), parsed.clone()));
                    let counts =
                        |status: &str| parsed.iter().filter(|i| i.status == status).count();
                    Ok(serde_json::json!({
                        "items": parsed
                            .iter()
                            .map(|item| serde_json::json!({
                                "content": item.content,
                                "status": item.status,
                            }))
                            .collect::<Vec<_>>(),
                        "pending": counts("pending"),
                        "in_progress": counts("in_progress"),
                        "done": counts("done"),
                    }))
                })
            })),
        }
    }

    /// Percent-encode one path or query segment so an id or prefix reaches the
    /// API byte-for-byte as the caller wrote it. The unreserved set passes
    /// through; anything that could end the segment or start a new query
    /// parameter is escaped, which is enough for both a path segment and a
    /// query value.
    fn encode_url_component(value: &str) -> String {
        let mut out = String::with_capacity(value.len());
        for b in value.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                    out.push(b as char)
                }
                _ => out.push_str(&format!("%{b:02X}")),
            }
        }
        out
    }

    /// The platform memory API base URL, or an error naming what is missing.
    ///
    /// The tools read over HTTP rather than resolving the backend in-process:
    /// the process that runs the loops holds no memory dataset on purpose, so an
    /// in-process handle is absent exactly where a squad runs, while the API's
    /// internal face is reachable with no credentials. An unconfigured base is a
    /// loud error: "nowhere to ask" and "this source does not exist" are
    /// different facts, and a caller that folds them reads an unwired layer as
    /// an empty one.
    fn memory_base(base: Option<&str>) -> SFResult<String> {
        base.filter(|b| !b.trim().is_empty())
            .map(|b| b.trim_end_matches('/').to_string())
            .ok_or_else(|| {
                SFError::Config(format!(
                    "{MEMORY_API_BASE_ENV} is not set: there is no memory API to read from"
                ))
            })
    }

    /// The HTTP client the tools read through, or an error naming what is
    /// missing. The tools are registered whether or not this process holds one:
    /// a tool that resolves to a configuration error tells a squad "no layer
    /// here", while a tool that was never registered at all would look like
    /// "this namespace is empty".
    fn memory_client(client: Option<Arc<dyn HttpClient>>) -> SFResult<Arc<dyn HttpClient>> {
        client.ok_or_else(|| {
            SFError::Config("no HTTP client is available to reach the memory API".into())
        })
    }

    /// GET `url` and decode the JSON body. A non-success status is an error
    /// carrying the status and the API's own body, so a caller sees the refusal
    /// rather than an empty object.
    async fn get_json(client: &Arc<dyn HttpClient>, url: &str) -> SFResult<serde_json::Value> {
        let req = HttpRequest::new("GET", url);
        let resp = client.execute(req).await?;
        if !resp.is_success() {
            return Err(SFError::Agent(format!(
                "memory API answered {} for {url}: {}",
                resp.status,
                String::from_utf8_lossy(&resp.body)
            )));
        }
        serde_json::from_slice(&resp.body)
            .map_err(|e| SFError::Agent(format!("memory API returned unreadable JSON: {e}")))
    }

    /// List archived raw sources with the metadata a caller needs to choose
    /// which to read.
    ///
    /// Reads over HTTP from the platform memory API. The in-process backend this
    /// used before is switched off in exactly the process that runs squads, so
    /// it was absent where the tool was needed; the API's internal face carries
    /// no token and is reachable by a credential-free pod. An unconfigured base
    /// fails loudly rather than returning an empty list, so a deployment with no
    /// memory API to ask is not read as a namespace that holds nothing.
    /// Read one projected design document on demand from the object store.
    /// The task layer carries only `(doc_path, source_rev, sha256)` references,
    /// and the body is fetched here instead of pasted into the stable prefix.
    pub fn read_design_doc(
        objects: Option<Arc<dyn cog_core::ObjectBackend>>,
        page_budget: Option<Arc<AtomicUsize>>,
    ) -> Tool {
        Tool {
            name: "read_design_doc".into(),
            description: "Read one projected design document cited by a task, by line range. \
                          Pass the repository-relative doc_path from design_docs; large documents \
                          are paged, and offset/limit select one page (replies carry total_lines, \
                          has_more and next_offset)."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "doc_path": {
                        "type": "string",
                        "description": "Repository-relative document path such as internal-docs/design.md"
                    },
                    "offset": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "1-based line to start at; omit to start at the first line"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "How many lines to return; omit to read one page or the rest"
                    }
                },
                "required": ["doc_path"]
            }),
            implementation: ToolImplementation::Native(Arc::new(move |args| {
                let objects = objects.clone();
                let page_budget = page_budget.clone();
                Box::pin(async move {
                    let doc_path = args["doc_path"]
                        .as_str()
                        .map(str::trim)
                        .filter(|path| !path.is_empty())
                        .ok_or_else(|| SFError::Validation("doc_path is required".into()))?
                        .to_string();
                    let safe = !doc_path.starts_with('/')
                        && !doc_path.contains('\\')
                        && !doc_path
                            .split('/')
                            .any(|part| part.is_empty() || part == "." || part == "..")
                        && (doc_path.starts_with("internal-docs/")
                            || doc_path.starts_with("specs/")
                            || doc_path.starts_with("principles/"));
                    if !safe {
                        return Err(SFError::Validation(format!(
                            "design document path {doc_path:?} is outside the registered document roots"
                        )));
                    }
                    let Some(objects) = objects else {
                        return Err(SFError::Agent(
                            "object storage is not configured for design document reads".into(),
                        ));
                    };
                    let key = format!("wiki/design-docs/{doc_path}");
                    let bytes = objects.get(&key).await?.ok_or_else(|| {
                        SFError::Agent(format!(
                            "design document {doc_path} is not projected in object storage at {key}"
                        ))
                    })?;
                    let content = String::from_utf8(bytes.clone()).map_err(|e| {
                        SFError::Agent(format!(
                            "projected design document {doc_path} is not UTF-8: {e}"
                        ))
                    })?;
                    use sha2::{Digest, Sha256};
                    let digest = Sha256::digest(&bytes);
                    let sha256: String = digest.iter().map(|b| format!("{b:02x}")).collect();
                    let offset = args.get("offset").and_then(|v| v.as_u64());
                    let limit = args.get("limit").and_then(|v| v.as_u64());
                    let page_chars = page_budget
                        .as_ref()
                        .map(|budget| budget.load(Ordering::Relaxed))
                        .unwrap_or(usize::MAX);
                    let window = read_window(&content, offset, limit, page_chars);
                    let mut reply = serde_json::Map::new();
                    reply.insert("doc_path".into(), serde_json::json!(doc_path));
                    reply.insert("object_key".into(), serde_json::json!(key));
                    reply.insert("sha256".into(), serde_json::json!(sha256));
                    if let Some(fields) = window.as_object() {
                        for (name, value) in fields {
                            reply.insert(name.clone(), value.clone());
                        }
                    }
                    Ok(serde_json::Value::Object(reply))
                })
            })),
        }
    }

    /// Read one evidence body by its sealed `BodyRef`, losslessly.
    ///
    /// Evidence carries the pointer and not the bytes so the first prompt is
    /// not charged for a whole snapshot. This tool is the read side of that
    /// split: it verifies the length and sha256 before returning any bytes,
    /// pages by byte offset, and never silently drops a suffix. Text pages are
    /// aligned to UTF-8 boundaries; binary pages are base64.
    pub fn read_evidence_body(
        bodies: Option<Arc<dyn cog_core::BodyStore>>,
        page_budget: Option<Arc<AtomicUsize>>,
    ) -> Tool {
        Tool {
            name: "read_evidence_body".into(),
            description: "Read a sealed evidence body by its BodyRef pointer, verifying \
                          bytes and sha256. Text is returned as UTF-8 and binary as base64; \
                          `encoding` says which. Use offset/limit (bytes) to page large bodies; \
                          replies carry total_bytes, has_more and next_offset."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "body": {
                        "type": "object",
                        "description": "The complete BodyRef object from an evidence item",
                        "properties": {
                            "oid": { "type": "integer" },
                            "sha256": { "type": "string" },
                            "bytes": { "type": "integer" }
                        },
                        "required": ["oid", "sha256", "bytes"]
                    },
                    "oid": {
                        "type": "integer",
                        "description": "Body oid when not passing the complete BodyRef object"
                    },
                    "sha256": {
                        "type": "string",
                        "description": "Expected sealed sha256; pass with bytes to verify a flat reference"
                    },
                    "bytes": {
                        "type": "integer",
                        "description": "Expected sealed byte length; pass with sha256 to verify a flat reference"
                    },
                    "offset": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Byte offset to start at; defaults to 0"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Maximum bytes in this page; defaults to one page of the shared context budget"
                    }
                },
                "anyOf": [
                    { "required": ["body"] },
                    { "required": ["oid", "sha256", "bytes"] }
                ]
            }),
            implementation: ToolImplementation::Native(Arc::new(move |args| {
                let bodies = bodies.clone();
                let page_budget = page_budget.clone();
                Box::pin(async move {
                    let has_flat = ["oid", "sha256", "bytes"]
                        .iter()
                        .any(|key| args.get(*key).is_some());
                    let (oid, expected_sha256, expected_bytes) = if let Some(body) =
                        args.get("body")
                    {
                        if has_flat {
                            return Err(SFError::Validation(
                                "pass either one complete body pointer or oid+sha256+bytes, not both"
                                    .into(),
                            ));
                        }
                        if !body.is_object() {
                            return Err(SFError::Validation(
                                "body must be the complete BodyRef object".into(),
                            ));
                        }
                        let body_object = body.as_object().expect("checked above");
                        let exact_fields = ["oid", "sha256", "bytes"];
                        if body_object.len() != exact_fields.len()
                            || !exact_fields
                                .iter()
                                .all(|key| body_object.contains_key(*key))
                        {
                            return Err(SFError::Validation(
                                "body must contain exactly oid, sha256 and bytes".into(),
                            ));
                        }
                        let reference: cog_core::BodyRef = serde_json::from_value(body.clone())
                            .map_err(|error| {
                                SFError::Validation(format!(
                                    "evidence body pointer is malformed: {error}"
                                ))
                            })?;
                        if !reference.is_well_formed() || reference.bytes == 0 {
                            return Err(SFError::Validation(
                                "evidence body pointer is not sealed correctly".into(),
                            ));
                        }
                        (reference.oid, reference.sha256, reference.bytes)
                    } else {
                        let oid = args
                            .get("oid")
                            .and_then(|value| value.as_u64())
                            .ok_or_else(|| SFError::Validation("oid is required".into()))?;
                        let oid = u32::try_from(oid)
                            .map_err(|_| SFError::Validation("oid is out of range".into()))?;
                        let sha256 = args
                            .get("sha256")
                            .and_then(|value| value.as_str())
                            .ok_or_else(|| {
                                SFError::Validation("sha256 is required with oid and bytes".into())
                            })?
                            .to_string();
                        let bytes = args
                            .get("bytes")
                            .and_then(|value| value.as_u64())
                            .ok_or_else(|| {
                                SFError::Validation("bytes is required with oid and sha256".into())
                            })?;
                        let reference = cog_core::BodyRef { oid, sha256, bytes };
                        if !reference.is_well_formed() || reference.bytes == 0 {
                            return Err(SFError::Validation(
                                "the flat evidence pointer is not sealed correctly".into(),
                            ));
                        }
                        (reference.oid, reference.sha256, reference.bytes)
                    };

                    let bodies = bodies.ok_or_else(|| {
                        SFError::Agent("body storage is not configured for evidence reads".into())
                    })?;
                    let raw = bodies.read(oid).await?;
                    let total_bytes = raw.len();
                    if total_bytes as u64 != expected_bytes {
                        return Err(SFError::Validation(format!(
                            "evidence body {oid} has {total_bytes} bytes, the pointer seals {expected_bytes}"
                        )));
                    }
                    use sha2::{Digest, Sha256};
                    let digest = Sha256::digest(&raw);
                    let actual_sha256: String =
                        digest.iter().map(|byte| format!("{byte:02x}")).collect();
                    if !actual_sha256.eq_ignore_ascii_case(&expected_sha256) {
                        return Err(SFError::Validation(format!(
                            "evidence body {oid} has sha256 {actual_sha256}, the pointer seals {expected_sha256}"
                        )));
                    }

                    let offset = args
                        .get("offset")
                        .and_then(|value| value.as_u64())
                        .unwrap_or(0);
                    let offset = usize::try_from(offset)
                        .map_err(|_| SFError::Validation("offset is out of range".into()))?;
                    if offset > total_bytes {
                        return Err(SFError::Validation(format!(
                            "offset {offset} is past the end of evidence body {oid} ({total_bytes} bytes)"
                        )));
                    }
                    let requested = args
                        .get("limit")
                        .and_then(|value| value.as_u64())
                        .map(|n| {
                            usize::try_from(n)
                                .map_err(|_| SFError::Validation("limit is out of range".into()))
                        })
                        .transpose()?;
                    if requested == Some(0) {
                        return Err(SFError::Validation("limit must be at least 1".into()));
                    }
                    let page_budget_chars = page_budget
                        .as_ref()
                        .map(|budget| budget.load(Ordering::Relaxed))
                        .unwrap_or(usize::MAX);
                    if page_budget_chars == 0 {
                        return Err(SFError::Validation(
                            "the shared evidence page budget is zero".into(),
                        ));
                    }

                    let whole_text = match std::str::from_utf8(&raw) {
                        Ok(text) => Some(text),
                        Err(_) => None,
                    };
                    let whole_is_utf8 = whole_text.is_some();
                    if let Some(text) = whole_text {
                        if !text.is_char_boundary(offset) {
                            return Err(SFError::Validation(format!(
                                "offset {offset} is not on a UTF-8 character boundary"
                            )));
                        }
                    }
                    let make_reply = |end: usize| -> serde_json::Map<String, serde_json::Value> {
                        let slice = &raw[offset..end];
                        let returned_bytes = slice.len();
                        let has_more = end < total_bytes;
                        let next_offset = has_more.then_some(end);
                        let mut reply = serde_json::Map::new();
                        reply.insert("oid".into(), serde_json::json!(oid));
                        reply.insert("sha256".into(), serde_json::json!(actual_sha256));
                        reply.insert("offset".into(), serde_json::json!(offset));
                        reply.insert("returned_bytes".into(), serde_json::json!(returned_bytes));
                        reply.insert("total_bytes".into(), serde_json::json!(total_bytes));
                        reply.insert("has_more".into(), serde_json::json!(has_more));
                        reply.insert("next_offset".into(), serde_json::json!(next_offset));
                        if whole_is_utf8 {
                            let text =
                                std::str::from_utf8(slice).expect("page ends on a UTF-8 boundary");
                            reply.insert("encoding".into(), serde_json::json!("utf8"));
                            reply.insert("content".into(), serde_json::json!(text));
                        } else {
                            use base64::Engine as _;
                            reply.insert("encoding".into(), serde_json::json!("base64"));
                            reply.insert(
                                "content_base64".into(),
                                serde_json::json!(
                                    base64::engine::general_purpose::STANDARD.encode(slice)
                                ),
                            );
                        }
                        reply
                    };
                    if offset == total_bytes {
                        return Ok(serde_json::Value::Object(make_reply(offset)));
                    }
                    let requested_end = requested
                        .map(|limit| offset.saturating_add(limit).min(total_bytes))
                        .unwrap_or(total_bytes);
                    let budget_cap = if page_budget_chars == usize::MAX {
                        requested_end
                    } else if whole_is_utf8 {
                        offset
                            .saturating_add(page_budget_chars.saturating_mul(4))
                            .min(requested_end)
                    } else {
                        offset
                            .saturating_add(page_budget_chars.saturating_mul(3) / 4 + 3)
                            .min(requested_end)
                    };
                    let reply_chars = |end: usize| -> usize {
                        serde_json::to_string(&make_reply(end))
                            .map(|text| text.chars().count())
                            .unwrap_or(usize::MAX)
                    };
                    let fits = |end: usize| reply_chars(end) <= page_budget_chars;
                    let end = if let Some(text) = whole_text {
                        let mut limit_end = requested_end;
                        while limit_end > offset && !text.is_char_boundary(limit_end) {
                            limit_end -= 1;
                        }
                        if limit_end == offset {
                            return Err(SFError::Validation(format!(
                                "limit ends before one complete UTF-8 character at offset {offset}"
                            )));
                        }
                        let mut max_end = budget_cap.min(limit_end);
                        while max_end > offset && !text.is_char_boundary(max_end) {
                            max_end -= 1;
                        }
                        if max_end == offset {
                            return Err(SFError::Validation(format!(
                                "the shared evidence page budget {page_budget_chars} is too small to encode one UTF-8 character"
                            )));
                        }
                        let mut min_end = offset + 1;
                        while min_end < total_bytes && !text.is_char_boundary(min_end) {
                            min_end += 1;
                        }
                        if fits(max_end) {
                            max_end
                        } else if !fits(min_end) {
                            return Err(SFError::Validation(format!(
                                "the shared evidence page budget {page_budget_chars} is too small to encode one UTF-8 character"
                            )));
                        } else {
                            let boundaries: Vec<usize> = text[offset..max_end]
                                .char_indices()
                                .map(|(index, _)| offset + index)
                                .filter(|position| *position > offset)
                                .collect();
                            let mut lo = 0usize;
                            let mut hi = boundaries.len();
                            let mut best = min_end;
                            while lo < hi {
                                let mid = lo + (hi - lo) / 2;
                                let candidate = boundaries[mid];
                                if fits(candidate) {
                                    best = candidate;
                                    lo = mid + 1;
                                } else {
                                    hi = mid;
                                }
                            }
                            best
                        }
                    } else {
                        let min_end = offset + 1;
                        let max_end = budget_cap.max(min_end).min(total_bytes);
                        if fits(max_end) {
                            max_end
                        } else if !fits(min_end) {
                            return Err(SFError::Validation(format!(
                                "the shared evidence page budget {page_budget_chars} is too small to encode one byte of base64"
                            )));
                        } else {
                            let mut lo = min_end;
                            let mut hi = max_end;
                            let mut best = min_end;
                            while lo <= hi {
                                let mid = lo + (hi - lo) / 2;
                                if fits(mid) {
                                    best = mid;
                                    lo = mid.saturating_add(1);
                                } else {
                                    if mid == 0 {
                                        break;
                                    }
                                    hi = mid - 1;
                                }
                            }
                            best
                        }
                    };
                    Ok(serde_json::Value::Object(make_reply(end)))
                })
            })),
        }
    }

    pub fn raw_list(client: Option<Arc<dyn HttpClient>>, base: Option<String>) -> Tool {
        Tool {
            name: "raw_list".into(),
            description: "List archived raw sources in the shared memory namespace, \
                          optionally filtered by content-type prefix. Each item carries its \
                          content type, payload length and creation time. Fails with an error \
                          when no memory API base is configured."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "content_type_prefix": {
                        "type": "string",
                        "description": "Only ids whose content type starts with this"
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Cap on how many ids to return"
                    }
                }
            }),
            implementation: ToolImplementation::Native(Arc::new(move |args| {
                let client = client.clone();
                let base = base.clone();
                Box::pin(async move {
                    let base = memory_base(base.as_deref())?;
                    let client = memory_client(client)?;
                    let mut url = format!("{base}{MEMORY_RAW_PATH}");
                    let mut query: Vec<String> = Vec::new();
                    if let Some(prefix) = args["content_type_prefix"].as_str() {
                        query.push(format!("prefix={}", encode_url_component(prefix)));
                    }
                    if let Some(limit) = args["limit"].as_u64() {
                        query.push(format!("limit={limit}"));
                    }
                    if !query.is_empty() {
                        url.push('?');
                        url.push_str(&query.join("&"));
                    }
                    let body = get_json(&client, &url).await?;
                    // `items` 就是这份清单本身。缺了它是这一份回话没读成，不是「这个
                    // 命名空间里什么都没有」——折成空表，调用方会照着一个空命名空间
                    // 行事，而真相是这份清单没读成。
                    let items = body["items"].as_array().cloned().ok_or_else(|| {
                        SFError::Agent(format!("memory API listing has no items array: {body}"))
                    })?;
                    let mut out = serde_json::json!({
                        "namespace": DEFAULT_MEMORY_NAMESPACE,
                        "count": items.len(),
                        "items": items,
                    });
                    // The store's full size, when the API trimmed the listing to
                    // `limit`: without it a capped read is indistinguishable
                    // from a complete one.
                    if let Some(total) = body["total"].as_u64() {
                        out["total"] = serde_json::json!(total);
                    }
                    Ok(out)
                })
            })),
        }
    }

    /// Fetch one archived raw source, bytes included, bounded by a byte budget.
    ///
    /// Two calls: the metadata route first for `payload_length`, then the
    /// content route only when the payload fits the budget. The order is the
    /// point -- a route that returned the bytes first would make the budget
    /// meaningless, because the transfer is spent by the time the size is known.
    /// A payload over budget is not an unexpected error: it is the budget
    /// working, so it comes back as an explicit outcome with its own reading,
    /// not as a silent truncation -- which a caller could not tell from a
    /// complete read.
    ///
    /// The id is checked against the contract's key rules before it reaches the
    /// URL: an id carrying a separator does not fail at the store, it becomes a
    /// subtree and the object disappears from every listing that would have
    /// counted it. Reporting that here turns a silently missing key into an
    /// error at the call that caused it.
    pub fn raw_fetch(
        client: Option<Arc<dyn HttpClient>>,
        base: Option<String>,
        metrics: Option<Arc<dyn MetricsBackend>>,
    ) -> Tool {
        Tool {
            name: "raw_fetch".into(),
            description: "Fetch one archived raw source by id, returning its bytes when \
                          they fit the byte budget. The payload is UTF-8 text when the \
                          source is text and base64 otherwise; `encoding` says which. Over \
                          budget, the result carries `budget_exhausted` and no bytes. Fails \
                          with an error when no memory API base is configured."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Raw source id" },
                    "budget": {
                        "type": "integer",
                        "description": "Max payload bytes; whole segment if omitted"
                    }
                },
                "required": ["id"]
            }),
            implementation: ToolImplementation::Native(Arc::new(move |args| {
                let client = client.clone();
                let base = base.clone();
                let metrics = metrics.clone();
                Box::pin(async move {
                    let id = args["id"]
                        .as_str()
                        .ok_or_else(|| SFError::Validation("id required".into()))?;
                    if let Some(why) = cog_core::raw_id_key_error(id) {
                        return Err(SFError::Validation(format!(
                            "raw id {:?} is not addressable: {}",
                            id, why
                        )));
                    }
                    let base = memory_base(base.as_deref())?;
                    let client = memory_client(client)?;
                    let segment = encode_url_component(id);
                    // 不设默认：调用方没报名额就整段搬。传送量本身由存储那边的
                    // 分段决定，这里不再替它挑一个数。
                    let budget = args["budget"].as_u64();

                    let item_url =
                        format!("{base}{}", MEMORY_RAW_ITEM_PATH.replace("{id}", &segment));
                    let meta = get_json(&client, &item_url).await?;
                    // 没有 `payload_length`，名额就无从判起。折成 0 等于把调用方的预算
                    // 整段关掉：结果里写着「没超预算」，而拿回来的是没有上限的一整段。
                    let payload_length = meta["payload_length"].as_u64().ok_or_else(|| {
                        SFError::Agent(format!("memory API metadata has no payload_length: {meta}"))
                    })?;
                    if let Some(budget) = budget.filter(|budget| payload_length > *budget) {
                        // The budget did its job: hand back an outcome a caller
                        // cannot mistake for the bytes, and count it so the
                        // bounded read is visible outside the tool result.
                        if let Some(metrics) = metrics.as_ref() {
                            let mut labels = HashMap::new();
                            labels.insert(crate::LABEL_TOOL.to_string(), "raw_fetch".to_string());
                            if let Err(e) = metrics
                                .record_counter(
                                    TOOL_OUTPUT_FETCH_BUDGET_EXHAUSTED_TOTAL,
                                    1.0,
                                    labels,
                                )
                                .await
                            {
                                tracing::warn!(
                                    error = %e,
                                    "raw_fetch: could not record budget-exhausted outcome"
                                );
                            }
                        }
                        return Ok(serde_json::json!({
                            "id": id,
                            "content_type": meta["content_type"],
                            "payload_length": payload_length,
                            "budget": budget,
                            "budget_exhausted": true,
                        }));
                    }

                    let content_url = format!(
                        "{base}{}",
                        MEMORY_RAW_CONTENT_PATH.replace("{id}", &segment)
                    );
                    get_json(&client, &content_url).await
                })
            })),
        }
    }

    /// HTTP request tool. Goes through the system's [`cog_core::HttpClient`]
    /// so proxy/TLS policy is applied uniformly; pods hold no credentials, so
    /// there is nothing in the environment for a request to exfiltrate.
    ///
    /// A response at or below `archive_threshold_chars` comes back inline, the
    /// way it always has. A larger one is stored as its own raw source under
    /// `external/<host>` and the turn carries a reference to it: material
    /// fetched from outside is not a turn of the conversation, and leaving it
    /// inside one is what made it unlistable and what let a single page push a
    /// conversation past its window. The reference is fetchable with
    /// `raw_fetch`, so nothing is lost by shortening the turn.
    ///
    /// When the store refuses the write the body comes back inline instead. The
    /// document was never cut, so that path loses nothing: it is the behaviour
    /// this tool had before there was a threshold at all. There is therefore no
    /// reading of its own for the failed store — the caller sees it in the
    /// result shape and the pod's log, which is what a fate that loses no bytes
    /// warrants.
    pub fn http_request(
        client: Arc<dyn cog_core::HttpClient>,
        memory_api_base: Option<String>,
        archive_threshold_chars: usize,
    ) -> Tool {
        Tool {
            name: "http_request".into(),
            description: "Make an HTTP request and return the status and body; a body too \
                          large to be a turn is stored instead, and the result names it"
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "Request URL" },
                    "method": { "type": "string", "description": "HTTP method (default GET)" },
                    "headers": { "type": "object", "description": "Optional header map" },
                    "body": { "type": "string", "description": "Optional request body" }
                },
                "required": ["url"]
            }),
            implementation: ToolImplementation::Native(Arc::new(move |args| {
                let client = client.clone();
                let memory_api_base = memory_api_base.clone();
                Box::pin(async move {
                    let url = args["url"]
                        .as_str()
                        .ok_or_else(|| cog_core::SFError::Validation("url required".into()))?;
                    let method = args["method"]
                        .as_str()
                        .unwrap_or("GET")
                        .to_ascii_uppercase();
                    // 时限走客户端配置：这里不另写一个秒数，那个数属于部署。
                    let mut req = cog_core::HttpRequest::new(method, url);
                    if let Some(headers) = args["headers"].as_object() {
                        for (k, v) in headers {
                            if let Some(v) = v.as_str() {
                                req.headers.insert(k.clone(), v.to_string());
                            }
                        }
                    }
                    if let Some(body) = args["body"].as_str() {
                        req.body = Some(body.as_bytes().to_vec());
                    }
                    let resp = client.execute(req).await?;
                    let body = String::from_utf8_lossy(&resp.body).to_string();
                    // The count is what decides, not the byte length: the two
                    // are the same number for ASCII and diverge by up to four
                    // for the CJK a fetched page is likely to be full of, and
                    // the budget this is kept under is a character count.
                    let body_chars = body.chars().count();
                    if body_chars <= archive_threshold_chars {
                        return Ok(serde_json::json!({
                            "status": resp.status,
                            "body": body,
                        }));
                    }
                    let host = url_host(url);
                    let id = cog_core::bounded_raw_id("external", &host, chrono::Utc::now());
                    let content_type = format!("external/{host}");
                    match crate::archive::post_raw(
                        client.as_ref(),
                        memory_api_base.as_deref(),
                        &id,
                        &content_type,
                        &body,
                    )
                    .await
                    {
                        Ok(artifact) => Ok(serde_json::json!({
                            "status": resp.status,
                            "artifact": artifact,
                            "body_chars": body_chars,
                            "preview": body.chars().take(archive_threshold_chars).collect::<String>(),
                        })),
                        Err(failure) => {
                            tracing::warn!(
                                url,
                                id = %id,
                                error = %failure.into_error(),
                                "fetched document could not be stored; returning it inline"
                            );
                            Ok(serde_json::json!({
                                "status": resp.status,
                                "body": body,
                            }))
                        }
                    }
                })
            })),
        }
    }

    /// The host of a URL, folded for use in a raw id and a content type.
    ///
    /// Everything that can appear between the scheme and the first path
    /// separator is dropped except the host itself: userinfo would put a
    /// credential where a listing shows, and the port is a property of this
    /// deployment's route rather than of the material. IPv6 literals keep their
    /// brackets, because a host is not the place to re-open the question of
    /// which colons belong to the address.
    pub(super) fn url_host(url: &str) -> String {
        let after_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
        let authority = after_scheme
            .split(['/', '?', '#'])
            .next()
            .unwrap_or_default();
        let host_port = authority.rsplit('@').next().unwrap_or_default();
        let host = if let Some(rest) = host_port.strip_prefix('[') {
            rest.split(']').next().unwrap_or_default().to_string()
        } else {
            host_port.split(':').next().unwrap_or_default().to_string()
        };
        if host.is_empty() {
            "unknown".to_string()
        } else {
            host.to_ascii_lowercase()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn filing(args: serde_json::Value) -> SFResult<StartTaskFiling> {
            start_task_filing(&args, Some("agent-caller"))
        }

        /// 属主会话交出来的活带三格，任务行也带这条意图的身份；缺一格就拒。
        #[test]
        fn a_filing_carries_the_three_cells_and_the_intent() {
            let filed = start_task_filing(
                &serde_json::json!({
                    "goal": "把门禁的归属改回来",
                    "acceptance": ["跑一次门"],
                    "terminal": "门禁只认它判的那个对象",
                    "now": "门禁仍认最后写它的那一方",
                    "gap": "还差把归属改回判定对象",
                }),
                Some("agent-caller"),
            )
            .expect("a complete three-cell filing files");
            let row = &filed.body["tasks"][0];
            // 三格随行交，是任务的一等字段，不再塞进 input 的开集载荷。
            assert_eq!(row["terminal"], "门禁只认它判的那个对象");
            assert_eq!(row["now"], "门禁仍认最后写它的那一方");
            assert_eq!(row["gap"], "还差把归属改回判定对象");
            assert!(row["input"].get("cells").is_none());
            assert_eq!(row["id"].as_str(), Some(filed.task_id.as_str()));
        }

        #[test]
        fn a_filing_with_only_some_of_the_three_cells_is_refused() {
            let refused = start_task_filing(
                &serde_json::json!({
                    "goal": "把门禁的归属改回来",
                    "acceptance": ["跑一次门"],
                    "terminal": "门禁只认它判的那个对象",
                }),
                Some("agent-caller"),
            );
            assert!(refused.is_err());
        }

        /// 归属写在行上：与 A2A 同一个键（`input.origin`），入口不同而读面不必分叉。
        #[test]
        fn a_filed_task_carries_who_filed_it() {
            let filed = filing(serde_json::json!({
                "goal": "把这批门禁的归属改回它判的那个对象",
                "terminal": "门禁只认它判的那个对象",
                "now": "门禁仍认最后写它的那一方",
                "gap": "还差把归属改回判定对象",
            }))
            .expect("a well-formed call files");
            let origin = &filed.body["tasks"][0]["input"]["origin"];
            assert_eq!(origin["source"], "internal_tool");
            assert_eq!(origin["said_by"], "agent-caller");
            assert_eq!(origin["addressed_to"], "");
        }

        /// 任务读口的替身：每一条等待都回同一个状态词。
        ///
        /// 与顶层的 `StubHttp` 分开写：那一只回答的是「请求到了没有」，这一只
        /// 回答的是「那一行走到了哪」——两种替身回答的是不同的问题，共用一个
        /// 只会让两边的判据都变松。
        #[derive(Debug)]
        struct TaskReading(&'static str);

        #[async_trait::async_trait]
        impl cog_core::HttpClient for TaskReading {
            async fn execute(
                &self,
                _req: cog_core::HttpRequest,
            ) -> SFResult<cog_core::HttpResponse> {
                let body = serde_json::json!({
                    "id": "task-1",
                    "status": self.0,
                    "result": { "said": "the work is done" },
                    "agent_id": "agent-b",
                });
                Ok(cog_core::HttpResponse {
                    status: 200,
                    headers: Default::default(),
                    body: serde_json::to_vec(&body).map_err(SFError::Serialization)?,
                })
            }
        }

        async fn wait_on(status: &'static str) -> serde_json::Value {
            let tool = await_task(
                Some(Arc::new(TaskReading(status))),
                Some("http://gateway:8081".into()),
            );
            let ToolImplementation::Native(run) = &tool.implementation else {
                panic!("await_task is native");
            };
            run(serde_json::json!({ "task_id": "task-1", "timeout_ms": 1_000 }))
                .await
                .expect("the read door answered")
        }

        /// 等到了头、没等到头、到了头但是失败——三种答案三句话。
        ///
        /// 「没在时限内答」与「对方没做完」是两件事：把前者说成后者，等的人会
        /// 把活再派一遍；把后者说成前者，等的人会一直等一条已经不会再动的行。
        #[tokio::test]
        async fn an_ended_wait_and_a_timed_out_wait_are_different_answers() {
            let done = wait_on("completed").await;
            assert_eq!(done["task_completed"], serde_json::json!(true));
            assert_eq!(done["status"], serde_json::json!("completed"));
            assert!(
                done.get("reason").is_none(),
                "走到了头的等待没有「没等到」这一说：{done}"
            );

            let running = wait_on("running").await;
            assert_eq!(running["task_completed"], serde_json::json!(false));
            assert_eq!(
                running["reason"],
                serde_json::json!("timeout"),
                "没在时限内答必须明说自己是超时：{running}"
            );
            let hint = running["hint"].as_str().unwrap_or_default();
            assert!(
                hint.contains("still"),
                "超时那一句要说明这一行可能还在跑，而不是没做完：{hint}"
            );
            assert_eq!(running["status"], serde_json::json!("running"));

            let failed = wait_on("failed").await;
            assert_eq!(failed["task_completed"], serde_json::json!(false));
            assert!(
                failed.get("reason").is_none(),
                "失败是走到了头，不是没等到：{failed}"
            );
        }

        /// 一个只会说一句话的模型：记住它看见的提示词，回一句固定的答案。
        #[derive(Debug, Default)]
        struct Says {
            seen: std::sync::Mutex<Vec<Vec<cog_core::Message>>>,
        }

        #[async_trait::async_trait]
        impl cog_core::LlmClient for Says {
            async fn chat_stream(
                &self,
                messages: &[cog_core::Message],
                _options: &cog_core::ChatOptions,
            ) -> SFResult<cog_core::AssistantMessageEventStream> {
                self.seen.lock().unwrap().push(messages.to_vec());
                let (stream, producer) = cog_core::EventStream::with_capacity(4);
                tokio::spawn(async move {
                    let mut producer = producer;
                    // 对话里模型的正文就是答案本身，不是一道协议信封：子任务
                    // 交回来的那一份也只该是这句话。
                    let said = "child answer";
                    let _ = producer
                        .push(cog_core::AssistantMessageEvent::TextDelta {
                            content_index: 0,
                            delta: said.into(),
                            timestamp: chrono::Utc::now(),
                        })
                        .await;
                    producer.end(cog_core::ChatResponse {
                        content: vec![cog_core::ContentBlock::Text {
                            text: said.into(),
                            text_signature: None,
                        }],
                        api: "mock".into(),
                        provider: "mock".into(),
                        model: "mock".into(),
                        response_id: None,
                        usage: cog_core::Usage::default(),
                        stop_reason: cog_core::StopReason::Stop,
                        error_message: None,
                        upstream_failure: None,
                        retry_after_secs: None,
                        timestamp: chrono::Utc::now(),
                    });
                });
                Ok(stream)
            }

            async fn complete_stream(
                &self,
                _prompt: &str,
                _options: &cog_core::CompleteOptions,
            ) -> SFResult<cog_core::AssistantMessageEventStream> {
                unimplemented!()
            }

            async fn chat(
                &self,
                _messages: &[cog_core::Message],
                _options: &cog_core::ChatOptions,
            ) -> SFResult<cog_core::ChatResponse> {
                unimplemented!()
            }

            async fn health_check(&self) -> bool {
                true
            }
        }

        /// 子任务只看见交给它的那一句、只答一次、结果以这一次调用回来；而它手上
        /// 的那张工具表是父表**在装上它自己之前**的副本——父子深度就是一。
        #[tokio::test]
        async fn a_subagent_sees_only_its_task_and_answers_once() {
            let says = Arc::new(Says::default());
            let llm: Arc<dyn cog_core::LlmClient> =
                Arc::clone(&says) as Arc<dyn cog_core::LlmClient>;
            let parent = ToolRegistry::new();
            cog_core::ToolRegistry::register(&parent, read_file());
            // 复制发生在装 `spawn_subagent` 之前：子任务拿不到它自己。
            let exported = Arc::new(parent.fork());
            cog_core::ToolRegistry::register(
                &parent,
                spawn_subagent(SubagentWiring {
                    llm: Some(Arc::clone(&llm)),
                    template: cog_core::RuntimeConfig {
                        agent_id: "agent-parent".into(),
                        ..Default::default()
                    },
                    tools: Some(Arc::clone(&exported)),
                    roster: None,
                    owner: "alice".into(),
                    session: "session-42".into(),
                    files_seen: None,
                }),
            );
            assert!(
                exported.get("read_file").is_some(),
                "副本要带着父表的工具走"
            );
            assert!(
                exported.get("spawn_subagent").is_none(),
                "子任务手上不该有它自己：一层写错的递归能吃掉整台机器的预算"
            );

            let tool = parent.get("spawn_subagent").expect("装进了父表");
            let ToolImplementation::Native(run) = &tool.implementation else {
                panic!("spawn_subagent is native");
            };
            let out = run(serde_json::json!({
                "task": "count the files under /data and say how many"
            }))
            .await
            .expect("the child answered");
            assert_eq!(out["subagent"], serde_json::json!(true));
            assert_eq!(
                out["result"],
                serde_json::json!("child answer"),
                "子任务的最终产出就是这一次调用的结果：{out}"
            );

            let seen = says.seen.lock().unwrap();
            assert_eq!(seen.len(), 1, "子任务答一次就结束，不该有多轮");
            let prompt: String = seen[0]
                .iter()
                .map(|message| format!("{message:?}"))
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                prompt.contains("count the files under /data"),
                "交给子任务的那一句没有进它的提示词：{prompt}"
            );
        }

        /// 没给任务、没有模型客户端的部署：两种都当场说出来，而不是起一个空循环。
        #[tokio::test]
        async fn a_subagent_without_a_task_is_refused_before_anything_starts() {
            let tool = spawn_subagent(SubagentWiring {
                llm: None,
                template: cog_core::RuntimeConfig {
                    agent_id: "agent-parent".into(),
                    ..Default::default()
                },
                tools: None,
                roster: None,
                owner: String::new(),
                session: "session-42".into(),
                files_seen: None,
            });
            let ToolImplementation::Native(run) = &tool.implementation else {
                panic!("spawn_subagent is native");
            };
            let empty = run(serde_json::json!({ "task": "   " })).await;
            assert!(matches!(empty, Err(SFError::Validation(_))), "{empty:?}");
            let no_model = run(serde_json::json!({ "task": "do one thing" })).await;
            assert!(matches!(no_model, Err(SFError::Agent(_))), "{no_model:?}");
        }

        /// The shape the door reads: one row, filed as already decided, with the
        /// terminal on the row and the venue on the row. Each of these is what
        /// keeps the row from being planned again, from being held for want of
        /// a statement of what done means, or from landing outside the board
        /// column its submitter named.
        #[test]
        fn a_filing_carries_one_verified_row_with_its_terminal_and_venue() {
            let filed = filing(serde_json::json!({
                "goal": "  read the last week of memory writes and rate their importance  ",
                "terminal": "every item carries a 1-10 rating in one JSON object",
                "now": "the week has not been read yet",
                "gap": "还差读完并打分这一遍",
                "venue": "  memory  ",
                "assign_to": "agent-abc",
            }))
            .expect("a complete filing is accepted");
            let body = &filed.body;
            assert_eq!(body["intent_kind"], "task");
            assert_eq!(
                body["tasks"].as_array().map(Vec::len),
                Some(1),
                "one goal gets one row; more rows would need the goal decomposition this \
                 submission exists to skip"
            );
            let row = &body["tasks"][0];
            assert_eq!(
                row["task_type"], "work",
                "a delegated work item runs the shared PGE graph, not the direct-answer branch"
            );
            assert_eq!(
                row["input"]["goal"],
                "read the last week of memory writes and rate their importance"
            );
            assert_eq!(
                row["terminal"], "every item carries a 1-10 rating in one JSON object",
                "终态就是验收：提交者说的那句话落在任务的一等字段上"
            );
            assert!(
                row["input"].get("acceptance").is_none(),
                "不再有第二份验收：终态在行上"
            );
            assert_eq!(row["venue"], "memory", "the venue travels trimmed");
            assert_eq!(row["agent_id"], "agent-abc");
            assert_eq!(row["input"]["agent_id"], "agent-abc");
            assert_eq!(row["action_planner_meta"]["verified"], true);
            assert_eq!(
                row["declared_duration_seconds"],
                DEFAULT_WORK_ITEM_DECLARED_SECS
            );
            assert_eq!(
                filed.event_id,
                row["id"].as_str().unwrap_or_default(),
                "一次提交的根任务就是它的目标：event_id 不是第四个 id"
            );
            assert!(
                body["workspace_id"].as_str().is_some_and(|w| !w.is_empty()),
                "a row filed into an empty workspace is a row no listing matches"
            );
        }

        /// 缺终态也照交：宁多毋漏，原因记在行上，发现环来接手。
        #[test]
        fn a_filing_without_a_terminal_lands_with_the_reason() {
            let filed = filing(serde_json::json!({
                "goal": "do the thing",
            }))
            .expect("a filing that states no terminal still files");
            let row = &filed.body["tasks"][0];
            assert!(
                row["terminal"].as_str().is_none_or(str::is_empty),
                "没有终态就不编一个：{row}"
            );
            assert!(
                row["gap"]
                    .as_str()
                    .is_some_and(|gap| gap.contains("缺终态")),
                "缺什么要写在行上：{row}"
            );
        }

        /// Continuing a goal is how several rows become one goal -- a squad
        /// formed around the work rather than around a role.
        #[test]
        fn a_filing_continues_the_goal_it_is_given() {
            let filed = filing(serde_json::json!({
                "goal": "second slice",
                "terminal": "the second slice is on the board under the first",
                "now": "only the first slice is on the board",
                "gap": "还差第二次提交",
                "event_id": "  7c1f0d  ",
            }))
            .expect("a continuation is accepted");
            assert_eq!(filed.event_id, "7c1f0d");
        }

        /// Zero would hand every reader that sizes its patience from the row
        /// the smallest duration there is, so it is refused where the caller can
        /// still fix it rather than queued as a success.
        #[test]
        fn a_zero_duration_is_refused_rather_than_read_as_no_limit() {
            let err = filing(serde_json::json!({
                "goal": "do the thing",
                "terminal": "the thing is done",
                "now": "the thing is not done",
                "gap": "还差做完",
                "declared_duration_seconds": 0,
            }))
            .err()
            .expect("a zero duration is refused");
            assert!(matches!(err, SFError::Validation(_)));
        }
    }

    /// 树读与改树的工具：命令对不对，以及它落在谁的树里。
    ///
    /// 这两条是这些工具唯一会说谎的地方。命令拼错了，`grep` 什么都不回，看起来
    /// 像「没有匹配」；树选错了，它回得整整齐齐，只是回的是另一份源码。两种错
    /// 都不报，所以都在这一层钉住——用一个记账的执行器，把请求原样留下来。
    #[cfg(test)]
    mod tree_tool_tests {
        use super::*;
        use std::sync::atomic::{AtomicI32, Ordering};

        /// 只回话不执行的执行器：记下身份与命令，stdout 由测试摆好。
        #[derive(Default)]
        struct Scripted {
            seen: std::sync::Mutex<Vec<(String, String, String)>>,
            stdout: std::sync::Mutex<String>,
            code: AtomicI32,
        }

        impl Scripted {
            fn answering(text: &str) -> Self {
                let backend = Self::default();
                *backend.stdout.lock().unwrap() = text.to_string();
                backend
            }

            fn failing() -> Self {
                let backend = Self::default();
                backend.code.store(1, Ordering::SeqCst);
                backend
            }

            fn requests(&self) -> Vec<(String, String, String)> {
                self.seen.lock().unwrap().clone()
            }
        }

        #[async_trait::async_trait]
        impl SandboxBackend for Scripted {
            async fn execute(&self, req: &SandboxRequest) -> SFResult<cog_core::SandboxResult> {
                let command = match &req.payload {
                    SandboxPayload::Command { command } => command.clone(),
                    _ => panic!("the tree tools run commands, not another payload"),
                };
                self.seen.lock().unwrap().push((
                    req.agent_id.clone(),
                    req.task_id.clone(),
                    command,
                ));
                Ok(cog_core::SandboxResult {
                    stdout: self.stdout.lock().unwrap().clone(),
                    exit_code: self.code.load(Ordering::SeqCst),
                    workdir: Some("/ws/employee-kai-a9ab11fc".into()),
                    ..Default::default()
                })
            }

            async fn precompile(&self, _bytes: &[u8]) -> SFResult<String> {
                Err(SFError::Agent("not a wasm backend".into()))
            }
        }

        fn tools(backend: Arc<Scripted>) -> SandboxTools {
            SandboxTools::new(Some(backend as Arc<dyn SandboxBackend>))
        }

        /// 工具不替运行时截：整份答案原样交出去。
        ///
        /// 截断只有一个地方做——运行时把结果裁进上下文那一步，它先把全文归档
        /// 成一条引用，再在标记里给出它。工具这边先截一刀，被截掉的尾部就再
        /// 也没有人见过，归档到的也只是截过的那份。所以这条测试要的是「一条
        /// 都不少」，以及命令拼出来的时候没有接 `head`。
        #[tokio::test]
        async fn the_tree_tools_hand_the_whole_answer_to_the_runtime() {
            let script: String = (0..500)
                .map(|i| format!("a.rs:{i}:{}\n", "x".repeat(200)))
                .collect();
            let backend = Arc::new(Scripted::answering(&script));
            let registry = ToolRegistry::new();
            cog_core::ToolRegistry::register(&registry, grep(tools(backend.clone())));
            let reply = registry
                .execute("grep", serde_json::json!({"pattern": "x"}))
                .await
                .expect("a scripted search answers");
            let matches = reply["matches"].as_array().expect("a list");
            assert_eq!(matches.len(), 500, "工具把尾部截掉了");
            assert_eq!(reply["truncated"], serde_json::json!(false));
            let seen = backend.requests();
            let (_, _, command) = &seen[0];
            assert!(!command.contains("head"), "命令里不许接 head：{command}");
        }

        /// 调用方自己说要几条时才截：那是它提的请求，不是平台替它拍的界。
        #[tokio::test]
        async fn only_the_caller_stated_count_cuts_the_answer() {
            let script: String = (0..10).map(|i| format!("a.rs:{i}:x\n")).collect();
            let backend = Arc::new(Scripted::answering(&script));
            let registry = ToolRegistry::new();
            cog_core::ToolRegistry::register(&registry, grep(tools(backend)));
            let reply = registry
                .execute(
                    "grep",
                    serde_json::json!({"pattern": "x", "max_results": 3}),
                )
                .await
                .expect("a scripted search answers");
            assert_eq!(reply["matches"].as_array().expect("a list").len(), 3);
            assert_eq!(reply["truncated"], serde_json::json!(true));
        }

        /// 一份 diff 也整份回来：工具不切字符串，答案始终是能被解析的 JSON。
        #[tokio::test]
        async fn a_diff_comes_back_whole() {
            let diff: String = (0..800)
                .map(|i| format!("+line {i} {}\n", "y".repeat(50)))
                .collect();
            let backend = Arc::new(Scripted::answering(&diff));
            let registry = ToolRegistry::new();
            cog_core::ToolRegistry::register(&registry, git_diff(tools(backend)));
            let reply = registry
                .execute("git_diff", serde_json::json!({}))
                .await
                .expect("a scripted diff answers");
            assert_eq!(reply["diff"].as_str().expect("diff is a string"), diff);
        }

        /// 一条匹配回成一个条目：文件、行号、那一行。三样都在，读的人才不必
        /// 再读一遍整个文件去找第几行。
        #[tokio::test]
        async fn search_code_answers_with_where_each_match_lives() {
            let backend = Arc::new(Scripted::answering(
                "crates/cog-agent/src/a.rs:12:fn search_code() {}\nweird:dir/b.rs:3:let x = 1;\n",
            ));
            let registry = ToolRegistry::new();
            cog_core::ToolRegistry::register(&registry, search_code(tools(backend.clone())));
            let reply = CALLER_AGENT_ID
                .scope("kai-a9ab11fc".to_string(), async {
                    registry
                        .execute(
                            "search_code",
                            serde_json::json!({"query": "fn search_code", "include": "*.rs"}),
                        )
                        .await
                })
                .await
                .expect("a scripted search answers");

            let matches = reply["matches"].as_array().expect("matches is a list");
            assert_eq!(matches.len(), 2, "{reply}");
            assert_eq!(matches[0]["path"], "crates/cog-agent/src/a.rs");
            assert_eq!(matches[0]["line"], 12);
            assert_eq!(matches[0]["text"], "fn search_code() {}");
            // 路径里的冒号不能把行号读错：拆分点在「冒号后面是数字再接冒号」。
            assert_eq!(matches[1]["path"], "weird:dir/b.rs");
            assert_eq!(matches[1]["line"], 3);
            assert_eq!(reply["truncated"], serde_json::json!(false));
            assert_eq!(reply["workdir"], "/ws/employee-kai-a9ab11fc");

            let seen = backend.requests();
            assert_eq!(seen.len(), 1, "{seen:?}");
            let (agent, _task, command) = &seen[0];
            assert_eq!(agent, "kai-a9ab11fc");
            assert!(command.contains("--include='*.rs'"), "{command}");
            assert!(command.contains("'fn search_code'"), "{command}");
            // 命令这一侧也不截：截断只由运行时那一步做，它同时归档全文。
            assert!(!command.contains("head"), "{command}");
        }

        /// 树由执行者决定，任务号只做归属。
        ///
        /// 反过来（按任务号选树）会让同一件活里的两位挤在一棵树里，而这正是
        /// 员工要有自己那棵树的原因。
        #[tokio::test]
        async fn a_tree_tool_runs_in_the_callers_checkout() {
            let backend = Arc::new(Scripted::answering(
                "## work/employee-squad-DSC-1-generator\n",
            ));
            let registry = ToolRegistry::new();
            cog_core::ToolRegistry::register(&registry, git_status(tools(backend.clone())));
            let reply = CALLER_AGENT_ID
                .scope("squad:DSC-1-generator".to_string(), async {
                    registry.execute("git_status", serde_json::json!({})).await
                })
                .await
                .expect("a scripted status answers");
            assert_eq!(reply["status"], "## work/employee-squad-DSC-1-generator\n");

            let seen = backend.requests();
            assert_eq!(seen.len(), 1);
            assert_eq!(seen[0].0, "squad:DSC-1-generator", "选树的是 agent id");
            assert_eq!(
                cog_core::checkout_lane(Some(seen[0].1.as_str()), Some(seen[0].0.as_str())),
                Some(cog_core::worktree_lane("squad:DSC-1-generator")),
                "归属写的是这条车道，不是别处"
            );
            assert_eq!(seen[0].2, "git status --short --branch");
        }

        /// 没公布过调用者时，身份写成「无主」，不编一个名字。
        #[tokio::test]
        async fn a_call_without_an_announced_caller_is_marked_unattributed() {
            let backend = Arc::new(Scripted::answering(""));
            let registry = ToolRegistry::new();
            cog_core::ToolRegistry::register(&registry, glob(tools(backend.clone())));
            registry
                .execute("glob", serde_json::json!({"pattern": "*.rs"}))
                .await
                .expect("a scripted listing answers");

            let seen = backend.requests();
            assert!(seen[0].0.starts_with("unscoped-tool-"), "{seen:?}");
            assert!(
                seen[0].1.starts_with("unscoped-shell-"),
                "无主的请求不该挂到别人的任务号上：{seen:?}"
            );
        }

        /// 没有执行器时，报错说的是缺执行器，不是缺工具、也不是没有匹配。
        #[tokio::test]
        async fn without_an_executor_the_tool_names_the_missing_layer() {
            let registry = ToolRegistry::new();
            cog_core::ToolRegistry::register(&registry, grep(SandboxTools::new(None)));
            let err = registry
                .execute("grep", serde_json::json!({"pattern": "x"}))
                .await
                .expect_err("no executor, no answer");
            assert!(
                err.to_string().contains("SandboxBackend not configured"),
                "缺执行器被说成了别的东西：{err}"
            );
        }

        /// 同一次调用里 `grep` 搜的树与 `run_command` 写进去的树是同一棵：
        /// 两条命令的身份必须落在同一条车道上。
        #[test]
        fn the_lane_is_derived_once_for_every_tool() {
            let caller = "squad:DSC-9-reviewer";
            let lane = cog_core::worktree_lane(caller);
            assert_eq!(lane, cog_core::worktree_lane(caller));
            assert!(lane.starts_with(cog_core::WORKTREE_LANE_PREFIX), "{lane}");
        }

        /// glob 的三种通配各走各的：`*` 不过 `/`，`**` 过，`**/` 还能匹配零层。
        #[test]
        fn a_glob_crosses_directories_only_where_the_pattern_says_so() {
            assert!(glob_matches("*.rs", "main.rs"));
            assert!(
                !glob_matches("*.rs", "src/main.rs"),
                "`*.rs` 只点名根下的文件；这是最容易读错的一格，工具描述里写明了"
            );
            assert!(glob_matches("src/*.rs", "src/main.rs"));
            assert!(!glob_matches("src/*.rs", "src/deep/main.rs"));
            assert!(glob_matches("src/**/*.rs", "src/deep/main.rs"));
            assert!(glob_matches("**/*.rs", "main.rs"), "`**/` 要能匹配零个目录");
            assert!(glob_matches("**/*.rs", "a/b/c.rs"));
            assert!(glob_matches("src/?.rs", "src/a.rs"));
            assert!(!glob_matches("src/?.rs", "src/ab.rs"));
            assert!(!glob_matches("src/*.rs", "src/a.rs.bak"));
            assert!(glob_matches("a/b", "a/b"), "没有通配时是逐字相等");
        }

        /// `path:line:text` 的拆分点在「数字后面那个冒号」，不是第一个冒号。
        #[test]
        fn a_match_line_splits_at_its_line_number() {
            assert_eq!(
                split_grep_line("src/a.rs:42:let x = 1;"),
                Some(("src/a.rs".into(), 42, "let x = 1;".into()))
            );
            assert_eq!(
                split_grep_line("C:/src/a.rs:7:data"),
                Some(("C:/src/a.rs".into(), 7, "data".into()))
            );
            assert_eq!(
                split_grep_line("src/a.rs:8:"),
                Some(("src/a.rs".into(), 8, String::new()))
            );
            // `grep -r ... .` 回的是 `./src/a.rs`；两条写法在模型眼里是两个
            // 字符串，`read_file` 会照着一个不存在的路径去开。
            assert_eq!(
                split_grep_line("./src/a.rs:9:text"),
                Some(("src/a.rs".into(), 9, "text".into()))
            );
            assert_eq!(split_grep_line("no line number here"), None);
            assert_eq!(split_grep_line("src/a.rs:not-a-number:x"), None);
        }

        /// 搜索词原样到 shell：引号、`$`、反引号都不许被展开。
        #[test]
        fn a_search_word_reaches_the_shell_verbatim() {
            assert_eq!(sh_quote("plain"), "'plain'");
            assert_eq!(sh_quote("it's $HOME `x`"), r#"'it'\''s $HOME `x`'"#);
        }

        /// 补丁从标准输入进去，正文一个字节都不动。
        #[tokio::test]
        async fn a_patch_travels_on_stdin_unchanged() {
            let patch = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n";
            let backend = Arc::new(Scripted::answering(""));
            let registry = ToolRegistry::new();
            cog_core::ToolRegistry::register(&registry, apply_patch(tools(backend.clone())));
            registry
                .execute("apply_patch", serde_json::json!({ "patch": patch }))
                .await
                .expect("a scripted apply answers");

            let seen = backend.requests();
            let command = &seen[0].2;
            assert!(
                command.starts_with("git apply --whitespace=nowarn <<'"),
                "{command}"
            );
            assert!(command.contains(patch), "补丁正文被改过了：{command}");
        }

        /// 补丁没打上去时报错，而不是回一个「成功」。
        #[tokio::test]
        async fn a_patch_that_does_not_apply_is_reported() {
            let backend = Arc::new(Scripted::failing());
            let registry = ToolRegistry::new();
            cog_core::ToolRegistry::register(&registry, apply_patch(tools(backend.clone())));
            let err = registry
                .execute(
                    "apply_patch",
                    serde_json::json!({ "patch": "--- a\n+++ b\n" }),
                )
                .await
                .expect_err("a failing apply is not a success");
            assert!(err.to_string().contains("did not apply"), "{err}");
        }

        /// 清单按人分开：一个人的清单不是另一个人的。
        #[tokio::test]
        async fn each_employee_keeps_its_own_list() {
            let registry = ToolRegistry::new();
            cog_core::ToolRegistry::register(&registry, todo());
            let two = serde_json::json!({"items": [
                {"content": "read the failing test", "status": "done"},
                {"content": "fix it", "status": "in_progress"},
            ]});
            let one = serde_json::json!({"items": [
                {"content": "something else entirely", "status": "pending"},
            ]});
            let mine = CALLER_AGENT_ID
                .scope("todo-owner-one".to_string(), async {
                    registry.execute("todo", two).await
                })
                .await
                .expect("a list is accepted");
            assert_eq!(mine["pending"], 0);
            assert_eq!(mine["in_progress"], 1);
            assert_eq!(mine["done"], 1);
            CALLER_AGENT_ID
                .scope("todo-owner-two".to_string(), async {
                    registry.execute("todo", one).await
                })
                .await
                .expect("another caller's list is its own");
            let again = CALLER_AGENT_ID
                .scope("todo-owner-one".to_string(), async {
                    registry
                        .execute(
                            "todo",
                            serde_json::json!({"items": [
                                {"content": "read the failing test", "status": "done"},
                                {"content": "fix it", "status": "done"},
                            ]}),
                        )
                        .await
                })
                .await
                .expect("the first caller still owns its list");
            assert_eq!(again["done"], 2);
            assert_eq!(again["in_progress"], 0);
        }

        /// 未知状态是调用方的错，说清楚，而不是当成 pending 收下。
        #[tokio::test]
        async fn an_unknown_status_is_refused() {
            let registry = ToolRegistry::new();
            cog_core::ToolRegistry::register(&registry, todo());
            let err = registry
                .execute(
                    "todo",
                    serde_json::json!({"items": [{"content": "x", "status": "blocked"}]}),
                )
                .await
                .expect_err("blocked is not a status this list has");
            assert!(err.to_string().contains("unknown status"), "{err}");
        }

        struct OneDoc(std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>);
        #[async_trait::async_trait]
        impl cog_core::ObjectBackend for OneDoc {
            async fn put(&self, key: &str, data: &[u8]) -> cog_core::SFResult<String> {
                self.0
                    .lock()
                    .unwrap()
                    .insert(key.to_string(), data.to_vec());
                Ok(format!("memory://{key}"))
            }
            async fn get(&self, key: &str) -> cog_core::SFResult<Option<Vec<u8>>> {
                Ok(self.0.lock().unwrap().get(key).cloned())
            }
            async fn delete(&self, key: &str) -> cog_core::SFResult<()> {
                self.0.lock().unwrap().remove(key);
                Ok(())
            }
            async fn presign_url(&self, _key: &str, _expiry: u64) -> cog_core::SFResult<String> {
                Ok(String::new())
            }
            async fn exists(&self, key: &str) -> cog_core::SFResult<bool> {
                Ok(self.0.lock().unwrap().contains_key(key))
            }
            async fn list(&self, _prefix: Option<&str>) -> cog_core::SFResult<Vec<String>> {
                Ok(self.0.lock().unwrap().keys().cloned().collect())
            }
        }

        #[tokio::test]
        async fn read_design_doc_reads_the_projected_bytes_and_refuses_outside_roots() {
            let objects = Arc::new(OneDoc(std::sync::Mutex::new(
                std::iter::once((
                    "wiki/design-docs/internal-docs/design.md".to_string(),
                    b"# design".to_vec(),
                ))
                .collect(),
            )));
            let registry = ToolRegistry::new();
            cog_core::ToolRegistry::register(&registry, read_design_doc(Some(objects), None));
            let reply = registry
                .execute(
                    "read_design_doc",
                    serde_json::json!({"doc_path": "internal-docs/design.md"}),
                )
                .await
                .unwrap();
            assert_eq!(reply["content"], "# design");
            assert_eq!(reply["sha256"].as_str().map(str::len), Some(64));
            let err = registry
                .execute(
                    "read_design_doc",
                    serde_json::json!({"doc_path": "../secret.md"}),
                )
                .await
                .unwrap_err();
            assert!(
                err.to_string().contains("registered document roots"),
                "{err}"
            );
        }

        #[tokio::test]
        async fn read_design_doc_pages_by_the_shared_page_budget_and_line_range() {
            let body: String = (1..=6).map(|i| format!("line {i}\n")).collect();
            let objects = Arc::new(OneDoc(std::sync::Mutex::new(
                std::iter::once((
                    "wiki/design-docs/internal-docs/long.md".to_string(),
                    body.into_bytes(),
                ))
                .collect(),
            )));
            let budget = Arc::new(AtomicUsize::new(20));
            let registry = ToolRegistry::new();
            cog_core::ToolRegistry::register(
                &registry,
                read_design_doc(Some(objects), Some(budget)),
            );

            let first = registry
                .execute(
                    "read_design_doc",
                    serde_json::json!({"doc_path": "internal-docs/long.md"}),
                )
                .await
                .unwrap();
            assert_eq!(first["total_lines"], 6);
            assert_eq!(first["has_more"], true);
            assert_eq!(first["start_line"], 1);
            let mut seen: Vec<String> = first["content"]
                .as_str()
                .unwrap()
                .lines()
                .map(str::to_string)
                .collect();
            assert_eq!(seen, vec!["line 1", "line 2"]);
            let mut next = first["next_offset"].as_u64().unwrap();
            while next <= 6 {
                let page = registry
                    .execute(
                        "read_design_doc",
                        serde_json::json!({"doc_path": "internal-docs/long.md", "offset": next}),
                    )
                    .await
                    .unwrap();
                let text = page["content"].as_str().unwrap();
                assert!(
                    text.chars().count() <= 20,
                    "a page must stay within the shared budget: {page}"
                );
                seen.extend(text.lines().map(str::to_string));
                if page["has_more"] == true {
                    next = page["next_offset"].as_u64().unwrap();
                    assert!(next > 1);
                } else {
                    break;
                }
            }
            assert_eq!(
                seen,
                (1..=6).map(|i| format!("line {i}")).collect::<Vec<_>>(),
                "walking next_offset must cover the whole document"
            );

            let slice = registry
                .execute(
                    "read_design_doc",
                    serde_json::json!({
                        "doc_path": "internal-docs/long.md",
                        "offset": 3,
                        "limit": 2
                    }),
                )
                .await
                .unwrap();
            assert_eq!(slice["start_line"], 3);
            assert_eq!(slice["content"], "line 3\nline 4");
            assert_eq!(slice["has_more"], true);
            assert_eq!(slice["total_lines"], 6);
        }

        struct OneBody(std::collections::HashMap<u32, Vec<u8>>);

        #[async_trait::async_trait]
        impl cog_core::BodyStore for OneBody {
            async fn open(&self) -> SFResult<Box<dyn cog_core::BodyWriter>> {
                Err(SFError::Agent("test body store is read-only".into()))
            }

            async fn read(&self, oid: u32) -> SFResult<Vec<u8>> {
                self.0
                    .get(&oid)
                    .cloned()
                    .ok_or_else(|| SFError::Agent(format!("no test body {oid}")))
            }
        }

        fn sealed_body(oid: u32, bytes: &[u8]) -> serde_json::Value {
            use sha2::{Digest, Sha256};
            let sha256: String = Sha256::digest(bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            serde_json::json!({ "oid": oid, "sha256": sha256, "bytes": bytes.len() })
        }

        fn evidence_registry(
            oid: u32,
            bytes: &[u8],
            budget: Option<Arc<AtomicUsize>>,
        ) -> (ToolRegistry, serde_json::Value) {
            let bodies = Arc::new(OneBody(std::iter::once((oid, bytes.to_vec())).collect()));
            let registry = ToolRegistry::new();
            cog_core::ToolRegistry::register(&registry, read_evidence_body(Some(bodies), budget));
            (registry, sealed_body(oid, bytes))
        }

        #[tokio::test]
        async fn read_evidence_body_requires_one_exact_sealed_pointer() {
            let raw = b"hello";
            let (registry, pointer) = evidence_registry(7, raw, None);
            let sha = pointer["sha256"].as_str().unwrap().to_string();

            let invalid = [
                (serde_json::json!({ "oid": 7 }), "sha256 is required"),
                (
                    serde_json::json!({ "oid": 7, "sha256": sha }),
                    "bytes is required",
                ),
                (
                    serde_json::json!({ "sha256": sha, "bytes": 5 }),
                    "oid is required",
                ),
                (
                    serde_json::json!({ "body": { "oid": 7, "sha256": sha } }),
                    "exactly oid, sha256 and bytes",
                ),
                (
                    serde_json::json!({
                        "body": { "oid": 7, "sha256": sha, "bytes": 5, "extra": true }
                    }),
                    "exactly oid, sha256 and bytes",
                ),
                (
                    serde_json::json!({
                        "body": { "oid": 7, "sha256": "not-a-sha", "bytes": 5 }
                    }),
                    "not sealed correctly",
                ),
                (
                    serde_json::json!({ "oid": 7, "sha256": sha, "bytes": 5, "body": pointer }),
                    "not both",
                ),
                (
                    serde_json::json!({
                        "body": { "oid": 7, "sha256": sha, "bytes": 4 }
                    }),
                    "has 5 bytes",
                ),
                (
                    serde_json::json!({
                        "body": {
                            "oid": 7,
                            "sha256": sealed_body(8, b"hellx")["sha256"],
                            "bytes": 5
                        }
                    }),
                    "has sha256",
                ),
            ];
            for (arguments, expected) in invalid {
                let error = registry
                    .execute("read_evidence_body", arguments.clone())
                    .await
                    .expect_err(&format!("pointer must be refused: {arguments}"));
                assert!(
                    error.to_string().contains(expected),
                    "expected {expected:?} for {arguments}, got {error}"
                );
            }

            let flat = registry
                .execute(
                    "read_evidence_body",
                    serde_json::json!({
                        "oid": 7,
                        "sha256": sha,
                        "bytes": 5
                    }),
                )
                .await
                .expect("the complete flat pointer reads");
            assert_eq!(flat["content"], "hello");
            assert_eq!(flat["encoding"], "utf8");
            assert_eq!(flat["has_more"], false);
        }

        #[tokio::test]
        async fn read_evidence_body_pages_utf8_without_exceeding_limit() {
            let text = "aé中🙂z";
            let (registry, pointer) = evidence_registry(9, text.as_bytes(), None);

            let whole = registry
                .execute("read_evidence_body", serde_json::json!({ "body": pointer }))
                .await
                .unwrap();
            assert_eq!(whole["content"], text);
            assert_eq!(whole["total_bytes"], text.len() as u64);
            assert_eq!(whole["returned_bytes"], text.len() as u64);
            assert_eq!(whole["has_more"], false);
            assert!(whole["next_offset"].is_null());

            let first = registry
                .execute(
                    "read_evidence_body",
                    serde_json::json!({ "body": pointer, "limit": 2 }),
                )
                .await
                .unwrap();
            assert_eq!(first["content"], "a");
            assert_eq!(first["next_offset"], 1);
            assert_eq!(first["has_more"], true);

            let second = registry
                .execute(
                    "read_evidence_body",
                    serde_json::json!({ "body": pointer, "offset": 1, "limit": 2 }),
                )
                .await
                .unwrap();
            assert_eq!(second["content"], "é");
            assert_eq!(second["next_offset"], 3);

            let third = registry
                .execute(
                    "read_evidence_body",
                    serde_json::json!({ "body": pointer, "offset": 3, "limit": 3 }),
                )
                .await
                .unwrap();
            assert_eq!(third["content"], "中");
            assert_eq!(third["next_offset"], 6);

            let short = registry
                .execute(
                    "read_evidence_body",
                    serde_json::json!({ "body": pointer, "offset": 6, "limit": 3 }),
                )
                .await
                .expect_err("a limit ending inside the first character must not expand past it");
            assert!(
                short
                    .to_string()
                    .contains("limit ends before one complete UTF-8 character"),
                "{short}"
            );

            let last = registry
                .execute(
                    "read_evidence_body",
                    serde_json::json!({ "body": pointer, "offset": 6, "limit": 5 }),
                )
                .await
                .unwrap();
            assert_eq!(last["content"], "🙂z");
            assert_eq!(last["has_more"], false);

            let end = registry
                .execute(
                    "read_evidence_body",
                    serde_json::json!({ "body": pointer, "offset": text.len() }),
                )
                .await
                .unwrap();
            assert_eq!(end["content"], "");
            assert_eq!(end["returned_bytes"], 0);
            assert_eq!(end["has_more"], false);

            for arguments in [
                serde_json::json!({ "body": pointer, "offset": 2 }),
                serde_json::json!({ "body": pointer, "offset": text.len() + 1 }),
                serde_json::json!({ "body": pointer, "limit": 0 }),
            ] {
                assert!(registry
                    .execute("read_evidence_body", arguments)
                    .await
                    .is_err());
            }

            let full_chars = serde_json::to_string(&whole).unwrap().chars().count();
            let budget = Arc::new(AtomicUsize::new(full_chars.saturating_sub(3)));
            let (registry, pointer) = evidence_registry(9, text.as_bytes(), Some(budget.clone()));
            let mut offset = 0usize;
            let mut seen = String::new();
            let mut pages = 0usize;
            loop {
                let page = registry
                    .execute(
                        "read_evidence_body",
                        serde_json::json!({ "body": pointer, "offset": offset }),
                    )
                    .await
                    .unwrap();
                let encoded = serde_json::to_string(&page).unwrap().chars().count();
                assert!(
                    encoded <= budget.load(Ordering::Relaxed),
                    "page uses {encoded} chars over budget {}: {page}",
                    budget.load(Ordering::Relaxed)
                );
                seen.push_str(page["content"].as_str().unwrap());
                pages += 1;
                if page["has_more"] != true {
                    break;
                }
                let next = page["next_offset"].as_u64().unwrap() as usize;
                assert!(next > offset);
                offset = next;
            }
            assert!(pages > 1, "the tight budget must page the body");
            assert_eq!(seen, text);
        }

        #[tokio::test]
        async fn read_evidence_body_pages_binary_as_budgeted_base64() {
            let raw: Vec<u8> = (0u8..64).map(|byte| byte | 0x80).collect();
            let (registry, pointer) = evidence_registry(11, &raw, None);

            let whole = registry
                .execute("read_evidence_body", serde_json::json!({ "body": pointer }))
                .await
                .unwrap();
            assert_eq!(whole["encoding"], "base64");
            let full_chars = serde_json::to_string(&whole).unwrap().chars().count();
            let budget = Arc::new(AtomicUsize::new(full_chars.saturating_sub(20)));
            let (registry, pointer) = evidence_registry(11, &raw, Some(budget.clone()));

            use base64::Engine as _;
            let mut offset = 0usize;
            let mut decoded = Vec::new();
            let mut pages = 0usize;
            loop {
                let page = registry
                    .execute(
                        "read_evidence_body",
                        serde_json::json!({ "body": pointer, "offset": offset }),
                    )
                    .await
                    .unwrap();
                let encoded = serde_json::to_string(&page).unwrap().chars().count();
                assert!(
                    encoded <= budget.load(Ordering::Relaxed),
                    "binary page uses {encoded} chars over budget {}: {page}",
                    budget.load(Ordering::Relaxed)
                );
                assert_eq!(page["encoding"], "base64");
                let chunk = base64::engine::general_purpose::STANDARD
                    .decode(page["content_base64"].as_str().unwrap())
                    .unwrap();
                assert_eq!(chunk.len() as u64, page["returned_bytes"].as_u64().unwrap());
                decoded.extend_from_slice(&chunk);
                pages += 1;
                if page["has_more"] != true {
                    break;
                }
                let next = page["next_offset"].as_u64().unwrap() as usize;
                assert!(next > offset);
                offset = next;
            }
            assert!(pages > 1, "the tight budget must page the binary body");
            assert_eq!(decoded, raw);
        }
    }
}
