//! Observable implementation for cog-agent.
//! Exposes the agent's cumulative run counters.

use async_trait::async_trait;
use cog_core::observability::{DimensionSpec, Observable, RawMetric, TraceFragment};
use cog_core::SFResult;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

static GLOBAL: OnceLock<Arc<AgentObservable>> = OnceLock::new();

/// 这一轮在用的窗口（token）——一条读数，不是配置项。
///
/// 谁在用它：属主约定的容量（`cogneva::owner_memory::bucket_limit_chars`）按窗口
/// 的 1/16 定上限，工具结果的预算也按窗口算。所以它自己必须读得到：一个由别的
/// 界导出、却没人能读的输入，换窗口时没有人看得出那条界为什么变了。
///
/// 量不到（`ContextWindowSource::Unstated`）时**不印这条序列**——0 会被读成
/// 「窗口是零」，而「没人说过」是另一种情形，它在读数面上就该是缺席。
pub const CONTEXT_WINDOW_TOKENS: &str = "agent_context_window_tokens";

/// 窗口那条读数按「谁说的」归属时的标签键。
///
/// 与 [`crate::LABEL_CEILING_SOURCE`] 同值不同序列：一个说轮次上限是谁给的，
/// 一个说窗口是谁给的，两边都必须分得开「钉死的数、厂商规格、实测抬上去、
/// 实测压下来」。
pub const LABEL_WINDOW_SOURCE: &str = crate::LABEL_CEILING_SOURCE;

pub fn global_observable() -> Arc<AgentObservable> {
    GLOBAL
        .get_or_init(|| Arc::new(AgentObservable::new()))
        .clone()
}

/// Agent-level observable state.
/// Tracks how the agent's runs ended and what the process is doing.
#[derive(Default)]
pub struct AgentObservable {
    run_count: AtomicU64,
    success_count: AtomicU64,
    budget_exhausted_count: AtomicU64,
    total_steps: AtomicU64,
    total_tool_calls: AtomicU64,
    /// Per-role counts of how a role's runs ended, keyed by role.
    ///
    /// Readings, not inputs: a label says which roster row keeps meeting a
    /// guardrail, and nothing here decides what a run does. The key is a role,
    /// which is a closed set the code names — not a task id or a path, which
    /// would grow without bound.
    role_calibrations: Arc<Mutex<HashMap<String, RoleCalibration>>>,
    /// The agents the manager currently holds, one entry per live object.
    ///
    /// Published by the manager on every change and read at scrape time, so the
    /// count is the roster as it stands rather than the last event that touched
    /// it. The age is computed here for the same reason: an age written at the
    /// moment an agent was created stops growing the moment nothing else
    /// happens, and "nothing else happened" is exactly the state a leaked agent
    /// is in.
    ///
    /// The roster exists beside `role_calibrations` rather than inside it
    /// because they answer different questions about the same role: calibration
    /// is what a role's finished runs needed, this is how many of its objects
    /// are still alive. A leak shows up as the count and the age rising while
    /// the runs behind the calibration stop arriving.
    roster: Mutex<Vec<RosterEntry>>,
    /// Every (role, lifetime class) pair the roster has ever held.
    ///
    /// A gauge has no delete: a role whose last agent goes away simply stops
    /// being written, and the last nonzero value stays in the store reading as
    /// "still N alive". So the scrape writes an explicit zero for every role
    /// it has seen, and needs this set to know which those are.
    ///
    /// Paired with the lifetime class, not just the role: the two classes are
    /// two populations under one name, and the age reading only means anything
    /// within one of them. A role that has held both would otherwise be one
    /// key, so one of the two series would never be written zero and the other
    /// would be born from whatever count the role happened to have.
    roster_roles: Mutex<HashMap<(String, bool), ()>>,
    /// How many objects have been retired, keyed by role and lifetime class.
    ///
    /// The roster count answers "how many are alive"; this answers "is
    /// retirement running at all". A roster that stops growing is also what a
    /// system that stopped creating agents looks like, so the count alone can
    /// never say whether anything was ever let go.
    retired_total: Mutex<HashMap<(String, bool), u64>>,
    /// Retirements whose consumer outlived the budget, keyed by role, lifetime
    /// class and whether the agent was busy when it was asked to leave.
    ///
    /// The two states are kept apart because they call for different repairs: a
    /// busy agent that will not stop means the budget is smaller than a turn, an
    /// idle one means the read loop never looked at the signal.
    retire_timeout_total: Mutex<HashMap<(String, bool, bool), u64>>,
    /// Inbox commands this process finished and acknowledged, keyed by kind.
    ///
    /// The delivery path had no reading at all: a command that ran and a
    /// command that was written to a stream no consumer group reads left the
    /// same evidence behind, which was a log line from the sender and nothing
    /// else. This is the denominator that makes the two below readable as a
    /// rate rather than as isolated events.
    inbox_delivered_total: Mutex<HashMap<&'static str, u64>>,
    /// Inbox commands whose handler failed and that were left pending for
    /// retry, keyed by kind.
    ///
    /// A failed command is not redelivered until this consumer next starts, so
    /// without a counter it is invisible until a restart: the sender saw its
    /// publish succeed, the queue holds the message, and no run will happen.
    inbox_undelivered_total: Mutex<HashMap<&'static str, u64>>,
    /// Inbox payloads that were not a command at all and went to the
    /// dead-letter queue.
    ///
    /// Counted apart from the failures because the repair is different: these
    /// can never succeed on redelivery, which is why they are acked out.
    inbox_poisoned_total: AtomicU64,
    /// Sends the addressing tool refused before writing anything, keyed by the
    /// reason it refused.
    ///
    /// The refusal is the correct behaviour, but a caller that keeps naming
    /// agents nobody holds is a broken producer, and the sender's retry loop
    /// looks the same as a working one from the outside.
    inbox_refused_total: Mutex<HashMap<&'static str, u64>>,
    /// Sends that waited for an answer, keyed by how the wait ended.
    ///
    /// An ask that timed out is not a failed send: the command was published
    /// and the target may still be running it, so no failure counter moves and
    /// no queue depth changes. The caller learns it from the tool result and
    /// nobody else would ever learn it at all, which is what this is for.
    inbox_ask_total: Mutex<HashMap<&'static str, u64>>,
    /// 每一轮跑完时，这件活的声明来自哪一类，按来源计数。
    ///
    /// 与 [`RoleCalibration`] 分开：那个按角色名数结局，这个数的是「这轮待遇
    /// 由什么决定」里属于活自己的那一半。四态全部计数，包括 `Unreadable`——
    /// 「说了但读不出来」单列一格，才看得出有多少活带着一句没人读懂的话在跑。
    decisions_by_declaration: Mutex<HashMap<cog_core::DeclarationState, u64>>,
    /// 每一轮跑完时，轮次上限是哪一个来源给的，按来源计数。
    ///
    /// 与 `decisions_by_declaration` 并列而不是交叉成一张表：交叉之后每一格
    /// 都是一小撮运行，而这两个问题各自有各自的读者——一个问「活自己说了没」，
    /// 一个问「上限是操作者钉的还是实测出来的」。交叉表只会同时答不上来。
    decisions_by_ceiling: Mutex<HashMap<CeilingSource, u64>>,
    /// How many tasks the pool may run at once, how many workers it holds, and
    /// the measured capacity those two are converging on.
    ///
    /// Published apart from the roster on purpose: the roster is how many
    /// workers this process holds, which does not change when the container
    /// tightens, and a pool that kept every worker but let one hold a task read
    /// exactly like a busy one on the roster alone.
    pool_slots: AtomicU64,
    pool_workers: AtomicU64,
    /// How many tasks the container was measured to fit, once it has been.
    /// Absent until a task has run and finished: a zero here would read as a
    /// container nothing fits in.
    pool_capacity: Mutex<Option<usize>>,
    /// Working set over limit, when the container could be read. `None` is
    /// "not measured" and writes no series: a zero here would read as a
    /// container with nothing in it.
    pool_memory_fraction: Mutex<Option<f64>>,
    /// What this process's calls have measured about the upstream's window.
    ///
    /// The window is a property of the upstream deployment, not of this tree:
    /// no file here carries it, and the value in `agent_loop` is a bootstrap
    /// rather than a fact. Two things measure it, and both are free — they are
    /// sides of calls that were being made anyway:
    ///
    /// - a served call reports the prompt tokens it took, so the window is at
    ///   least that large;
    /// - a refusal that says the prompt was too long and names the limit says
    ///   exactly how large the window is.
    ///
    /// Kept in the process and not per agent or per role: the upstream is a
    /// property of the deployment, so every employee talking to it is talking
    /// to the same window.
    ///
    /// An `Arc` rather than a plain `Mutex` because the runtime holds the same
    /// cell: the call that measures the window happens inside a runtime that
    /// was built from this observable, and handing it the cell keeps the
    /// measurement and the decision looking at one number.
    context_measurements: Arc<Mutex<ContextMeasurements>>,
}

/// One runtime's handle on the process's window measurements, kept per model.
///
/// Cloneable and cheap: the observable owns one, and every runtime built from
/// it takes a clone. The buckets are shared because the upstream is shared —
/// but the *model* answering is not necessarily the same: a deployment lets
/// each session pick one, and a limit stated by one model says nothing about
/// the next one's window. So a measurement is filed under the model that made
/// it, and [`Self::decision_for`] reads the bucket of the model in use.
#[derive(Clone, Default)]
pub struct ContextWindowProbe {
    measurements: Arc<Mutex<ContextMeasurements>>,
}

/// 一只型号量到的三样东西，单位与上游一致：token。
#[derive(Debug, Clone, Copy, Default)]
struct ModelMeasurements {
    /// The largest prompt this model accepted here; zero for none yet.
    accepted_max: u64,
    /// The smallest limit a refusal from this model named. `None` is "not
    /// measured", which is a different fact from any number: a refusal that
    /// names no number teaches nothing, and reading it as zero would collapse
    /// the budget.
    limit_min: Option<u64>,
    /// 上游回报的型号在厂商规格里公布的那个窗口（`cog_core::model_windows::configured`，来自 LLM 设置页）。
    ///
    /// 与下面两个实测分开存：它是「厂商说过多少」，不是「这台机器上量到多少」。
    /// 两者的来源在读数面上必须分得开——规格查不到时这里是 `None`，与「规格说
    /// 就是 0」不是一件事。它是起点而不是事实：实测（尤其拒收时自述的界）
    /// 永远压在它上面。
    published: Option<u64>,
}

