use crate::contract::llm::UpstreamFailure;
use crate::contract::outcome::FailureCause;
use chrono::{DateTime, Utc};
use serde::ser::SerializeStruct;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ─── Goal Message ──────────────────────────────────────────────────────────

/// 目标提交的线上形态，由 DagExecutorRuntime 从 `goals:{workspace_id}`
/// stream 消费并驱动后续编排。
///
/// 目前没有生产者：Gateway、GitHub discovery、reflection 等入口都在进程内
/// 直接调 `OrchestratorControl::submit_goal_auto`，这条流自部署以来没有收到
/// 过消息。保留它是为跨进程投递留的通道，但任何依赖"消息会被重投"的假设
/// 在这条流上没有依据。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoalMessage {
    pub message_id: String,
    pub timestamp: DateTime<Utc>,
    pub workspace_id: String,
    pub event_id: String,
    pub goal: String,
    pub tasks: Vec<Task>,
    pub priority: i32,
    pub source: GoalSource,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalSource {
    Api,
    WebSocket,
    Scheduler,
    Internal,
}

/// ActionPlanner 对任务的来源标记。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ActionPlannerSource {
    /// 用户直接提供的任务，未经 ActionPlanner 处理。
    UserProvided,
    /// 基于用户提供的任务经过 ActionPlanner 优化后的任务。
    Optimized,
    /// 由 ActionPlanner 通过 Collaboration 完整分解生成的任务。
    Decomposed,
}

/// 一条计划基线：这条任务「打算怎么做」。
///
/// 单独一行的理由不是分层好看，而是**打算**与**做成**会朝不同方向变：
/// 任务图上的行每次状态迁移都要重写，而计划一旦排定就不该跟着动——把两者放进
/// 同一张表，后续每一次状态迁移都会顺带改写计划的证据，事后没人分得清哪一版是
/// 当初排的。所以这张表**没有状态列**：状态的唯一正本是任务状态账本的最后一条迁移
/// （`task_transition`），两张表各存一份状态就是两份真值。
///
/// 预算与工期用的是分解器已经算出来的那两个数（`AtomicTask::estimated_tokens` /
/// `estimated_seconds`），不是在这里另估一遍：估算器的正本只有一处，读者要问的是
/// 「当初按什么排的」。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskPlan {
    pub workspace_id: String,
    pub task_id: String,
    /// 计划起止。分解没给出工期时两者都是 `None`：预算已知、排期未知——
    /// 这与「计划长度为零」是两件事，编一个零长度条会让甘特面把它画成已完成。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned_start: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned_end: Option<DateTime<Utc>>,
    /// 计划花掉的 token。与 token 账同一把尺子（`gateway_llm_usage`）。
    pub budget_tokens: u64,
    /// 这一版基线是哪一次规划写下的。同一批任务共享一个值；重新规划写入的值
    /// 单调前进，读者据此分辨两版基线，而不是把它们读成同一版的两个部分。
    pub baseline_rev: String,
    pub updated_at: DateTime<Utc>,
}

/// 一种任务跑完过的样本：中位花销与中位时长。
///
/// 它是**测量**而不是估计器的参数表：读的数来自任务图里已完成的行（创建到最近
/// 一次更新的时长）与 token 清点表（那件任务自己的累计花销）。派发侧拿它给同
/// 种类的新任务排一次期，前提是样本够——样本不够就没有这一行，没有这一行就不
/// 排期，而不是拿一个凭空的零充数。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskKindRecord {
    /// 与 [`TaskType::kind_key`] 同一个拼写，也就是任务 JSON 里那个字符串。
    pub kind: String,
    /// 参与计算的已完成任务条数。
    pub samples: u64,
    /// 中位花销（token）。0 表示这一类跑完的任务一条带花销的清点都没有。
    pub median_tokens: u64,
    /// 中位时长（秒）：从开工到最近一次更新，排队时间不算工期。
    pub median_duration_secs: u64,
    /// 跑完的这一类里，九成九在多少秒内做完。
    ///
    /// 与中位数分开取，因为两者的用途不能互换：中位数回答「这一类活一般要多久」，
    /// 拿它当硬停等于让一半的活必然停在半路。时间界要的是分布的末端——它回答
    /// 「这一类活跑完时最多用了多久」，所以取的是长尾而不是中段。
    ///
    /// 取九成九而不是最大值：一个病态样本（机器卡住、等人批了很久）就能把最大值
    /// 拉到一个再也不会被越过的数，墙就永远不亮了；而长尾本身要是常见，九成九
    /// 自己就在长尾上。0 表示这一类还没有可用的时长样本。
    pub p99_duration_secs: u64,
}

/// DagExecutor 任务类型
/// 标记任务是否经过 ActionPlanner 验证/分解。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ActionPlannerMeta {
    /// 该任务是否已被 ActionPlanner 验证为可靠。
    pub verified: bool,
    /// 验证/分解时使用的 ActionPlanner 版本或签名。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// 验证时产生的附加信息（如 LLM 评估分数、优化建议等）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// 任务的来源标记。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<ActionPlannerSource>,
    /// LLM 评估置信度（0.0 ~ 1.0）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    /// 验证/标记时间戳。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<DateTime<Utc>>,
}

/// A design document this task is to be implemented against.
///
/// The reference is a pointer into the private document repository: a stable
/// repository-relative path, the commit revision the task was written against,
/// and the sha256 of that revision's bytes. The task fact stream stores the
/// reference, never the document body; whether the reference is still current
/// is derived from the document projection, not copied into the task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesignDocRef {
    /// Stable repository-relative path (forward slashes, no leading `./`).
    pub doc_path: String,
    /// Immutable commit revision in the private document repository.
    pub source_rev: String,
    /// Lowercase hex sha256 of the document bytes at `source_rev`.
    pub sha256: String,
}

impl DesignDocRef {
    /// Why this reference is malformed, or `None` when it has a safe path, a
    /// non-empty revision, and a lowercase hex sha256.
    pub fn malformed_reason(&self) -> Option<&'static str> {
        let path = self.doc_path.as_str();
        if path.trim().is_empty() {
            return Some("design_docs.doc_path is empty");
        }
        if path != path.trim() {
            return Some("design_docs.doc_path has surrounding whitespace");
        }
        if path.starts_with('/') || path.starts_with("./") || path.contains('\\') {
            return Some("design_docs.doc_path must be repository-relative with forward slashes");
        }
        if path
            .split('/')
            .any(|segment| segment == "." || segment == ".." || segment.is_empty())
        {
            return Some("design_docs.doc_path has an empty, current or parent segment");
        }
        if self.source_rev.trim().is_empty() {
            return Some("design_docs.source_rev is empty");
        }
        if self.sha256.len() != 64
            || !self
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Some("design_docs.sha256 must be 64 lowercase hex characters");
        }
        None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Task {
    pub id: String,
    /// 任务类型：已知词落进枚举，任何别的词是 `Custom`——提交方写的种类是开集。
    #[serde(deserialize_with = "deserialize_task_type")]
    pub task_type: TaskType,
    /// 运行时状态；提交时缺省为 `Pending`，由执行侧推进。
    #[serde(default)]
    pub status: TaskStatus,
    pub input: serde_json::Value,
    /// 终态描述：讨论写下的那段话，原样。判据只读这一格。
    ///
    /// 与 `now`／`gap` 一起是待办的五格里的三格（另两格是 `id` 与算出来的
    /// 状态）。它们是一等字段而不是 `input` 里的一个键：判据与界面都按名读它们，
    /// 埋在文本载荷里就不可查询，只好像什么「按键读的键升成真列」那样再补一层。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub terminal: String,
    /// 此刻的样子，写明来源（census／test／planner／owner）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub now: String,
    /// 终态减现在，用话写明缺什么；空 = 到终态。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub gap: String,
    /// Design documents this task is to be implemented against.
    ///
    /// First-class rather than a key inside `input`: task gates, completion
    /// review and verifiers read it by name. Old `task_defined` events decode
    /// to an empty list and an empty list is omitted from serialization, so
    /// existing payload bytes do not change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub design_docs: Vec<DesignDocRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 失败原因的类型：上游拒绝（来自 HTTP 状态码）或环境拒绝（池停供、进程被
    /// 要求停下）。
    ///
    /// [`Self::error`] 是给人看的文本，它随上游措辞和语言变化；任何判定读这个
    /// 字段。为 `None` 表示这次失败只有文本可依——那时下游不得从文本里猜类型。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_cause: Option<UpstreamFailure>,
    /// 这笔账记在谁头上：工作的，还是环境的。
    ///
    /// 与 [`Self::error_cause`] 分开。那一格只说「哪个上游拒了这次调用」，是
    /// 传输层给出的事实；这一格答的是重试判决要问的问题，并且覆盖两个没有上游
    /// 参与的原因（池停供、进程被要求停下）。分开的另一个理由是滚动部署：加在
    /// `error_cause` 里意味着老进程读到一个不认识的原因名，那一行乃至整个工作区
    /// 的读都会失败；新增一个可选字段，老进程直接忽略它。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_payer: Option<FailureCause>,
    #[serde(default)]
    pub blocked_by: Vec<String>,
    #[serde(default)]
    pub blocks: Vec<String>,
    #[serde(default = "default_priority")]
    pub priority: i32,
    #[serde(default = "chrono::Utc::now")]
    pub created_at: DateTime<Utc>,
    #[serde(default = "chrono::Utc::now")]
    pub updated_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    /// 造这条任务的那一侧自己愿意等多久（秒）。
    ///
    /// **它不是平台给这条任务的一道墙。** 平台不按已用时长回收或取消任何一条
    /// 正在跑的尝试：一条慢而一直在产出的执行买到的是产出，砍掉它就是把那一轮
    /// 的钱扔掉。判「它是不是卡住了」读的是实测的步间隔
    /// （`cog_core::progress`），与这个数无关。
    ///
    /// 留着它，是因为还有调用方**自己**要等：评测桥要决定一个用例最多等多久，
    /// 沙盒工具要把一个外部进程按住不让它跑飞。那些等待由发起方兑现，不由平台
    /// 兑现——平台这边读它的地方只有读数（「按经验这条活该有结局了」），没有
    /// 一处拿它做删除或取消。
    #[serde(default = "default_declared_duration_seconds")]
    pub declared_duration_seconds: u64,
    /// ActionPlanner 验证标记。存在且 verified=true 时可直接进入 DagExecutor。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_planner_meta: Option<ActionPlannerMeta>,
    /// 所属 goal 的全局唯一标识。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
    /// 父任务 ID。原子任务指向其所属的整体任务。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_task_id: Option<String>,
    /// 这次分解里承载答案的那一条任务的 id，写在**目标行**（不可执行的那个占位）上。
    ///
    /// 目标行自己不执行，它的终态是从这条声明指向的那行抄来的：`Some(id)` 读作「这道
    /// 目标的答案就是 id 那条任务的终态与结果」。所以问「谁在最后」要读这条声明，不能
    /// 按「谁没有下游」重算——别的目标的行、单独提交的行都会落进那种算法里。
    /// 没有恰好一条这样的任务（零条＝各片从不收口，两条以上＝没有哪一条承载答案）是
    /// 一次分解失败，整份提交判退，不会静默挑一条。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sink_task_id: Option<String>,
    /// 这道任务属于哪个面。
    ///
    /// 面本身也是任务图里的一行（不可执行、只做登记），所以这一列在两处都有意义：
    /// 面节点的 `face_id` 指向自己，工作的 `face_id` 指向它服务的那一面。`None`
    /// 表示不服务任何面——平台内部任务与旧行都落在这里，读面不得把「没填」读成
    /// 「属于某个默认面」。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face_id: Option<String>,
    /// 这道活落在**哪个场地**上：memory、wiki、eval…
    ///
    /// 两个问题是分开的：`agent_id` 回答「谁在做」，这一列回答「在哪儿做」，`acceptance` 回答「怎么算做完」。合成一列就会长出「memory
    /// 员工」这种角色——同一个通用员工今天在这个场地、明天在另一个，场地跟着活
    /// 走，不跟着身份走。
    ///
    /// 场地不是「面」（`face_id`）：面是组织上的责任归属，一个面可以同时往几个
    /// 场地交活，一个场地也可以收几个面的活。`None` 表示这件活不属于任何场地
    /// （平台内部任务、旧行），读面不得把「没填」读成某个默认场地。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub venue: Option<String>,
    /// 这件活是**谁交上来的**。
    ///
    /// 与 `agent_id` 答的是两个不同的问题：`agent_id` 是「结果谁交的」，这一列是
    /// 「谁为这件活付钱」。它只由提交
    /// 口在验过令牌之后写，调用方在请求体里自报的名字不算——那一格决定人的当日额度，
    /// 一个能自己填它的调用方等于能把自己的花销记到别人头上。
    ///
    /// 放在任务行上而不是只在请求上过一遍，是因为钱是在**任务跑起来之后**才花的：
    /// 分解出的子任务、重试、后台重跑，没有一处在处理那次请求，它们只有这一行可读。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submitted_by: Option<String>,
}

