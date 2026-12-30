//! 事实只有四样：员工、任务、消息、事件。事件是唯一的正本，它的载荷是一个枚举。
//!
//! （载荷里有哪些字段由 `event_payload` 的目录回答；这个文件回答「载荷有哪几种形状」。）
//!
//! 意图、待办定义、员工编制、消息、轮次、判词、调用、变更、擦除——这些不是各自独立
//! 的「事实种类」，而是同一条流上的不同载荷。此前每一种都带一个 trait、一个信封构造
//! 器、一个服务注册：同一件事写了七八遍，改一处漏七处。这里把载荷收成一个枚举，信封
//! 由 [`EventPayload::envelope`] 一处拼，落库只有一个方法 [`EventStore::append`]。
//!
//! 变体**不合并**：一次任务的 `defined`/`leased`/`transitioned`/`terminal`/`reclaimed`
//! 各是一个变体，各带自己那几个字段。把它们并成「整份 Task 快照」一个变体，读的人就
//! 分不出「这一条改了什么」，而「改了什么」正是流存在的理由。
//!
//! 读面（名册、任务、会话、台账）是投影：按载荷的字段查索引重建，不另存副本。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::contract::STORAGE_PRESSURE_KIND;
#[cfg(test)]
use crate::ChangeCandidate;
use crate::{EnvelopeFields, IntentRow, LlmCall, RoundOpened, ToolCallEvent};

/// 这条事件是什么。
///
/// 变体名就是 `kind` 列上的那个词；加一种事实就是加一个变体，闭集由编译器与
/// [`crate::KINDS`] 的测试一起守。
#[allow(clippy::large_enum_variant)]
// 每条事实在写入口即时构造、即时消费：把变体装箱只是给每一笔多加一次分配
#[derive(Debug, Clone, PartialEq)]
pub enum EventPayload {
    /// 一个人离场（工号不回收）。
    EmployeeRetired(crate::contract::event_employee::EmployeeRetiredFact),
    /// 一条消息被发出。
    ///
    /// 正文可以外置：`artifact` 在时 `text` 为空，字节在 `artifact://<ns>/<id>`
    /// 指向的那一份里；擦除销毁那一份并追加 `redacted`，这条事件与它的哈希不动。
    MessageSent(crate::contract::event_message::MessageFact),
    /// 一句意图到达。
    IntentRecorded(IntentRow),
    /// 这一句已经有人接手（或判成「只是话」）。
    IntentTriaged(crate::contract::intent_events::IntentTriagedFact),
    /// 一版任务定义。
    TaskDefined(crate::types::task::TaskDefinedFact),
    /// 一次任务状态转移。
    TaskTransition(crate::types::task::TaskTransitionFact),
    /// 一次任务尝试的开始或结束。
    TaskAttempted(crate::types::task::TaskAttemptedFact),
    /// 一次编辑改完验证的作品判词，绑定任务、终态哈希与变更内容指纹。
    TaskCompletionReviewed(crate::types::task::CompletionReviewedFact),
    /// 一条任务的租约发出去／换到另一个员工手上。
    ///
    /// 续租（同一个 owner、只是到期时刻往后挪）不写这一条：租约的到期时刻是读数，
    /// 「谁接下了这条活」才是事实。
    TaskLeased(crate::types::task::TaskLeasedFact),
    /// 一个员工注册上来（进程报出自己的身份与所在）。
    ///
    /// 心跳不进流：它是一条**读数**（这个进程此刻还活着），每几十秒一次会让事件流
    /// 的写入速率变成心跳速率。名册的存活由注册表的 TTL 回答，不由事件条数回答。
    EmployeeRegistered(crate::contract::event_employee::EmployeeRegisteredFact),
    /// 一个员工换了名字（同一个人，`agent_id` 不变；旧名留在流里）。
    ///
    /// 与注册分开成一步，是因为「这个人一直是谁」与「他现在叫什么」是两件事：
    /// 把更名写成又一次注册，读历史的人会看见两个人；把旧名从流里抹掉，改名后的
    /// 那一段就再也追不回同一个人。
    EmployeeRenamed(crate::contract::employee_events::EmployeeRenamedFact),
    /// 一轮开工：这一批要做的那几条。
    RoundOpened(RoundOpened),
    /// 一轮收工。
    ///
    /// `status` 是闭集里的一个词（今天只有 `closed`）；`elapsed_ms` 从开工那条事件
    /// 算起。`iterations` 不在这里——没有量得到的来源，不编。
    RoundClosed(crate::contract::event_employee::RoundClosedFact),
    /// 一条变更候选被生成。
    ChangeCandidate(crate::contract::event_change::ChangeCandidateFact),
    /// 候选被量了一次（状态推进）。
    ChangeMeasured(crate::contract::event_change::ChangeMeasuredFact),
    /// 候选被定案：接受与拒绝是同一次发生，`decision` 说哪一种。
    ChangeDecided(crate::contract::event_change::ChangeDecidedFact),
    /// 一次 LLM 调用。
    LlmCall(LlmCall),
    /// 一次工具调用。
    ToolCall(ToolCallEvent),
    /// PGE 阶段采纳事实：选中的调用身份与可选的 harvest 正文指针。
    PgeStage(crate::PgeStageFact),
    /// 一条原则被判成什么。
    ///
    /// `state`/`platform_gate` 是 `None` 时读作「只有人能判」：表里这两格清空，
    /// 流里留下一次同形的判决事件——不是「没有判过」。
    PrincipleJudged(crate::contract::event_principle::PrincipleJudgedFact),
    /// 一把签名钥匙被签发。
    KeyIssued(crate::contract::event_key::KeyIssuedFact),
    /// 一把钥匙被轮换：新钥匙接替旧的，旧的还留一段重叠期验旧包。
    KeyRotated(crate::contract::event_key::KeyRotatedFact),
    /// 一把钥匙被吊销：此后它签的包拒载。
    KeyRevoked(crate::contract::event_key::KeyRevokedFact),
    /// 一个调用点选择不调用（省下一次花销）。
    LlmSkip(crate::contract::event_spend::LlmSkipFact),
    /// 一个窗口的花销判词：某个调用点在这一窗里该不该花。
    SpendVerdict(crate::contract::event_spend::SpendVerdictFact),
    /// 一次变更测量：这条变更对着树量出来是什么状态。
    ChangeJudged(crate::contract::event_change::ChangeJudgedFact),
    /// 一次 reading：一行变更账的 title／assertion 从哪来，以及一条引用
    /// （哪份文档、它当时的判决、要求的档与面）。
    ///
    /// 判决（`change_judged`）与交付（`change_delivered`）已经在流上，但「它当时说的是
    /// 一次落地走到哪：这次变更落在哪个分支、落到哪个 rev、此刻在生命周期的哪一步、
    /// 为什么退。落地账的文件从此只是它的缓存。
    ChangeLanded(crate::contract::event_change::ChangeLandedFact),
    /// 一条待办的判据（终态）被换过，带着理由。判据只在下一次计划时定下，
    /// 换它是一件要留痕的事：后面每一圈都对着**同一段话**说，所以那一段话
    /// 换了没有、为什么换，必须从流上读得出来。
    TerminalRevised(crate::types::task::TerminalRevisedFact),
    /// 一次工作区测试计划怎么决定：哪些格重跑、哪些复用、由多少条改动路径算来。
    ///
    /// 构建计划是树上的事，但它决定「这一次跑了什么、省了什么」——没有这一条，
    /// 「复用与真跑的条数」只活在钩子的 stderr 里，下一次读不到。
    BuildPlanned(crate::contract::event_build::BuildPlannedFact),
    /// 一次存储压力的提出：哪几条读数触发了、哪几条量不到，以及那一刻各是多少。
    ///
    /// 判词只在有人问它时才存在（`cogneva storage-pressure`）。这一条把「该换存储了」
    /// 的**提出**留在流上：没有它，一次退出码 2 只在调用者的终端里存在过。
    StoragePressureRaised(crate::contract::event_storage::StoragePressureRaisedFact),
    /// 对一次「该换存储了」的提出的处理：决定继续用（`keep`）还是前移写入口（`front`），
    /// 为什么，谁做的。提出与决定是两条事实：一次提出可以被不同的决定回答。
    StoragePressureDecided(crate::contract::event_storage::StoragePressureDecidedFact),
    /// 一条变更的 diff 交付到了某个 rev。
    ChangeDelivered(crate::contract::event_change::ChangeDeliveredFact),
    /// 一段正文被擦除。
    Redacted(crate::contract::event_redaction::RedactedFact),
    /// 文档同步发生过的一件事（投影 / 回写提案 / 回写提交 / 冲突）。
    DocSync(crate::contract::event_doc_sync::DocSyncFact),
}