/// 按型号分桶的读数，外加一桶「上游没报型号」时量到的数。
///
/// 为什么要分桶：设置页让每段对话挑一只型号，同一个进程里可以同时跑着窗口不同
/// 的两只。甲的拒收自述的是甲的界，混进一个数里，小的那只就会一直压着大的那只
/// ——而那正是「用哪只型号就用哪只型号的窗口」要避免的。
///
/// `unattributed` 只在型号从头到尾没报出来时才非空（有的上游不回型号）。那时确实
/// 不知道答话的是哪一只，只能按实测优先、宁可保守的老口径算进每一只的决定；
/// 它出现得越少，这条退化越不要紧。
#[derive(Debug, Clone, Default)]
struct ContextMeasurements {
    per_model: HashMap<String, ModelMeasurements>,
    unattributed: ModelMeasurements,
}

impl ContextMeasurements {
    /// 桶名：大小写不决定查不查得到（与 `cog_core::model_windows` 同一条）。
    fn key(model: &str) -> String {
        model.trim().to_ascii_lowercase()
    }

    fn bucket_mut(&mut self, model: Option<&str>) -> &mut ModelMeasurements {
        match model.map(Self::key).filter(|key| !key.is_empty()) {
            Some(key) => self.per_model.entry(key).or_default(),
            None => &mut self.unattributed,
        }
    }

    /// 这只型号此刻的读数：它自己的，叠上「没报型号」那一桶。
    fn reading(&self, model: Option<&str>) -> ModelMeasurements {
        let own = model
            .map(Self::key)
            .filter(|key| !key.is_empty())
            .and_then(|key| self.per_model.get(&key).copied())
            .unwrap_or_default();
        ModelMeasurements {
            accepted_max: own.accepted_max.max(self.unattributed.accepted_max),
            limit_min: match (own.limit_min, self.unattributed.limit_min) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            },
            published: own.published.or(self.unattributed.published),
        }
    }
}

/// Which input decided the window this process trims to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextWindowSource {
    /// 没有任何一条读数说过窗口：没有型号报过名，也没有部署声明的值可兜底
    /// （文档里没有那一格）。这是「量不到」那一档，必须与「量到正好是这个数」
    /// 分得开——此时窗口是 `None`，调用方读作「不设界」，而不是零个 token。
    Unstated,
    /// 上游回报的型号在厂商公布的规格里查到了窗口，且没有实测数据压过它。
    /// 这是「厂商说的」：比任何本地缺省值都更接近真窗口，但仍然不是实测。
    PublishedSpec,
    /// A served call reported a prompt larger than the starting point, so the
    /// window is at least that large; the window was raised to it.
    MeasuredAccepted,
    /// A refusal named the upstream's limit; the window was lowered to it.
    /// This one is authoritative: it is the upstream stating its own bound.
    MeasuredLimit,
}

impl ContextWindowSource {
    /// 型号声明的窗口是否比当前在用的预算还小。
    ///
    /// 这条比较回答的是与「窗口太大」相反的问题：**有人按一个比型号更小的数在裁**。
    /// 只有 `PublishedSpec` 才会这样——另外三种来源要么是实测抬上去的（那时它就在
    /// 预算上），要么根本没人说过（没有界可裁）。所以它不是一个阈值，是一次来源判定：
    /// 型号说了 200K，而这一轮的预算还在 64K，说明那 64K 没有出处。
    pub fn narrower_than(self, window: Option<usize>, in_use: usize) -> bool {
        matches!(self, Self::PublishedSpec) && window.is_some_and(|tokens| in_use < tokens)
    }

    /// The word this source is stored and read under. A reader taking its
    /// predicate from here cannot drift from the writer.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unstated => "unstated",
            Self::PublishedSpec => "published_spec",
            Self::MeasuredAccepted => "measured_accepted",
            Self::MeasuredLimit => "measured_limit",
        }
    }
}

/// Every kind of inbox command this build can execute.
///
/// The series are written for all of these on every scrape, not only for the
/// ones that have been seen, so that a zero is a measurement rather than an
/// absence. Kept as a list beside [`inbox_kind`] so a variant added to the wire
/// form without a label here shows up as a compile error at the match below
/// rather than as a command counted under nothing.
const INBOX_KINDS: [&str; 5] = ["prompt", "continue", "abort", "reset", "steering"];

/// The reasons the addressing tool refuses a send before it writes anything.
///
/// Closed for the same reason the kinds are: one of these means the caller
/// named an agent nobody holds, the other means the roster itself could not be
/// read, and they call for different repairs.
const INBOX_REFUSAL_REASONS: [&str; 2] = ["no_live_agent", "roster_unreadable"];

/// How a waited-for answer ended.
///
/// `timeout` says the wait gave up, not that the send failed — the distinction
/// is the reason these are counted apart from deliveries: a target that keeps
/// taking longer than its askers are willing to wait is a capacity question,
/// while a stream that closes under the reader is a broken channel.
///
/// `abandoned` is the fourth: the asker stopped before the wait could return,
/// either because the turn that was waiting was cancelled or because the send
/// failed after the reply stream already existed. It is counted apart from
/// `timeout` because the repair is different — nothing is slow here; the party
/// that was going to read the answer went away, so the answer will be written
/// to a stream nobody is subscribed to. Before this cell existed the reply
/// stream of a cancelled ask was simply left in the backend with no record that
/// it had ever been asked for.
const INBOX_ASK_OUTCOMES: [&str; 4] = ["replied", "timeout", "stream_error", "abandoned"];

/// The label an inbox command is counted under.
///
/// A closed set rather than the wire tag read back out of the payload: the set
/// of commands a build can execute is fixed by this enum, and a label taken
/// from bytes would let a producer choose the cardinality of the series.
pub(crate) fn inbox_kind(msg: &cog_core::InboxMessage) -> &'static str {
    match msg {
        cog_core::InboxMessage::Prompt { .. } => "prompt",
        cog_core::InboxMessage::Continue { .. } => "continue",
        cog_core::InboxMessage::Abort => "abort",
        cog_core::InboxMessage::Reset => "reset",
        cog_core::InboxMessage::Steering { .. } => "steering",
    }
}

/// The label a role's lifetime class is published under.
fn lifetime_label(task_scoped: bool) -> &'static str {
    if task_scoped {
        "task"
    } else {
        "process"
    }
}

/// One live agent as the manager holds it.
#[derive(Clone)]
struct RosterEntry {
    role: String,
    created_at: std::time::Instant,
    /// Whether this object is scoped to a task or lives as long as the process.
    ///
    /// Carried into the exposition because the age reading is only judgeable
    /// within one of the two: one process-lifetime agent makes the age of the
    /// oldest object climb to the process uptime forever, and every forgotten
    /// task-scoped agent hides behind it.
    task_scoped: bool,
}

/// How a role's own finished runs ended.
#[derive(Default)]
struct RoleCalibration {
    /// Runs of this role that were cut off at the ceiling. A run that stops
    /// this way is direct evidence the ceiling was binding, which is what an
    /// operator needs to see when the derived value is not moving.
    exhausted_runs: u64,
    /// Of those, the ones that ended with no answer at all — the run spent its
    /// whole budget and the forced final ask did not produce one either. Kept
    /// apart from `exhausted_runs` because that series also carries the runs the
    /// forced ask salvaged (`RunOutcome::DeliveredAfterExhaustion`), and the two
    /// endings cost the same and mean different things: one bought nothing, the
    /// other bought an answer out of a budget it had already spent. A reader
    /// told only the total cannot tell a role whose ceiling is too low from one
    /// whose work is simply not answering.
    exhausted_no_deliverable_runs: u64,
    /// Runs of this role that ended because a guardrail rule refused their
    /// calls. Kept per role because the answer an operator needs — which role
    /// keeps meeting a rule, and whether the rule is the one that role works
    /// under — is a question about that role, not about the process.
    refused_runs: u64,
}

/// How an agent run ended.
///
/// A run that spent its whole iteration budget still reading and testing has
/// bought nothing: it hands back a sentinel, not an answer. Counting it as a
/// success hides the ending that costs the most tokens, so the endings are
/// distinguished here and counted apart — including the one that delivers
/// anyway, because "it delivered" and "it delivered out of a budget it had
/// already spent" cost the same and mean different things.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    /// The model stopped calling tools and produced an answer.
    Delivered,
    /// The iteration budget ran out, and the forced ask still produced an
    /// answer. The run handed something back, but how long it *needed* is
    /// unmeasured — it was cut off — so this ending may not feed the
    /// calibration that decides how long this role's runs may be.
    DeliveredAfterExhaustion,
    /// The iteration budget ran out before an answer was written.
    BudgetExhausted,
    /// 这一轮的窗口连自己上一步的结果都装不下：地板（system 与首条 user）
    /// 本身就超预算，于是每条结果进来都在同一拍被裁掉，模型每一轮收到的是
    /// 同一份请求。与 [`Self::BudgetExhausted`] 分开计：那一个说「再给几轮就行」，
    /// 这一个说「给多少轮都一样」——要改的是任务输入的大小或窗口预算。
    Unreadable,
    /// 这一轮把一段时间花在了只读调用上：被提醒过两次「工作树没动」，仍然没有
    /// 写下去。与 [`Self::BudgetExhausted`] 分开计：那一个说轮数不够，这一个说
    /// 轮数够了、动作没有——再给轮数只会换来同一批读。
    NoProgress,
    /// 进程被要求停下，运行在回合边界主动让路。
    ///
    /// 与 [`Self::BudgetExhausted`] 分开计：那一个说「再给几轮就行」，这一个
    /// 说这次运行是被外部叫停的，轮数还有。它不算交付（没有答案），也不该算
    /// 这个角色失败——真正读它的是重投之后那一次续跑。
    ///
    /// A run that stopped between turns because the process is shutting down.
    /// It delivered nothing, but nothing it did was wasted: the conversation is
    /// left open and the next dispatch resumes from it.
    Preempted,
    /// A guardrail rule refused a tool call and the run's refusal allowance was
    /// spent, so the run stopped without an answer.
    ///
    /// Apart from the two budget endings on purpose: those say the role needed
    /// more turns, and the cure is a larger ceiling. This one says a rule stood
    /// in the way, and buying more turns would only buy the same refusal again.
    /// Counted per role because the rule that refuses is usually the role's, and
    /// a total across roles cannot say which one keeps meeting it.
    Refused,
}

