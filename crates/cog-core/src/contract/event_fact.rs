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
    /// 工号发出去。
    EmployeeNumberAllocated(crate::contract::event_employee::EmployeeAllocatedFact),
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
    /// 候选落地。
    ChangeAccepted(crate::contract::event_change::ChangeAcceptedFact),
    /// 候选被拒。
    ChangeRejected(crate::contract::event_change::ChangeRejectedFact),
    /// 一次 LLM 调用。
    LlmCall(LlmCall),
    /// 一次工具调用。
    ToolCall(ToolCallEvent),
    /// 一条原则被判成什么。
    ///
    /// `state`/`platform_gate` 是 `None` 时读作「只有人能判」：表里这两格清空，
    /// 流里留下一次同形的判决事件——不是「没有判过」。
    PrincipleJudged(crate::contract::event_principle::PrincipleJudgedFact),
    /// 一条原则被声明（谁、载体在哪一版、门在哪）。
    PrincipleDeclared(crate::PrincipleReading),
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
    /// 什么」只在表里——台账要能整行从流上重建，这一条得先落。
    ChangeDeclared(crate::contract::event_change::ChangeDeclaredFact),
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
            Self::EmployeeNumberAllocated { .. }
            | Self::EmployeeRetired(..)
            | Self::MessageSent(..)
            | Self::IntentRecorded(..)
            | Self::IntentTriaged(..)
            | Self::TaskDefined(..)
            | Self::TaskTransition(..)
            | Self::TaskLeased(..)
            | Self::EmployeeRegistered(..)
            | Self::RoundOpened { .. }
            | Self::RoundClosed(..)
            | Self::ChangeCandidate(..)
            | Self::ChangeMeasured(..)
            | Self::ChangeAccepted(..)
            | Self::ChangeRejected(..)
            | Self::PrincipleJudged(..)
            | Self::PrincipleDeclared { .. }
            | Self::KeyIssued(..)
            | Self::KeyRotated(..)
            | Self::KeyRevoked(..)
            | Self::LlmSkip(..)
            | Self::SpendVerdict(..)
            | Self::ChangeJudged(..)
            | Self::ChangeDeclared(..)
            | Self::ChangeLanded(..)
            | Self::TerminalRevised(..)
            | Self::ChangeDelivered(..)
            | Self::BuildPlanned(..)
            | Self::StoragePressureRaised(..)
            | Self::StoragePressureDecided(..)
            | Self::Redacted(..) => EventClass::Domain,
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
    subject_kind: String,
    subject_id: String,
    unit_of_work: String,
    step: String,
    outcome: String,
    idempotency_key: String,
    actor: String,
    scope: String,
    attributes: String,
}