/// 一类事件回答的是哪一类问题。
///
/// 领域事实说「世界里发生了什么」（任务、变更、消息、钥匙……）；遥测说「这一次
/// 调用花了什么」（模型调用、工具调用）。两者进同一条流，但读的人问的不是同一个
/// 问题：折叠当前值的时候遥测不参与，按花费读的时候领域事实不参与。
///
/// 分类写在这里并且**穷尽匹配**：新加一个变体而不给它分类，编译就红——这比在
/// 每一处读面各自按名字认「哪些是遥测」可靠，后者会随着新变体静默走散。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventClass {
    Domain,
    Telemetry,
}

impl EventPayload {
    pub fn class(&self) -> EventClass {
        match self {
            Self::LlmCall(..) | Self::ToolCall(..) => EventClass::Telemetry,
            Self::EmployeeRetired(..)
            | Self::MessageSent(..)
            | Self::IntentRecorded(..)
            | Self::IntentTriaged(..)
            | Self::TaskDefined(..)
            | Self::TaskTransition(..)
            | Self::TaskAttempted(..)
            | Self::TaskCompletionReviewed(..)
            | Self::TaskLeased(..)
            | Self::EmployeeRegistered(..)
            | Self::EmployeeRenamed(..)
            | Self::RoundOpened { .. }
            | Self::RoundClosed(..)
            | Self::ChangeCandidate(..)
            | Self::ChangeMeasured(..)
            | Self::ChangeDecided(..)
            | Self::PrincipleJudged(..)
            | Self::KeyIssued(..)
            | Self::KeyRotated(..)
            | Self::KeyRevoked(..)
            | Self::LlmSkip(..)
            | Self::SpendVerdict(..)
            | Self::ChangeJudged(..)
            | Self::ChangeLanded(..)
            | Self::TerminalRevised(..)
            | Self::ChangeDelivered(..)
            | Self::BuildPlanned(..)
            | Self::StoragePressureRaised(..)
            | Self::StoragePressureDecided(..)
            | Self::Redacted(..)
            | Self::DocSync(..)
            | Self::PgeStage(..) => EventClass::Domain,
        }
    }
}

/// 已知 kind 的类别；闭集之外的 kind 答 `None`（老构建写下的，不猜）。
///
/// 这一格是从闭集推出来的，不是另一张名单：遥测只有两条调用，其余每一个在闭集里
/// 的 kind 都是领域事实。新加一个 kind 而忘了把它算进 `KINDS`，`kinds()` 的覆盖门
/// 会先红；忘了想它属于哪一类，读面上它会落进 `unknown` 且门会点名。
pub fn class_of_kind(kind: &str) -> Option<EventClass> {
    if kind == "llm_call" || kind == "tool_call" {
        return Some(EventClass::Telemetry);
    }
    crate::contract::event_envelope::KINDS
        .contains(&kind)
        .then_some(EventClass::Domain)
}

/// 信封里除 `event_id`/`writer` 之外的那些列。
///
/// 一个具名结构而不是九元组：构造器里 `actor` 与 `cause` 写反过一次，位置参数不会报错。
struct Parts {
    step: String,
    agent_id: String,
    task_id: Option<String>,
    idempotency_key: String,
    workspace: Option<String>,
    attributes: String,
}