impl RunOutcome {
    /// Whether this ending handed an answer back.
    ///
    /// Two readers judge the same endings the same way — the per-role success
    /// counter and whatever scores the skill the role was bound to — so the
    /// rule sits here rather than being restated at each of them. A run cut off
    /// at the ceiling that still answered counts, because it did hand something
    /// back; one that spent the budget without an answer does not.
    pub fn delivered(self) -> bool {
        matches!(self, Self::Delivered | Self::DeliveredAfterExhaustion)
    }
}

/// 这一轮跑的轮次上限是谁给的。
///
/// 只有一格操作者在配置面上明确写下的数，和一格「没人写」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CeilingSource {
    /// 操作者明确写在配置面上的上限。
    Operated,
    /// 没人写上限：这一轮没有轮数天花板。
    Unmeasured,
}

impl CeilingSource {
    /// 读数标签上的那个词。
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Operated => "operated",
            Self::Unmeasured => "unmeasured",
        }
    }
}

/// 一轮运行跑完之后的代价，三项都是读数直接要用的量。
///
/// 打成一个值而不是三个位置参数：它们一起进 [`AgentObservable::record_run`]，
/// 一起决定「这一轮值多少」；逐项摆出来时，多一个读数项就多一个参数，而漏传
/// 一项在编译期看不见——结构体字段少一项就会在解构处响。
#[derive(Debug, Clone, Copy)]
pub struct RunCost {
    /// 上限与实测窗口使用的单位：轮数。
    pub iterations: u32,
    /// 助手回合数。
    pub steps: usize,
    /// 工具调用次数。
    pub tool_calls: usize,
}

/// 一轮运行跑完之后要记下的「待遇由谁决定」。
///
/// 与结局、花销一起在 [`AgentObservable::record_run`] 的同一处写，而不是由调用方
/// 顺手另记一笔：那一笔漏掉时，来源计数会安静地小于运行总数，而「小于」在读数面
/// 上看不出是漏记还是这部分运行本来就不存在。传一个值而不是两个可选参数，也让
/// 「这一轮没说」只能是一个明确的 `Unstated`，不能是忘了传。
#[derive(Debug, Clone, Copy)]
pub struct RunDecision {
    /// 这件活的声明来自哪一类。
    pub declaration: cog_core::DeclarationState,
    /// 轮次上限是哪个来源给的。
    pub ceiling: CeilingSource,
}

#[cfg(test)]
impl RunDecision {
    /// 单元测试里不关心待遇时的取值：没有声明，也没有设轮次上限。
    ///
    /// 只在本 crate 的测试里可用；其它 crate 的测试要自己写出那两个值，
    /// 因为那里的运行通常正是在验证其中一个。
    pub const fn no_declaration() -> Self {
        Self {
            declaration: cog_core::DeclarationState::Unstated,
            ceiling: CeilingSource::Unmeasured,
        }
    }
}

impl AgentObservable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Publish the pool's concurrency and the reading that decided it.
    ///
    /// `capacity` and `memory_fraction` are `None` when they have not been
    /// measured, and then no series is written at all: the pool holds where it
    /// is in that state, and a zero would say the opposite.
    pub fn publish_pool_sizing(
        &self,
        slots: usize,
        workers: usize,
        capacity: Option<usize>,
        memory_fraction: Option<f64>,
    ) {
        self.pool_slots.store(slots as u64, Ordering::Relaxed);
        self.pool_workers.store(workers as u64, Ordering::Relaxed);
        *self
            .pool_capacity
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = capacity;
        *self
            .pool_memory_fraction
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = memory_fraction;
    }

    /// Replace the published roster with `entries`
    /// (agent id, role, creation instant, task scoped).
    ///
    /// Replaced wholesale rather than incremented on create and on retire: a
    /// reader comparing a count that was incremented and decremented on two
    /// separate paths can only ask whether the two balanced, and a path that
    /// failed to decrement looks exactly like a path that never ran. Publishing
    /// the list makes the manager the single owner of the truth and the scrape
    /// a plain view of it.
    ///
    pub fn publish_roster(
        &self,
        entries: impl IntoIterator<Item = (String, String, std::time::Instant, bool)>,
    ) {
        let next: Vec<RosterEntry> = entries
            .into_iter()
            .map(|(_agent_id, role, created_at, task_scoped)| RosterEntry {
                role,
                created_at,
                task_scoped,
            })
            .collect();
        {
            let mut roles = self
                .roster_roles
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for entry in &next {
                roles.insert((entry.role.clone(), entry.task_scoped), ());
            }
        }
        *self
            .roster
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = next;
    }

    /// Record one retirement, and whether its consumer ended on time.
    ///
    /// A repeated call on an already-retired object reports `performed: false`
    /// and is not counted: a task that reaches its terminal state twice would
    /// otherwise double its own retirement in the series, and the number would
    /// stop being "how many objects were let go".
    pub fn record_retirement(
        &self,
        role: &str,
        task_scoped: bool,
        report: crate::agent::RetireReport,
    ) {
        if !report.performed {
            return;
        }
        {
            let mut retired = self
                .retired_total
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *retired.entry((role.to_string(), task_scoped)).or_insert(0) += 1;
        }
        if !report.consumer_ended {
            let mut timeouts = self
                .retire_timeout_total
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *timeouts
                .entry((role.to_string(), task_scoped, report.was_busy))
                .or_insert(0) += 1;
        }
    }

    /// Record one inbox command this process ran and acknowledged.
    pub fn record_inbox_delivered(&self, kind: &'static str) {
        let mut counts = self
            .inbox_delivered_total
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *counts.entry(kind).or_insert(0) += 1;
    }

    /// Record one inbox command whose handler failed, left pending for retry.
    pub fn record_inbox_undelivered(&self, kind: &'static str) {
        let mut counts = self
            .inbox_undelivered_total
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *counts.entry(kind).or_insert(0) += 1;
    }

    /// Record one inbox payload that was not a command and went to the DLQ.
    pub fn record_inbox_poisoned(&self) {
        self.inbox_poisoned_total.fetch_add(1, Ordering::Relaxed);
    }

    /// Record a send the addressing tool refused, by the reason it gave.
    pub fn record_inbox_refused(&self, reason: &'static str) {
        let mut counts = self
            .inbox_refused_total
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *counts.entry(reason).or_insert(0) += 1;
    }

    /// Record one send that waited for an answer, by how the wait ended.
    pub fn record_inbox_ask(&self, outcome: &'static str) {
        let mut counts = self
            .inbox_ask_total
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *counts.entry(outcome).or_insert(0) += 1;
    }

    /// Record a high-level agent run (called by AgentRuntime::run).
    ///
    /// `role` labels the ending counts only: a role is a free label and does not
    /// decide any treatment. `cost.iterations` is the run length in turns.
    pub fn record_run(
        &self,
        _agent: &str,
        role: &str,
        outcome: RunOutcome,
        cost: RunCost,
        decision: RunDecision,
    ) {
        self.run_count.fetch_add(1, Ordering::Relaxed);
        // 「这轮待遇由谁决定」在同一处记账：漏记时来源计数会小于运行总数，
        // 而分开记的两个调用点迟早会有一个被绕过。
        *self
            .decisions_by_declaration
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(decision.declaration)
            .or_insert(0) += 1;
        *self
            .decisions_by_ceiling
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(decision.ceiling)
            .or_insert(0) += 1;
        if outcome.delivered() {
            self.success_count.fetch_add(1, Ordering::Relaxed);
        }
        self.total_steps
            .fetch_add(cost.steps as u64, Ordering::Relaxed);
        self.total_tool_calls
            .fetch_add(cost.tool_calls as u64, Ordering::Relaxed);

        let mut calibrations = self
            .role_calibrations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let calibration = calibrations.entry(role.to_string()).or_default();
        // Counted here, at the run's end, and not at the moment the ceiling is
        // judged spent (`note_budget_exhausted`): only the ending says whether
        // the forced ask produced an answer. The judgement-time counter cannot
        // tell the two apart, which is exactly the gap this one fills.
        if outcome == RunOutcome::BudgetExhausted {
            calibration.exhausted_no_deliverable_runs += 1;
        }
        if outcome == RunOutcome::Refused {
            calibration.refused_runs += 1;
        }
    }

    /// Note that a run's iteration budget was spent, at the moment the budget is
    /// judged spent rather than at the end of the run.
    ///
    /// What a run cost and what it finally handed back are two facts about two
    /// moments. Recorded only at the end, a run that spent everything and was
    /// then salvaged by the forced ask would read exactly like one that never
    /// came near the ceiling: the ending that costs the most tokens, reported as
    /// the healthy one. Recorded here, it is counted whatever ending the run
    /// lands on — and counted even if it never lands on one.
    pub fn note_budget_exhausted(&self, role: &str) {
        self.budget_exhausted_count.fetch_add(1, Ordering::Relaxed);
        let mut calibrations = self
            .role_calibrations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        calibrations
            .entry(role.to_string())
            .or_default()
            .exhausted_runs += 1;
    }

    /// This process's window measurements, for a runtime to hold.
    pub fn context_probe(&self) -> ContextWindowProbe {
        ContextWindowProbe {
            measurements: Arc::clone(&self.context_measurements),
        }
    }

    /// The measurements as they stand: `(accepted_max, limit_min)`.
    ///
    /// For the reading surface: a zero accepted size and a `None` limit are
    /// "not measured yet", and a series that shows the numbers as they are is
    /// what keeps the bootstrap readable as a bootstrap.
    pub fn context_measurements(&self) -> (u64, Option<u64>) {
        self.context_probe().measurements(None)
    }

    /// Note that a refusal named the upstream's limit.
    ///
    /// 这不带型号：它答的是「这个进程量到了什么」，读数面用；决定窗口时走
    /// [`ContextWindowProbe::note_limit`]，那条按答话的型号分桶。
    pub fn note_context_limit(&self, limit_tokens: u64) {
        self.context_probe().note_limit(None, limit_tokens);
    }

    /// Note that a served call's prompt was this many tokens.
    pub fn note_context_accepted(&self, prompt_tokens: u64) {
        self.context_probe().note_accepted(None, prompt_tokens);
    }

    /// 记下上游回报的型号在公布规格里的窗口（见 [`ContextWindowProbe::note_published`]）。
    pub fn note_context_published(&self, window_tokens: u64) {
        self.context_probe().note_published(None, window_tokens);
    }

    /// 公布规格里那个窗口；`None` = 还没查到，不是 0。
    pub fn context_published(&self) -> Option<u64> {
        self.context_probe().published(None)
    }

    /// The window this process should trim to, and which input decided it.
    ///
    /// 没有型号时不挑任何一只：只读「上游没报型号」那一桶的实测，读到什么算什么。
    /// `starting` 是调用方手上已有的起点读数——生产里没有部署声明的窗口，构造时
    /// 传 `None`；会话那一层已有决定时把它交进来，不必重算。
    pub fn context_window_decision_for(
        &self,
        starting: Option<usize>,
    ) -> (Option<usize>, ContextWindowSource) {
        let (window, source) = self.context_probe().decision_for(None, starting);
        // 起点比型号公布的窗口还小：这一轮之前，有人按一个更小的数在裁，
        // 而那个数没有出处。现在预算跟着型号走了，所以这是一条**已经改正**的读数，
        // 不是一条当下的故障——它回答的是「那个种子错得多离谱」。
        if let Some(starting) = starting {
            if source.narrower_than(window, starting) {
                tracing::warn!(
                    starting,
                    window = window.unwrap_or_default(),
                    source = source.as_str(),
                    "上下文窗口的起点比型号公布的还小：预算已按型号走，这个种子没有出处"
                );
            }
        }
        (window, source)
    }
}