/// 提交方写的种类是开集：已知拼法落回枚举，其余原样进 `Custom`。
///
/// 序列化形状不变：`Custom` 仍然写成 `{"custom": "…"}`（冻结的载荷字节不动），
/// 只有“从 JSON 读回一个 `Task`”时接受裸字符串。
fn deserialize_task_type<'de, D>(deserializer: D) -> Result<TaskType, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error as _;
    let value = serde_json::Value::deserialize(deserializer)?;
    match value {
        serde_json::Value::String(word) => Ok(TaskType::from_word(&word)),
        serde_json::Value::Object(mut map) => match map.remove("custom") {
            Some(serde_json::Value::String(word)) => Ok(TaskType::Custom(word)),
            _ => Err(D::Error::custom(
                "a task type object must be a {custom: word} object",
            )),
        },
        _ => Err(D::Error::custom(
            "a task type is a string or a {custom: word} object",
        )),
    }
}

// cap: fixed — 任务协议：优先级从 1 起，缺省就是这一档
// keep: 删掉这个界：任务协议：优先级从 1 起，缺省就是这一档
const DEFAULT_TASK_PRIORITY: i32 = 1;

fn default_priority() -> i32 {
    DEFAULT_TASK_PRIORITY
}

fn default_declared_duration_seconds() -> u64 {
    DEFAULT_DECLARED_DURATION_SECS
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum TaskType {
    // Agent role types
    Planner,
    Generator,
    Evaluator,
    Reviewer,

    // Operation types for retry matrix (Layer 9)
    LlmCall,
    ToolCall,
    FileOp,
    DbTransaction,
    NetworkRequest,
    WasmSkill,
    Skill,
    DagNode,

    Custom(String),
}

/// 任务类型在线上是**一个词**：已知种类写已知拼法，开集种类写它自己的那个词。
///
/// 不写成 `{"custom": "…"}`：类型是开集，但线上形状只有一种——说人话就是
/// `"task_type": "self_evolution"`，读的人不必先判断这是不是带标签的对象。
impl Serialize for TaskType {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let word = match self {
            Self::Planner => crate::roles::PLANNER,
            Self::Generator => crate::roles::GENERATOR,
            Self::Evaluator => crate::roles::EVALUATOR,
            Self::Reviewer => "reviewer",
            Self::LlmCall => "llm_call",
            Self::ToolCall => "tool_call",
            Self::FileOp => "file_op",
            Self::DbTransaction => "db_transaction",
            Self::NetworkRequest => "network_request",
            Self::WasmSkill => "wasm_skill",
            Self::Skill => "skill",
            Self::DagNode => "dag_node",
            Self::Custom(word) => word.as_str(),
        };
        serializer.serialize_str(word)
    }
}

impl TaskType {
    /// 一个拼法落到哪一种；不认识的词是 `Custom`，不是错误。
    pub fn from_word(word: &str) -> Self {
        match word {
            crate::roles::PLANNER => Self::Planner,
            crate::roles::GENERATOR => Self::Generator,
            crate::roles::EVALUATOR => Self::Evaluator,
            "reviewer" => Self::Reviewer,
            "llm_call" => Self::LlmCall,
            "tool_call" => Self::ToolCall,
            "file_op" => Self::FileOp,
            "db_transaction" => Self::DbTransaction,
            "network_request" => Self::NetworkRequest,
            "wasm_skill" => Self::WasmSkill,
            "skill" => Self::Skill,
            "dag_node" => Self::DagNode,
            other => Self::Custom(other.to_string()),
        }
    }

    /// The spelling a retrieval keys its rows on and builds its query from.
    ///
    /// One spelling, in one place, because the write side derives the key from
    /// it and the read side derives the query from it: two spellings of the
    /// same type are two strings that have to stay equal, and the store
    /// matches a query as a substring of a key, so the day they diverge the
    /// namespace reads back empty with every row still sitting in it.
    pub fn retrieval_class(&self) -> String {
        format!("{self:?}")
    }

    /// 这一种类在任务 JSON 里的拼写，按样本分组用的那一把尺子。
    ///
    /// 读样本的那条 SQL 从 `task->'task_type'` 里取同一个字符串（自定义类型取
    /// `custom`，其余取变体名本身）。两处必须是同一把尺子：拼写一旦分叉，按种类
    /// 查出来的样本读成空，于是每一件新任务都排不上期，而读数上只表现成「没有
    /// 样本」，看不出是拼写对不上。
    pub fn kind_key(&self) -> String {
        match serde_json::to_value(self) {
            Ok(serde_json::Value::String(s)) => s,
            Ok(serde_json::Value::Object(m)) => m
                .get("custom")
                .and_then(|v| v.as_str())
                .unwrap_or("other")
                .to_string(),
            _ => "other".to_string(),
        }
    }
}

/// Which entry point put a self-evolution task into the main flow.
///
/// Bounded on purpose. A producer spells its task kind as a free-form string —
/// `TaskType::Custom(String)` or the `task_kind` input field — and a metric
/// label carrying those verbatim would take a new value every time someone
/// typed a new name, so the series count would grow with the vocabulary rather
/// than with the work. The set below is fixed; anything outside it reads as
/// `Unattributed`, which is itself a finding about the producer rather than a
/// silent drop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvolutionIntent {
    /// A condition the platform detected about itself: a recurring task
    /// failure, a queue that is not draining, or a firing alert.
    SelfSignal,
    /// The periodic audit of the platform's own repository.
    SelfAudit,
    /// A red CI run on the base branch, including the re-drive that a failed
    /// landing triggers.
    CiFix,
    /// A tracked public issue.
    IssueFix,
    /// An external pull request whose intent should be carried out.
    PrIntent,
    /// A move of the tracked upstream baseline invalidated an earlier attempt.
    BaselineRework,
    /// A gate refused a change, and the defect it named is being generated for
    /// again through the main flow.
    ChangeRework,
    /// The explicit `self_evolution` task form, without a narrower producer.
    SelfEvolution,
    /// A self-evolution task whose kind is not one of the above.
    Unattributed,
}

impl EvolutionIntent {
    /// Every value. A producer that publishes one series per class needs the
    /// classes it has none of as well, or an empty class is indistinguishable
    /// from a class that was never wired up. The list is the enum, so adding a
    /// variant cannot leave a reader silently short of a series.
    pub const ALL: [EvolutionIntent; 9] = [
        EvolutionIntent::SelfSignal,
        EvolutionIntent::SelfAudit,
        EvolutionIntent::CiFix,
        EvolutionIntent::IssueFix,
        EvolutionIntent::PrIntent,
        EvolutionIntent::BaselineRework,
        EvolutionIntent::ChangeRework,
        EvolutionIntent::SelfEvolution,
        EvolutionIntent::Unattributed,
    ];