impl EventPayload {
    /// `kind` 列上的词。
    pub fn kind(&self) -> &'static str {
        match self {
            EventPayload::EmployeeRetired(..) => "employee_retired",
            EventPayload::MessageSent(..) => "message_sent",
            EventPayload::BuildPlanned(..) => "build_planned",
            EventPayload::IntentRecorded(_) => "intent_received",
            EventPayload::IntentTriaged(..) => "intent_triaged",
            EventPayload::TaskDefined(..) => "task.defined",
            EventPayload::TaskTransition(..) => "task.transitioned",
            EventPayload::TaskAttempted(..) => "task.attempted",
            EventPayload::TaskCompletionReviewed(..) => "task.completion_reviewed",
            // 聚合词：`step` 说这一步是什么。
            EventPayload::TaskLeased(..) => "task.leased",
            EventPayload::EmployeeRegistered(..) => "employee",
            EventPayload::EmployeeRenamed(..) => "employee",
            EventPayload::RoundOpened(_) => "round_opened",
            EventPayload::RoundClosed(..) => "round_closed",
            EventPayload::ChangeCandidate(..) => "change_candidate",
            EventPayload::ChangeMeasured(..) => "change_measured",
            EventPayload::ChangeDecided(..) => "change_decided",
            EventPayload::LlmCall(_) => "llm_call",
            EventPayload::ToolCall(_) => "tool_call",
            EventPayload::PgeStage(..) => "pge_stage",
            EventPayload::PrincipleJudged(..) => "principle_judged",

            EventPayload::Redacted(..) => "redacted",
            EventPayload::KeyIssued(..)
            | EventPayload::KeyRotated(..)
            | EventPayload::KeyRevoked(..) => "key",
            EventPayload::LlmSkip(..) => "llm_skip",
            EventPayload::SpendVerdict(..) => "spend_verdict",
            EventPayload::ChangeJudged(..) => "change_judged",
            EventPayload::ChangeDelivered(..) => "change_delivered",
            EventPayload::TerminalRevised(..) => "task.terminal_revised",
            EventPayload::ChangeLanded(..) => "change_landed",
            EventPayload::StoragePressureRaised(..) | EventPayload::StoragePressureDecided(..) => {
                STORAGE_PRESSURE_KIND
            }
            EventPayload::DocSync(..) => "doc_sync",
        }
    }

    /// 幂等键：同一件事重放写同一条。
    pub fn idempotency_key(&self) -> String {
        self.fields().idempotency_key
    }

    /// `step` 列上的词：同一族里说这一步是什么。
    pub fn step(&self) -> String {
        self.fields().step
    }

    /// 因果根：这条事实由哪一条事件直接触发。
    pub fn causation(&self) -> Option<String> {
        match self {
            EventPayload::MessageSent(fact) => fact.causation.clone(),
            EventPayload::ToolCall(call) => call.causation.clone(),
            // 接手的因果就是「哪一条到达被接走了」；不搬到信封上，收件台那句
            // 「有事实指着这条到达吗」永远答否，被接走的话还留在待办里。
            EventPayload::IntentTriaged(fact) => fact.causation.clone(),
            _ => None,
        }
    }

    /// 这一段属于哪一件活；`None` 是这条入口没有任务。
    ///
    /// 它就是信封的 `task_id` 列：行上那一格叫 `task`（见 [`crate::USAGE_CELL_MAP`]），
    /// 读侧要逐格比对时问这里，而不是去载荷字节里找——身份与归属不进载荷。
    pub fn task_id(&self) -> Option<String> {
        match self {
            EventPayload::LlmCall(call) => call.task_id.clone().filter(|t| !t.trim().is_empty()),
            EventPayload::ToolCall(call) => {
                Some(call.unit_of_work.clone()).filter(|t| !t.trim().is_empty())
            }
            EventPayload::LlmSkip(fact) => fact.task_id.clone().filter(|t| !t.trim().is_empty()),
            EventPayload::DocSync(fact) => fact.task_id.clone().filter(|t| !t.trim().is_empty()),
            _ => None,
        }
    }

    /// 这一段属于哪一段会话；`None` 是这条入口没有会话。
    pub fn session(&self) -> Option<String> {
        match self {
            EventPayload::MessageSent(fact) => fact.session.clone(),
            EventPayload::IntentRecorded(row) => row.session.clone(),
            EventPayload::ToolCall(call) => call.session.clone(),
            EventPayload::LlmCall(call) => call.session.clone(),
            _ => None,
        }
    }

    /// 这条事实发生在哪一刻（载荷自己带的时刻）；`None` 由写入口取钟。
    pub fn at(&self) -> Option<DateTime<Utc>> {
        match self {
            EventPayload::IntentRecorded(row) => Some(row.at),
            _ => None,
        }
    }

    /// 这一条的信封。`event_id` 由写入口发，载荷只负责「这条事实说什么」。
    ///
    /// 因果与批号也在这里：载荷知道它挂在哪条事件上、属于哪一批，写口不再收第二组
    /// 参数——一条事件的每一列只从一个地方来。
    pub fn envelope(&self, event_id: &str, writer: &str, at: DateTime<Utc>) -> EnvelopeFields {
        let parts = self.fields();
        EnvelopeFields {
            event_id: event_id.to_string(),
            at,
            kind: self.kind().to_string(),
            step: parts.step,
            payload_version: 1,
            agent_id: parts.agent_id,
            task_id: parts.task_id,
            causation_id: self.causation(),
            idempotency_key: if parts.idempotency_key.is_empty() {
                event_id.to_string()
            } else {
                parts.idempotency_key
            },
            session: self.session(),
            workspace: parts.workspace,
            writer: writer.to_string(),
            attributes: parts.attributes,
        }
    }

    fn fields(&self) -> Parts {
        match self {
            EventPayload::EmployeeRetired(fact) => Parts {
                step: "retired".into(),
                agent_id: fact.agent_id.clone(),
                task_id: None,
                idempotency_key: format!(
                    "{}:retired:{}",
                    fact.agent_id,
                    fact.at.timestamp_millis()
                ),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("EmployeeRetiredFact is serializable")
                    .to_string(),
            },
            EventPayload::MessageSent(fact) => Parts {
                step: "sent".into(),
                // 信封的 agent_id 不许空：空串在这里读作「没留名」，不是编一个人。
                agent_id: if fact.from.is_empty() {
                    "unknown".into()
                } else {
                    fact.from.clone()
                },
                task_id: None,
                idempotency_key: crate::contract::message_events::message_idempotency(
                    &fact.from,
                    &fact.to,
                    &fact.kind,
                    // 正文外置时 text 为空：拿存放处的引用算幂等，否则两条不同的
                    // 外置消息会撞在同一个空串上。
                    if fact.text.is_empty() {
                        fact.artifact.as_deref().unwrap_or("")
                    } else {
                        &fact.text
                    },
                    fact.session.as_deref(),
                    fact.causation.as_deref(),
                    fact.at,
                ),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("MessageFact is serializable")
                    .to_string(),
            },
            EventPayload::IntentRecorded(row) => Parts {
                step: "received".into(),
                agent_id: row.said_by.clone(),
                task_id: None,
                // 调用方给的幂等键；没有就回退到事件 id，等于不去重。
                idempotency_key: row.idempotency_key.clone().unwrap_or_default(),
                workspace: None,
                attributes: row.attributes().to_string(),
            },
            EventPayload::IntentTriaged(fact) => Parts {
                step: "triaged".into(),
                agent_id: fact.actor.clone(),
                task_id: if fact.task_id.is_empty() {
                    None
                } else {
                    Some(fact.task_id.clone())
                },
                idempotency_key: format!(
                    "{}:triaged:{}:{}",
                    fact.task_id,
                    fact.decision,
                    fact.causation.clone().unwrap_or_default()
                ),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("IntentTriagedFact is serializable")
                    .to_string(),
            },
            EventPayload::TaskDefined(fact) => Parts {
                step: "defined".into(),
                agent_id: fact
                    .task
                    .submitted_by
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "storage".into()),
                task_id: Some(fact.task.id.clone()),
                idempotency_key: format!("{}:defined:{}", fact.task.id, fact.rev),
                workspace: Some(fact.workspace_id.clone()).filter(|w| !w.trim().is_empty()),
                attributes: serde_json::to_value(fact)
                    .expect("TaskDefinedFact is serializable")
                    .to_string(),
            },
            EventPayload::TaskTransition(fact) => Parts {
                step: fact.to.clone(),
                agent_id: fact.actor.clone(),
                task_id: Some(fact.task_id.clone()),
                idempotency_key: format!("{}:{}", fact.task_id, fact.seq),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("TaskTransitionFact is serializable")
                    .to_string(),
            },
            EventPayload::TaskAttempted(fact) => Parts {
                step: fact.phase.clone(),
                agent_id: fact
                    .agent_id
                    .clone()
                    .or_else(|| fact.owner.clone())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "storage".into()),
                task_id: Some(fact.task_id.clone()),
                idempotency_key: format!(
                    "{}:attempt:{}:{}",
                    fact.task_id, fact.attempt_no, fact.phase
                ),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("TaskAttemptedFact is serializable")
                    .to_string(),
            },
            EventPayload::TaskCompletionReviewed(fact) => Parts {
                step: "reviewed".into(),
                agent_id: fact.actor.clone(),
                task_id: Some(fact.task_id.clone()),
                idempotency_key: fact.idempotency_key(),
                workspace: Some(fact.workspace_id.clone()).filter(|w| !w.trim().is_empty()),
                attributes: serde_json::to_value(fact)
                    .expect("CompletionReviewedFact is serializable")
                    .to_string(),
            },
            EventPayload::TaskLeased(fact) => Parts {
                step: "leased".into(),
                agent_id: fact.actor.clone(),
                task_id: Some(fact.task_id.clone()),
                idempotency_key: format!(
                    "{}:leased:{}:{}",
                    fact.task_id,
                    fact.owner,
                    fact.expires_at.timestamp_millis()
                ),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("TaskLeasedFact is serializable")
                    .to_string(),
            },
            EventPayload::EmployeeRegistered(fact) => Parts {
                step: "registered".into(),
                agent_id: fact.agent_id.clone(),
                task_id: None,
                // 重投同一个注册是同一件事：身份＋岗位＋所在。
                idempotency_key: format!(
                    "{}:registered:{}:{}",
                    fact.agent_id, fact.workspace_id, fact.hostname
                ),
                workspace: Some(fact.workspace_id.clone()).filter(|w| !w.trim().is_empty()),
                attributes: serde_json::to_value(fact)
                    .expect("EmployeeRegisteredFact is serializable")
                    .to_string(),
            },
            EventPayload::EmployeeRenamed(fact) => Parts {
                step: crate::contract::employee_events::RENAMED.into(),
                agent_id: fact.agent_id.clone(),
                task_id: None,
                // 同一个人把同一个旧名换成同一个新名，同一毫秒重投是同一件事；
                // 换个时刻再改一次名字是另一条事实。
                idempotency_key: crate::contract::employee_events::renamed_idempotency(
                    &fact.agent_id,
                    &fact.previous_name,
                    &fact.next_name,
                    fact.at,
                ),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("EmployeeRenamedFact is serializable")
                    .to_string(),
            },
            EventPayload::RoundOpened(round) => Parts {
                step: "open".into(),
                agent_id: round.actor.clone(),
                task_id: None,
                idempotency_key: round.idempotency_key(),
                workspace: None,
                attributes: round.attributes().to_string(),
            },
            EventPayload::RoundClosed(fact) => Parts {
                step: "close".into(),
                agent_id: fact.actor.clone(),
                task_id: None,
                idempotency_key: format!("{}:closed", fact.round),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("RoundClosedFact is serializable")
                    .to_string(),
            },
            EventPayload::ChangeCandidate(fact) => Parts {
                step: "generated".into(),
                agent_id: fact.actor.clone(),
                task_id: fact.unit_of_work.clone().filter(|t| !t.trim().is_empty()),
                idempotency_key: format!("change_candidate:{}", fact.artifact_id),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("ChangeCandidateFact is serializable")
                    .to_string(),
            },
            EventPayload::ChangeMeasured(fact) => Parts {
                step: "verified".into(),
                agent_id: fact.actor.clone(),
                task_id: None,
                idempotency_key: format!("change_measured:{}:{}", fact.artifact_id, fact.status),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("ChangeMeasuredFact is serializable")
                    .to_string(),
            },
            EventPayload::ChangeDecided(fact) => Parts {
                step: "decided".into(),
                agent_id: fact.actor.clone(),
                task_id: None,
                idempotency_key: format!("change_decided:{}:{}", fact.artifact_id, fact.decision),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("ChangeDecidedFact is serializable")
                    .to_string(),
            },
            EventPayload::LlmCall(call) => Parts {
                step: "call".into(),
                agent_id: call.actor.clone(),
                task_id: call.task_id.clone().filter(|t| !t.trim().is_empty()),
                idempotency_key: call.idempotency_key(),
                workspace: None,
                attributes: call.attributes().to_string(),
            },
            EventPayload::ToolCall(call) => Parts {
                step: "call".into(),
                agent_id: call.actor.clone(),
                task_id: Some(call.unit_of_work.clone()).filter(|t| !t.trim().is_empty()),
                idempotency_key: call.idempotency_key(),
                workspace: None,
                attributes: call.attributes().to_string(),
            },
            EventPayload::PgeStage(fact) => Parts {
                step: "adopted".into(),
                agent_id: "pge".into(),
                task_id: None,
                idempotency_key: fact.idempotency_key(),
                workspace: None,
                attributes: fact.attributes().to_string(),
            },
            EventPayload::PrincipleJudged(fact) => Parts {
                step: "measured".into(),
                agent_id: "principle-ledger".into(),
                task_id: None,
                idempotency_key: format!(
                    "{}:judged:{}:{}",
                    fact.slug,
                    fact.state.as_deref().unwrap_or("human-only"),
                    fact.measured_rev.as_deref().unwrap_or("-")
                ),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("PrincipleJudgedFact is serializable")
                    .to_string(),
            },
            EventPayload::KeyIssued(fact) => Parts {
                step: "issued".into(),
                agent_id: fact.actor.clone(),
                task_id: None,
                idempotency_key: format!("{}:issued:{}", fact.key_id, fact.fingerprint),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("KeyIssuedFact is serializable")
                    .to_string(),
            },
            EventPayload::KeyRotated(fact) => Parts {
                step: "rotated".into(),
                agent_id: fact.actor.clone(),
                task_id: None,
                idempotency_key: format!("{}:rotated:{}", fact.key_id, fact.fingerprint),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("KeyRotatedFact is serializable")
                    .to_string(),
            },
            EventPayload::KeyRevoked(fact) => Parts {
                step: "revoked".into(),
                agent_id: fact.actor.clone(),
                task_id: None,
                idempotency_key: format!("{}:revoked", fact.key_id),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("KeyRevokedFact is serializable")
                    .to_string(),
            },
            EventPayload::LlmSkip(fact) => {
                let task_id = fact.task_id.clone().filter(|t| !t.trim().is_empty());
                Parts {
                    step: "skipped".into(),
                    agent_id: fact.stage.clone(),
                    task_id,
                    idempotency_key: format!(
                        "{}:{}:skip:{}:{}",
                        fact.stage,
                        fact.task_id
                            .as_deref()
                            .filter(|t| !t.trim().is_empty())
                            .unwrap_or("-"),
                        fact.at_millis,
                        fact.reason
                    ),
                    workspace: None,
                    attributes: serde_json::to_value(fact)
                        .expect("LlmSkipFact is serializable")
                        .to_string(),
                }
            }
            EventPayload::SpendVerdict(fact) => Parts {
                step: "judged".into(),
                agent_id: fact.actor.clone(),
                task_id: None,
                idempotency_key: format!(
                    "{}:{}:{}:{}:{}",
                    fact.window_start, fact.window_end, fact.actor, fact.verdict, fact.skip_reason
                ),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("SpendVerdictFact is serializable")
                    .to_string(),
            },
            EventPayload::ChangeJudged(fact) => Parts {
                step: "judged".into(),
                agent_id: "change-ledger".into(),
                task_id: None,
                idempotency_key: {
                    use sha2::{Digest, Sha256};
                    let digest = Sha256::digest(
                        serde_json::to_value(fact)
                            .expect("ChangeJudgedFact is serializable")
                            .to_string()
                            .as_bytes(),
                    );
                    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
                    format!(
                        "{}|{}|{}:judged:{}",
                        fact.kind,
                        fact.change_scope,
                        fact.literal,
                        &hex[..26]
                    )
                },
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("ChangeJudgedFact is serializable")
                    .to_string(),
            },
            EventPayload::StoragePressureRaised(fact) => Parts {
                step: "raised".into(),
                agent_id: "cogneva".into(),
                task_id: None,
                idempotency_key: format!("storage_pressure:{}", fact.at_millis),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("StoragePressureRaisedFact is serializable")
                    .to_string(),
            },
            EventPayload::StoragePressureDecided(fact) => Parts {
                step: "decided".into(),
                agent_id: fact.actor.clone(),
                task_id: None,
                idempotency_key: format!("storage_pressure:decided:{}", fact.at_millis),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("StoragePressureDecidedFact is serializable")
                    .to_string(),
            },
            EventPayload::BuildPlanned(fact) => Parts {
                step: "planned".into(),
                agent_id: "cargo-hook".into(),
                task_id: None,
                idempotency_key: format!(
                    "build_planned:{}:{}:{}",
                    fact.source,
                    fact.rerun.join(","),
                    fact.changed
                ),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("BuildPlannedFact is serializable")
                    .to_string(),
            },
            EventPayload::ChangeDelivered(fact) => Parts {
                step: "delivered".into(),
                agent_id: "change-ledger".into(),
                task_id: None,
                idempotency_key: format!(
                    "{}|{}|{}:delivered:{}",
                    fact.kind, fact.change_scope, fact.literal, fact.rev
                ),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("ChangeDeliveredFact is serializable")
                    .to_string(),
            },
            EventPayload::ChangeLanded(fact) => Parts {
                step: "landed".into(),
                agent_id: "cog-github".into(),
                task_id: None,
                idempotency_key: format!(
                    "change_landed:{}:{}:{}:{}",
                    fact.change_id, fact.state, fact.landed_rev, fact.closed
                ),
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("ChangeLandedFact is serializable")
                    .to_string(),
            },
            EventPayload::TerminalRevised(fact) => Parts {
                step: "terminal_revised".into(),
                agent_id: fact.actor.clone(),
                task_id: Some(fact.item_id.clone()).filter(|t| !t.trim().is_empty()),
                // 同一份新终态＋同一条理由重放写同一条；换了一段话就是另一条。
                idempotency_key: {
                    use sha2::{Digest, Sha256};
                    let mut hasher = Sha256::new();
                    hasher.update(fact.terminal.as_bytes());
                    hasher.update([0u8]);
                    hasher.update(fact.reason.as_bytes());
                    format!("terminal_revised:{}:{:x}", fact.item_id, hasher.finalize())
                },
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("TerminalRevisedFact is serializable")
                    .to_string(),
            },
            EventPayload::DocSync(fact) => {
                let task_id = fact.task_id.clone().filter(|t| !t.trim().is_empty());
                let agent_id = fact
                    .agent_id
                    .clone()
                    .filter(|a| !a.trim().is_empty())
                    .unwrap_or_else(|| "doc-sync".into());
                let content_id = fact
                    .source_rev
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or(fact.proposed_sha256.as_deref())
                    .unwrap_or("-");
                let base_id = fact.base_rev.as_deref().unwrap_or("-");
                Parts {
                    step: fact.action.clone(),
                    agent_id,
                    task_id,
                    idempotency_key: format!(
                        "doc_sync:{}:{}:{}:{}",
                        fact.doc_path, fact.action, content_id, base_id
                    ),
                    workspace: None,
                    attributes: serde_json::to_value(fact)
                        .expect("DocSyncFact is serializable")
                        .to_string(),
                }
            }
            EventPayload::Redacted(fact) => Parts {
                step: "redact".into(),
                agent_id: fact.actor.clone(),
                task_id: None,
                idempotency_key: {
                    let body_id = fact
                        .oid
                        .map(|oid| format!("body:{oid}"))
                        .or_else(|| fact.artifact.clone())
                        .unwrap_or_else(|| format!("body:sha256:{}", fact.sha256));
                    format!("redact:{body_id}:{}", fact.sha256)
                },
                workspace: None,
                attributes: serde_json::to_value(fact)
                    .expect("RedactedFact is serializable")
                    .to_string(),
            },
        }
    }
}