impl ContextWindowProbe {
    /// Note that a served call's prompt was this many tokens.
    ///
    /// The upstream answered, so its window is at least this large — that is a
    /// measurement, and the only one available on the successful side. Zero
    /// means the upstream reported no count (some faces do not fill
    /// `usage.input`), and then nothing is learned: a zero prompt is not
    /// evidence of a small window.
    ///
    /// 记在答话的那只型号名下：它证明的是这只型号的窗口有多大。
    pub fn note_accepted(&self, model: Option<&str>, prompt_tokens: u64) {
        if prompt_tokens == 0 {
            return;
        }
        let mut held = self
            .measurements
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let bucket = held.bucket_mut(model);
        bucket.accepted_max = bucket.accepted_max.max(prompt_tokens);
    }

    /// Note that a refusal named the upstream's limit.
    ///
    /// The smallest stated limit for *this model* is kept rather than the
    /// newest: the same model may sit behind several upstreams, and a prompt
    /// that fits the largest of them is still refused by the smallest — so the
    /// number that keeps the budget usable without being refused is the
    /// minimum. A limit another model stated says nothing here.
    pub fn note_limit(&self, model: Option<&str>, limit_tokens: u64) {
        if limit_tokens == 0 {
            return;
        }
        let mut held = self
            .measurements
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let bucket = held.bucket_mut(model);
        bucket.limit_min = Some(match bucket.limit_min {
            Some(held) => held.min(limit_tokens),
            None => limit_tokens,
        });
    }

    /// 记下上游回报的型号在厂商规格里公布的窗口。
    ///
    /// 覆盖而不是取小：换了一只型号，起点就该跟着换。真正压住它的是
    /// [`Self::note_limit`] 那条实测，`decision_for` 里更紧的那个界永远说了算。
    pub fn note_published(&self, model: Option<&str>, window_tokens: u64) {
        if window_tokens == 0 {
            return;
        }
        let mut held = self
            .measurements
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        held.bucket_mut(model).published = Some(window_tokens);
    }

    /// 规格里查到的那个窗口（`None` = 还没查到，不是 0）。
    pub fn published(&self, model: Option<&str>) -> Option<u64> {
        self.measurements
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .reading(model)
            .published
    }

    /// The window the given model should trim to, and which input decided it.
    ///
    /// The starting point is, in order: the model's published spec (once an
    /// upstream has named it), the configured value otherwise. Neither is an
    /// authority — nothing in this tree knows the upstream's actual window —
    /// and once a measurement exists the measurement wins in both directions:
    /// the accepted size raises a starting point that was too small, and a
    /// stated limit lowers one that was too large.
    ///
    /// Only this model's measurements are read. The same model behind several
    /// upstreams still takes the minimum stated limit, because any call may
    /// land on the smaller one; a limit *another* model stated is not read at
    /// all, because with per-session model choice it says nothing about this
    /// one. `model` of `None` reads only the bucket for calls whose upstream
    /// never named a model.
    ///
    /// `declared` of `None` means the caller stated no window at all; with no
    /// published spec either, the answer is `None`, which callers read as "no
    /// budget stated" (the unscoped context grows and the first refusal — which
    /// names the real limit for every vendor shape in
    /// [`cog_core::context_limit_from_refusal`] — closes the loop). `None` is
    /// never a window of zero tokens.
    pub fn decision_for(
        &self,
        model: Option<&str>,
        declared: Option<usize>,
    ) -> (Option<usize>, ContextWindowSource) {
        let held = self
            .measurements
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .reading(model);
        let (mut window, mut source) = match held.published {
            Some(published) => (Some(published), ContextWindowSource::PublishedSpec),
            None => (
                declared.map(|declared| declared as u64),
                ContextWindowSource::Unstated,
            ),
        };
        if held.accepted_max > window.unwrap_or(0) {
            window = Some(held.accepted_max);
            source = ContextWindowSource::MeasuredAccepted;
        }
        if let Some(limit) = held.limit_min {
            // 还没说过窗口时，任何具名的界都比「没说」更贴近事实。
            if window.is_none_or(|window| limit < window) {
                window = Some(limit);
                source = ContextWindowSource::MeasuredLimit;
            }
        }
        (
            window.map(|window| window.min(usize::MAX as u64) as usize),
            source,
        )
    }

    /// The measurements as they stand: `(accepted_max, limit_min)`.
    ///
    /// For the reading surface: a zero accepted size and a `None` limit are
    /// "not measured yet", and a series that shows the numbers as they are is
    /// what keeps the bootstrap readable as a bootstrap.
    pub fn measurements(&self, model: Option<&str>) -> (u64, Option<u64>) {
        let held = self
            .measurements
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .reading(model);
        (held.accepted_max, held.limit_min)
    }
}