impl EventPayload {
    /// `kind` 列上的词。
    pub fn kind(&self) -> &'static str {
        match self {
            EventPayload::EmployeeNumberAllocated(..) => "employee_number_allocated",
            EventPayload::EmployeeRetired(..) => "employee_retired",
            EventPayload::MessageSent(..) => "message_sent",
            EventPayload::BuildPlanned(..) => "build_planned",
            EventPayload::IntentRecorded(_) => "intent_received",
            EventPayload::IntentTriaged(..) => "intent_triaged",
            EventPayload::TaskDefined(..) => "task_defined",
            EventPayload::TaskTransition(..) => "task_transition",
            // 聚合词：`step` 说这一步是什么。
            EventPayload::TaskLeased(..) => "task",
            EventPayload::EmployeeRegistered(..) => "employee",
            EventPayload::RoundOpened(_) => "round_opened",
            EventPayload::RoundClosed(..) => "round_closed",
            EventPayload::ChangeCandidate(..) => "change_candidate",
            EventPayload::ChangeMeasured(..) => "change_measured",
            EventPayload::ChangeAccepted(..) => "change_accepted",
            EventPayload::ChangeRejected(..) => "change_rejected",
            EventPayload::LlmCall(_) => "llm_call",
            EventPayload::ToolCall(_) => "tool_call",
            EventPayload::PrincipleJudged(..) => "principle_judged",
            EventPayload::PrincipleDeclared(_) => "principle_declared",

            EventPayload::Redacted(..) => "redacted",
            EventPayload::KeyIssued(..)
            | EventPayload::KeyRotated(..)
            | EventPayload::KeyRevoked(..) => "key",
            EventPayload::LlmSkip(..) => "llm_skip",
            EventPayload::SpendVerdict(..) => "spend_verdict",
            EventPayload::ChangeJudged(..) => "change_judged",
            EventPayload::ChangeDelivered(..) => "change_delivered",
            EventPayload::TerminalRevised(..) => "task",
            EventPayload::ChangeDeclared(..) => "change_declared",
            EventPayload::ChangeLanded(..) => "change_landed",
            EventPayload::StoragePressureRaised(..) | EventPayload::StoragePressureDecided(..) => {
                STORAGE_PRESSURE_KIND
            }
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

    /// 批号：这条事实属于哪一批；`None` 不属于任何一批。
    pub fn batch(&self) -> Option<String> {
        match self {
            EventPayload::LlmCall(call) => call.batch_id.clone(),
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
            subject_kind: parts.subject_kind,
            subject_id: parts.subject_id,
            unit_of_work: parts.unit_of_work,
            step: parts.step,
            outcome: parts.outcome,
            idempotency_key: if parts.idempotency_key.is_empty() {
                event_id.to_string()
            } else {
                parts.idempotency_key
            },
            causation_id: self.causation(),
            batch_id: self.batch(),
            session_id: self.session(),
            attempt: 1,
            payload_version: 1,
            actor: parts.actor,
            writer: writer.to_string(),
            scope: parts.scope,
            attributes: parts.attributes,
        }
    }

    fn fields(&self) -> Parts {
        match self {
            EventPayload::EmployeeNumberAllocated(fact) => Parts {
                subject_kind: "employee".into(),
                subject_id: fact.agent_id.clone(),
                unit_of_work: fact.agent_id.clone(),
                step: "allocated".into(),
                outcome: "ok".into(),
                idempotency_key: format!("{}:number:{}", fact.agent_id, fact.number),
                actor: fact.agent_id.clone(),
                scope: "employee".into(),
                attributes: serde_json::to_value(fact)
                    .expect("EmployeeAllocatedFact is serializable")
                    .to_string(),
            },
            EventPayload::EmployeeRetired(fact) => Parts {
                subject_kind: "employee".into(),
                subject_id: fact.agent_id.clone(),
                unit_of_work: fact.agent_id.clone(),
                step: "retired".into(),
                outcome: "ok".into(),
                idempotency_key: format!(
                    "{}:retired:{}",
                    fact.agent_id,
                    fact.at.timestamp_millis()
                ),
                actor: fact.agent_id.clone(),
                scope: "employee".into(),
                attributes: serde_json::to_value(fact)
                    .expect("EmployeeRetiredFact is serializable")
                    .to_string(),
            },
            EventPayload::MessageSent(fact) => Parts {
                subject_kind: "message".into(),
                subject_id: if fact.from.is_empty() {
                    fact.to.clone()
                } else {
                    fact.from.clone()
                },
                unit_of_work: fact.to.clone(),
                step: "sent".into(),
                outcome: "ok".into(),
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
                actor: if fact.from.is_empty() {
                    "unknown".into()
                } else {
                    fact.from.clone()
                },
                scope: "message".into(),
                attributes: serde_json::to_value(fact)
                    .expect("MessageFact is serializable")
                    .to_string(),
            },
            EventPayload::IntentRecorded(row) => Parts {
                subject_kind: "agent".into(),
                subject_id: row.said_by.clone(),
                unit_of_work: row.said_by.clone(),
                step: "received".into(),
                outcome: "ok".into(),
                // 调用方给的幂等键；没有就回退到事件 id，等于不去重。
                idempotency_key: row.idempotency_key.clone().unwrap_or_default(),
                actor: row.said_by.clone(),
                scope: "intent".into(),
                attributes: row.attributes().to_string(),
            },
            EventPayload::IntentTriaged(fact) => Parts {
                subject_kind: if fact.task_id.is_empty() {
                    "event"
                } else {
                    "task"
                }
                .into(),
                subject_id: if fact.task_id.is_empty() {
                    fact.causation.clone().unwrap_or_default()
                } else {
                    fact.task_id.clone()
                },
                unit_of_work: if fact.task_id.is_empty() {
                    fact.causation.clone().unwrap_or_default()
                } else {
                    fact.task_id.clone()
                },
                step: "triaged".into(),
                outcome: "ok".into(),
                idempotency_key: format!(
                    "{}:triaged:{}",
                    fact.task_id,
                    fact.causation.clone().unwrap_or_default()
                ),
                actor: fact.actor.clone(),
                scope: "intent".into(),
                attributes: serde_json::to_value(fact)
                    .expect("IntentTriagedFact is serializable")
                    .to_string(),
            },
            EventPayload::TaskDefined(fact) => Parts {
                subject_kind: "task".into(),
                subject_id: fact.task.id.clone(),
                unit_of_work: fact.task.id.clone(),
                step: "defined".into(),
                outcome: "ok".into(),
                idempotency_key: format!("{}:defined:{}", fact.task.id, fact.rev),
                actor: fact
                    .task
                    .submitted_by
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "storage".into()),
                scope: "task".into(),
                attributes: serde_json::to_value(fact)
                    .expect("TaskDefinedFact is serializable")
                    .to_string(),
            },
            EventPayload::TaskTransition(fact) => Parts {
                subject_kind: "task".into(),
                subject_id: fact.task_id.clone(),
                unit_of_work: fact.task_id.clone(),
                step: fact.to.clone(),
                outcome: "ok".into(),
                idempotency_key: format!("{}:{}", fact.task_id, fact.seq),
                actor: fact.actor.clone(),
                scope: "task".into(),
                attributes: serde_json::to_value(fact)
                    .expect("TaskTransitionFact is serializable")
                    .to_string(),
            },
            EventPayload::TaskLeased(fact) => Parts {
                subject_kind: "task".into(),
                subject_id: fact.task_id.clone(),
                unit_of_work: fact.task_id.clone(),
                step: "leased".into(),
                outcome: "ok".into(),
                idempotency_key: format!(
                    "{}:leased:{}:{}",
                    fact.task_id,
                    fact.owner,
                    fact.expires_at.timestamp_millis()
                ),
                actor: fact.actor.clone(),
                scope: "task".into(),
                attributes: serde_json::to_value(fact)
                    .expect("TaskLeasedFact is serializable")
                    .to_string(),
            },
            EventPayload::EmployeeRegistered(fact) => Parts {
                subject_kind: "employee".into(),
                subject_id: fact.agent_id.clone(),
                unit_of_work: fact.agent_id.clone(),
                step: "registered".into(),
                outcome: "ok".into(),
                // 重投同一个注册是同一件事：身份＋岗位＋所在。
                idempotency_key: format!(
                    "{}:registered:{}:{}",
                    fact.agent_id, fact.workspace_id, fact.hostname
                ),
                actor: fact.agent_id.clone(),
                scope: "employee".into(),
                attributes: serde_json::to_value(fact)
                    .expect("EmployeeRegisteredFact is serializable")
                    .to_string(),
            },
            EventPayload::RoundOpened(round) => Parts {
                subject_kind: "round".into(),
                subject_id: round.round.clone(),
                unit_of_work: round.round.clone(),
                step: "open".into(),
                outcome: "ok".into(),
                idempotency_key: round.idempotency_key(),
                actor: round.actor.clone(),
                scope: "round".into(),
                attributes: round.attributes().to_string(),
            },
            EventPayload::RoundClosed(fact) => Parts {
                subject_kind: "round".into(),
                subject_id: fact.round.clone(),
                unit_of_work: fact.round.clone(),
                step: "close".into(),
                outcome: "ok".into(),
                idempotency_key: format!("{}:closed", fact.round),
                actor: fact.actor.clone(),
                scope: "round".into(),
                attributes: serde_json::to_value(fact)
                    .expect("RoundClosedFact is serializable")
                    .to_string(),
            },
            EventPayload::ChangeCandidate(fact) => Parts {
                subject_kind: "change".into(),
                subject_id: fact.artifact_id.clone(),
                unit_of_work: fact.artifact_id.clone(),
                step: "generated".into(),
                outcome: "ok".into(),
                idempotency_key: format!("change_candidate:{}", fact.artifact_id),
                actor: fact.actor.clone(),
                scope: fact.scope.clone(),
                attributes: serde_json::to_value(fact)
                    .expect("ChangeCandidateFact is serializable")
                    .to_string(),
            },
            EventPayload::ChangeMeasured(fact) => Parts {
                subject_kind: "change".into(),
                subject_id: fact.artifact_id.clone(),
                unit_of_work: fact.artifact_id.clone(),
                step: "verified".into(),
                outcome: "ok".into(),
                idempotency_key: format!("change_measured:{}:{}", fact.artifact_id, fact.status),
                actor: fact.actor.clone(),
                scope: fact.scope.clone(),
                attributes: serde_json::to_value(fact)
                    .expect("ChangeMeasuredFact is serializable")
                    .to_string(),
            },
            EventPayload::ChangeAccepted(fact) => Parts {
                subject_kind: "change".into(),
                subject_id: fact.artifact_id.clone(),
                unit_of_work: fact.artifact_id.clone(),
                step: "landed".into(),
                outcome: "ok".into(),
                idempotency_key: format!("change_accepted:{}", fact.artifact_id),
                actor: fact.actor.clone(),
                scope: fact.scope.clone(),
                attributes: serde_json::to_value(fact)
                    .expect("ChangeAcceptedFact is serializable")
                    .to_string(),
            },
            EventPayload::ChangeRejected(fact) => Parts {
                subject_kind: "change".into(),
                subject_id: fact.artifact_id.clone(),
                unit_of_work: fact.artifact_id.clone(),
                step: "evaluated".into(),
                outcome: "failed".into(),
                idempotency_key: format!("change_rejected:{}", fact.artifact_id),
                actor: fact.actor.clone(),
                scope: fact.scope.clone(),
                attributes: serde_json::to_value(fact)
                    .expect("ChangeRejectedFact is serializable")
                    .to_string(),
            },
            EventPayload::LlmCall(call) => Parts {
                subject_kind: "llm_call".into(),
                subject_id: call.call_id.clone(),
                unit_of_work: call.call_id.clone(),
                step: "call".into(),
                outcome: "ok".into(),
                idempotency_key: call.idempotency_key(),
                actor: call.actor.clone(),
                scope: call.model.clone(),
                attributes: call.attributes().to_string(),
            },
            EventPayload::ToolCall(call) => Parts {
                subject_kind: "tool_call".into(),
                subject_id: call.call_id.clone(),
                unit_of_work: call.unit_of_work.clone(),
                step: "call".into(),
                outcome: call.outcome.clone(),
                idempotency_key: call.idempotency_key(),
                actor: call.actor.clone(),
                scope: call.tool.clone(),
                attributes: call.attributes().to_string(),
            },
            EventPayload::PrincipleJudged(fact) => Parts {
                subject_kind: "principle".into(),
                subject_id: fact.slug.clone(),
                unit_of_work: fact.slug.clone(),
                step: "measured".into(),
                outcome: "ok".into(),
                idempotency_key: format!(
                    "{}:judged:{}:{}",
                    fact.slug,
                    fact.state.as_deref().unwrap_or("human-only"),
                    fact.measured_rev.as_deref().unwrap_or("-")
                ),
                actor: "principle-ledger".into(),
                scope: "principle".into(),
                attributes: serde_json::to_value(fact)
                    .expect("PrincipleJudgedFact is serializable")
                    .to_string(),
            },
            EventPayload::PrincipleDeclared(row) => Parts {
                subject_kind: "principle".into(),
                subject_id: row.slug.clone(),
                unit_of_work: row.slug.clone(),
                step: "declared".into(),
                outcome: "ok".into(),
                // 声明内容任何一格变了都是另一条事实：幂等键取整行摘要，
                // 不能只取载体哈希（门路径或优先级变了、载体没变也会撞）。
                idempotency_key: {
                    use sha2::{Digest, Sha256};
                    let digest =
                        Sha256::digest(serde_json::to_string(row).unwrap_or_default().as_bytes());
                    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
                    format!("{}:declared:{}", row.slug, &hex[..26])
                },
                actor: "principle-ledger".into(),
                scope: "principle".into(),
                attributes: serde_json::to_value(row)
                    .map(|v| v.to_string())
                    .unwrap_or_else(|_| "{}".into()),
            },
            EventPayload::KeyIssued(fact) => Parts {
                subject_kind: "key".into(),
                subject_id: fact.key_id.clone(),
                unit_of_work: fact.key_id.clone(),
                step: "issued".into(),
                outcome: "ok".into(),
                idempotency_key: format!("{}:issued:{}", fact.key_id, fact.fingerprint),
                actor: fact.actor.clone(),
                scope: "key".into(),
                attributes: serde_json::to_value(fact)
                    .expect("KeyIssuedFact is serializable")
                    .to_string(),
            },
            EventPayload::KeyRotated(fact) => Parts {
                subject_kind: "key".into(),
                subject_id: fact.key_id.clone(),
                unit_of_work: fact.key_id.clone(),
                step: "rotated".into(),
                outcome: "ok".into(),
                idempotency_key: format!("{}:rotated:{}", fact.key_id, fact.fingerprint),
                actor: fact.actor.clone(),
                scope: "key".into(),
                attributes: serde_json::to_value(fact)
                    .expect("KeyRotatedFact is serializable")
                    .to_string(),
            },
            EventPayload::KeyRevoked(fact) => Parts {
                subject_kind: "key".into(),
                subject_id: fact.key_id.clone(),
                unit_of_work: fact.key_id.clone(),
                step: "revoked".into(),
                outcome: "ok".into(),
                idempotency_key: format!("{}:revoked", fact.key_id),
                actor: fact.actor.clone(),
                scope: "key".into(),
                attributes: serde_json::to_value(fact)
                    .expect("KeyRevokedFact is serializable")
                    .to_string(),
            },

            EventPayload::LlmSkip(fact) => Parts {
                subject_kind: "call_site".into(),
                subject_id: fact.stage.clone(),
                unit_of_work: fact.stage.clone(),
                step: "skipped".into(),
                outcome: "ok".into(),
                idempotency_key: format!("{}:skip:{}:{}", fact.stage, fact.at_millis, fact.reason),
                actor: fact.stage.clone(),
                scope: "usage".into(),
                attributes: serde_json::to_value(fact)
                    .expect("LlmSkipFact is serializable")
                    .to_string(),
            },
            EventPayload::SpendVerdict(fact) => Parts {
                subject_kind: "call_site".into(),
                subject_id: fact.actor.clone(),
                unit_of_work: fact.actor.clone(),
                step: "judged".into(),
                outcome: "ok".into(),
                idempotency_key: format!(
                    "{}:{}:{}:{}:{}",
                    fact.window_start, fact.window_end, fact.actor, fact.verdict, fact.skip_reason
                ),
                actor: fact.actor.clone(),
                scope: "usage".into(),
                attributes: serde_json::to_value(fact)
                    .expect("SpendVerdictFact is serializable")
                    .to_string(),
            },

            EventPayload::ChangeJudged(fact) => Parts {
                subject_kind: "change".into(),
                subject_id: format!("{}|{}|{}", fact.kind, fact.scope, fact.literal),
                unit_of_work: format!("{}|{}|{}", fact.kind, fact.scope, fact.literal),
                step: "judged".into(),
                outcome: "ok".into(),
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
                        fact.scope,
                        fact.literal,
                        &hex[..26]
                    )
                },
                actor: "change-ledger".into(),
                scope: "change".into(),
                attributes: serde_json::to_value(fact)
                    .expect("ChangeJudgedFact is serializable")
                    .to_string(),
            },