/// 一条要写下的事实：载荷、身份、哪一刻。
#[derive(Debug, Clone)]
pub struct FactEvent {
    pub payload: EventPayload,
    /// 写入口发的事件 id；没有就由写入口现发一个。
    pub event_id: Option<String>,
    /// 这一条发生/入库的时刻；`None` 取写入口的钟。
    pub at: Option<DateTime<Utc>>,
}

impl FactEvent {
    pub fn new(payload: EventPayload) -> Self {
        Self {
            payload,
            event_id: None,
            at: None,
        }
    }
}

/// 落地事实的读口：每条变更最后一条 `change_landed` 的属性 JSON（按 seq 升序）。
///
/// 写口只追加（[`EventStore`]），读口是另一件事：落地通道要的是「每条变更此刻
/// 最后一条记录」。把它做成 trait，是为了让 cog-github 不必依赖存储层——由存储
/// 插件发布、装配处接给落地账。
#[async_trait::async_trait]
pub trait LandingFactReader: Send + Sync {
    async fn latest_landing_attributes(&self) -> crate::SFResult<Vec<String>>;
}

/// 从事件流本身读出的一行事实（不经过任务图投影）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventStreamFactRow {
    pub event_id: String,
    pub kind: String,
    pub at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

/// 事件流最近一段窗口的事实摘要：节点代理用它确认自己读到的是
/// `cogneva_event` 正本，而不是任务图投影。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventStreamFacts {
    pub generated_at: DateTime<Utc>,
    pub window_seconds: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_event_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_task_event_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub recent_by_kind: BTreeMap<String, u64>,
    #[serde(default)]
    pub recent_task_by_kind: BTreeMap<String, u64>,
    #[serde(default)]
    pub latest: Vec<EventStreamFactRow>,
    #[serde(default)]
    pub latest_task_events: Vec<EventStreamFactRow>,
}