#[async_trait]
impl Observable for AgentObservable {
    async fn collect_metrics(&self, _dimension: &str) -> SFResult<Vec<RawMetric>> {
        let mut metrics = Vec::new();

        // High-level counters (available in all dimensions)
        let runs = self.run_count.load(Ordering::Relaxed);
        metrics.push(RawMetric::new("agent_run_count", runs as f64));

        // 窗口：属主约定容量与工具结果预算共同的输入。来源进标签，这样换窗口
        // 之后读得出是厂商规格、实测抬高、还是实测压低——三种情形对「那条界
        // 为什么变了」的回答不同。量不到时不印，见 [`CONTEXT_WINDOW_TOKENS`]。
        let (window, window_source) = self.context_window_decision_for(None);
        if let Some(window) = window {
            metrics.push(
                RawMetric::new(CONTEXT_WINDOW_TOKENS, window as f64)
                    .with_label(LABEL_WINDOW_SOURCE, window_source.as_str()),
            );
        }
        metrics.push(RawMetric::new(
            "agent_success_count",
            self.success_count.load(Ordering::Relaxed) as f64,
        ));
        metrics.push(RawMetric::new(
            "agent_budget_exhausted_count",
            self.budget_exhausted_count.load(Ordering::Relaxed) as f64,
        ));
        metrics.push(RawMetric::new(
            "agent_total_steps",
            self.total_steps.load(Ordering::Relaxed) as f64,
        ));
        metrics.push(RawMetric::new(
            "agent_total_tool_calls",
            self.total_tool_calls.load(Ordering::Relaxed) as f64,
        ));

        // 每一轮跑完都记下待遇的两半由谁决定：活自己声明的是哪一态，轮次上限
        // 是操作者明确写下的数还是没写。运行总数是分母——这两族逐个来源加起来
        // 应当等于它，少了就是有运行没记下自己的决定。
        //
        // 写「见过的那些格」而不是每次都写全零：一个从没出现过的来源在这一刻
        // 是零，但 scrape 之间它可能刚发生又刚翻页，写零会把「发生过」抹成
        // 「没发生」。没写过的那一格读作「这进程里没发生过」，这正是对的。
        for (state, count) in self
            .decisions_by_declaration
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
        {
            metrics.push(
                RawMetric::new("agent_runs_by_declaration", *count as f64)
                    .with_label(crate::LABEL_DECLARATION, state.as_str()),
            );
        }
        for (source, count) in self
            .decisions_by_ceiling
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
        {
            metrics.push(
                RawMetric::new("agent_runs_by_ceiling", *count as f64)
                    .with_label(crate::LABEL_CEILING_SOURCE, source.as_str()),
            );
        }

        // The iteration ceiling is decided per role, so the reading of it has
        // to be per role too: a single process-wide number here could not tell
        // an operator which role is being cut off, which is the one question
        // this pair of series exists to answer.
        for (role, calibration) in self
            .role_calibrations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
        {
            metrics.push(
                RawMetric::new(
                    "agent_iteration_budget_exhausted",
                    calibration.exhausted_runs as f64,
                )
                .with_label(crate::LABEL_ROLE, role),
            );
            metrics.push(
                RawMetric::new(
                    "agent_iteration_budget_exhausted_no_deliverable",
                    calibration.exhausted_no_deliverable_runs as f64,
                )
                .with_label(crate::LABEL_ROLE, role),
            );
            // A sibling series, not a label on either of the two above: those
            // count runs that needed more turns, this one counts runs a rule
            // stopped, and raising a ceiling answers only the first. Reported
            // per role because that is the question an operator asks of it.
            metrics.push(
                RawMetric::new(
                    "agent_guardrail_refused_runs",
                    calibration.refused_runs as f64,
                )
                .with_label(crate::LABEL_ROLE, role),
            );
        }

        // The manager's roster, published on every change and read here. Two
        // series per role because either one alone can be read as healthy: a
        // count that stopped falling says nothing about how long the oldest
        // object has been there, and one agent created at boot looks exactly
        // like a busy role on the count alone.
        {
            let roster = self
                .roster
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // Counted per (role, lifetime), not per role. A role can hold both
            // a process-lifetime object and task-scoped ones at the same time,
            // and a count that adds them together answers neither question: the
            // task-scoped series would be inflated by the one object that never
            // dies, so it could sit above its own ceiling forever without any
            // leak, and the process series would move with the workload.
            let mut by_lifetime: HashMap<(&str, bool), (u64, f64)> = HashMap::new();
            for entry in roster.iter() {
                let age = entry.created_at.elapsed().as_secs_f64();
                let slot = by_lifetime
                    .entry((entry.role.as_str(), entry.task_scoped))
                    .or_insert((0, 0.0));
                slot.0 += 1;
                if age > slot.1 {
                    slot.1 = age;
                }
            }
            let roles = self
                .roster_roles
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for ((role, task_scoped), ()) in roles.iter() {
                let lifetime = lifetime_label(*task_scoped);
                let (count, oldest_age) = by_lifetime
                    .get(&(role.as_str(), *task_scoped))
                    .copied()
                    .unwrap_or((0, f64::NAN));
                metrics.push(
                    RawMetric::new("agent_roster", count as f64)
                        .with_label(crate::LABEL_ROLE, role)
                        .with_label(crate::LABEL_LIFETIME, lifetime),
                );
                // Only while the role still holds something. An age with no
                // object behind it would be a number left over from the last
                // scrape, and a reader who takes it as the age of the oldest
                // live agent reads a leak where there is none. The count is the
                // gate: zero there means the age of this role is not a reading.
                if count > 0 {
                    metrics.push(
                        RawMetric::new("agent_roster_oldest_age_seconds", oldest_age)
                            .with_label(crate::LABEL_ROLE, role)
                            .with_label(crate::LABEL_LIFETIME, lifetime),
                    );
                }
            }
        }

        // Retirements, by role and lifetime class. A counter rather than a
        // gauge: the roster above already says how many are alive, and a roster
        // that merely stops growing is also what a system that stopped creating
        // agents looks like. Only this counter tells the two apart.
        {
            let retired = self
                .retired_total
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for ((role, task_scoped), count) in retired.iter() {
                metrics.push(
                    RawMetric::new("agent_retired_total", *count as f64)
                        .with_label(crate::LABEL_ROLE, role)
                        .with_label(crate::LABEL_LIFETIME, lifetime_label(*task_scoped)),
                );
            }
        }
        {
            let timeouts = self
                .retire_timeout_total
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for ((role, task_scoped, was_busy), count) in timeouts.iter() {
                metrics.push(
                    RawMetric::new("agent_retire_timeout_total", *count as f64)
                        .with_label(crate::LABEL_ROLE, role)
                        .with_label(crate::LABEL_LIFETIME, lifetime_label(*task_scoped))
                        .with_label(crate::LABEL_STATE, if *was_busy { "busy" } else { "idle" }),
                );
            }
        }

        // Inter-agent delivery. Printed as a matching pair of counters over the
        // same label set, because either alone can be read as healthy: a
        // process that delivered nothing because nothing was sent and one that
        // delivered nothing because every command failed both leave no
        // `undelivered` series behind, and only the delivered counter beside it
        // says which one happened.
        {
            let delivered = self
                .inbox_delivered_total
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let undelivered = self
                .inbox_undelivered_total
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // Every kind is written, including the ones this process has never
            // seen. A counter left out until its first event makes "no command
            // of this kind has failed" and "this build cannot name this kind"
            // the same absent series, and an alert written over the pair needs
            // the denominator to exist before the first command arrives.
            for kind in INBOX_KINDS {
                metrics.push(
                    RawMetric::new(
                        "agent_inbox_delivered_total",
                        delivered.get(kind).copied().unwrap_or(0) as f64,
                    )
                    .with_label(crate::LABEL_KIND, kind),
                );
                metrics.push(
                    RawMetric::new(
                        "agent_inbox_undelivered_total",
                        undelivered.get(kind).copied().unwrap_or(0) as f64,
                    )
                    .with_label(crate::LABEL_KIND, kind),
                );
            }
        }
        metrics.push(RawMetric::new(
            "agent_inbox_poisoned_total",
            self.inbox_poisoned_total.load(Ordering::Relaxed) as f64,
        ));
        {
            let refused = self
                .inbox_refused_total
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for reason in INBOX_REFUSAL_REASONS {
                metrics.push(
                    RawMetric::new(
                        "agent_inbox_refused_total",
                        refused.get(reason).copied().unwrap_or(0) as f64,
                    )
                    .with_label(crate::LABEL_REASON, reason),
                );
            }
        }
        {
            let asks = self
                .inbox_ask_total
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for outcome in INBOX_ASK_OUTCOMES {
                metrics.push(
                    RawMetric::new(
                        "agent_inbox_ask_total",
                        asks.get(outcome).copied().unwrap_or(0) as f64,
                    )
                    .with_label(crate::LABEL_OUTCOME, outcome),
                );
            }
        }

        // The pool's concurrency and the reading behind it. Written only when
        // a pool exists: a process with the pool switched off has no count to
        // report, and a zero would read as a pool that shrank to nothing.
        let slots = self.pool_slots.load(Ordering::Relaxed);
        if slots > 0 {
            metrics.push(RawMetric::new("agent_pool_slots", slots as f64));
            metrics.push(RawMetric::new(
                "agent_pool_workers",
                self.pool_workers.load(Ordering::Relaxed) as f64,
            ));
            if let Some(capacity) = *self
                .pool_capacity
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
            {
                metrics.push(RawMetric::new("agent_pool_capacity", capacity as f64));
            }
            if let Some(fraction) = *self
                .pool_memory_fraction
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
            {
                metrics.push(RawMetric::new("agent_pool_memory_fraction", fraction));
            }
        }

        Ok(metrics)
    }

    async fn collect_trace(&self, _task_id: &str) -> SFResult<Vec<TraceFragment>> {
        // No per-step records are kept. The series this used to serve were keyed
        // by task id, so their cardinality grew with every task, and nothing read
        // them: the scrape never asks for them and no rule or panel named them.
        Ok(Vec::new())
    }

    /// 空集：这个 observable 的读数不随维度变。它只报累计计数器，采集侧因此
    /// "没有可采维度时采一次"，而不是按维度重复问同一份读数回来。
    fn available_dimensions(&self) -> Vec<DimensionSpec> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一律按「活自己声明了什么、上限谁给的」记账：三样决定者的第一样与第三样
    /// 每轮都要在读数里留下自己那一格。
    ///
    /// 漏记是这条读数的坏法：某一格变小，在读数面上与「这种运行本来就更少」
    /// 长得一样。所以两个方向都判——每个来源的格子数对得上，且加起来等于运行
    /// 总数，没有哪一轮漏报了自己的决定。
    #[tokio::test]
    async fn every_run_names_the_declaration_and_the_ceiling_that_decided_it() {
        let o = AgentObservable::new();
        let decided = |declaration, ceiling| RunDecision {
            declaration,
            ceiling,
        };
        o.record_run(
            "employee-1",
            "generator",
            RunOutcome::Delivered,
            RunCost {
                iterations: 4,
                steps: 9,
                tool_calls: 3,
            },
            decided(cog_core::DeclarationState::Stated, CeilingSource::Operated),
        );
        o.record_run(
            "employee-1",
            "generator",
            RunOutcome::Delivered,
            RunCost {
                iterations: 4,
                steps: 9,
                tool_calls: 3,
            },
            decided(cog_core::DeclarationState::Stated, CeilingSource::Operated),
        );
        o.record_run(
            "employee-1",
            "evaluator",
            RunOutcome::BudgetExhausted,
            RunCost {
                iterations: 10,
                steps: 12,
                tool_calls: 2,
            },
            decided(
                cog_core::DeclarationState::Unstated,
                CeilingSource::Unmeasured,
            ),
        );

        let metrics = o.collect_metrics("").await.expect("collect_metrics");
        let by_label = |name: &str, key: &str| -> HashMap<String, f64> {
            metrics
                .iter()
                .filter(|m| m.name == name)
                .map(|m| (m.labels.get(key).cloned().unwrap_or_default(), m.value))
                .collect()
        };

        let declarations = by_label("agent_runs_by_declaration", crate::LABEL_DECLARATION);
        assert_eq!(declarations.get("stated"), Some(&2.0), "{declarations:?}");
        assert_eq!(declarations.get("unstated"), Some(&1.0), "{declarations:?}");

        let ceilings = by_label("agent_runs_by_ceiling", crate::LABEL_CEILING_SOURCE);
        assert_eq!(ceilings.get("operated"), Some(&2.0), "{ceilings:?}");
        assert_eq!(ceilings.get("unmeasured"), Some(&1.0), "{ceilings:?}");

        let runs = metrics
            .iter()
            .find(|m| m.name == "agent_run_count")
            .map(|m| m.value)
            .expect("agent_run_count");
        let declared: f64 = declarations.values().sum();
        let decided_by: f64 = ceilings.values().sum();
        assert_eq!(
            (declared, decided_by),
            (runs, runs),
            "有运行没记下自己的决定：运行 {runs}，按声明记下 {declared}，按上限来源记下 {decided_by}"
        );
    }