            EventPayload::StoragePressureRaised(fact) => Parts {
                subject_kind: STORAGE_PRESSURE_KIND.into(),
                subject_id: "pressure".into(),
                unit_of_work: "storage-pressure".into(),
                step: "raised".into(),
                outcome: "triggered".into(),
                idempotency_key: format!("storage_pressure:{}", fact.at_millis),
                actor: "cogneva".into(),
                scope: "storage".into(),
                attributes: serde_json::to_value(fact)
                    .expect("StoragePressureRaisedFact is serializable")
                    .to_string(),
            },
            EventPayload::StoragePressureDecided(fact) => Parts {
                subject_kind: STORAGE_PRESSURE_KIND.into(),
                subject_id: "pressure".into(),
                unit_of_work: "storage-pressure".into(),
                step: "decided".into(),
                outcome: "ok".into(),
                idempotency_key: format!("storage_pressure:decided:{}", fact.at_millis),
                actor: fact.actor.clone(),
                scope: "storage".into(),
                attributes: serde_json::to_value(fact)
                    .expect("StoragePressureDecidedFact is serializable")
                    .to_string(),
            },
            EventPayload::BuildPlanned(fact) => Parts {
                subject_kind: "build".into(),
                subject_id: fact.source.clone(),
                // 一次计划挂在产出它的那一趟上：`source` 是钩子还是推送前的门。
                unit_of_work: format!("build-plan:{}", fact.source),
                step: "planned".into(),
                outcome: "ok".into(),
                idempotency_key: format!(
                    "build_planned:{}:{}:{}",
                    fact.source,
                    fact.rerun.join(","),
                    fact.changed
                ),
                actor: "cargo-hook".into(),
                scope: "build".into(),
                attributes: serde_json::to_value(fact)
                    .expect("BuildPlannedFact is serializable")
                    .to_string(),
            },
            EventPayload::ChangeDelivered(fact) => Parts {
                subject_kind: "change".into(),
                subject_id: format!("{}|{}|{}", fact.kind, fact.scope, fact.literal),
                unit_of_work: format!("{}|{}|{}", fact.kind, fact.scope, fact.literal),
                step: "delivered".into(),
                outcome: "ok".into(),
                idempotency_key: format!(
                    "{}|{}|{}:delivered:{}",
                    fact.kind, fact.scope, fact.literal, fact.rev
                ),
                actor: "change-ledger".into(),
                scope: "change".into(),
                attributes: serde_json::to_value(fact)
                    .expect("ChangeDeliveredFact is serializable")
                    .to_string(),
            },
            EventPayload::ChangeLanded(fact) => Parts {
                subject_kind: "change".into(),
                subject_id: fact.change_id.clone(),
                unit_of_work: fact.change_id.clone(),
                step: "landed".into(),
                outcome: "ok".into(),
                idempotency_key: format!(
                    "change_landed:{}:{}:{}:{}",
                    fact.change_id, fact.state, fact.landed_rev, fact.closed
                ),
                actor: "cog-github".into(),
                scope: "landing".into(),
                attributes: serde_json::to_value(fact)
                    .expect("ChangeLandedFact is serializable")
                    .to_string(),
            },
            EventPayload::ChangeDeclared(fact) => Parts {
                subject_kind: "change".into(),
                subject_id: format!("{}|{}|{}", fact.kind, fact.scope, fact.literal),
                unit_of_work: format!("{}|{}|{}", fact.kind, fact.scope, fact.literal),
                step: "declared".into(),
                outcome: "ok".into(),
                // 同一份内容重放写同一条；文档改了说法就是另一条（重建取最新）。
                idempotency_key: {
                    use sha2::{Digest, Sha256};
                    let mut hasher = Sha256::new();
                    for part in [
                        fact.kind.as_str(),
                        fact.scope.as_str(),
                        fact.literal.as_str(),
                        fact.doc.as_str(),
                        fact.title.as_deref().unwrap_or(""),
                        fact.assertion.as_deref().unwrap_or(""),
                        fact.verdict.as_deref().unwrap_or(""),
                        fact.priority.as_str(),
                        fact.block.as_str(),
                    ] {
                        hasher.update(part.as_bytes());
                        hasher.update([0u8]);
                    }
                    format!(
                        "{}|{}|{}:declared:{}:{:x}",
                        fact.kind,
                        fact.scope,
                        fact.literal,
                        fact.doc,
                        hasher.finalize()
                    )
                },
                actor: "change-ledger".into(),
                scope: "change".into(),
                attributes: serde_json::to_value(fact)
                    .expect("ChangeDeclaredFact is serializable")
                    .to_string(),
            },
            EventPayload::TerminalRevised(fact) => Parts {
                subject_kind: "item".into(),
                subject_id: fact.item_id.clone(),
                unit_of_work: fact.item_id.clone(),
                step: "terminal_revised".into(),
                outcome: "ok".into(),
                // 同一份新终态＋同一条理由重放写同一条；换了一段话就是另一条。
                idempotency_key: {
                    use sha2::{Digest, Sha256};
                    let mut hasher = Sha256::new();
                    hasher.update(fact.terminal.as_bytes());
                    hasher.update([0u8]);
                    hasher.update(fact.reason.as_bytes());
                    format!("terminal_revised:{}:{:x}", fact.item_id, hasher.finalize())
                },
                actor: fact.actor.clone(),
                scope: "task".into(),
                attributes: serde_json::to_value(fact)
                    .expect("TerminalRevisedFact is serializable")
                    .to_string(),
            },
            EventPayload::Redacted(fact) => {
                // 身份二选一：大对象用 oid，外置正文用存放处的引用。两者都缺时
                // 只留哈希——「擦掉的是哪一段」仍然读得出来。
                let body_id = fact
                    .oid
                    .map(|oid| format!("body:{oid}"))
                    .or_else(|| fact.artifact.clone())
                    .unwrap_or_else(|| format!("body:sha256:{}", fact.sha256));
                Parts {
                    subject_kind: "body".into(),
                    subject_id: body_id.clone(),
                    unit_of_work: body_id.clone(),
                    step: "redact".into(),
                    outcome: "ok".into(),
                    idempotency_key: format!("redact:{body_id}:{}", fact.sha256),
                    actor: fact.actor.clone(),
                    scope: "body".into(),
                    attributes: serde_json::to_value(fact)
                        .expect("RedactedFact is serializable")
                        .to_string(),
                }
            }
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

/// 唯一的写口：一条流、一个方法。
#[async_trait::async_trait]
pub trait EventStore: Send + Sync {
    fn writer(&self) -> &str;
    fn next_event_id(&self) -> String;
    async fn append(&self, event: FactEvent) -> crate::SFResult<()>;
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
        assert!(
            fields.attributes.contains("00:01:40"),
            "载荷的观测时刻仍在载荷里：{}",
            fields.attributes
        );
    }

