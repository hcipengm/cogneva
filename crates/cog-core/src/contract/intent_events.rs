//! 属主说的话是这条流水线的**一种输入**，与外部情报、外部仓库、系统自发现同级。
//!
//! 在此之前它只有一处落点：对话记录。记录是「这里有过一段对话」，不是「这里有一件
//! 要办的事」——两者在库里长得一样，于是属主说过的每一句需要有人去做的话，都停在
//! 记录里，等属主自己再想起一次。这一条把它变成一行：谁在哪说的、说给谁、原话、
//! 从哪一条派生。
//!
//! 两个面分开：写面只回答「把这一句记下来」，读面只回答「哪些还没有人接手」。写面
//! 给对话那一屏，读面给把它变成待办的那条循环——谁都不该拿到对方的那一半。
//!
//! 「接手」记成**第二条事件**（`intent_triaged`），不是改写第一条：原话与到达时刻是
//! 证据，证据不改；派生出什么、派给谁，是后来发生的事。于是「哪条处理过」是一次
//! 事件流上的存在性判断，而不是一个会被覆盖的状态列。

use chrono::{DateTime, Utc};

use crate::SFResult;

/// The source names for the ledger's own structured producers.
pub const SOURCE_DOC_DECLARATION: &str = "doc-declaration";
pub const SOURCE_DEBT: &str = "debt";

/// How the shared chat triage batch treats an arrival source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntentTriageRoute {
    /// The source's text is judged by the shared conversation/chat triage batch:
    /// the receiver turn decides it, and `signal_watcher` batches anything left.
    FreeText,
    /// The source already writes deterministic triage when it files its task;
    /// its arrivals are never quoted again as chat work.
    Structured,
}

/// One registered arrival source and its triage route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntentSourceSpec {
    pub name: &'static str,
    pub triage: IntentTriageRoute,
}

/// The registered entry adapters: every source name an adapter may write into
/// `intent_received`, together with the single triage route it takes. A
/// producer outside this table is counted under `unattributed` rather than
/// silently kept as a new series.
pub const REGISTERED_INTENT_SOURCES: &[IntentSourceSpec] = &[
    IntentSourceSpec {
        name: "chat",
        triage: IntentTriageRoute::FreeText,
    },
    IntentSourceSpec {
        name: "task-door",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "a2a",
        triage: IntentTriageRoute::FreeText,
    },
    IntentSourceSpec {
        name: "cli",
        triage: IntentTriageRoute::FreeText,
    },
    IntentSourceSpec {
        name: "internal",
        triage: IntentTriageRoute::FreeText,
    },
    IntentSourceSpec {
        name: "agent",
        triage: IntentTriageRoute::FreeText,
    },
    IntentSourceSpec {
        name: "github",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "gitee",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "face-drift",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "face-lifecycle",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "reflection",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "evolution",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "memory-extract",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "self-discovery",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "promotion-eval",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "wiki-distill",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "signal-watcher",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "landing",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "mainline-deployer",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "baseline-port",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "outward",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "doc-sync-conflict",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "claude-code",
        triage: IntentTriageRoute::FreeText,
    },
    IntentSourceSpec {
        name: "codex",
        triage: IntentTriageRoute::FreeText,
    },
    IntentSourceSpec {
        name: "kimi-code",
        triage: IntentTriageRoute::FreeText,
    },
    IntentSourceSpec {
        name: "mcp",
        triage: IntentTriageRoute::FreeText,
    },
    IntentSourceSpec {
        name: "external",
        triage: IntentTriageRoute::FreeText,
    },
    IntentSourceSpec {
        name: "external_intel",
        triage: IntentTriageRoute::FreeText,
    },
    IntentSourceSpec {
        name: "employee",
        triage: IntentTriageRoute::FreeText,
    },
    IntentSourceSpec {
        name: "inbox",
        triage: IntentTriageRoute::FreeText,
    },
    IntentSourceSpec {
        name: "taste",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "wiki-maintainer",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "doc-declaration",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "debt",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "self_signal",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "self_audit",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "ci_fix",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "issue_fix",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "pr_intent",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "baseline_rework",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "change_rework",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "self_evolution",
        triage: IntentTriageRoute::Structured,
    },
    IntentSourceSpec {
        name: "principle",
        triage: IntentTriageRoute::Structured,
    },
];

/// The free-text sources whose arrivals the shared chat triage batch reads,
/// derived from the same declaration that registers them.
pub fn free_text_intent_sources() -> Vec<&'static str> {
    REGISTERED_INTENT_SOURCES
        .iter()
        .filter(|spec| spec.triage == IntentTriageRoute::FreeText)
        .map(|spec| spec.name)
        .collect()
}