    /// The collector asks an observable that declares no dimensions once, with
    /// an empty name; that is the only call this observable ever answers.
    async fn readings(o: &AgentObservable) -> (f64, f64, f64) {
        let metrics = o.collect_metrics("").await.expect("collect_metrics");
        let read = |name: &str| {
            metrics
                .iter()
                .find(|m| m.name == name)
                .map(|m| m.value)
                .unwrap_or(-1.0)
        };
        (
            read("agent_run_count"),
            read("agent_success_count"),
            read("agent_budget_exhausted_count"),
        )
    }

    /// A role whose last agent was removed must still be written, as zero.
    ///
    /// A gauge has no delete. If the empty role is simply left out of the
    /// scrape, the store keeps the last nonzero value and every reader of it
    /// sees a role that still holds agents, forever.
    #[tokio::test]
    async fn an_emptied_role_is_written_as_zero_rather_than_left_out() {
        let o = AgentObservable::new();
        let now = std::time::Instant::now();
        o.publish_roster(vec![(
            "planner-1".to_string(),
            "planner".to_string(),
            now,
            true,
        )]);
        o.publish_roster(Vec::<(String, String, std::time::Instant, bool)>::new());

        let metrics = o.collect_metrics("").await.expect("collect_metrics");
        let count = metrics
            .iter()
            .find(|m| {
                m.name == "agent_roster"
                    && m.labels.get(crate::LABEL_ROLE).map(String::as_str) == Some("planner")
            })
            .expect("the role is still reported after it emptied");
        assert_eq!(count.value, 0.0);
        assert_eq!(
            count.labels.get(crate::LABEL_LIFETIME).map(String::as_str),
            Some("task")
        );
        assert!(
            !metrics
                .iter()
                .any(|m| m.name == "agent_roster_oldest_age_seconds"),
            "an age with nothing behind it would be the previous scrape's number"
        );
    }

    /// The process-lifetime agent must be separable, or the age reading cannot
    /// be judged: it alone would hold the oldest age at the process uptime and
    /// hide every task agent that was never retired.
    #[tokio::test]
    async fn a_process_lifetime_agent_is_labelled_apart_from_task_agents() {
        let o = AgentObservable::new();
        let now = std::time::Instant::now();
        o.publish_roster(vec![
            ("planner-1".to_string(), "planner".to_string(), now, true),
            (
                "background-loop".to_string(),
                "background_loop".to_string(),
                now,
                false,
            ),
        ]);

        let metrics = o.collect_metrics("").await.expect("collect_metrics");
        let lifetime_of = |role: &str| {
            metrics
                .iter()
                .find(|m| {
                    m.name == "agent_roster"
                        && m.labels.get(crate::LABEL_ROLE).map(String::as_str) == Some(role)
                })
                .and_then(|m| m.labels.get(crate::LABEL_LIFETIME).map(String::as_str))
        };
        assert_eq!(lifetime_of("planner"), Some("task"));
        assert_eq!(lifetime_of("background_loop"), Some("process"));
    }

    /// One role can hold both lifetimes at once, and they are two populations.
    ///
    /// A series that adds them together answers neither question: the task
    /// series would be inflated by the one object that never dies, so it could
    /// sit above its own ceiling with no leak behind it, and the process series
    /// would move with the workload. The age has the same problem one step
    /// further — merging makes the process-lifetime object's age the age of
    /// every task agent under that role, which is the reading that lets a leak
    /// hide.
    ///
    /// Judged as two rows, each carrying its own population's count and oldest
    /// age: a role-only key produces one row with the sum, so both of these
    /// assertions are exactly what it cannot produce.
    #[tokio::test]
    async fn a_role_holding_both_lifetimes_reports_each_population_on_its_own() {
        let o = AgentObservable::new();
        let now = std::time::Instant::now();
        let long_lived = now - std::time::Duration::from_secs(30);
        o.publish_roster(vec![
            ("planner-1".to_string(), "planner".to_string(), now, true),
            ("planner-2".to_string(), "planner".to_string(), now, true),
            (
                "planner-3".to_string(),
                "planner".to_string(),
                long_lived,
                false,
            ),
        ]);

        let metrics = o.collect_metrics("").await.expect("collect_metrics");
        let rows: Vec<_> = metrics
            .iter()
            .filter(|m| {
                m.name == "agent_roster"
                    && m.labels.get(crate::LABEL_ROLE).map(String::as_str) == Some("planner")
            })
            .collect();
        assert_eq!(
            rows.len(),
            2,
            "both lifetimes of one role need a row of their own, not one merged row"
        );
        let count = |lifetime: &str| {
            rows.iter()
                .find(|m| m.labels.get(crate::LABEL_LIFETIME).map(String::as_str) == Some(lifetime))
                .map(|m| m.value)
        };
        assert_eq!(
            count("task"),
            Some(2.0),
            "the two task agents, without the permanent one"
        );
        assert_eq!(
            count("process"),
            Some(1.0),
            "the permanent one, without the task agents"
        );

        let age = |lifetime: &str| {
            metrics
                .iter()
                .find(|m| {
                    m.name == "agent_roster_oldest_age_seconds"
                        && m.labels.get(crate::LABEL_ROLE).map(String::as_str) == Some("planner")
                        && m.labels.get(crate::LABEL_LIFETIME).map(String::as_str) == Some(lifetime)
                })
                .map(|m| m.value)
        };
        let process_age = age("process").expect("the permanent object has an age");
        let task_age = age("task").expect("the task agents have an age");
        assert!(
            process_age >= 29.0,
            "the permanent object is the old one, measured {process_age}"
        );
        assert!(
            task_age < 29.0,
            "the task agents must not inherit the permanent object's age, measured {task_age}"
        );
    }

    /// The counters carry the same two populations the roster does.
    ///
    /// "One object of this lifetime was let go" and "one of the other was" are
    /// different facts — one is the long-lived member being replaced, the other
    /// is a task's agent being released — and a counter keyed by role alone
    /// reports them as one number. The same goes for a consumer that overran
    /// its budget: which lifetime it belonged to decides whether the observer
    /// is looking at a turn that outlasted the budget or a permanent member
    /// that went down.
    #[tokio::test]
    async fn retirement_counters_keep_the_two_lifetimes_apart() {
        let o = AgentObservable::new();
        let retired = |consumer_ended, was_busy| crate::agent::RetireReport {
            performed: true,
            consumer_ended,
            was_busy,
        };
        o.record_retirement("planner", true, retired(true, false));
        o.record_retirement("planner", false, retired(false, true));

        let metrics = o.collect_metrics("").await.expect("collect_metrics");
        let read = |name: &str, role: &str, lifetime: &str, state: Option<&str>| {
            metrics
                .iter()
                .find(|m| {
                    m.name == name
                        && m.labels.get(crate::LABEL_ROLE).map(String::as_str) == Some(role)
                        && m.labels.get(crate::LABEL_LIFETIME).map(String::as_str) == Some(lifetime)
                        && state.map(|s| {
                            m.labels.get(crate::LABEL_STATE).map(String::as_str) == Some(s)
                        }) != Some(false)
                })
                .map(|m| m.value)
        };
        assert_eq!(
            read("agent_retired_total", "planner", "task", None),
            Some(1.0)
        );
        assert_eq!(
            read("agent_retired_total", "planner", "process", None),
            Some(1.0)
        );
        assert_eq!(
            read(
                "agent_retire_timeout_total",
                "planner",
                "process",
                Some("busy")
            ),
            Some(1.0),
            "the permanent member that overran is one timeout, on the process row"
        );
        assert_eq!(
            read(
                "agent_retire_timeout_total",
                "planner",
                "task",
                Some("busy")
            ),
            None,
            "the task agent ended on time and must not appear as a timeout"
        );
    }

    #[tokio::test]
    async fn a_run_that_spent_its_budget_is_counted_as_an_exhaustion_not_a_success() {
        let o = AgentObservable::new();
        o.note_budget_exhausted("generator");
        o.record_run(
            "employee-1",
            "generator",
            RunOutcome::BudgetExhausted,
            RunCost {
                iterations: 10,
                steps: 21,
                tool_calls: 12,
            },
            RunDecision::no_declaration(),
        );

        let (runs, successes, exhausted) = readings(&o).await;
        assert_eq!(runs, 1.0);
        assert_eq!(
            successes, 0.0,
            "a run that wrote no answer must not be counted as a success"
        );
        assert_eq!(exhausted, 1.0);
    }

    /// 抢救回来的那一轮照样把预算花光了。读数必须两件都说：它是一次交付，
    /// 也是一次烧空。只在终局记一次的话，这种结尾会读成完全健康的一轮——
    /// 而它恰恰是最贵的那种。
    #[tokio::test]
    async fn a_run_salvaged_after_spending_its_budget_reads_as_both() {
        let o = AgentObservable::new();
        o.note_budget_exhausted("generator");
        o.record_run(
            "employee-1",
            "generator",
            RunOutcome::DeliveredAfterExhaustion,
            RunCost {
                iterations: 11,
                steps: 21,
                tool_calls: 12,
            },
            RunDecision::no_declaration(),
        );

        let (runs, successes, exhausted) = readings(&o).await;
        assert_eq!(runs, 1.0);
        assert_eq!(successes, 1.0, "它确实把东西交出去了");
        assert_eq!(exhausted, 1.0, "而它确实把预算花光了才交出去");
    }

    #[tokio::test]
    async fn a_run_that_delivered_an_answer_is_counted_as_a_success() {
        let o = AgentObservable::new();
        o.record_run(
            "employee-1",
            "generator",
            RunOutcome::Delivered,
            RunCost {
                iterations: 3,
                steps: 7,
                tool_calls: 2,
            },
            RunDecision::no_declaration(),
        );

        let (runs, successes, exhausted) = readings(&o).await;
        assert_eq!(runs, 1.0);
        assert_eq!(successes, 1.0);
        assert_eq!(exhausted, 0.0);
    }