    /// 每种载荷的信封都过得了检查：kind 在闭集里、必填格不空。
    ///
    /// 同时是**双向覆盖**的样本身份表：这里少一种载荷、或 `KINDS` 里多一个没有载荷
    /// 的词，两边的集合对不上就红。

    /// 每种 `(kind, step)` 写出去的 attributes 的 sha256（改前金标准）。
    const FROZEN_ATTRIBUTES: &[(&str, &str, &str)] = &[
        (
            "build_planned",
            "planned",
            "f3876b05c909b365f474c0e5f83251f5bf0d48e8cd64ead46cb8519bb8201697",
        ),
        (
            "change_accepted",
            "landed",
            "059f20f0e371714b763d26b6ef73c20478ce850dc3c2bf5976a30f7d3b3fa16a",
        ),
        (
            "change_candidate",
            "generated",
            "a587cce7607526b0b1aea08f0564468901c32778c5f9c0e577c57126a7ba8c62",
        ),
        (
            "change_declared",
            "declared",
            "bbbd1d1d214a3bd217edf662f4d9b55843fb1145a057639f51034d955fad1c70",
        ),
        (
            "change_delivered",
            "delivered",
            "1472a565732b3767915051dd0616954c8778eed1b0d508ac8beec4645cff6a82",
        ),
        (
            "change_judged",
            "judged",
            "fa8d55534a6564321398b66b98bd5ab32abf6b8eedb96cdb51801781f6880ee3",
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
            "change_rejected",
            "evaluated",
            "88af9fc6ef135221678b647cd4c5a6b18b21210958c134e74522c539ac640b4e",
        ),
        (
            "employee",
            "registered",
            "ad5e15cc021b1b2c32b824514592ad036652e853fcbae5dc842efba199c58b26",
        ),
        (
            "employee_number_allocated",
            "allocated",
            "421be96578a007b100b2ebea6aa4d0b34b14485c44efff80314a3bc01c3fc835",
        ),
        (
            "employee_retired",
            "retired",
            "298ba6f3fd4118b7d025ed867d71e6664fd46afad140d430527460bceece9fa6",
        ),
        (
            "intent_received",
            "received",
            "efbae704e7c7383ba35e15e31f6a816b51a32899779d1eab03f1ef4cce40bfd0",
        ),
        (
            "intent_triaged",
            "triaged",
            "83edda86ef2889bf770246befdf21e598497c90ec1707c5d22719df886664be0",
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
            "4a9c9fefac16995c039c0f541a167824e6965ddb13c8713fed99c1d55092946e",
        ),
        (
            "llm_skip",
            "skipped",
            "456d6ab971044882067240eeeb6072107370e7bd98b9b2b8ecbb162398607787",
        ),
        (
            "message_sent",
            "sent",
            "81f7d9a60c0928465294f8e9bcf603e44753de6fe9965247dcd795915af503e9",
        ),
        (
            "principle_declared",
            "declared",
            "ea914b9e3e16492dc80e8908319e817195460a07581afe29929a05fd28dd7f1f",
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
            "task",
            "leased",
            "5582d430803a2aa7610c89826cda4ab4dfc512adbc06af4d4f71964326454cf4",
        ),
        (
            "task",
            "terminal_revised",
            "d72b42e3d68044f72c827867575e2dd128d0d515ec2665a40c0441cf2bae4a5b",
        ),
        (
            "task_defined",
            "defined",
            "0e6bb6a4026950fb34ceafb7bd510ac78b68505ac6022fe5d6030a66a17f5cd0",
        ),
        (
            "task_transition",
            "running",
            "9961f2d1fadea3a8a276691ab833bee28b651abfbc311115aac29397e68aff81",
        ),
        (
            "tool_call",
            "call",
            "f3fb27a52ffc13ed81960fff85bb70f9ff8a457eada0d339900be186d152052a",
        ),
    ];