/// Process-wide arrival counters shared by every crate that records an
/// `intent_received` fact, not just the gateway entry.
static RECEIVED_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static UNATTRIBUTED_TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Count one arrival fact by its source and flag a source outside the
/// registered adapter table. Every producer that constructs an arrival fact
/// runs this, so an unregistered producer cannot hide behind a code path that
/// never reaches the gateway's own counter.
pub fn note_intent_received(source: &str) {
    use std::sync::atomic::Ordering;
    RECEIVED_TOTAL.fetch_add(1, Ordering::Relaxed);
    if !is_registered_intent_source(source) {
        UNATTRIBUTED_TOTAL.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn intent_received_total() -> u64 {
    RECEIVED_TOTAL.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn intent_unattributed_total() -> u64 {
    UNATTRIBUTED_TOTAL.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether this adapter source is registered. Qualified sources such as
/// `outward:rust` or `outward:github` belong to their registered family.
pub fn is_registered_intent_source(source: &str) -> bool {
    let source = source.trim();
    if source.is_empty() {
        return false;
    }
    REGISTERED_INTENT_SOURCES
        .iter()
        .any(|spec| spec.name == source)
        || source.split_once(':').is_some_and(|(family, rest)| {
            !rest.trim().is_empty()
                && REGISTERED_INTENT_SOURCES
                    .iter()
                    .any(|spec| spec.name == family)
        })
}

/// The label a reading counts this arrival under: its own registered source
/// name, or `unattributed` when the producer is outside the table.
pub fn intent_source_label(source: &str) -> &str {
    if is_registered_intent_source(source) {
        source.trim()
    } else {
        "unattributed"
    }
}

/// 一条意图：谁、在哪、说给谁、原话、从哪一条派生。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IntentRow {
    /// 这条事实的键：写口发的事件 id。一句话没有独立身份，这一行就是它。
    pub event_id: String,
    /// 调用方给的幂等键；`None` 等于不去重（信封回退到事件 id）。
    ///
    /// 只给重投要落在同一行的入口用（外部发现按来源＋url、同事消息按两端＋原话），
    /// 它不是身份，不进载荷。
    #[serde(skip)]
    pub idempotency_key: Option<String>,
    /// 从哪儿进来的（`chat`、`external_intel`、……）。同一个身份经两个入口到达是
    /// 两条意图：入口决定了这一句被谁听见。
    pub source: String,
    /// 说这句话的人；空串是「没有身份的那条连接」。
    pub said_by: String,
    /// 说给谁听（员工身份）。空串是「没有指名某个人」——今天的对话就是一整段，
    /// 没有人名可选，而空串把这件事写下来，而不是替它编一个名字。
    pub addressed_to: String,
    /// 原话，一个字节都不改写。转述过的意图是另一个人的话。
    pub text: String,
    /// 由哪一条派生；`None` 是一线入口。
    pub parent: Option<String>,
    /// 模型实际读到的那一段（斜杠命令展开之后的文本）；`None` 表示与 `text` 相同。
    ///
    /// `text` 永远是原话，不改写；展开是派生出来的另一种写法，它也要留一份——
    /// 会话表坏掉之后，「模型当时看到的是什么」只有这一格答得出来。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_text: Option<String>,
    /// 这一句属于哪一段会话；`None` 是「这条入口没有会话」（外部情报、A2A 的
    /// 任务提交、系统自发现）。会话是投影，这一格是它的归属。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// 到达时刻，由写入口取自己的钟填进来。
    #[serde(skip)]
    pub at: DateTime<Utc>,
}

impl IntentRow {
    /// 一个入口交上来的那一行：身份、谁说的、说给谁、原话、父意图。
    ///
    /// `at` 在这里取钟，`identity` 就是幂等键：入口不再自己补两格，否则每多一个
    /// 入口就多一份「时间怎么取、键怎么拼」的写法。
    pub fn new(
        source: impl Into<String>,
        said_by: impl Into<String>,
        addressed_to: impl Into<String>,
        text: impl Into<String>,
        parent: Option<String>,
    ) -> Self {
        Self {
            event_id: String::new(),
            idempotency_key: None,
            source: source.into(),
            said_by: said_by.into(),
            addressed_to: addressed_to.into(),
            text: text.into(),
            parent,
            session: None,
            model_text: None,
            at: Utc::now(),
        }
    }

    /// 载荷。读面按同一组键还原，键名只此一份。
    pub fn attributes(&self) -> serde_json::Value {
        serde_json::json!({
            "source": self.source,
            "said_by": self.said_by,
            "addressed_to": self.addressed_to,
            "text": self.text,
            "parent": self.parent,
            "model_text": self.model_text,
        })
    }

    /// 从载荷与身份还原一行。读面用这一个，不再自己拼键名。
    pub fn from_attributes(
        event_id: String,
        attributes: &serde_json::Value,
        at: DateTime<Utc>,
    ) -> Option<Self> {
        let text = attributes.get("text")?.as_str()?.to_string();
        let read = |key: &str| {
            attributes
                .get(key)
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        Some(Self {
            event_id,
            idempotency_key: None,
            source: read("source"),
            said_by: read("said_by"),
            addressed_to: read("addressed_to"),
            text,
            parent: attributes
                .get("parent")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            session: attributes
                .get("session")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            model_text: attributes
                .get("model_text")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            at,
        })
    }
}

/// 一句意图已经有人接手（或判成「只是话」）的载荷。
///
/// 载荷里只有接手的任务；`identity` 是信封的 subject，`actor` 是信封的 actor，
/// 两者都不进 `attributes`。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IntentTriagedFact {
    /// `task` / `talk`：这句话被派成活，还是读成「只是话」。
    pub decision: String,
    /// 判成哪一种的理由；必填，空理由不是一次判定。
    pub reason: String,
    /// 判成 `task` 时这件活交什么（`plan`/`change`/`judgement`/`answer`/`work_product`/`unstated`）；
    /// `talk` 时为空。
    pub delivers: String,
    /// 接手的那条待办；`talk` 时为空。它是信封的 `task_id`，不重复进载荷。
    #[serde(skip)]
    pub task_id: String,
    /// 信封的因果：它接手的那条到达事件。不进 attributes。
    #[serde(skip)]
    pub causation: Option<String>,
    #[serde(skip)]
    pub actor: String,
}

/// 一条「意图到达」的事实：id 由写口发，时刻取行的时刻。
pub fn intent_received_event(row: &IntentRow, event_id: &str) -> crate::FactEvent {
    note_intent_received(&row.source);
    let mut row = row.clone();
    row.event_id = event_id.to_string();
    let at = row.at;
    let mut event = crate::FactEvent::new(crate::EventPayload::IntentRecorded(row));
    event.event_id = Some(event_id.to_string());
    event.at = Some(at);
    event
}

/// 一批「已接手」的事实：每条自带因果——它接手的那条到达事件。
pub fn intent_triaged_events(
    arrivals: &[String],
    decision: &str,
    reason: &str,
    task_id: &str,
    actor: &str,
    at: DateTime<Utc>,
) -> Vec<crate::FactEvent> {
    intent_triaged_events_with_delivers(arrivals, decision, reason, task_id, "", actor, at)
}

/// 带交付物声明的一批接手事实：`decision=task` 时同时记下这件活交什么。
#[allow(clippy::too_many_arguments)]
pub fn intent_triaged_events_with_delivers(
    arrivals: &[String],
    decision: &str,
    reason: &str,
    task_id: &str,
    delivers: &str,
    actor: &str,
    at: DateTime<Utc>,
) -> Vec<crate::FactEvent> {
    arrivals
        .iter()
        .map(|arrival| {
            let mut event =
                crate::FactEvent::new(crate::EventPayload::IntentTriaged(IntentTriagedFact {
                    decision: decision.to_string(),
                    reason: reason.to_string(),
                    delivers: if decision == "task" {
                        delivers.to_string()
                    } else {
                        String::new()
                    },
                    task_id: task_id.to_string(),
                    causation: Some(arrival.clone()),
                    actor: actor.to_string(),
                }));
            event.at = Some(at);
            event
        })
        .collect()
}

/// 读「还没有人接手的意图」。
#[async_trait::async_trait]
pub trait IntentReader: Send + Sync {
    /// 按到达次序取最多 `limit` 条还没有接手的意图。
    ///
    /// 读不出来是 `Err`，不是空清单：把一次读失败读成「没有人说过话」，会让这一段
    /// 里的每一句都在下一拍被当成新到达，或者在下一拍之前一直没有人看见。
    async fn undispatched(&self, limit: i64) -> SFResult<Vec<IntentRow>>;

    /// 按事件 id 取回那一行。派生的任务要知道「这句话是谁说的、说给谁」——
    /// 它手上只有到达事件的 id（信封的因果）。
    ///
    /// 读不出来是 `Err`，找不到是 `Ok(None)`：两者分开，「库没答」不该读成
    /// 「这条意图不存在」。
    async fn by_event_id(&self, event_id: &str) -> SFResult<Option<IntentRow>>;

    /// How many arrivals currently have no triage/task fact. Implementations
    /// that can count without materialising rows override this; the default
    /// counts the rows returned by [`Self::undispatched`].
    async fn undispatched_count(&self) -> SFResult<u64> {
        self.undispatched(i64::MAX)
            .await
            .map(|rows| rows.len() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> IntentRow {
        IntentRow {
            event_id: "01INTENT0000000000000000A1".into(),
            idempotency_key: None,
            source: "chat".into(),
            said_by: "owner".into(),
            addressed_to: String::new(),
            text: "把这批门禁的归属改回它判的那个对象".into(),
            parent: None,
            session: None,
            model_text: None,
            at: Utc::now(),
        }
    }

    /// 载荷与还原是同一个形状：读面不再自己拼键名，两边写着同一组键。
    #[test]
    fn a_row_survives_its_own_attributes() {
        let original = row();
        let back = IntentRow::from_attributes(
            original.event_id.clone(),
            &original.attributes(),
            original.at,
        )
        .expect("a recorded row is readable");
        assert_eq!(back, original);
    }

    /// 没有正文的载荷不是一条意图：读回来 `None` 而不是一条空话。
    #[test]
    fn a_row_without_its_own_words_is_not_an_intent() {
        assert!(IntentRow::from_attributes(
            "01INTENT0000000000000000A2".into(),
            &serde_json::json!({"source": "chat"}),
            Utc::now(),
        )
        .is_none());
    }

    /// 构造器只补时刻；事件 id 由写口发，构造器不替它铸一个。
    #[test]
    fn the_constructor_leaves_the_id_to_the_writer() {
        let made = IntentRow::new("a2a", "u1", "", "写回来", None);
        assert_eq!(made.event_id, "");
        assert_eq!(made.source, "a2a");
        assert_eq!(made.said_by, "u1");
        assert_eq!(made.text, "写回来");
    }

    /// 接手事实的因果就是那条到达事件；任务 id 落在载荷里。
    #[test]
    fn a_triage_points_at_the_arrival_it_handled() {
        let events = intent_triaged_events(
            &["01ARRIVED".to_string()],
            "task",
            "派成了活",
            "task-7",
            "conversation",
            Utc::now(),
        );
        assert_eq!(events.len(), 1);
        match &events[0].payload {
            crate::EventPayload::IntentTriaged(fact) => {
                assert_eq!(fact.task_id, "task-7");
                assert_eq!(fact.causation.as_deref(), Some("01ARRIVED"));
            }
            other => panic!("{}", other.kind()),
        }
    }

    /// task 接手事实带着交付物声明，talk 不留交付物。
    #[test]
    fn a_task_triage_carries_its_deliverable_and_a_talk_triage_does_not() {
        let task = intent_triaged_events_with_delivers(
            &["01ARRIVED".to_string()],
            "task",
            "派成了活",
            "task-8",
            "change",
            "conversation",
            Utc::now(),
        );
        match &task[0].payload {
            crate::EventPayload::IntentTriaged(fact) => assert_eq!(fact.delivers, "change"),
            other => panic!("{}", other.kind()),
        }
        let talk = intent_triaged_events_with_delivers(
            &["01ARRIVED".to_string()],
            "talk",
            "只是问一句",
            "",
            "change",
            "conversation",
            Utc::now(),
        );
        match &talk[0].payload {
            crate::EventPayload::IntentTriaged(fact) => assert_eq!(fact.delivers, ""),
            other => panic!("{}", other.kind()),
        }
    }

    /// 到达事实用的是写口给的 id，而不是从内容里再推一个。
    #[test]
    fn the_received_event_keeps_the_id_the_writer_gave() {
        let event = intent_received_event(&row(), "01WRITER000000000000000001");
        assert_eq!(
            event.event_id.as_deref(),
            Some("01WRITER000000000000000001")
        );
        match &event.payload {
            crate::EventPayload::IntentRecorded(row) => {
                assert_eq!(row.event_id, "01WRITER000000000000000001");
            }
            other => panic!("{}", other.kind()),
        }
    }
    /// Every registered source keeps its name; a producer outside the table is
    /// counted as unattributed rather than becoming a new series.
    #[test]
    fn a_registered_source_keeps_its_label_and_an_unknown_one_is_unattributed() {
        for spec in REGISTERED_INTENT_SOURCES {
            assert_eq!(intent_source_label(spec.name), spec.name);
        }
        assert_eq!(intent_source_label("outward:rust"), "outward:rust");
        assert_eq!(intent_source_label("mystery-adapter"), "unattributed");
        assert_eq!(intent_source_label(""), "unattributed");
    }
}