    /// 每个角色的截断次数要能被读到：上限是不是在绑住某条路径，是这次改动
    /// 存在的原因本身，看不见就等于没改。
    #[tokio::test]
    async fn exhausted_runs_are_readable_per_role() {
        let o = AgentObservable::new();
        // 撞墙记在判定的那一刻，终局记在 run 结束时——按真实顺序两件都走一遍。
        for _ in 0..2 {
            o.note_budget_exhausted("generator");
            o.record_run(
                "employee-1",
                "generator",
                RunOutcome::BudgetExhausted,
                RunCost {
                    iterations: 10,
                    steps: 21,
                    tool_calls: 12,
                },
                RunDecision::no_declaration(),
            );
        }
        o.record_run(
            "employee-1",
            "evaluator",
            RunOutcome::Delivered,
            RunCost {
                iterations: 3,
                steps: 7,
                tool_calls: 2,
            },
            RunDecision::no_declaration(),
        );

        let metrics = o.collect_metrics("D1").await.expect("collect_metrics");
        let exhausted = |role: &str| {
            metrics
                .iter()
                .find(|m| {
                    m.name == "agent_iteration_budget_exhausted"
                        && m.labels.get(crate::LABEL_ROLE).map(String::as_str) == Some(role)
                })
                .map(|m| m.value)
                .unwrap_or(-1.0)
        };
        assert_eq!(exhausted("generator"), 2.0);
        assert_eq!(
            exhausted("evaluator"),
            0.0,
            "a role that never exhausted must read zero, not be missing"
        );
    }

    /// 「跑到顶且没交卷」与「跑到顶、被强制一问救回来」是两种结局，在
    /// `exhausted_runs` 那条总线上读不出差别。这条钉住只数前者的那条序列：
    /// 总额把两者都算上，无交付那条只算真买了空的一个。
    #[tokio::test]
    async fn a_no_deliverable_ending_is_counted_apart_from_a_salvaged_one() {
        let o = AgentObservable::new();
        for _ in 0..2 {
            o.note_budget_exhausted("generator");
            o.record_run(
                "employee-1",
                "generator",
                RunOutcome::BudgetExhausted,
                RunCost {
                    iterations: 10,
                    steps: 21,
                    tool_calls: 12,
                },
                RunDecision::no_declaration(),
            );
        }
        o.note_budget_exhausted("generator");
        o.record_run(
            "employee-1",
            "generator",
            RunOutcome::DeliveredAfterExhaustion,
            RunCost {
                iterations: 10,
                steps: 21,
                tool_calls: 12,
            },
            RunDecision::no_declaration(),
        );

        let metrics = o.collect_metrics("D1").await.expect("collect_metrics");
        let read = |name: &str| {
            metrics
                .iter()
                .find(|m| {
                    m.name == name
                        && m.labels.get(crate::LABEL_ROLE).map(String::as_str) == Some("generator")
                })
                .map(|m| m.value)
                .unwrap_or(-1.0)
        };
        assert_eq!(read("agent_iteration_budget_exhausted"), 3.0);
        assert_eq!(
            read("agent_iteration_budget_exhausted_no_deliverable"),
            2.0,
            "the salvaged run belongs on the total but not on the no-deliverable series"
        );
    }

    /// A run a rule stopped is counted where the per-role reader looks, and
    /// under its own name: a role that keeps meeting a guardrail is a different
    /// finding from one whose ceiling is too low, and the cure is different
    /// too — raising the ceiling answers the second and only re-buys the first.
    #[tokio::test]
    async fn a_run_stopped_by_a_rule_is_counted_per_role_under_its_own_name() {
        let o = AgentObservable::new();
        o.record_run(
            "employee-1",
            "writer",
            RunOutcome::Refused,
            RunCost {
                iterations: 2,
                steps: 3,
                tool_calls: 2,
            },
            RunDecision::no_declaration(),
        );
        o.record_run(
            "employee-1",
            "writer",
            RunOutcome::Refused,
            RunCost {
                iterations: 2,
                steps: 3,
                tool_calls: 2,
            },
            RunDecision::no_declaration(),
        );
        o.record_run(
            "employee-1",
            "planner",
            RunOutcome::Delivered,
            RunCost {
                iterations: 4,
                steps: 9,
                tool_calls: 3,
            },
            RunDecision::no_declaration(),
        );
        // A budget ending must not land on this series: the two are different
        // findings and a reader that cannot separate them cannot act on either.
        o.record_run(
            "employee-1",
            "planner",
            RunOutcome::BudgetExhausted,
            RunCost {
                iterations: 10,
                steps: 21,
                tool_calls: 12,
            },
            RunDecision::no_declaration(),
        );

        let metrics = o.collect_metrics("D1").await.expect("collect_metrics");
        let read = |role: &str| {
            metrics
                .iter()
                .find(|m| {
                    m.name == "agent_guardrail_refused_runs"
                        && m.labels.get(crate::LABEL_ROLE).map(String::as_str) == Some(role)
                })
                .map(|m| m.value)
                .unwrap_or(-1.0)
        };
        assert_eq!(read("writer"), 2.0);
        assert_eq!(
            read("planner"),
            0.0,
            "a role that never met a rule must read zero, not be missing"
        );
    }

    /// 这一组就是这个 observable 的全部产出。多一个名字就多一条没人读的序列，
    /// 少一个名字就是一条静默消失的读数，两种都要在这里响。
    #[tokio::test]
    async fn the_published_set_is_exactly_the_cumulative_counters() {
        let o = AgentObservable::new();
        o.record_run(
            "employee-1",
            "generator",
            RunOutcome::Delivered,
            RunCost {
                iterations: 3,
                steps: 7,
                tool_calls: 2,
            },
            RunDecision::no_declaration(),
        );
        o.record_run(
            "employee-1",
            "evaluator",
            RunOutcome::BudgetExhausted,
            RunCost {
                iterations: 10,
                steps: 21,
                tool_calls: 12,
            },
            RunDecision::no_declaration(),
        );

        let mut names: Vec<String> = o
            .collect_metrics("")
            .await
            .expect("collect_metrics")
            .into_iter()
            .map(|m| m.name)
            .collect();
        names.sort();
        names.dedup();
        assert_eq!(
            names,
            vec![
                "agent_budget_exhausted_count",
                "agent_guardrail_refused_runs",
                "agent_inbox_ask_total",
                "agent_inbox_delivered_total",
                "agent_inbox_poisoned_total",
                "agent_inbox_refused_total",
                "agent_inbox_undelivered_total",
                "agent_iteration_budget_exhausted",
                "agent_iteration_budget_exhausted_no_deliverable",
                "agent_run_count",
                "agent_runs_by_ceiling",
                "agent_runs_by_declaration",
                "agent_success_count",
                "agent_total_steps",
                "agent_total_tool_calls",
            ]
        );
    }

    /// 声明为空集不是遗漏：它让采集侧只问一次。一旦重新声明某个维度，采集侧
    /// 会按维度把同一份不随维度变的读数问回来，Prometheus 会把重复样本丢掉。
    #[test]
    fn no_dimension_is_declared_because_the_readings_do_not_vary_by_one() {
        assert!(AgentObservable::new().available_dimensions().is_empty());
    }

    /// A failed command stays pending until this consumer next starts, so the
    /// only evidence that outlives the log window is the counter. Delivered and
    /// undelivered are read together: either alone reads as healthy.
    #[tokio::test]
    async fn an_inbox_failure_is_counted_not_only_logged() {
        let o = AgentObservable::new();
        o.record_inbox_delivered("prompt");
        o.record_inbox_delivered("prompt");
        o.record_inbox_undelivered("steering");
        o.record_inbox_poisoned();
        o.record_inbox_refused("no_live_agent");

        let metrics = o.collect_metrics("").await.expect("collect_metrics");
        let labelled = |name: &str, key: &str, value: &str| {
            metrics
                .iter()
                .find(|m| m.name == name && m.labels.get(key).map(String::as_str) == Some(value))
                .map(|m| m.value)
        };
        assert_eq!(
            labelled("agent_inbox_delivered_total", "kind", "prompt"),
            Some(2.0)
        );
        assert_eq!(
            labelled("agent_inbox_undelivered_total", "kind", "steering"),
            Some(1.0)
        );
        assert_eq!(
            labelled("agent_inbox_refused_total", "reason", "no_live_agent"),
            Some(1.0)
        );
        assert_eq!(
            metrics
                .iter()
                .find(|m| m.name == "agent_inbox_poisoned_total")
                .map(|m| m.value),
            Some(1.0)
        );
    }

    /// A kind with no traffic is written as zero rather than left out, so the
    /// pair exists before the first command and a rate can be computed without
    /// waiting for the denominator to be born.
    #[tokio::test]
    async fn every_kind_is_written_even_before_any_command_arrives() {
        let o = AgentObservable::new();
        let metrics = o.collect_metrics("").await.expect("collect_metrics");
        for name in [
            "agent_inbox_delivered_total",
            "agent_inbox_undelivered_total",
        ] {
            for kind in INBOX_KINDS {
                let found = metrics.iter().find(|m| {
                    m.name == name
                        && m.labels.get(crate::LABEL_KIND).map(String::as_str) == Some(kind)
                });
                assert_eq!(found.map(|m| m.value), Some(0.0), "{name} kind={kind}");
            }
        }
        for reason in INBOX_REFUSAL_REASONS {
            let found = metrics.iter().find(|m| {
                m.name == "agent_inbox_refused_total"
                    && m.labels.get(crate::LABEL_REASON).map(String::as_str) == Some(reason)
            });
            assert_eq!(found.map(|m| m.value), Some(0.0), "reason={reason}");
        }
        for outcome in INBOX_ASK_OUTCOMES {
            let found = metrics.iter().find(|m| {
                m.name == "agent_inbox_ask_total"
                    && m.labels.get(crate::LABEL_OUTCOME).map(String::as_str) == Some(outcome)
            });
            assert_eq!(found.map(|m| m.value), Some(0.0), "outcome={outcome}");
        }
    }