    pub(crate) fn samples() -> Vec<EventPayload> {
        let at = DateTime::from_timestamp(100, 0).unwrap();
        vec![
            EventPayload::EmployeeNumberAllocated(
                crate::contract::event_employee::EmployeeAllocatedFact {
                    agent_id: "employee:7".into(),
                    person: "employee:7".into(),
                    number: 7,
                },
            ),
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
                },
            ),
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
            EventPayload::ChangeAccepted(crate::contract::event_change::ChangeAcceptedFact {
                artifact_id: "c-1".into(),
                reason: "landed".into(),
                actor: "reflection".into(),
                scope: "reflection".into(),
            }),
            EventPayload::ChangeRejected(crate::contract::event_change::ChangeRejectedFact {
                artifact_id: "c-1".into(),
                reason: "tests red".into(),
                actor: "reflection".into(),
                scope: "reflection".into(),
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
            EventPayload::PrincipleJudged(crate::contract::event_principle::PrincipleJudgedFact {
                slug: "no-hardcoded-knobs".into(),
                state: Some("enforced".into()),
                platform_gate: Some("tunable-registry".into()),
                measured_rev: Some("rev-1".into()),
            }),
            EventPayload::PrincipleDeclared(crate::PrincipleReading {
                slug: "no-hardcoded-knobs".into(),
                source: "list-principles.sh".into(),
                lead: Some("数值不硬编码".into()),
                carrier_path: Some("memory/principles/x.md".into()),
                carrier_sha256: Some("abc".into()),
                host_gate: Some("tunable_registry_contract_test".into()),
                where_red: Some("crates/cogneva/tests/x.rs".into()),
                check_kind: Some(crate::PrincipleCheckKind::Tree),
                priority: Some(crate::ChangePriority::P1),
            }),
            EventPayload::LlmSkip(crate::contract::event_spend::LlmSkipFact {
                stage: "planner".into(),
                reason: "no new work".into(),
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
                scope: "crates/x".into(),
                literal: "a rule".into(),
                state: "landed".into(),
                measured_rev: Some("rev-1".into()),
                retire_reason: None,
                unsettled_reason: None,
                parent_observation: None,
            }),
            EventPayload::BuildPlanned(crate::contract::event_build::BuildPlannedFact {
                rerun: vec!["cog-core".into()],
                reused: 3,
                changed: 1,
                source: "cargo-hook".into(),
            }),
            EventPayload::ChangeDelivered(crate::contract::event_change::ChangeDeliveredFact {
                kind: "source".into(),
                scope: "crates/x".into(),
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
            EventPayload::ChangeDeclared(crate::contract::event_change::ChangeDeclaredFact {
                kind: "source".into(),
                scope: "crates/x".into(),
                literal: "a rule".into(),
                title: Some("一条规则".into()),
                assertion: Some("函数 f 不再返回 None".into()),
                doc: "specs/a.md".into(),
                verdict: Some("must".into()),
                priority: "P1".into(),
                block: "none".into(),
                first_seen_rev: Some("rev-1".into()),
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
                fields.session_id,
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
            .filter(|payload| payload.kind() == "task_defined")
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
            "task_transition",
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