/// 唯一的写口：一条流、一个方法。
#[async_trait::async_trait]
pub trait EventStore: Send + Sync {
    fn writer(&self) -> &str;
    fn next_event_id(&self) -> String;
    async fn append(&self, event: FactEvent) -> crate::SFResult<()>;

    /// The event id of the `intent_triaged` fact already recorded for this
    /// arrival, when the store enforces one triage per arrival. Stores that
    /// cannot answer return `None`; the append slot remains the enforcement
    /// point for those.
    async fn intent_triage_event_id(
        &self,
        _arrival_event_id: &str,
    ) -> crate::SFResult<Option<String>> {
        Ok(None)
    }

    /// The event already holding an idempotency identity, when the store can
    /// answer. A store that does not track identities returns `None` and the
    /// caller appends normally.
    async fn event_id_for_idempotency(&self, _key: &str) -> crate::SFResult<Option<String>> {
        Ok(None)
    }

    /// Whether the task is still running in the canonical event stream.
    ///
    /// The agent turn loop can run inside an inbox consumer that is not the
    /// task future, so cancelling that future alone does not reach it. Every
    /// model call asks this before spending tokens: a cancellation committed
    /// by any process stops the loop at the next boundary. Stores that cannot
    /// answer return true rather than inventing a cancellation.
    async fn task_is_running(&self, _task_id: &str) -> crate::SFResult<bool> {
        Ok(true)
    }

    /// 按调用身份取回一条 `llm_call` 事实，正文已从正文载体回填。
    async fn llm_call_by_id(&self, _call_id: &str) -> crate::SFResult<Option<crate::LlmCall>> {
        Ok(None)
    }

    /// 某个 actor 在某件任务上最近一条 `llm_call`（正文已回填）。
    async fn latest_llm_call(
        &self,
        _actor: &str,
        _task_id: Option<&str>,
    ) -> crate::SFResult<Option<crate::LlmCall>> {
        Ok(None)
    }

    /// 按阶段标记取该阶段最近一次 `llm_call`（阶段位置写在调用自身的 `stage` 上，
    /// 不再另存一张阶段索引表）。
    async fn llm_call_for_stage(&self, _stage: &str) -> crate::SFResult<Option<crate::LlmCall>> {
        Ok(None)
    }

    /// 按阶段标记取最近一条 `pge_stage` 采纳事实（仅多调用或 harvest 时才有）。
    async fn pge_stage_fact(&self, _stage: &str) -> crate::SFResult<Option<crate::PgeStageFact>> {
        Ok(None)
    }

    /// 最新一条带该阶段标记的 `llm_call` 的身份（只取 id，不读正文）。
    ///
    /// 写侧用它判断采纳的调用是否就是标记指向的最新一条；是则无需再写
    /// `pge_stage` 事实，普通单调用阶段不产生额外事件。
    async fn llm_call_id_for_stage(&self, _stage: &str) -> crate::SFResult<Option<String>> {
        Ok(None)
    }