    /// An ask that timed out moved no delivery counter: the command was
    /// published and the target may still be running it, so the only place the
    /// wait itself is visible is here. Counted by outcome because the three
    /// call for different repairs -- a peer that is slow, a caller that waits
    /// too briefly, and a channel that closed under the reader.
    #[tokio::test]
    async fn a_waited_for_answer_is_counted_by_how_the_wait_ended() {
        let o = AgentObservable::new();
        o.record_inbox_ask("replied");
        o.record_inbox_ask("timeout");
        o.record_inbox_ask("timeout");

        let metrics = o.collect_metrics("").await.expect("collect_metrics");
        let read = |outcome: &str| {
            metrics
                .iter()
                .find(|m| {
                    m.name == "agent_inbox_ask_total"
                        && m.labels.get(crate::LABEL_OUTCOME).map(String::as_str) == Some(outcome)
                })
                .map(|m| m.value)
        };
        assert_eq!(read("replied"), Some(1.0));
        assert_eq!(read("timeout"), Some(2.0));
        assert_eq!(
            read("stream_error"),
            Some(0.0),
            "an outcome no ask met reads zero, not missing"
        );
        assert_eq!(
            metrics
                .iter()
                .filter(|m| m.name.starts_with("agent_inbox_delivered")
                    || m.name.starts_with("agent_inbox_undelivered"))
                .map(|m| m.value)
                .sum::<f64>(),
            0.0,
            "a wait that gave up says nothing about delivery either way"
        );
    }

    /// The label list is a second spelling of the wire form, and a variant
    /// added to the enum without a label here would be counted under nothing:
    /// the scrape loop walks `INBOX_KINDS`, so the missing kind would simply
    /// never be printed and its commands would vanish from the reading.
    #[test]
    fn the_label_list_covers_every_command_the_wire_form_can_carry() {
        let every = [
            cog_core::InboxMessage::Prompt {
                goal: serde_json::Value::Null,
                reply_stream: None,
                from_agent: None,
                intent: None,
            },
            cog_core::InboxMessage::Continue {
                instruction: String::new(),
                from_agent: None,
                intent: None,
            },
            cog_core::InboxMessage::Abort,
            cog_core::InboxMessage::Reset,
            cog_core::InboxMessage::Steering {
                instruction: String::new(),
                from_agent: None,
                intent: None,
            },
        ];
        let mut kinds: Vec<&'static str> = every.iter().map(inbox_kind).collect();
        kinds.sort_unstable();
        kinds.dedup();
        let mut listed = INBOX_KINDS.to_vec();
        listed.sort_unstable();
        assert_eq!(kinds, listed);
    }

    /// Before anything is measured the bootstrap is in force, and the reading
    /// says so. The two must stay distinguishable: a `measured_*` label on the
    /// configured number would claim a measurement that never happened.
    #[test]
    fn with_no_measurement_the_bootstrap_stands_and_says_it_is_the_bootstrap() {
        let o = AgentObservable::new();
        assert_eq!(
            o.context_window_decision_for(Some(64_000)),
            (Some(64_000), ContextWindowSource::Unstated)
        );
        assert_eq!(o.context_measurements(), (0, None));
    }

    /// A prompt the upstream accepted proves the window is at least that
    /// large. The bootstrap rises to it — that is the direction in which the
    /// 1,563-repeated-request livelock is broken: the floor that exceeded the
    /// configured window stops being over budget on the very next round.
    #[test]
    fn an_accepted_prompt_raises_a_bootstrap_that_was_too_small() {
        let o = AgentObservable::new();
        o.note_context_accepted(66_368);
        assert_eq!(
            o.context_window_decision_for(Some(64_000)),
            (Some(66_368), ContextWindowSource::MeasuredAccepted)
        );
        // A smaller accepted prompt later does not undo it: the largest one is
        // the evidence, and it does not expire because the next call was small.
        o.note_context_accepted(1_000);
        assert_eq!(o.context_window_decision_for(Some(64_000)).0, Some(66_368));
        // An upstream that reports no count teaches nothing.
        o.note_context_accepted(0);
        assert_eq!(o.context_measurements().0, 66_368);
    }

    /// A refusal that names the limit is the upstream stating its own bound;
    /// it lowers the budget, and the smallest statement is the one kept
    /// because the pool may hold upstreams with different windows.
    #[test]
    fn a_named_limit_lowers_the_budget_and_the_smallest_statement_binds() {
        let o = AgentObservable::new();
        o.note_context_limit(200_000);
        assert_eq!(
            o.context_window_decision_for(Some(64_000)),
            (Some(64_000), ContextWindowSource::Unstated),
            "a limit above the bootstrap does not bind"
        );
        o.note_context_limit(32_000);
        assert_eq!(
            o.context_window_decision_for(Some(64_000)),
            (Some(32_000), ContextWindowSource::MeasuredLimit)
        );
        // A later, larger statement does not raise it back: the pool still
        // contains the smaller upstream.
        o.note_context_limit(200_000);
        assert_eq!(o.context_window_decision_for(Some(64_000)).0, Some(32_000));
        // Even a bootstrap smaller than the limit is not raised by the limit;
        // the limit is a ceiling, not a target.
        let fresh = AgentObservable::new();
        fresh.note_context_limit(200_000);
        assert_eq!(
            fresh.context_window_decision_for(Some(16_000)).0,
            Some(16_000)
        );
    }

    /// The measured limit wins over the accepted size when the two disagree:
    /// the accepted size came from an upstream with more room, and every call
    /// may land on the one that stated less.
    #[test]
    fn a_limit_below_an_accepted_size_still_binds() {
        let o = AgentObservable::new();
        o.note_context_accepted(66_368);
        o.note_context_limit(50_000);
        assert_eq!(
            o.context_window_decision_for(Some(64_000)),
            (Some(50_000), ContextWindowSource::MeasuredLimit)
        );
    }

    /// 型号的公布规格是起点，而且在读数面上与实测分得开。
    ///
    /// 「厂商说过 200,000」与「这里量到 200,000」是两件事：前者换了型号就会变，
    /// 后者是这个池子的实测。测量压过规格，规格压过配置里的数——而配置里的 0
    /// 不是「零个 token 的窗口」，是「没人说过」。
    #[test]
    fn a_published_window_is_a_starting_point_and_measurements_still_win() {
        let o = AgentObservable::new();
        o.note_context_published(200_000);
        assert_eq!(
            o.context_window_decision_for(None),
            (Some(200_000), ContextWindowSource::PublishedSpec)
        );
        // 规格说了就不再靠声明的那个数；声明值只兜底。
        assert_eq!(
            o.context_window_decision_for(Some(64_000)),
            (Some(200_000), ContextWindowSource::PublishedSpec)
        );
        // 上游自述的界压过规格。
        o.note_context_limit(150_000);
        assert_eq!(
            o.context_window_decision_for(None),
            (Some(150_000), ContextWindowSource::MeasuredLimit)
        );
        // 换了型号，起点跟着换；实测的界仍然说了算。
        o.note_context_published(1_048_576);
        assert_eq!(o.context_window_decision_for(None).0, Some(150_000));
        assert_eq!(o.context_published(), Some(1_048_576));
    }

    /// 什么都没有时窗口是「没人说过」，不是 0：任何具名的界都比它更贴近事实，
    /// 而不是被一个假的 0 挡在比较之外。
    #[test]
    fn an_unstated_window_is_not_a_window_of_zero_tokens() {
        let o = AgentObservable::new();
        assert_eq!(
            o.context_window_decision_for(None),
            (None, ContextWindowSource::Unstated)
        );
        o.note_context_limit(128_000);
        assert_eq!(
            o.context_window_decision_for(None),
            (Some(128_000), ContextWindowSource::MeasuredLimit)
        );
    }

    /// 一只型号量到的数不压另一只型号的窗口。
    ///
    /// 设置页让每段对话挑一只型号，同一个进程里可以同时跑着窗口差一个数量级的
    /// 两只。甲被拒时自述的是甲的界；把它算进乙，乙的窗口就被按到了甲那儿。
    #[test]
    fn one_models_measurement_does_not_lower_another_models_window() {
        let o = AgentObservable::new();
        let probe = o.context_probe();
        probe.note_limit(Some("small-model"), 32_000);
        probe.note_accepted(Some("big-model"), 900_000);
        probe.note_published(Some("big-model"), 1_048_576);
        assert_eq!(
            probe.decision_for(Some("big-model"), None),
            (Some(1_048_576), ContextWindowSource::PublishedSpec),
            "小那只型号自述的界不是大这只的界"
        );
        // 型号比对不认大小写，上游换个拼写不该换一桶。
        assert_eq!(
            probe.decision_for(Some("BIG-MODEL"), None),
            (Some(1_048_576), ContextWindowSource::PublishedSpec)
        );
        assert_eq!(
            probe.decision_for(Some("small-model"), None),
            (Some(32_000), ContextWindowSource::MeasuredLimit),
            "它自己的界仍然说了算"
        );
    }
}

#[cfg(test)]
mod narrower_than_tests {
    use super::ContextWindowSource;

    /// 型号说了 200K 而预算还在 64K：这是「按一个更小的数在裁」，要能问出来。
    #[test]
    fn a_published_spec_below_the_budget_in_use_is_reported() {
        assert!(ContextWindowSource::PublishedSpec.narrower_than(Some(200_000), 64_000));
        assert!(!ContextWindowSource::PublishedSpec.narrower_than(Some(200_000), 200_000));
        assert!(!ContextWindowSource::PublishedSpec.narrower_than(Some(32_000), 64_000));
    }

    /// 另外三种来源都不是这条告警：实测过的那个数就是预算，没有人说过就没有界。
    #[test]
    fn the_other_sources_never_answer_yes() {
        for source in [
            ContextWindowSource::MeasuredAccepted,
            ContextWindowSource::MeasuredLimit,
            ContextWindowSource::Unstated,
        ] {
            assert!(
                !source.narrower_than(Some(1), 1_000_000),
                "{} 不该触发「型号比预算小」",
                source.as_str()
            );
        }
        assert!(!ContextWindowSource::PublishedSpec.narrower_than(None, 64_000));
    }
}