    /// The label spelling. The variants are the whole domain, so these strings
    /// are too.
    pub fn as_str(self) -> &'static str {
        match self {
            EvolutionIntent::SelfSignal => "self_signal",
            EvolutionIntent::SelfAudit => "self_audit",
            EvolutionIntent::CiFix => "ci_fix",
            EvolutionIntent::IssueFix => "issue_fix",
            EvolutionIntent::PrIntent => "pr_intent",
            EvolutionIntent::BaselineRework => "baseline_rework",
            EvolutionIntent::ChangeRework => "change_rework",
            EvolutionIntent::SelfEvolution => "self_evolution",
            EvolutionIntent::Unattributed => "unattributed",
        }
    }

    /// Classify a producer's own spelling of a task kind.
    ///
    /// One definition, because the reading is only useful if every producer is
    /// classified the same way wherever it is counted.
    pub fn classify(kind: &str) -> Self {
        match kind {
            "self_signal" => EvolutionIntent::SelfSignal,
            "self_audit" => EvolutionIntent::SelfAudit,
            "platform_ci_fix" => EvolutionIntent::CiFix,
            "platform_issue_fix" => EvolutionIntent::IssueFix,
            "platform_pr_intent" => EvolutionIntent::PrIntent,
            "baseline_port_rework" => EvolutionIntent::BaselineRework,
            "change_rework" => EvolutionIntent::ChangeRework,
            "self_evolution" => EvolutionIntent::SelfEvolution,
            // The change ledger dispatches an owed row as a `change_ledger`
            // task. It is the plain self-evolution form: the audit found the
            // row and the main flow generates the change, with no narrower
            // class naming the producer. Missing from this table, the kind
            // fell through to `unattributed` and the funnel could not say who
            // held 55 of its retired changes.
            "change_ledger" => EvolutionIntent::SelfEvolution,
            _ => EvolutionIntent::Unattributed,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    #[default]
    Pending,
    Scheduled,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl TaskStatus {
    /// Every variant, so a gate can cover the whole enum instead of the
    /// subset someone happened to remember.
    pub const ALL: [TaskStatus; 6] = [
        TaskStatus::Pending,
        TaskStatus::Scheduled,
        TaskStatus::Running,
        TaskStatus::Completed,
        TaskStatus::Failed,
        TaskStatus::Cancelled,
    ];

    /// The spelling stored in a task-state table's `status` column.
    ///
    /// The single place a variant becomes a string. Writers, readers and any
    /// query over the resulting rows go through it, so a status cannot mean
    /// one thing in a row and another in a count over those rows.
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskStatus::Pending => "pending",
            TaskStatus::Scheduled => "scheduled",
            TaskStatus::Running => "running",
            TaskStatus::Completed => "completed",
            TaskStatus::Failed => "failed",
            TaskStatus::Cancelled => "cancelled",
        }
    }

    /// Read back what [`Self::as_str`] wrote.
    ///
    /// `None` for a string this version does not know: the caller has to
    /// decide what an unrecognised status means, and quietly filing it under a
    /// default would hide a producer and a consumer that no longer share a
    /// vocabulary — the rows would keep counting while their states stopped
    /// being told apart.
    pub fn parse(status: &str) -> Option<Self> {
        match status {
            "pending" => Some(TaskStatus::Pending),
            "scheduled" => Some(TaskStatus::Scheduled),
            "running" => Some(TaskStatus::Running),
            "completed" => Some(TaskStatus::Completed),
            "failed" => Some(TaskStatus::Failed),
            "cancelled" => Some(TaskStatus::Cancelled),
            _ => None,
        }
    }

    /// Whether the task has stopped moving on its own: no transition leaves
    /// these states, so a row in one of them is history rather than work
    /// standing in a column.
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled
        )
    }

    /// 合法状态机边：一条任务转移事实的 from->to 必须落在这张表里。
    ///
    /// 终态不再向外出（修订终态走 `task.terminal_revised`，不是一次状态转移）。
    /// 任务失败是终态，后续补救走新的到达与意图，不把同一行重新派发。
    pub fn can_transition_to(&self, to: TaskStatus) -> bool {
        if *self == to {
            return true;
        }
        match self {
            TaskStatus::Pending | TaskStatus::Scheduled => {
                matches!(to, TaskStatus::Running | TaskStatus::Cancelled)
            }
            TaskStatus::Running => matches!(
                to,
                TaskStatus::Pending
                    | TaskStatus::Completed
                    | TaskStatus::Failed
                    | TaskStatus::Cancelled
            ),
            TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled => false,
        }
    }

    /// Whether a row in this state can still change a dispatch decision.
    ///
    /// A ready scan reads the whole graph to answer three questions: what may
    /// start, what is already moving, and which dependencies have been met.
    /// Two of the six states cannot bear on any of them. A `Failed` row never
    /// starts, and a `Cancelled` row never will; `blocked_by` resolves only
    /// through `Completed`, so neither can satisfy a dependency either.
    /// `Completed` is the one terminal state that stays: it is what makes a
    /// successor ready.
    ///
    /// This is a separate question from [`Self::is_terminal`] and is not its
    /// negation. The difference is exactly `Completed`, and a reader that
    /// conflated the two would stop resolving dependencies the moment it
    /// skipped terminal rows — every dependent would read as blocked forever.
    /// Measured on 2026-11-05: 5,843 of 9,916 rows in one workspace were
    /// `Cancelled` or `Failed`, and every dispatch pass was reading them back.
    pub fn affects_dispatch(&self) -> bool {
        !matches!(self, TaskStatus::Failed | TaskStatus::Cancelled)
    }
}

/// What the task list and graph endpoints accept in their `status` query.
///
/// The status words are the ones [`TaskStatus::as_str`] writes -- the same
/// spelling a row carries to the reader -- and [`TaskFilter::Ready`] names the
/// queue instead: never started, every blocker done. `ready` is not a state any
/// row holds, so a reader that treated it as one selects nothing, and an empty
/// list reads exactly like "nothing is waiting" -- the reading the tab exists
/// to give.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskFilter {
    Ready,
    Status(TaskStatus),
}

impl TaskFilter {
    /// Every word the endpoints accept, so a client's tabs and a gate can be
    /// held to this declaration instead of to whoever typed the list.
    pub const ALL: [TaskFilter; 7] = [
        TaskFilter::Ready,
        TaskFilter::Status(TaskStatus::Pending),
        TaskFilter::Status(TaskStatus::Scheduled),
        TaskFilter::Status(TaskStatus::Running),
        TaskFilter::Status(TaskStatus::Completed),
        TaskFilter::Status(TaskStatus::Failed),
        TaskFilter::Status(TaskStatus::Cancelled),
    ];

    /// The word to send and the word this declaration spells for it.
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskFilter::Ready => "ready",
            TaskFilter::Status(status) => status.as_str(),
        }
    }

    /// Read back a query word.
    ///
    /// Case-insensitive: the parameter always was, and a reader typing `Failed`
    /// asked for the same rows as one typing `failed`. `None` for a word this
    /// version does not know -- the caller answers with the words it does
    /// accept rather than with an empty list.
    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|filter| filter.as_str().eq_ignore_ascii_case(word))
    }
}

/// The bucket id for tasks that belong to no goal.
///
/// Named rather than dropped: a reading that leaves those rows out makes the
/// projects sum to less than the whole graph, and the difference is a number
/// no surface reports. The writer that labels the workspace totals and the
/// board reading that labels a column both use this spelling, so a limit
/// configured for one is read back under the name the other publishes.
pub const UNGROUPED_PROJECT: &str = "ungrouped";

impl Task {
    /// Which project this task belongs to: the event root it was submitted
    /// under, or [`UNGROUPED_PROJECT`] when it was submitted outside one.
    ///
    /// The publisher's WIP limits and the project reading both key on this, so
    /// it is defined once. An empty event id counts as none: a row written by a
    /// path that set the field to `""` was not submitted under a project either,
    /// and treating it as one would invent a project named after nothing.
    pub fn project_key(&self) -> &str {
        match self.event_id.as_deref() {
            Some(goal) if !goal.is_empty() => goal,
            _ => UNGROUPED_PROJECT,
        }
    }

    /// The venue this task is filed under, trimmed, or `None` when it carries
    /// no label.
    ///
    /// Defined once because three readers decide membership by it -- the
    /// board's fold, the store query that prefilters rows for it, and the
    /// in-memory graph path -- and a row the query keeps but the fold drops
    /// (or the other way round) is a column that silently disagrees with the
    /// tasks it is supposed to be counting. A label of only spaces is not a
    /// venue: the submit path already drops empty labels, and a row written by
    /// something that did not would otherwise appear as a venue with no name.
    pub fn venue_label(&self) -> Option<&str> {
        self.venue
            .as_deref()
            .map(str::trim)
            .filter(|venue| !venue.is_empty())
    }
}

/// How the tasks a store holds distribute over the states the cluster
/// overview reports.
///
/// Three buckets plus the total; terminal non-failing states (completed,
/// cancelled) carry no counter of their own and show up in `total` only,
/// because the overview has no field for them and inventing one here would
/// put a reading in a place nobody asked for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskStatusCounts {
    /// Every task the store holds, in any state.
    pub total: usize,
    /// Tasks a worker is executing right now.
    pub active: usize,
    /// Tasks waiting for a worker: never started, or published to the ready
    /// stream and not yet claimed.
    pub queued: usize,
    /// Tasks that ended in failure.
    pub failed: usize,
}

impl TaskStatusCounts {
    /// Count a bag of statuses.
    pub fn of<'a>(statuses: impl IntoIterator<Item = &'a TaskStatus>) -> Self {
        let mut counts = Self::default();
        for status in statuses {
            counts.add(status, 1);
        }
        counts
    }

    /// Fold `count` tasks in `status` into the counts.
    pub fn add(&mut self, status: &TaskStatus, count: usize) {
        self.total = self.total.saturating_add(count);
        match status {
            TaskStatus::Running => self.active = self.active.saturating_add(count),
            TaskStatus::Pending | TaskStatus::Scheduled => {
                self.queued = self.queued.saturating_add(count)
            }
            TaskStatus::Failed => self.failed = self.failed.saturating_add(count),
            TaskStatus::Completed | TaskStatus::Cancelled => {}
        }
    }
}

/// 一个工作区的任务结果流名前缀，后面接 workspace id。
///
/// 这条名字的两头在不同 crate 里：执行器把结果发上来（编排器与自带执行能力的
/// 进程各发各的），DagExecutor 的消费循环在另一处读它并建消费组。两头各自
/// `format!` 一遍时，改名只改一侧不会有任何报错——发布方报「已发送」，消费组的
/// 那一侧读到的是空流，而空流与「还没有任务完成」长得一模一样，任务就停在
/// running，依赖它的下游永远不就绪，没有任何一个面能说出丢了什么。
pub const TASK_RESULT_STREAM_PREFIX: &str = "orchestrator:results:";