    /// 最近 `window_seconds` 内的事件流事实摘要。默认不回答：只有持有
    /// `cogneva_event` 的存储实现能读它，别的写口不能凭空编一份。
    async fn recent_facts(
        &self,
        _window_seconds: i64,
        _limit: usize,
    ) -> crate::SFResult<EventStreamFacts> {
        Err(crate::SFError::NotImplemented(
            "this EventStore does not read the event stream".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每种载荷写出去的 `attributes` 字节被钉住：改了字段、改了拼法、改了键的
    /// 存在性（`null` 变成缺席）都会红。要改就必须有意改这份金标准。
    #[test]
    fn every_payloads_attributes_are_frozen() {
        use sha2::{Digest, Sha256};
        let mut actual: Vec<(String, String, String)> = samples()
            .into_iter()
            .map(|payload| {
                let fields = payload.envelope("e-1", "probe", Utc::now());
                let digest = Sha256::digest(fields.attributes.as_bytes());
                let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
                (fields.kind, fields.step, hex)
            })
            .collect();
        actual.sort();
        let expected: Vec<(String, String, String)> = FROZEN_ATTRIBUTES
            .iter()
            .map(|(kind, step, hash)| (kind.to_string(), step.to_string(), hash.to_string()))
            .collect();
        assert_eq!(
            actual, expected,
            "载荷的 attributes 变了；不是有意的就改回去，是有意的就更新 FROZEN_ATTRIBUTES"
        );
    }

    /// N107 的字段门：载荷不重复信封的列。同名的只允许显式登记的那几处——
    /// `task_defined.agent_id` 是被指定执行的人（与信封的提交人是两个角色），
    /// `message_sent.kind` 与 `change_*.kind` 是消息／变更自己的种类（与事实 kind 同词不同事）。
    #[test]
    fn a_payload_does_not_repeat_an_envelope_column() {
        const ENVELOPE: [&str; 13] = [
            "event_id",
            "at",
            "kind",
            "step",
            "payload_version",
            "agent_id",
            "task_id",
            "causation_id",
            "idempotency_key",
            "session",
            "workspace",
            "writer",
            "attributes",
        ];
        const SAME_WORD_DIFFERENT_THING: [(&str, &str); 6] = [
            ("task.defined", "agent_id"),
            ("task.attempted", "agent_id"),
            ("message_sent", "kind"),
            ("change_candidate", "kind"),
            ("change_judged", "kind"),
            ("change_delivered", "kind"),
        ];
        for payload in samples() {
            let fields = payload.envelope("e-1", "probe", Utc::now());
            let value: serde_json::Value =
                serde_json::from_str(&fields.attributes).expect("attributes is JSON");
            let Some(object) = value.as_object() else {
                continue;
            };
            for key in object.keys() {
                if !ENVELOPE.contains(&key.as_str()) {
                    continue;
                }
                let registered = SAME_WORD_DIFFERENT_THING
                    .iter()
                    .any(|(kind, cell)| *kind == fields.kind && *cell == key.as_str());
                assert!(
                    registered,
                    "{} 的载荷里出现了信封列 `{key}`：内容与信封同名列会让读的人不知道\n                     该信哪一格。把它移到信封，或在 SAME_WORD_DIFFERENT_THING 里写清为什么同形不同事",
                    fields.kind
                );
            }
        }
    }

    /// 写入时刻是信封的一列：`envelope` 收到什么时刻，信封就带什么时刻；
    /// 载荷里记的观测时刻留在载荷里，不顶替写入时刻。
    ///
    /// 没有这次改动（`at` 另传一个参数），这条测试根本不编译；编译过了也说明
    /// 「一条事实 = 信封 + 载荷」里没有第二个时刻入口。
    #[test]
    fn the_write_time_rides_in_the_envelope_and_the_observation_time_stays_in_the_payload() {
        let observed = DateTime::from_timestamp(100, 0).unwrap();
        let written = DateTime::from_timestamp(200, 0).unwrap();
        let payload =
            EventPayload::EmployeeRetired(crate::contract::event_employee::EmployeeRetiredFact {
                agent_id: "employee:7".into(),
                at: observed,
            });
        let fields = payload.envelope("e-1", "probe", written);
        assert_eq!(fields.at, written, "信封的 at 就是写入时刻");
        assert_eq!(
            fields.attributes, "{}",
            "观测时刻不再在载荷里复印一份：信封的 at 就是它"
        );
    }

    /// 原则声明不是事实：它的正本是签名密封包，流上没有这一 kind。
    ///
    /// 没有这次改动（把 `principle_declared` 留在闭集里），这条测试不编译；
    /// 把它加回去，它当场红。
    #[test]
    fn a_principle_declaration_is_not_a_fact_kind() {
        assert!(!crate::KINDS.contains(&"principle_declared"));
        assert!(
            crate::contract::event_payload::PAYLOAD_CATALOG
                .iter()
                .all(|field| field.kind != "principle_declared"),
            "载荷目录里还有 principle_declared：读文档不是发生"
        );
    }

    // 每种载荷的信封都过得了检查：kind 在闭集里、必填格不空。同时是双向覆盖的
    // 样本身份表：这里少一种载荷、或 `KINDS` 里多一个没有载荷的词，两边的集合
    // 对不上就红。
    /// 每种 `(kind, step)` 写出去的 attributes 的 sha256（改前金标准）。
    const FROZEN_ATTRIBUTES: &[(&str, &str, &str)] = &[
        (
            "build_planned",
            "planned",
            "f3876b05c909b365f474c0e5f83251f5bf0d48e8cd64ead46cb8519bb8201697",
        ),
        (
            "change_candidate",
            "generated",
            "02f818547edac219363eae736e06907b8a93fc00a3abb2266b0fc22a247378cc",
        ),
        (
            "change_decided",
            "decided",
            "5b6fa5ee8bf5cd0ac4a8ab7b5ea089fd1d10ffe79b9119dc8705b25a6c6addfa",
        ),
        (
            "change_delivered",
            "delivered",
            "3b9420c5fedf0f927b5dca82e04f7a69b3d85c4aafb84c93a5884841509cb9a8",
        ),
        (
            "change_judged",
            "judged",
            "f3e47c0f238130dbe06732a59d1764f9531a62bdfc5cb150cd7a1c4e21a86ad3",
        ),
        (
            "change_landed",
            "landed",
            "95a7334d2e7f1708498034b5c949aa215dab4a2f173550fc01219dc7ed75756b",
        ),
        (
            "change_measured",
            "verified",
            "8ae880b176b2b99653735cedb73304ebbdd41d798882d2e1d3013d8d577a1050",
        ),
        (
            "doc_sync",
            "conflict",
            "6d8ef86982c8aaf4554216a504668956dc2474a7d493c3596e163a41ee6a22ee",
        ),
        (
            "doc_sync",
            "projected",
            "0806dfc82b0519b3d64838dd9f1000a90be095f752d46dfa7da2dd6d72043a9a",
        ),
        (
            "doc_sync",
            "writeback_committed",
            "b7f8569ac51c76cf5d671e53b0ac95ff3def97d0b07afd3251e469971f6ab52d",
        ),
        (
            "doc_sync",
            "writeback_proposed",
            "b6f80c82e45abebdba060d2ce2da787ae69429068dc3e4005b8b395ae28c0961",
        ),
        (
            "employee",
            "registered",
            "004b0d33c2276f510b1594e13a365e076a9dc0b38eb904970aee103062001eb1",
        ),
        (
            "employee",
            "renamed",
            "e48f539acd555c7efecf92354ce563bc312e0b63a18c83bb6724acd3d1dff14d",
        ),
        (
            "employee_retired",
            "retired",
            "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a",
        ),
        (
            "intent_received",
            "received",
            "ec0b97cbfd1a54f302a3271948c60ac243ba0e456c3b9bf5fa6233fbac36f91e",
        ),
        (
            "intent_triaged",
            "triaged",
            "e08b0b3f04514ff4c53107eaae60d84c9cbd33539d9832d4ead87c12d279bba3",
        ),
        (
            "key",
            "issued",
            "c9cc8a31c0dae1741c478f7ce2847113848ff97d1ed74b0f3f67b38917f1f02f",
        ),
        (
            "key",
            "revoked",
            "6784a8fb4dfd641d316611f3aba3bb2edf385c79405c018042115acf34f8d818",
        ),
        (
            "key",
            "rotated",
            "28155805620ae97e2dd61b62f0fb374c5d527a49cea552dfbe01bd86fce0c1aa",
        ),
        (
            "llm_call",
            "call",
            "e1f8c09eaa2b3d3a5c7c572c01625f28574f2b8aab46b9410918186835fb1284",
        ),
        (
            "llm_skip",
            "skipped",
            "456d6ab971044882067240eeeb6072107370e7bd98b9b2b8ecbb162398607787",
        ),
        (
            "message_sent",
            "sent",
            "ceebad3d1ef62502a47812cdd5846407f9da192f9d88ccbf32339c3e746735f2",
        ),
        (
            "pge_stage",
            "adopted",
            "7077477b940e1fe0d66adf41cc1416c92feb16634b8f4c16e5a9edd9398ebbcd",
        ),
        (
            "principle_judged",
            "measured",
            "22c448b1c3c19c871df344f1c6f7271dc6a67854f942e1638f69f30be2b1fe10",
        ),
        (
            "redacted",
            "redact",
            "76469e5028e00eeab4c0576eabad7be44b943e7a1b072aaa6b6450de1e7619f2",
        ),
        (
            "round_closed",
            "close",
            "0c2ff1452ba514921ed76d0112dd60526954fbb2da2bc81acc283129c2140dfc",
        ),
        (
            "round_opened",
            "open",
            "a935a18c70f93d3d778e09407b2e434073dba2f1986eeab616f9d3a9d1b1a1b1",
        ),
        (
            "spend_verdict",
            "judged",
            "43f083eceb2cfb3dda0229d115813acc239e498cd30e0825468132a3ea5f0196",
        ),
        (
            "storage_pressure",
            "decided",
            "baba9c3c6f7998e8f9ef2bd815e82be6f88ff24f65208e3859a70b44ff94695e",
        ),
        (
            "storage_pressure",
            "raised",
            "fbaef03a6e48bf000af977bcabdef4a4517b5573c2528c61fbfd81f48cb5e4ca",
        ),
        (
            "task.attempted",
            "started",
            "f27d83385a9ce6c28073be370fc2aee136a2082a1a2dd9b224b4bb7633142514",
        ),
        (
            "task.completion_reviewed",
            "reviewed",
            "366e940e0fb3157992461b62e32a0cafd9c36ea1b08844c822b6b6d2dca46d11",
        ),
        (
            "task.defined",
            "defined",
            "a46d8f7bfeeaa81d8fe6a75881a1f8eaf21ac632e9e9c5645f6dea59a03c8b3b",
        ),
        (
            "task.leased",
            "leased",
            "5582d430803a2aa7610c89826cda4ab4dfc512adbc06af4d4f71964326454cf4",
        ),
        (
            "task.terminal_revised",
            "terminal_revised",
            "2c5b13edccc7a230740c6c4fa55afadac89d43d8bae69dc81715a139551bbf8c",
        ),
        (
            "task.transitioned",
            "running",
            "b7f156cd8bc840570be6c5a743d3cb4f4e4cf357ed1bd909146577552bc92428",
        ),
        (
            "tool_call",
            "call",
            "fbf6411620dcf796cabe276e2b315250be5398d3118fa189b4a94565ac105577",
        ),
    ];

    pub(crate) fn samples() -> Vec<EventPayload> {
        let at = DateTime::from_timestamp(100, 0).unwrap();
        vec![
            EventPayload::EmployeeRetired(crate::contract::event_employee::EmployeeRetiredFact {
                agent_id: "employee:7".into(),
                at,
            }),
            EventPayload::MessageSent(crate::contract::event_message::MessageFact {
                artifact: None,
                from: "employee:7".into(),
                to: "alice".into(),
                kind: "answer".into(),
                text: "改好了".into(),
                session: Some("s-1".into()),
                causation: Some("e-1".into()),
                at,
            }),
            EventPayload::IntentRecorded(IntentRow::new(
                "chat",
                "alice",
                "employee:7",
                "改掉",
                None,
            )),
            EventPayload::IntentTriaged(crate::contract::intent_events::IntentTriagedFact {
                decision: "talk".into(),
                reason: "只是问一句".into(),
                task_id: String::new(),
                causation: Some("id-1".into()),
                actor: "conversation:no-work".into(),
            }),
            EventPayload::TaskDefined(crate::types::task::TaskDefinedFact {
                task: Box::new({
                    let mut task =
                        crate::Task::new("t-1", crate::TaskType::DagNode, serde_json::json!({}));
                    task.created_at = at;
                    task.updated_at = at;
                    task
                }),
                rev: 1,
                workspace_id: "ws-1".into(),
            }),
            EventPayload::TaskTransition(crate::types::task::TaskTransitionFact {
                task_id: "t-1".into(),
                from: Some("pending".into()),
                to: "running".into(),
                actor: "worker".into(),
                cause: "leased".into(),
                seq: 1,
                detail: None,
                not_before: None,
                failure_payer: None,
            }),
            EventPayload::TaskAttempted(crate::types::task::TaskAttemptedFact {
                phase: "started".into(),
                attempt_no: 1,
                started_at: Some(at),
                ended_at: None,
                owner: Some("employee:7".into()),
                agent_id: None,
                outcome: None,
                error_code: None,
                error_text: None,
                result: None,
                role: Some("generator".into()),
                person: Some("employee:7".into()),
                task_id: "t-1".into(),
            }),
            EventPayload::TaskCompletionReviewed(crate::types::task::CompletionReviewedFact {
                ok: false,
                reason: "the tree does not show the terminal yet".into(),
                terminal_sha256: "terminal-hash".into(),
                change_fingerprint: Some("change-fp".into()),
                items: vec![crate::types::task::CompletionReviewItem {
                    id: "i1".into(),
                    ok: false,
                    reason: "the tree does not show the terminal yet".into(),
                }],
                verdict: serde_json::json!({
                    "ok": false,
                    "reason": "the tree does not show the terminal yet",
                    "terminal_sha256": "terminal-hash",
                    "change_fingerprint": "change-fp",
                    "items": [{"id": "i1", "ok": false, "reason": "the tree does not show the terminal yet"}]
                }),
                task_id: "t-1".into(),
                workspace_id: "ws-1".into(),
                actor: "evaluator".into(),
            }),
            EventPayload::TaskLeased(crate::types::task::TaskLeasedFact {
                task_id: "t-1".into(),
                owner: "employee:7".into(),
                expires_at: at,
                actor: "store".into(),
            }),
            EventPayload::EmployeeRegistered(
                crate::contract::event_employee::EmployeeRegisteredFact {
                    agent_id: "employee:7".into(),
                    role: "generator".into(),
                    workspace_id: "ws-1".into(),
                    hostname: "pod-a".into(),
                    number: Some(7),
                },
            ),
            EventPayload::EmployeeRenamed(crate::contract::employee_events::EmployeeRenamedFact {
                at,
                agent_id: "employee:7".into(),
                previous_name: "pod-a".into(),
                next_name: "pod-b".into(),
            }),
            EventPayload::RoundOpened(RoundOpened {
                round: "r-1".into(),
                ledger_rev: "rev-1".into(),
                code_rev: "rev-1".into(),
                batch: vec!["L1".into()],
                actor: "owner".into(),
                at,
            }),
            EventPayload::RoundClosed(crate::contract::event_employee::RoundClosedFact {
                round: "r-1".into(),
                actor: "owner".into(),
                status: "closed".into(),
                elapsed_ms: Some(1_000),
            }),
            EventPayload::ChangeCandidate(
                crate::contract::event_change::ChangeCandidateFact::from_candidate(
                    &ChangeCandidate {
                        artifact_id: "c-1".into(),
                        kind: "code_change".into(),
                        description: "改一门".into(),
                        content: "diff".into(),
                        created_at: at,
                        recorded_status: "awaiting_review".into(),
                        eval_summary: None,
                        tiering: None,
                        unit_of_work: None,
                        status: "candidate".into(),
                        decision_reason: None,
                        event_id: "e-c1".into(),
                    },
                    "reflection",
                    "reflection",
                ),
            ),
            EventPayload::ChangeMeasured(crate::contract::event_change::ChangeMeasuredFact {
                artifact_id: "c-1".into(),
                status: "compiled".into(),
                note: String::new(),
                actor: "reflection".into(),
                scope: "reflection".into(),
            }),
            EventPayload::ChangeDecided(crate::contract::event_change::ChangeDecidedFact {
                artifact_id: "c-1".into(),
                decision: "accepted".into(),
                reason: "landed".into(),
                change_scope: "reflection".into(),
                actor: "reflection".into(),
            }),
            EventPayload::LlmCall(LlmCall {
                call_id: "call-1".into(),
                upstream: "pool-a".into(),
                api_style: "anthropic".into(),
                model: "claude-sonnet-5-5".into(),
                result: "ok".into(),
                input_tokens: 10,
                output_tokens: 20,
                cached_tokens: 0,
                cache_created_tokens: None,
                origin: "interactive".into(),
                owner: Some("alice".into()),
                latency_ms: Some(120),
                task_id: None,
                actor: "alice".into(),
                cost_micros: None,
                price_book: None,
                batch_id: Some("b-1".into()),
                session: None,
                pace: None,
                tokens_reasoning: None,
                refusal_kind: None,
                retry_after_secs: None,
                usage_outcome: None,
                estimated_input: None,
                refused_scope: None,
                finish_reason: None,
                ttft_ms: None,
                prompt_manifest: None,
                prompt_dropped: None,
                request_sha256: None,
                request_bytes: None,
                response_sha256: None,
                response_bytes: None,
                response_seen_bytes: None,
                request_body_oid: None,
                response_body_oid: None,
                stage: None,
                request_body: None,
                response_body: None,
                at,
            }),
            EventPayload::ToolCall(ToolCallEvent {
                call_id: "tool-1".into(),
                unit_of_work: "t-1".into(),
                tool: "read_file".into(),
                tool_description: None,
                schema_sha256: None,
                arguments_sha256: "abc".into(),
                arguments_bytes: 3,
                result_sha256: Some("def".into()),
                result_bytes: 3,
                outcome: "ok".into(),
                latency_ms: Some(3),
                path: Some("src/lib.rs".into()),
                artifact: None,
                session: None,
                causation: Some("e-1".into()),
                actor: "worker".into(),
                at,
            }),
            EventPayload::PgeStage(crate::PgeStageFact {
                stage: "task=t-1;gen=1;repair=0;stage=generated;req=abc".into(),
                call_id: "call-1".into(),
                output_oid: Some(7),
                output_sha256: Some("def".into()),
                output_bytes: Some(3),
            }),
            EventPayload::PrincipleJudged(crate::contract::event_principle::PrincipleJudgedFact {
                slug: "no-hardcoded-knobs".into(),
                state: Some("enforced".into()),
                platform_gate: Some("tunable-registry".into()),
                measured_rev: Some("rev-1".into()),
            }),
            EventPayload::LlmSkip(crate::contract::event_spend::LlmSkipFact {
                stage: "planner".into(),
                reason: "no new work".into(),
                task_id: None,
                at_millis: 1,
            }),
            EventPayload::SpendVerdict(crate::contract::event_spend::SpendVerdictFact {
                window_start: "2026-11-25T00:00:00Z".into(),
                window_end: "2026-11-25T01:00:00Z".into(),
                actor: "agent:generator".into(),
                verdict: "documented_skip".into(),
                skip_reason: "no new work".into(),
                skips: 1,
                calls: 0,
                tokens_input: 0,
                tokens_output: 0,
            }),
            EventPayload::ChangeJudged(crate::contract::event_change::ChangeJudgedFact {
                kind: "source".into(),
                change_scope: "crates/x".into(),
                literal: "a rule".into(),
                state: "landed".into(),
                measured_rev: Some("rev-1".into()),
                retire_reason: None,
                unsettled_reason: None,
                parent_observation: None,
                task_id: None,
            }),
            EventPayload::BuildPlanned(crate::contract::event_build::BuildPlannedFact {
                rerun: vec!["cog-core".into()],
                reused: 3,
                changed: 1,
                source: "cargo-hook".into(),
            }),
            EventPayload::ChangeDelivered(crate::contract::event_change::ChangeDeliveredFact {
                kind: "source".into(),
                change_scope: "crates/x".into(),
                literal: "a rule".into(),
                rev: "rev-1".into(),
            }),
            EventPayload::StoragePressureDecided(
                crate::contract::event_storage::StoragePressureDecidedFact {
                    decision: "keep".into(),
                    reason: "the host still has years of headroom".into(),
                    actor: "owner".into(),
                    at_millis: 2,
                },
            ),
            EventPayload::StoragePressureRaised(
                crate::contract::event_storage::StoragePressureRaisedFact {
                    triggered: "growth".into(),
                    unread: "stream_lag".into(),
                    readings: "{\"growth_headroom_days\":10.0}".into(),
                    at_millis: 1,
                },
            ),
            EventPayload::ChangeLanded(crate::contract::event_change::ChangeLandedFact {
                change_id: "c-1".into(),
                base: "main".into(),
                landed_rev: "rev-1".into(),
                state: "pushed".into(),
                retired_reason: None,
                record: Some("{}".into()),
                closed: false,
            }),
            EventPayload::KeyIssued(crate::contract::event_key::KeyIssuedFact {
                key_id: "k-1".into(),
                purpose: "principle-bundle".into(),
                public_key_b64: "cHVibGlj".into(),
                fingerprint: "fp-1".into(),
                actor: "owner".into(),
            }),
            EventPayload::KeyRotated(crate::contract::event_key::KeyRotatedFact {
                key_id: "k-2".into(),
                previous_key_id: "k-1".into(),
                public_key_b64: "cHVibGlj".into(),
                fingerprint: "fp-2".into(),
                overlap_until: None,
                actor: "owner".into(),
            }),
            EventPayload::KeyRevoked(crate::contract::event_key::KeyRevokedFact {
                key_id: "k-1".into(),
                reason: "retired".into(),
                actor: "owner".into(),
            }),
            EventPayload::TerminalRevised(crate::types::task::TerminalRevisedFact {
                item_id: "S19".into(),
                previous: "the old sentence".into(),
                terminal: "the new sentence".into(),
                reason: "the old one judged the wrong surface".into(),
                actor: "owner".into(),
            }),
            EventPayload::Redacted(crate::contract::event_redaction::RedactedFact {
                artifact: None,
                oid: Some(7),
                sha256: "abc".into(),
                bytes: 10,
                reason: "owner asked".into(),
                actor: "owner".into(),
            }),
            EventPayload::DocSync(crate::contract::event_doc_sync::DocSyncFact {
                action: "projected".into(),
                doc_path: "internal-docs/design.md".into(),
                source_rev: Some("abc123".into()),
                sha256: Some("0123456789abcdef".into()),
                base_rev: None,
                base_sha256: None,
                proposed_sha256: None,
                object_ref: None,
                commit: None,
                wiki_path: Some("design-docs/internal-docs/design.md".into()),
                reason: None,
                task_id: None,
                agent_id: Some("doc-sync".into()),
            }),
            EventPayload::DocSync(crate::contract::event_doc_sync::DocSyncFact {
                action: "writeback_proposed".into(),
                doc_path: "internal-docs/design.md".into(),
                source_rev: None,
                sha256: None,
                base_rev: Some("abc123".into()),
                base_sha256: Some("0123456789abcdef".into()),
                proposed_sha256: Some("fedcba9876543210".into()),
                object_ref: Some("wiki://design-docs/internal-docs/design.md@proposal".into()),
                commit: None,
                wiki_path: None,
                reason: None,
                task_id: Some("t-1".into()),
                agent_id: Some("employee:7".into()),
            }),
            EventPayload::DocSync(crate::contract::event_doc_sync::DocSyncFact {
                action: "writeback_committed".into(),
                doc_path: "internal-docs/design.md".into(),
                source_rev: Some("def456".into()),
                sha256: Some("fedcba9876543210".into()),
                base_rev: Some("abc123".into()),
                base_sha256: Some("0123456789abcdef".into()),
                proposed_sha256: None,
                object_ref: None,
                commit: Some("commit123".into()),
                wiki_path: None,
                reason: None,
                task_id: None,
                agent_id: Some("doc-sync".into()),
            }),
            EventPayload::DocSync(crate::contract::event_doc_sync::DocSyncFact {
                action: "conflict".into(),
                doc_path: "internal-docs/design.md".into(),
                source_rev: Some("def456".into()),
                sha256: Some("fedcba9876543210".into()),
                base_rev: Some("abc123".into()),
                base_sha256: Some("0123456789abcdef".into()),
                proposed_sha256: None,
                object_ref: None,
                commit: None,
                wiki_path: None,
                reason: Some("base_moved".into()),
                task_id: None,
                agent_id: Some("doc-sync".into()),
            }),
        ]
    }

    /// 每种载荷的信封都过得了检查：kind 在闭集里、必填格不空。
    #[test]
    fn every_payload_builds_a_complete_envelope() {
        for payload in samples() {
            let fields = payload.envelope("e-1", "probe", Utc::now());
            assert!(
                crate::contract::event_envelope::check(&fields).is_ok(),
                "{:?} 的信封过不了检查",
                payload.kind()
            );
        }
    }

    /// 会话在信封上，不在载荷里：有会话的那几种载荷把会话写进 `session_id`，
    /// 没有会话的一线事实留 `None`——两者在列上分得开。
    #[test]
    fn a_payload_that_has_a_session_puts_it_on_the_envelope() {
        for payload in samples() {
            let fields = payload.envelope("e-1", "probe", Utc::now());
            let expected = payload.session();
            assert_eq!(
                fields.session,
                expected,
                "{} 的会话没有进信封",
                payload.kind()
            );
        }
        assert!(samples()
            .iter()
            .any(|payload| payload.session().as_deref() == Some("s-1")));
        assert!(samples()
            .iter()
            .filter(|payload| payload.kind() == "task.defined")
            .all(|payload| payload.session().is_none()));
    }

    /// 有目录的载荷，写出去的键必须与目录逐字一致。
    #[test]
    fn a_catalogued_payload_writes_exactly_the_catalogued_keys() {
        for payload in samples() {
            let Some(fields) = crate::payload_fields_for(payload.kind(), &payload.step(), 1) else {
                continue;
            };
            let catalogued: std::collections::BTreeSet<String> = fields
                .iter()
                .map(|(field, _)| (*field).to_string())
                .collect();
            let envelope = payload.envelope("e-1", "probe", Utc::now());
            let written: std::collections::BTreeSet<String> =
                serde_json::from_str::<serde_json::Value>(&envelope.attributes)
                    .expect("attributes are an object")
                    .as_object()
                    .expect("attributes are an object")
                    .keys()
                    .cloned()
                    .collect();
            assert_eq!(
                written,
                catalogued,
                "{} 写出去的键与目录不一致",
                payload.kind()
            );
        }
    }

    /// 目录覆盖闭集：每个 kind 要么有目录（至少一步），要么在豁免表里写明为什么。
    #[test]
    fn every_kind_is_either_catalogued_or_exempt_with_a_reason() {
        const EXEMPT: &[(&str, &str)] = &[(
            "task.transitioned",
            "step 是目标状态（running/completed/…），不是固定的一步，目录按动态 step 列不出来",
        )];
        let catalogued: std::collections::BTreeSet<&str> = crate::PAYLOAD_CATALOG
            .iter()
            .map(|entry| entry.kind)
            .collect();
        let mut missing = Vec::new();
        for kind in crate::contract::event_envelope::KINDS {
            if !catalogued.contains(kind) && !EXEMPT.iter().any(|(exempt, _)| *exempt == kind) {
                missing.push(kind);
            }
        }
        assert!(
            missing.is_empty(),
            "这些 kind 既没有目录也不在豁免表里：{missing:?}"
        );
        for (kind, why) in EXEMPT {
            assert!(crate::is_known_kind(kind), "豁免表点名了闭集外的 {kind}");
            assert!(!why.trim().is_empty(), "{kind} 的豁免没写理由");
        }
    }

    /// 双向覆盖：闭集里每个词都有一个载荷，每个载荷的词都在闭集里。
    ///
    /// 单向不够——闭集多一个没人写的词，读面按它去查永远查不到；载荷多一个不在闭集
    /// 的词，写入口当场拒。两边各数一遍，少的那个当场红。
    #[test]
    fn the_closed_set_and_the_payload_enum_cover_each_other() {
        let words: std::collections::BTreeSet<&str> =
            samples().iter().map(|payload| payload.kind()).collect();
        let closed: std::collections::BTreeSet<&str> =
            crate::contract::event_envelope::KINDS.into_iter().collect();
        assert_eq!(
            words,
            closed,
            "载荷枚举与闭集不是同一组词：只在载荷里 {:?}，只在闭集里 {:?}",
            words.difference(&closed).collect::<Vec<_>>(),
            closed.difference(&words).collect::<Vec<_>>()
        );
        // 一个聚合词下面可以有几个变体（`task` 的 leased/reclaimed），但它们
        // 的 `(kind, step)` 必须各不相同：同一步两种载荷，读的人就分不出这一条
        // 是哪一种。
        let steps: std::collections::BTreeSet<(String, String)> = samples()
            .iter()
            .map(|payload| (payload.kind().to_string(), payload.step()))
            .collect();
        assert_eq!(
            steps.len(),
            samples().len(),
            "同一个 (kind, step) 被两种载荷各写了一遍"
        );
    }
}