/// 一个工作区的任务结果流名。生产方与消费方都从这里取。
pub fn task_result_stream(workspace_id: &str) -> String {
    format!("{TASK_RESULT_STREAM_PREFIX}{workspace_id}")
}

/// DagExecutor 消息协议
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DagMessage {
    TaskAssign {
        message_id: String,
        timestamp: DateTime<Utc>,
        payload: TaskPayload,
        sender: String,
        recipient: String,
    },
    TaskComplete {
        message_id: String,
        timestamp: DateTime<Utc>,
        task_id: String,
        result: serde_json::Value,
        sender: String,
        recipient: String,
    },
    TaskFailed {
        message_id: String,
        timestamp: DateTime<Utc>,
        task_id: String,
        error: String,
        /// `error` 的类型化原因。错误在总线上以文本存活，类型靠这个字段过桥；
        /// 老版本发布者不带它，反序列化按 `None` 处理。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_cause: Option<UpstreamFailure>,
        /// 这笔账该记在谁头上，类型化的完整原因（含没有上游参与的两种）。
        /// 与 `error_cause` 分开传递，理由同任务行上的同名字段：老版本订阅者
        /// 不认识这个字段，直接忽略；塞进 `error_cause` 会让它整条解析失败。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure_payer: Option<FailureCause>,
        /// 上游这次拒绝时自己说的等待时长（秒）。与同一变体的 `error_cause` 并行
        /// 传递，理由相同：它是判定重试时刻的输入，而判定发生在消费这条消息的
        /// 进程里，不是产生它的进程里。老版本发布者不带它，按 `None` 处理。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_after_secs: Option<u64>,
        sender: String,
        recipient: String,
    },
    EventNotify {
        message_id: String,
        timestamp: DateTime<Utc>,
        payload: serde_json::Value,
        sender: String,
        recipient: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskPayload {
    pub task_id: String,
    pub task_type: TaskType,
    pub input: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<serde_json::Value>,
    pub priority: i32,
}

// ─── Self-evolution markers on a task's own input ──────────────────────────
//
// These live on `task.input`, which is free-form JSON: producers in other
// crates write them and this crate decides what they mean. Spelling them by
// hand on both sides makes the reader's copy authoritative over nothing — the
// writer keeps filling in the old word, the reader keeps comparing against the
// new one, and every task quietly stops being recognised. Nothing fails; the
// flow just degrades into ordinary output.

/// The `task.input` key that marks a task as part of the self-evolution flow.
pub const INPUT_EVOLUTION_MODE: &str = "evolution_mode";

/// The `evolution_mode` value that selects the change-generation flow.
pub const EVOLUTION_MODE_GENERATE_CHANGE: &str = "generate_change";

/// The `task.input` key that names which entry point submitted the task.
pub const INPUT_TASK_KIND: &str = "task_kind";

/// The `task.input` key that carries the principles this unit of work is held
/// to, as the reading named them.
///
/// The producer fills it because the producer is the only one that knows which
/// principles bear on this piece of work — the face it serves, the paths it will
/// touch. The generator reads it and prints it; it does not select. A key rather
/// than a sentence laid out at each call site, for the same reason as the two
/// above: a caller that spells the word by hand and a reader that compares
/// against a constant are two spellings that drift apart silently.
pub const INPUT_PRINCIPLES: &str = "principles";

/// The `task.input` key that carries the principles selected for the planner
/// turn (scope/design-doc paths, declared themes, cross-cutting flow rules).
/// Generator principles stay under [`INPUT_PRINCIPLES`]; the two selections
/// follow different structured declarations and must not overwrite each other.
pub const INPUT_PLANNER_PRINCIPLES: &str = "planner_principles";

/// The `task.input` key that names the ready-queue lane this task must travel in.
///
/// The queue is a first-in-first-out stream with one consumer: a message
/// appended today is read after every message already in front of it. That is
/// the right shape for ordinary work — it lets a slow producer meet a fast
/// consumer without losing anything — and the wrong shape for work whose whole
/// value is that it happens now. A producer that says "nothing else may go
/// first" needs a lane of its own, because no priority, however high, reorders
/// a message that was already handed to the stream.
///
/// The producer writes the lane; the queue reads it when it decides where a
/// ready task is published. One key rather than a string spelled at both ends,
/// for the reason the markers above state.
pub const INPUT_READY_LANE: &str = "ready_lane";

/// The `task.input` key under which a signal-filed task carries the detail of
/// the reading that filed it.
pub const INPUT_SIGNAL: &str = "signal";

/// 无损原始证据的指针清单。每个元素带 `source` 与 `body`（[`crate::BodyRef`]）；
/// 正文只存在 `BodyStore`，任务事实只保留指针。
pub const INPUT_EVIDENCE: &str = "evidence";

/// 验收方式。直接数字员工只接可由外部事实或命令直接验证的验收：
/// `{"mode":"external","source":"..."}` 或 `{"mode":"command","command":"..."}`。
pub const INPUT_VERIFICATION: &str = "verification";

/// 任务由哪条编排路径执行。
///
/// 这是策略选择，不是场景角色：判据只读任务事实（三格是否闭合、证据是否无损、
/// 验收是否可直接验证）。场景名和任务 kind 不参与选择。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskOrchestration {
    /// 目标或差距需要规划、分解或语义判断。
    Pge,
    /// 三格闭合、证据无损、验收可直接验证，一位通用数字员工能直接接住。
    DirectEmployee,
}

/// The detail's own `kind` for a taste submission.
pub const TASTE_SIGNAL_KIND: &str = "taste_intent";

/// The detail's own `kind` for a batch of chat intents taken up for triage.
pub const CHAT_INTENT_TASK_KIND: &str = "chat_intents";

/// The lane for work that must run before ordinary work, whether or not the
/// ordinary lane is full.
///
/// Its one user is the repair of a red main: the mainline deployer holds every
/// rollout while upstream CI reports a failure, so every fix waiting behind the
/// ordinary queue is a fix the whole platform waits on. The lane is served by a
/// consumer with a budget of its own, which is what makes the word "priority"
/// mean something here rather than only describing the order of a list.
pub const READY_LANE_STOP_THE_LINE: &str = "stop_the_line";

/// 交活方没说「这件活预计多久」时，任务行上的声明值（秒）。
///
/// 它不是刀：平台从不拿它砍正在跑的活。它被读成「这条活预计多久」，探针那一侧的
/// `outcome_deadline` 用它算「多久没有结局算欠着」。与 `DISCOVERY_PROBE_CONTRACT_SECS`
/// 是同一个数，两边读同一个名字。
// cap: fixed — 与探针那一侧的「一轮工期」约定同值（五分钟），不是测出来的量
// keep: 删掉后工期声明没有默认值，读的人分不出慢与卡；由「与探针那一侧的轮工期同值」兜住
pub const DEFAULT_DECLARED_DURATION_SECS: u64 = 300;

impl Task {
    /// 待办的第五格：状态是算出来的，不是存的。
    ///
    /// 只有「完成且差距为空（空串或破折号）」才是 `已落`；失败、撤回、还在跑，
    /// 或者完成却仍写着差距，都是 `未落`——一次运行报告成功不等于那件事在树上成立了。
    pub fn ledger_state(&self) -> crate::contract::task_cells::LedgerState {
        // 任务被撤回不等于属主豁免：员工页读的是「这一件做完没有」，撤回的一件
        // 没有交付，按未落读。台账那一侧的 `已豁免` 只在五格行的读法里映射（导入
        // 把 `已豁免` 写成 Cancelled；`LedgerView` 再把它们读回 Exempt）。
        crate::contract::task_cells::LedgerState::from_outcome(
            self.status == TaskStatus::Completed,
            &self.gap,
        )
    }

    /// 这条待办此刻的五格。字段是唯一正本；三格全空即不是待办，答 `None`。
    /// 状态按任务的当前状态与差距现算。
    pub fn cells(&self) -> Option<crate::contract::task_cells::TaskCells> {
        if self.terminal.is_empty() && self.now.is_empty() && self.gap.is_empty() {
            return None;
        }
        Some(crate::contract::task_cells::TaskCells {
            id: self.id.clone(),
            terminal: self.terminal.clone(),
            now: self.now.clone(),
            gap: self.gap.clone(),
            state: self.ledger_state(),
        })
    }

    /// 把一条待办的三格挂到任务行上（一等字段）。
    ///
    /// 意图的入口不止一处——对话、GitHub 发现、A2A、信号、变更再修——它们都要把
    /// 「做完是什么样、现在什么样、还差什么」一起交进来；字段是唯一正本，输入里不再
    /// 留副本。
    pub fn with_cells(
        mut self,
        terminal: impl Into<String>,
        now: impl Into<String>,
        gap: impl Into<String>,
    ) -> Self {
        self.terminal = terminal.into();
        self.now = now.into();
        self.gap = gap.into();
        self
    }

    /// 这条任务自动声明的可观察面；没有声明时是空列表。
    pub fn observable_surfaces(
        &self,
    ) -> Vec<crate::contract::observable_surface::ObservableSurface> {
        crate::contract::observable_surface::surfaces_from_input(&self.input)
    }

    /// 最近一次编辑改完验证的判词，若任务行上已经留下这一格。
    pub fn completion_review(&self) -> Option<&serde_json::Value> {
        self.result
            .as_ref()
            .and_then(|result| result.get("completion_review"))
    }

    /// The verdict state recorded by the single completion writer, when one
    /// exists. Direct employees persist `waiting` while an external source has
    /// not produced the acceptance fact yet; that is a fact on the task, not a
    /// reason to spin the dispatcher.
    pub fn completion_review_state(&self) -> Option<&str> {
        self.completion_review()
            .and_then(|review| review.get("state"))
            .and_then(serde_json::Value::as_str)
    }

    /// Whether the work is owned but explicitly waiting for its external
    /// source fact to change. A waiting row is not crash-recovered by the
    /// direct runner; the source watcher requeues it only when the fact moves.
    pub fn awaits_external_fact(&self) -> bool {
        self.completion_review_state() == Some("waiting")
    }

    /// 已经交给 ChangeSink 的改动 id。
    ///
    /// 新路径把提交事实与验证判词一起放在 `completion_review` 里；旧路径
    /// 还把 `change_ids` 放在结果顶层。读方走这一处，两个形状不再各自解释。
    pub fn change_ids(&self) -> Vec<String> {
        let Some(result) = self.result.as_ref() else {
            return Vec::new();
        };
        let from = |value: Option<&serde_json::Value>| -> Vec<String> {
            value
                .and_then(|value| value.get("change_ids"))
                .and_then(|ids| ids.as_array())
                .map(|ids| {
                    ids.iter()
                        .filter_map(|id| id.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        let top = from(Some(result));
        if top.is_empty() {
            from(result.get("completion_review"))
        } else {
            top
        }
    }

    /// 「说清怎样算做完」了没有：终态就是那一句，空读作「没说过」。
    pub fn states_how_it_ends(&self) -> bool {
        !self.terminal.trim().is_empty()
    }

    /// 这条任务该走 PGE 还是直接数字员工。
    pub fn orchestration(&self) -> TaskOrchestration {
        if self.direct_employee_eligible() {
            TaskOrchestration::DirectEmployee
        } else {
            TaskOrchestration::Pge
        }
    }

    /// 直接数字员工的判据。开放任务（缺三格、没有无损证据、或验收只能靠语义
    /// 判断）留在 PGE；闭合且可直接验证的任务不需要先让 planner 拆一遍。
    pub fn direct_employee_eligible(&self) -> bool {
        !self.terminal.trim().is_empty()
            && !self.now.trim().is_empty()
            && !self.gap.trim().is_empty()
            && self.has_lossless_evidence()
            && self.verification_is_direct()
    }

    /// 证据清单中至少有指针，且每个指针都有可校验的 `BodyRef` 三格。
    fn has_lossless_evidence(&self) -> bool {
        let Some(items) = self.input.get(INPUT_EVIDENCE).and_then(|v| v.as_array()) else {
            return false;
        };
        !items.is_empty()
            && items.iter().all(|item| {
                item.get("body")
                    .cloned()
                    .and_then(|body| serde_json::from_value::<crate::BodyRef>(body).ok())
                    .is_some_and(|body| body.is_well_formed())
            })
    }

    /// 验收是否能由外部事实或一条命令直接判定。
    fn verification_is_direct(&self) -> bool {
        let Some(verification) = self.input.get(INPUT_VERIFICATION) else {
            return false;
        };
        let non_empty = |key: &str| {
            verification
                .get(key)
                .and_then(|v| v.as_str())
                .is_some_and(|value| !value.trim().is_empty())
        };
        match verification.get("mode").and_then(|v| v.as_str()) {
            Some("external") => non_empty("source"),
            Some("command") => non_empty("command"),
            _ => false,
        }
    }

    /// 缺终态不是「不是任务」：把它记成一句缺什么，行照落。
    ///
    /// 宁多毋漏：写不出终态的行仍然是一件要办的活，只是还没有人说得清做完
    /// 是什么样。返回是否补了这句原因。
    pub fn note_missing_terminal(&mut self) -> bool {
        if self.states_how_it_ends() {
            return false;
        }
        const REASON: &str = "缺终态：提交时没有说清怎样算做完";
        let current = self.gap.trim();
        self.gap = if current.is_empty() {
            REASON.to_string()
        } else if current.contains(REASON) {
            current.to_string()
        } else {
            format!("{REASON}；{current}")
        };
        true
    }

    /// 记下一条「怎样算做完」。终态为空就用它，已有就并进去（同一句不重复）。
    ///
    /// 设计里没有一个单独的 acceptance 字段：终态就是验收；多条条目以全角分号
    /// 相连，仍是一句话。
    pub fn add_how_it_ends(&mut self, criterion: impl AsRef<str>) {
        let criterion = criterion.as_ref().trim();
        if criterion.is_empty() {
            return;
        }
        let current = self.terminal.trim();
        if current.is_empty() {
            self.terminal = criterion.to_string();
        } else if !current.split('\n').any(|part| part.trim() == criterion) {
            self.terminal = format!("{current}\n{criterion}");
        }
    }

    /// 终态拆成逐条读的视角（外部 API 与旧计划形状用）：仍是一句话，不是第二格。
    pub fn how_it_ends(&self) -> Vec<String> {
        self.terminal
            .split('\n')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect()
    }

    pub fn new(id: impl Into<String>, task_type: TaskType, input: serde_json::Value) -> Self {
        let now = Utc::now();
        Task {
            id: id.into(),
            task_type,
            status: TaskStatus::Pending,
            input,
            terminal: String::new(),
            now: String::new(),
            gap: String::new(),
            design_docs: Vec::new(),
            result: None,
            error: None,
            error_cause: None,
            failure_payer: None,
            blocked_by: Vec::new(),
            blocks: Vec::new(),
            priority: DEFAULT_TASK_PRIORITY,
            created_at: now,
            updated_at: now,
            agent_id: None,
            workspace_id: None,
            started_at: None,
            declared_duration_seconds: DEFAULT_DECLARED_DURATION_SECS,
            action_planner_meta: None,
            event_id: None,
            parent_task_id: None,
            sink_task_id: None,
            venue: None,
            face_id: None,
            submitted_by: None,
        }
    }

    /// 提交侧那一份 `Task`：门收到的那一行在本进程里就此定形。
    ///
    /// 提交与读回是**同一个结构体**——没有第二种交活格式。这里只做两件事：
    /// 把提交者不拥有的运行时格子归零（状态、结果、租约、重试），以及拒绝
    /// 一条说不出终态或说不出此刻的行。终态就是「怎样算做完」，别处不再有
    /// 第二个验收字段。
    pub fn seal_for_submission(mut self) -> Result<Self, String> {
        if self.id.trim().is_empty() {
            return Err("a submitted task has no id".into());
        }
        if self
            .input
            .as_object()
            .is_some_and(|input| input.contains_key("design_docs"))
        {
            return Err(format!(
                "task {} copies design_docs into input; design_docs is a first-class Task field",
                self.id
            ));
        }
        let now = Utc::now();
        self.status = TaskStatus::Pending;
        self.result = None;
        self.error = None;
        self.error_cause = None;
        self.failure_payer = None;
        self.started_at = None;
        self.created_at = now;
        self.updated_at = now;
        for doc in &self.design_docs {
            if let Some(reason) = doc.malformed_reason() {
                return Err(format!(
                    "task {} has a malformed design reference: {reason}",
                    self.id
                ));
            }
        }
        Ok(self)
    }

    /// Whether this task opts into the self-evolution change-generation flow.
    ///
    /// Producers mark the task's own input with
    /// `evolution_mode == "generate_change"`; `TaskType::Custom("self_evolution")`
    /// is the equivalent explicit form, and `platform_issue_fix` /
    /// `platform_ci_fix` use the input marker. One definition, because the
    /// routing decision, the planner, the generator and the evaluator must all
    /// answer the same question.
    ///
    /// Read it from the task, never from a role-shaped prompt context. Those
    /// carry only the fields a role needs — the generator nests the whole task
    /// input under `input` and the evaluator omits it — so a predicate that
    /// inspects the built context silently never matches, and change generation
    /// degrades into ordinary narrative output.
    /// 这一条是谁提的：各入口写同一组键（`input.origin`），读的人不必按入口分叉。
    /// 空串与缺失都读作「这条连接没有身份」——不编一个匿名的人。
    pub fn said_by(&self) -> Option<&str> {
        self.input
            .get("origin")?
            .get("said_by")?
            .as_str()
            .filter(|s| !s.is_empty())
    }

    /// 这一跑是不是「把收件台上的意图变成工作」的那一批。
    ///
    /// 收件台只能有**一个**读它并处置它的角色：两个读者各接一次时，同一句话会
    /// 被两边各派一次活（2026-11-24 合流时撞到）。所以 planner 只在跑这一类任务
    /// 时把未派生的意图读进请求——普通目标的那一跑不该看见别人说的话。
    pub fn is_chat_intent_batch(&self) -> bool {
        matches!(&self.task_type, TaskType::Custom(s) if s == CHAT_INTENT_TASK_KIND)
            || self.input.get(INPUT_TASK_KIND).and_then(|v| v.as_str())
                == Some(CHAT_INTENT_TASK_KIND)
    }

    pub fn is_self_evolution(&self) -> bool {
        if self.is_chat_intent_batch() {
            // The intent batch is a triage/planning call; it never generates
            // the change itself, whatever the signal producer marked.
            return false;
        }
        matches!(&self.task_type, TaskType::Custom(s) if s == "self_evolution")
            || self
                .input
                .get(INPUT_EVOLUTION_MODE)
                .and_then(|v| v.as_str())
                == Some(EVOLUTION_MODE_GENERATE_CHANGE)
    }

    /// 有人就这份活说过的方向，原文照录；没人说过就是空的。
    ///
    /// 「这一轮什么算好」不只有规格说了算。外部提交的判词里，`direction_preference`
    /// 说了两个方向里偏好哪一个，`rubric_override` 说判据本身该改成什么——这两类此前
    /// 只变成一件新活，改不动判活的标准。文件这条任务的那次读数把提交的内容留在
    /// [`INPUT_SIGNAL`] 里，所以从任务自己读得出来：读任务，不读接手的人。
    ///
    /// 只收这两类。`evaluator_verdict` 说的是某份材料够不够格，不是「以后按什么算
    /// 好」；把它也当成方向，等于让一次对结果的判断永久改写判据。读不出、种类不对、
    /// 字段缺，一律当没说过——这里不猜。
    pub fn stated_directions(&self) -> Vec<String> {
        let Some(detail) = self.input.get(INPUT_SIGNAL) else {
            return Vec::new();
        };
        if detail.get("kind").and_then(|v| v.as_str()) != Some(TASTE_SIGNAL_KIND) {
            return Vec::new();
        }
        let Some(payload) = detail.get("payload") else {
            return Vec::new();
        };
        let Ok(payload) = serde_json::from_value::<crate::TasteIntentPayload>(payload.clone())
        else {
            return Vec::new();
        };
        if matches!(payload, crate::TasteIntentPayload::EvaluatorVerdict(_)) {
            return Vec::new();
        }
        vec![payload.summary()]
    }

    /// The producer's own spelling of this task's entry point, or `None` for a
    /// task that is not a self-evolution one.
    ///
    /// This is the input the classification table is asked about, kept apart
    /// from its answer on purpose: a class written down today is only right for
    /// as long as the table is, and the table is exactly what gets fixed when an
    /// entry point was classified wrongly. A record that carries the spelling
    /// can be re-classified by whatever the table says later; a record that
    /// carries only the class is frozen at the answer of the day it was written.
    ///
    /// The `task_kind` input field wins over the task type because a producer
    /// that sets it is naming its own entry point more precisely than the type
    /// string does — the signal watcher submits several distinct signals under
    /// one type. Producers that only fill in the type are read from there.
    pub fn evolution_kind(&self) -> Option<&str> {
        if !self.is_self_evolution() {
            return None;
        }
        Some(
            self.input
                .get(INPUT_TASK_KIND)
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .or(match &self.task_type {
                    TaskType::Custom(s) => Some(s.as_str()),
                    _ => None,
                })
                .unwrap_or_default(),
        )
    }

    /// Which entry point submitted this self-evolution task, or `None` for a
    /// task that is not one.
    ///
    /// Read from the task, like [`Self::is_self_evolution`], and for the same
    /// reason: the kind lives on the task and disappears from every context
    /// built out of it.
    pub fn evolution_intent(&self) -> Option<EvolutionIntent> {
        self.evolution_kind().map(EvolutionIntent::classify)
    }

    pub fn is_ready(&self, tasks: &HashMap<String, Task>) -> bool {
        self.blocked_by.iter().all(|dep_id| {
            tasks
                .get(dep_id)
                .map(|t| t.status == TaskStatus::Completed)
                .unwrap_or(false)
        })
    }
}

/// 一版任务定义（`task.defined` 的载荷）：整条 `Task` 与它的版本。
///
/// 线上只写定义格：状态、结局、错误和时刻各有自己的事实
/// （`task.transitioned`），定义事件里不再带一份会在任务推进后变旧的副本。
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TaskDefinedFact {
    pub rev: i64,
    #[serde(skip)]
    pub workspace_id: String,
    pub task: Box<Task>,
}

impl Serialize for TaskDefinedFact {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut task = serde_json::to_value(&self.task).map_err(serde::ser::Error::custom)?;
        if let Some(object) = task.as_object_mut() {
            object.retain(|key, _| {
                !matches!(
                    key.as_str(),
                    "status"
                        | "result"
                        | "error"
                        | "error_cause"
                        | "failure_payer"
                        | "started_at"
                        | "updated_at"
                )
            });
        }
        let mut state = serializer.serialize_struct("TaskDefinedFact", 2)?;
        state.serialize_field("rev", &self.rev)?;
        state.serialize_field("task", &task)?;
        state.end()
    }
}

/// 一条待办的判据被换过，带着理由（`task` 的 `terminal_revised` 载荷）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalRevisedFact {
    pub item_id: String,
    pub previous: String,
    pub terminal: String,
    pub reason: String,
    #[serde(skip)]
    pub actor: String,
}

/// 编辑改完验证的一条工作判词（`task.completion_reviewed` 载荷）。
///
/// 判词绑定身份 `(task_id, 终态哈希, 变更内容指纹)`；无论通过还是不通过都写，
/// 环境不可用的空答不写作品判词。逐条证据在 `verdict` 里原样保留，读侧按身份
/// 复用它而不是再买一次 evaluator 调用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionReviewItem {
    pub id: String,
    pub ok: bool,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionReviewedFact {
    pub ok: bool,
    pub reason: String,
    pub terminal_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_fingerprint: Option<String>,
    #[serde(default)]
    pub items: Vec<CompletionReviewItem>,
    /// The evaluator's full verdict, preserved byte-for-byte where JSON allows.
    pub verdict: serde_json::Value,
    /// Envelope fields (not repeated in the payload).
    #[serde(skip)]
    pub task_id: String,
    #[serde(skip)]
    pub workspace_id: String,
    #[serde(skip)]
    pub actor: String,
}

impl CompletionReviewedFact {
    /// Idempotency identity of one judged world state: the same task, terminal
    /// and observable change fingerprint is one verdict, not a stream of copies.
    pub fn idempotency_key(&self) -> String {
        format!(
            "{}:completion_review:{}:{}:{}",
            self.task_id,
            self.terminal_sha256,
            self.change_fingerprint.as_deref().unwrap_or(""),
            self.ok
        )
    }
}

/// 一次任务状态转移（`task.transitioned` 的载荷）。
///
/// 载荷里是这一步本身：从哪来、到哪去、谁做的、为什么、任务的第几次转移，
/// 以及完成结果或失败类型。`task_id` 是信封的 subject，不进载荷；`seq` 同时进
/// 幂等键与载荷，因为读视图要按任务的序号折叠，而旧事件没有把序号写进载荷时
/// 只能从幂等键取。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCancellation {
    /// The principal or subsystem that made the cancellation decision.
    pub actor: String,
    /// The mechanism through which the decision arrived.
    pub source: String,
    /// Why this task was cancelled; kept verbatim on the row and transition fact.
    pub reason: String,
}

impl TaskCancellation {
    pub fn new(
        actor: impl Into<String>,
        source: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            actor: actor.into(),
            source: source.into(),
            reason: reason.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskTransitionFact {
    /// 从哪个状态来；第一次转移没有「来处」。
    #[serde(default)]
    pub from: Option<String>,
    pub to: String,
    pub actor: String,
    pub cause: String,
    #[serde(default)]
    pub seq: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// 完成时交付的结果正文；其它转移为空。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    /// 上游拒绝的类型；没有可类型化的上游故障为空。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_cause: Option<UpstreamFailure>,
    /// 这笔失败账记在工作上还是环境上；没有失败时为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_payer: Option<FailureCause>,
    /// 信封的 subject：不进载荷。
    #[serde(skip)]
    pub task_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkout::repo_root;

    /// 三格挂在任务的一等字段上，输入里不再有副本。
    #[test]
    fn with_cells_puts_the_three_cells_on_the_task() {
        let task = Task::new("L1", TaskType::DagNode, serde_json::json!({})).with_cells(
            "到终态",
            "此刻",
            "缺的是：接线",
        );
        assert_eq!(task.terminal, "到终态");
        assert_eq!(task.now, "此刻");
        assert_eq!(task.gap, "缺的是：接线");
        assert_eq!(task.cells().expect("cells").terminal, "到终态");
    }

    /// 状态是算出来的：完成且差距为空才已落；完成却还写着差距仍是未落。
    #[test]
    fn the_ledger_state_is_computed_from_status_and_gap() {
        use crate::contract::task_cells::LedgerState;
        let mut task = Task::new("L1", TaskType::DagNode, serde_json::json!({}));
        task.status = TaskStatus::Completed;
        assert_eq!(
            task.ledger_state(),
            LedgerState::Reached,
            "完成且差距为空才是终态"
        );
        task.gap = "缺的是：最后一处".into();
        assert_eq!(
            task.ledger_state(),
            LedgerState::Open,
            "完成却还写着差距，不许冒充终态"
        );
        task.gap = "—".into();
        assert_eq!(
            task.ledger_state(),
            LedgerState::Reached,
            "破折号是排版上的「没有差距」，与空串同义"
        );
        task.gap = String::new();
        task.status = TaskStatus::Running;
        assert_eq!(task.ledger_state(), LedgerState::Open);
        // 撤回不等于豁免：员工页读的是「做完没有」，撤回的一件没有交付。
        // 五格里的 `已豁免` 是台账读法的事（`LedgerView` 把 Cancelled 映射回 Exempt）。
        task.gap = "撤回：依赖失败".into();
        task.status = TaskStatus::Cancelled;
        assert_eq!(task.ledger_state(), LedgerState::Open);
    }

    /// 任务字段是唯一读法：只在输入里写着三格的旧任务不再被读成待办。
    #[test]
    fn an_input_copy_is_not_read_back_as_task_cells() {
        let task = Task::new(
            "L1",
            TaskType::DagNode,
            serde_json::json!({ "cells": {
                "id": "L1",
                "terminal": "到终态",
                "now": "此刻",
                "gap": "缺的是：接线"
            } }),
        );
        assert!(task.cells().is_none());
    }

    /// 设计文档引用只有 `Task.design_docs` 一个位置；提交时把副本收掉，
    /// 不让它重新长回输入载荷里。
    #[test]
    fn a_submitted_task_keeps_design_docs_out_of_input() {
        let mut with_copy = Task::new(
            "L1",
            TaskType::DagNode,
            serde_json::json!({ "design_docs": [] }),
        );
        with_copy.design_docs.push(DesignDocRef {
            doc_path: "internal-docs/design.md".into(),
            source_rev: "rev".into(),
            sha256: "a".repeat(64),
        });
        let error = with_copy
            .seal_for_submission()
            .expect_err("a second design_docs copy must be refused");
        assert!(error.contains("first-class Task field"), "{error}");

        let canonical = Task::new(
            "L2",
            TaskType::DagNode,
            serde_json::json!({ "goal": "keep the task field" }),
        );
        assert!(canonical.seal_for_submission().is_ok());
    }

    /// 「谁提的」读同一个键；缺失与空串都读作没有身份。
    #[test]
    fn who_filed_it_is_read_from_one_key() {
        let mut task = Task::new(
            "t",
            TaskType::Custom("dag_node".into()),
            serde_json::json!({}),
        );
        assert_eq!(task.said_by(), None);
        task.input["origin"] = serde_json::json!({"source": "a2a", "said_by": ""});
        assert_eq!(task.said_by(), None, "空串是「没有身份」，不是一个匿名的人");
        task.input["origin"] = serde_json::json!({"source": "a2a", "said_by": "u-1"});
        assert_eq!(task.said_by(), Some("u-1"));
    }

    /// 只有「意图那一批」的任务算这一类：普通目标带着 `task_kind` 的旧写法也算，
    /// 而 `self_evolution` 不算——两族各读各的输入。
    #[test]
    fn only_the_intent_batch_reads_the_receipt_desk() {
        let batch = Task::new(
            "t1",
            TaskType::Custom(CHAT_INTENT_TASK_KIND.into()),
            serde_json::json!({}),
        );
        assert!(batch.is_chat_intent_batch());
        let by_input = Task::new(
            "t2",
            TaskType::Custom("dag_node".into()),
            serde_json::json!({ INPUT_TASK_KIND: CHAT_INTENT_TASK_KIND }),
        );
        assert!(by_input.is_chat_intent_batch());
        let goal = Task::new(
            "t3",
            TaskType::Custom("dag_node".into()),
            serde_json::json!({}),
        );
        assert!(!goal.is_chat_intent_batch());
    }

    /// The intent batch is triage/planning, never change generation: a stale
    /// `evolution_mode=generate_change` marker must not route it through the
    /// self-evolution schema/change pipeline.
    #[test]
    fn an_intent_batch_is_never_self_evolution_even_if_marked() {
        let batch = Task::new(
            "t-batch",
            TaskType::Custom(CHAT_INTENT_TASK_KIND.into()),
            serde_json::json!({
                "goal": "take up messages",
                INPUT_EVOLUTION_MODE: EVOLUTION_MODE_GENERATE_CHANGE,
            }),
        );
        assert!(batch.is_chat_intent_batch());
        assert!(!batch.is_self_evolution());
    }

    /// 三格挂在任务行上：终态、此刻、差距各读得回来（漏了这条它就不会被跑）。
    #[test]
    fn a_task_carries_its_cells_on_its_fields() {
        use crate::contract::task_cells::LedgerState;
        let task = Task::new("t1", TaskType::DagNode, serde_json::json!({"goal": "g"})).with_cells(
            "窗口里每一轮都带着它需要的全部",
            "地板还装不下",
            "缺的是：地板外置",
        );
        let back = task.cells().expect("三格在任务字段上");
        assert_eq!(back.id, "t1");
        assert_eq!(back.terminal, "窗口里每一轮都带着它需要的全部");
        assert_eq!(back.now, "地板还装不下");
        assert_eq!(back.gap, "缺的是：地板外置");
        assert_eq!(back.state, LedgerState::Open);
        assert_eq!(
            task.input.get("goal").and_then(|v| v.as_str()),
            Some("g"),
            "原有字段不该丢"
        );
    }

    #[test]
    fn a_task_reads_its_observable_surfaces_from_input() {
        let task = Task::new(
            "t-surf",
            TaskType::DagNode,
            serde_json::json!({
                crate::contract::observable_surface::OBSERVABLE_SURFACES_KEY: [{
                    "id": "t-surf",
                    "kind": "code_tree",
                    "selector": "crates/x/src/lib.rs",
                    "adapter": "git_diff",
                    "read_params": {},
                    "canonicalization": "paths+lines",
                    "expected_literal": "fn ok"
                }]
            }),
        );
        let surfaces = task.observable_surfaces();
        assert_eq!(surfaces.len(), 1);
        assert_eq!(surfaces[0].kind, "code_tree");
    }

    #[test]
    fn a_new_task_carries_the_named_defaults() {
        let task = Task::new("t1", TaskType::DagNode, serde_json::json!({}));
        assert_eq!(
            task.declared_duration_seconds, DEFAULT_DECLARED_DURATION_SECS,
            "声明时长要读那个名字，不是写一个数"
        );
    }

    /// 一个场地标签只有一种「算有」的拼法。
    ///
    /// 三个读者拿它判成员：看板的折叠、替它预筛行的存储查询、内存里那条
    /// 图路径。任何一处自己再写一遍「非空」，就会有一行被查询留下、被折叠扔掉
    /// （或者反过来），而两边的读数各自都说得通——一栏数出四件活、却只有三件的
    /// 写回量。空格串也在这里落网：提交那一路已经丢掉了空标签，别处写进来的
    /// `"   "` 若算作场地，看板上就多出一栏没有名字的。
    #[test]
    fn a_venue_label_is_what_it_says_after_trimming_and_nothing_else_counts() {
        let mut task = Task::new("t1", TaskType::DagNode, serde_json::json!({}));
        assert_eq!(task.venue_label(), None);
        for spelled_as_empty in ["", "   ", "\t\n"] {
            task.venue = Some(spelled_as_empty.to_string());
            assert_eq!(task.venue_label(), None, "{spelled_as_empty:?}");
        }
        task.venue = Some("  memory ".to_string());
        assert_eq!(task.venue_label(), Some("memory"));
    }

    #[test]
    fn only_the_two_states_that_can_never_move_are_left_out_of_a_dispatch_read() {
        // 逐个变体过一遍 `ALL`，不点名字集：新增一个状态却忘了判它，这条会红，
        // 而不是让新状态悄悄落进「不该被读出来」或者「必须每轮都读」里。
        let kept: Vec<&str> = TaskStatus::ALL
            .iter()
            .filter(|s| s.affects_dispatch())
            .map(|s| s.as_str())
            .collect();
        assert_eq!(kept, vec!["pending", "scheduled", "running", "completed"]);
        // 与 `is_terminal` 的差正好是 `completed`：把两者当成一个，依赖就永远
        // 解不开——被依赖的那一行读不回来，后继每一轮都判成阻塞。
        assert!(TaskStatus::Completed.is_terminal());
        assert!(TaskStatus::Completed.affects_dispatch());
    }

    /// 状态字符串必须双向可逆：写进 `status` 列的那套拼写，是所有按状态数行
    /// 的查询唯一的依据，往一个方向漂了就会去数另一套拼写写下的行——计数看着
    /// 有值，实际一条都对不上。
    #[test]
    fn every_status_round_trips_through_its_stored_spelling() {
        for status in TaskStatus::ALL {
            let spelling = status.as_str();
            assert_eq!(
                TaskStatus::parse(spelling),
                Some(status),
                "{status:?} does not survive as_str -> parse"
            );
        }
    }

    /// 认不出的拼写不许被猜成某个状态：那样一行来历不明的状态会混进某个计数，
    /// 而"产出方与消费方已经不同语"这件事就再也看不见了。
    #[test]
    fn an_unknown_status_spelling_is_not_guessed() {
        assert_eq!(TaskStatus::parse("suspended"), None);
        assert_eq!(TaskStatus::parse("Running"), None);
        assert_eq!(TaskStatus::parse(""), None);
    }

    /// 每个状态对总数的贡献恰好是一，且落在三个具名桶里至多一个。
    ///
    /// 三个具名桶不覆盖整个枚举：跑完与取消的任务既不在跑、也不在等、也不算
    /// 失败，只进总数。要守的不是"桶加起来等于几"，而是"没有状态被数两遍、也没
    /// 有状态整个丢掉"——总数与三个桶放在一起自相矛盾时，读的人分不清集群真的
    /// 有这么多任务，还是某个状态被重复计入。
    #[test]
    fn every_status_is_counted_once_and_lands_in_at_most_one_bucket() {
        for status in TaskStatus::ALL {
            let mut counts = TaskStatusCounts::default();
            counts.add(&status, 1);

            assert_eq!(counts.total, 1, "{status:?} must move the total by one");
            let bucketed = counts.active + counts.queued + counts.failed;
            assert!(
                bucketed <= 1,
                "{status:?} landed in {bucketed} named buckets at once"
            );
            assert!(
                bucketed == 1 || matches!(status, TaskStatus::Completed | TaskStatus::Cancelled),
                "{status:?} reached no named bucket and is not a closed state"
            );
        }
    }

    /// 全体状态各来一次：总数六个，三个具名桶合起来四个，差的正是跑完与取消。
    /// 四个数字因此互相可推——余数不是被吞掉，而是由总数减出来。
    #[test]
    fn the_named_buckets_leave_the_closed_states_in_the_total_only() {
        let counts = TaskStatusCounts::of(TaskStatus::ALL.iter());
        assert_eq!(counts.total, TaskStatus::ALL.len());
        assert_eq!(counts.active, 1, "running is the only active state");
        assert_eq!(counts.queued, 2, "pending and scheduled are both waiting");
        assert_eq!(counts.failed, 1);
        assert_eq!(
            counts.total - (counts.active + counts.queued + counts.failed),
            2,
            "completed and cancelled are the remainder"
        );
    }

    /// 计数是可加的，且按状态而不是按调用次数累计。
    #[test]
    fn counts_accumulate_by_status() {
        let counts = TaskStatusCounts::of([
            &TaskStatus::Running,
            &TaskStatus::Running,
            &TaskStatus::Failed,
        ]);
        assert_eq!(
            counts,
            TaskStatusCounts {
                total: 3,
                active: 2,
                queued: 0,
                failed: 1
            }
        );
    }

    /// 失败的类型必须能过桥：任务记录与失败消息都要带着它往返，且没有这个
    /// 字段的老发布者发的消息仍要能被读成"没有类型"。
    #[test]
    fn failure_cause_survives_the_wire_and_older_messages_do_not() {
        let mut task = Task::new("t1", TaskType::DagNode, serde_json::json!({}));
        task.error = Some("LLM upstream refused (quota_exhausted): spent".into());
        task.error_cause = Some(UpstreamFailure::QuotaExhausted);
        let json = serde_json::to_string(&task).unwrap();
        let back: Task = serde_json::from_str(&json).unwrap();
        assert_eq!(back.error_cause, Some(UpstreamFailure::QuotaExhausted));

        let msg = DagMessage::TaskFailed {
            message_id: "m1".into(),
            timestamp: Utc::now(),
            task_id: "t1".into(),
            error: "boom".into(),
            error_cause: Some(UpstreamFailure::Auth),
            failure_payer: Some(FailureCause::Upstream(UpstreamFailure::Auth)),
            retry_after_secs: Some(90),
            sender: "executor-loop".into(),
            recipient: "dag-executor".into(),
        };
        let json = serde_json::to_string(&msg).unwrap();
        match serde_json::from_str::<DagMessage>(&json).unwrap() {
            DagMessage::TaskFailed {
                error_cause,
                retry_after_secs,
                ..
            } => {
                assert_eq!(error_cause, Some(UpstreamFailure::Auth));
                assert_eq!(retry_after_secs, Some(90));
            }
            other => panic!("expected TaskFailed, got {other:?}"),
        }

        // 老发布者的消息里没有这两个字段：只能读成"没有类型、没有明说的等待
        // 可依"，不能猜。
        let older = serde_json::json!({
            "type": "task_failed",
            "message_id": "m2",
            "timestamp": Utc::now(),
            "task_id": "t2",
            "error": "quota exceeded",
            "sender": "executor-loop",
            "recipient": "dag-executor",
        });
        match serde_json::from_value::<DagMessage>(older).unwrap() {
            DagMessage::TaskFailed {
                error_cause,
                retry_after_secs,
                ..
            } => {
                assert_eq!(error_cause, None);
                assert_eq!(retry_after_secs, None);
            }
            other => panic!("expected TaskFailed, got {other:?}"),
        }
    }

    #[test]
    fn self_evolution_task_type_is_self_evolution() {
        let task = Task::new(
            "t1",
            TaskType::Custom("self_evolution".into()),
            serde_json::json!({}),
        );
        assert!(task.is_self_evolution());
    }

    /// 外部就这份活说过的方向，任务自己带得住；没说、说了别的种类、读不出来，都不编。
    ///
    /// 这两类判词此前只变成一件新活，改不动判活的标准。任务带着提交时的 detail
    /// 走，判它的时候就还在；这条测试钉的是「读得回来」与「不猜」两半。
    #[test]
    fn a_task_carries_the_direction_stated_about_it() {
        fn filed(input: serde_json::Value) -> Task {
            Task::new("t-direction", TaskType::Custom("self_signal".into()), input)
        }
        let detail = |payload: serde_json::Value| {
            serde_json::json!({
                INPUT_SIGNAL: {
                    "kind": TASTE_SIGNAL_KIND,
                    "taste_kind": payload["kind"].clone(),
                    "payload": payload,
                }
            })
        };

        let preferred = filed(detail(serde_json::json!({
            "kind": "direction_preference",
            "preferred": "the stricter one",
            "alternative": "the looser one",
            "rationale": "the looser one hid a regression"
        })));
        assert_eq!(
            preferred.stated_directions(),
            vec![
                "prefers \"the stricter one\" over \"the looser one\": the looser one hid a \
                 regression"
                    .to_string()
            ],
            "提交原文要原样回到判它的人手里，不是重新概括一遍"
        );

        let override_ = filed(detail(serde_json::json!({
            "kind": "rubric_override",
            "criterion": "the review rubric",
            "new_wording": "quote the failing line",
            "rationale": "prose verdicts could not be checked"
        })));
        assert_eq!(
            override_.stated_directions(),
            vec![
                "the evaluation criterion \"the review rubric\" should read \"quote the failing \
                 line\": prose verdicts could not be checked"
                    .to_string()
            ],
            "改判据的那一类也是方向，同样要到得了判活的那一侧"
        );

        // 对某份材料的判断不是「以后按什么算好」：把它当方向，等于让一次对结果的
        // 判断永久改写判据。
        let verdict = filed(detail(serde_json::json!({
            "kind": "evaluator_verdict",
            "verdict": "insufficient",
            "rationale": "the log lines do not show the retry"
        })));
        assert!(verdict.stated_directions().is_empty());

        // 没有 detail、detail 不是这一种、payload 读不出来：都当没说过。
        let plain = Task::new(
            "t-plain",
            TaskType::Custom("platform_task".into()),
            serde_json::json!({ "goal": "read the timeout" }),
        );
        assert!(plain.stated_directions().is_empty());

        let alert = filed(serde_json::json!({
            INPUT_SIGNAL: { "kind": "persisted_alert", "rule": "ApiDown",
                            "payload": { "kind": "rubric_override", "criterion": "x",
                                         "new_wording": "y", "rationale": "z" } }
        }));
        assert!(
            alert.stated_directions().is_empty(),
            "别的信号碰巧带一个 payload 键，不该被读成方向"
        );

        let broken = filed(serde_json::json!({
            INPUT_SIGNAL: {
                "kind": TASTE_SIGNAL_KIND,
                "payload": { "kind": "direction_preference", "preferred": "a" }
            }
        }));
        assert!(
            broken.stated_directions().is_empty(),
            "字段缺一半的提交读不成方向：猜出来的那半句会冒充提交者的话"
        );
    }

    #[test]
    fn evolution_mode_marker_is_self_evolution() {
        // The marker is how the platform integrations opt in: the task type is
        // the platform's own (platform_issue_fix / platform_ci_fix), not
        // self_evolution.
        let task = Task::new(
            "t2",
            TaskType::Custom("platform_issue_fix".into()),
            serde_json::json!({"goal": "fix it", "evolution_mode": "generate_change"}),
        );
        assert!(task.is_self_evolution());
    }

    #[test]
    fn other_evolution_modes_and_plain_tasks_are_not_self_evolution() {
        let baseline = Task::new(
            "t3",
            TaskType::Custom("platform_issue_fix".into()),
            serde_json::json!({"evolution_mode": "baseline_port"}),
        );
        assert!(!baseline.is_self_evolution());

        let plain = Task::new(
            "t4",
            TaskType::Custom("platform_issue_fix".into()),
            serde_json::json!({"goal": "fix it"}),
        );
        assert!(!plain.is_self_evolution());

        let generated = Task::new(
            "t5",
            TaskType::Custom("generator".into()),
            serde_json::json!({}),
        );
        assert!(!generated.is_self_evolution());
    }

    /// The `task_kind` field names the entry point more precisely than the task
    /// type does, and wins where both are present: the signal watcher submits
    /// several distinct signals under the one `self_signal` type.
    #[test]
    fn the_entry_point_is_read_from_the_task_kind_field_first() {
        let task = Task::new(
            "t1",
            TaskType::Custom("self_signal".into()),
            serde_json::json!({"evolution_mode": "generate_change", "task_kind": "self_audit"}),
        );
        assert_eq!(task.evolution_intent(), Some(EvolutionIntent::SelfAudit));
    }

    /// Producers that only fill in the task type are read from there, and an
    /// empty `task_kind` is treated as absent rather than as an unnamed class —
    /// a producer that leaves the field blank means "use the type".
    #[test]
    fn the_task_type_carries_the_entry_point_when_the_field_is_blank() {
        let typed = Task::new(
            "t1",
            TaskType::Custom("platform_pr_intent".into()),
            serde_json::json!({"evolution_mode": "generate_change"}),
        );
        assert_eq!(typed.evolution_intent(), Some(EvolutionIntent::PrIntent));

        let blank = Task::new(
            "t2",
            TaskType::Custom("platform_ci_fix".into()),
            serde_json::json!({"evolution_mode": "generate_change", "task_kind": ""}),
        );
        assert_eq!(blank.evolution_intent(), Some(EvolutionIntent::CiFix));
    }

    /// A task that is not generating changes has no entry point, and saying
    /// `None` is what keeps an ordinary task out of the funnel rather than in
    /// it under a borrowed class.
    #[test]
    fn a_task_that_is_not_self_evolution_has_no_intent() {
        let plain = Task::new(
            "t1",
            TaskType::Custom("platform_issue_fix".into()),
            serde_json::json!({"goal": "fix it"}),
        );
        assert_eq!(plain.evolution_intent(), None);
    }

    /// Every task kind a producer in this workspace declares is a named class.
    ///
    /// The file is read and searched for the kind: a producer that is renamed
    /// or deleted fails here instead of quietly leaving its class unreachable,
    /// and a kind that a new producer invents lands in `Unattributed` — which
    /// the census publishes as its own series and the alert rules watch, so an
    /// entry point added later is visible rather than absorbed.
    #[test]
    fn every_declared_task_kind_classifies_to_a_named_entry_point() {
        let root = repo_root();
        let declared: &[(&str, &[&str], EvolutionIntent)] = &[
            (
                "self_signal",
                &["crates/cog-reflection/src/signal_watcher.rs"],
                EvolutionIntent::SelfSignal,
            ),
            (
                "self_audit",
                &["crates/cog-reflection/src/signal_watcher.rs"],
                EvolutionIntent::SelfAudit,
            ),
            (
                "platform_ci_fix",
                &[
                    "crates/cog-github/src/discovery_loop.rs",
                    "crates/cog-github/src/landing.rs",
                ],
                EvolutionIntent::CiFix,
            ),
            (
                "platform_issue_fix",
                &["crates/cog-github/src/discovery_loop.rs"],
                EvolutionIntent::IssueFix,
            ),
            (
                "platform_pr_intent",
                &["crates/cog-github/src/discovery_loop.rs"],
                EvolutionIntent::PrIntent,
            ),
            (
                "baseline_port_rework",
                &["crates/cog-reflection/src/baseline_port.rs"],
                EvolutionIntent::BaselineRework,
            ),
            (
                "change_rework",
                &["crates/cog-reflection/src/lib.rs"],
                EvolutionIntent::ChangeRework,
            ),
            (
                "self_evolution",
                &["crates/cog-core/src/types/task.rs"],
                EvolutionIntent::SelfEvolution,
            ),
            (
                "change_ledger",
                &["crates/cog-orchestrator/src/change_ledger.rs"],
                EvolutionIntent::SelfEvolution,
            ),
        ];

        let mut problems: Vec<String> = Vec::new();
        for (kind, files, expected) in declared {
            let mapped = EvolutionIntent::classify(kind);
            if mapped != *expected {
                problems.push(format!("{kind} classifies as {mapped:?}, not {expected:?}"));
            }
            if mapped == EvolutionIntent::Unattributed {
                problems.push(format!("{kind} is declared by a producer but unattributed"));
            }
            for file in *files {
                let text = std::fs::read_to_string(root.join(file)).unwrap_or_default();
                if !text.contains(kind) {
                    problems.push(format!("{kind} is no longer declared in {file}"));
                }
            }
        }

        // A class with no declared producer is either a producer this table
        // has not caught up with or a class nothing can reach; both are worth
        // failing over, and neither is visible from the mapping alone.
        let named: Vec<EvolutionIntent> = declared.iter().map(|(_, _, i)| *i).collect();
        for intent in EvolutionIntent::ALL {
            if intent != EvolutionIntent::Unattributed && !named.contains(&intent) {
                problems.push(format!("{intent:?} has no producer declaring it"));
            }
        }

        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    /// 这条名字是线上的事实，不是格式选择：部署里已经存在按这个拼法建的消费
    /// 组，发到别的拼法上的结果**没有任何人读**，而发布方仍然报成功。所以这里
    /// 钉的是拼法本身，不是「函数等于自己」。
    #[test]
    fn the_result_stream_name_does_not_drift() {
        assert_eq!(
            task_result_stream("ws-1"),
            "orchestrator:results:ws-1",
            "改这条名字等于让执行器把结果发进一条没人订阅的流"
        );
    }
}
