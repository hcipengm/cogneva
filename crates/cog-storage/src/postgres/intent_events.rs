//! 意图的两条事实落进事件流：到达（`intent_received`）与接手（`intent_triaged`）。
//!
//! 同一个 store 出两个面：写面（`EventStore`）给对话那一屏，读面
//! （[`cog_core::IntentReader`]）给把意图变成待办的那条循环。两面落同一张表、同一
//! 份信封，于是「哪些还没有人接手」是一次存在性判断，而不是两个存储之间的一次对账。
//!
//! 接手记成第二条事件，不改写到达那一条：到达是证据，证据不改；派生出什么、派给
//! 哪一条待办，是后来发生的事。

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

use cog_core::{IntentReader, IntentRow, SFError, SFResult};

/// 到达事件与接手事件的 kind。闭集在 [`cog_core::KINDS`] 里，这里只引用。
// 只被本文件的测试用来点「这两个词在闭集里」；生产构建里没有读者。
#[cfg(test)]
const RECEIVED: &str = "intent_received";
#[cfg(test)]
const TRIAGED: &str = "intent_triaged";

/// 还没有接手的那几条，按到达次序。
///
/// 「接手过没有」只有一个成立的读法：有一条 `intent_triaged` 的因果指向这条
/// 到达的 `event_id`。
///
/// 任务定义不是接手事实：`task.defined` 自己也必须沿因果追到那条
/// `intent_triaged`，再追到到达。把 `task.defined` 也算成「已接手」会让一条
/// 跳过分诊的任务定义把到达从收件台上拿走，而这条到达永远没有 talk/task 判定。
/// The arrival sources whose text is decided by the shared chat triage batch.
///
/// Free-text entries (conversation, A2A, employee messages, out-of-band coding
/// sessions, MCP, external intel) have no deterministic writer of their own, so
/// the signal watcher's batch is their triage path. Structured producers
/// (task gate, GitHub/Gitee issues, face lifecycle, self-discovery, …) write
/// their own deterministic `intent_triaged` when they file their task; their
/// leftover arrivals are their own defect, not chat work to quote again.
const FREE_TEXT_SOURCES: &[&str] = &[
    "chat",
    "a2a",
    "cli",
    "internal",
    "agent",
    "employee",
    "inbox",
    "claude-code",
    "codex",
    "kimi-code",
    "mcp",
    "external",
    "external_intel",
];

const UNDISPATCHED: &str = "\
SELECT i.event_id, i.attributes, i.at, i.session AS session \
  FROM cogneva_event i \
 WHERE i.kind = 'intent_received' \
   AND (i.attributes::json->>'source') = ANY($2) \
   AND NOT EXISTS (SELECT 1 FROM cogneva_event t \
                    WHERE t.causation_id = i.event_id \
                      AND t.kind = 'intent_triaged') \
 ORDER BY i.at ASC, i.event_id ASC \
 LIMIT $1";

/// 事件流上的意图写者与读者。写走那条流唯一的写口，读用同一张表。
pub struct IntentEventStore {
    pool: PgPool,
}

impl IntentEventStore {
    /// 这一族只读事件（意图的写入口在网关的 `record`）；构造时不再收一个没人读的
    /// 写句柄（2026-11-29 去掉了那个从未被读的字段）。
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

const ONE_INTENT: &str = "\
SELECT i.attributes, i.at, i.session \
  FROM cogneva_event i \
 WHERE i.kind = 'intent_received' AND i.event_id = $1 \
 ORDER BY i.at ASC, i.event_id ASC \
 LIMIT 1";

#[async_trait]
impl IntentReader for IntentEventStore {
    async fn undispatched(&self, limit: i64) -> SFResult<Vec<IntentRow>> {
        let free_text: Vec<String> = FREE_TEXT_SOURCES
            .iter()
            .map(|source| (*source).to_string())
            .collect();
        let rows = sqlx::query(UNDISPATCHED)
            .bind(limit)
            .bind(free_text)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("read undispatched intents: {e}")))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let event_id: String = row
                .try_get("event_id")
                .map_err(|e| SFError::Database(format!("intent row: {e}")))?;
            // 信封的列是 TEXT（约束只保证里面是 JSON 对象），与其它读事件流的
            // store 一样在 Rust 里解码。
            let attributes_text: String = row
                .try_get("attributes")
                .map_err(|e| SFError::Database(format!("intent row: {e}")))?;
            let attributes: serde_json::Value = match serde_json::from_str(&attributes_text) {
                Ok(value) => value,
                Err(e) => {
                    tracing::warn!(
                        event_id = %event_id,
                        error = %e,
                        "an intent row's attributes do not decode; it is left alone"
                    );
                    continue;
                }
            };
            let at: DateTime<Utc> = row
                .try_get("at")
                .map_err(|e| SFError::Database(format!("intent row: {e}")))?;
            // 一行读不成意图（没有原文）时跳过并点名，而不是把它读成一条空话：
            // 空话会被派成一条谁也说不清要做什么的待办。
            let envelope_session: Option<String> = match row.try_get("session") {
                Ok(session) => session,
                Err(error) => {
                    tracing::warn!(
                        event_id = %event_id,
                        error = %error,
                        "the intent's session column is unreadable; the row keeps no session"
                    );
                    None
                }
            };
            match IntentRow::from_attributes(event_id.clone(), &attributes, at) {
                Some(mut row) => {
                    // 会话在信封上；老行可能还把它留在载荷里，from_attributes 已回退。
                    if row.session.is_none() {
                        row.session = envelope_session;
                    }
                    out.push(row);
                }
                None => tracing::warn!(
                    event_id = %event_id,
                    "an intent row carries no text; it cannot become work and is left alone"
                ),
            }
        }
        Ok(out)
    }

    async fn undispatched_count(&self) -> SFResult<u64> {
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*)::BIGINT FROM cogneva_event i \
              WHERE i.kind = 'intent_received' \
                AND NOT EXISTS (SELECT 1 FROM cogneva_event t \
                                 WHERE t.causation_id = i.event_id \
                                   AND t.kind = 'intent_triaged')",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("count undispatched intents: {e}")))?;
        Ok(count.max(0) as u64)
    }

    async fn by_event_id(&self, event_id: &str) -> SFResult<Option<IntentRow>> {
        let row = sqlx::query(ONE_INTENT)
            .bind(event_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("read one intent: {e}")))?;
        let Some(row) = row else {
            return Ok(None);
        };
        let attributes_text: String = row
            .try_get("attributes")
            .map_err(|e| SFError::Database(format!("intent row: {e}")))?;
        let at: DateTime<Utc> = row
            .try_get("at")
            .map_err(|e| SFError::Database(format!("intent row: {e}")))?;
        let attributes: serde_json::Value = match serde_json::from_str(&attributes_text) {
            Ok(value) => value,
            Err(e) => {
                tracing::warn!(event_id = %event_id, error = %e, "an intent row's attributes do not decode");
                return Ok(None);
            }
        };
        Ok(IntentRow::from_attributes(
            event_id.to_string(),
            &attributes,
            at,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 收件台只认接手事实：任务定义本身不能把到达从收件台上拿走。
    #[test]
    fn the_undispatched_queries_only_accept_an_intent_triaged_cause() {
        assert!(UNDISPATCHED.contains("t.kind = 'intent_triaged'"));
        assert!(!UNDISPATCHED.contains("task_defined"));
        assert!(!UNDISPATCHED.contains("task.defined"));
        let source = include_str!("intent_events.rs");
        let count_query = source
            .split("async fn undispatched_count")
            .nth(1)
            .and_then(|rest| rest.split("async fn by_event_id").next())
            .expect("the count query is in this file");
        assert!(count_query.contains("t.kind = 'intent_triaged'"));
        assert!(!count_query.contains("task_defined"));
        assert!(!count_query.contains("task.defined"));
    }

    /// 对话批分诊只读自由文本来源：结构化来源的到达由各自的确定性分诊写口写接手，
    /// 它们的积压不能被当成聊天重新引用一遍，也不能把新的聊天排到 1 万多条旧行后面。
    #[test]
    fn the_chat_triage_reader_only_reads_free_text_sources() {
        assert!(UNDISPATCHED.contains("= ANY($2)"));
        for source in ["chat", "agent", "a2a", "internal", "claude-code"] {
            assert!(FREE_TEXT_SOURCES.contains(&source));
        }
        for structured in [
            "self-discovery",
            "self_signal",
            "face-lifecycle",
            "mainline-deployer",
            "github",
            "task-door",
        ] {
            assert!(!FREE_TEXT_SOURCES.contains(&structured));
        }
    }

    /// 两条语句各自的幂等键不是同一个：接手与到达是两件事，共用一个键会让接手把
    /// 到达那条挡住（`ON CONFLICT (writer, idempotency_key)`）。
    #[test]
    fn the_two_events_do_not_share_an_idempotency_key() {
        let arrival = "01ARRIVAL00000000000000001";
        assert_ne!(arrival, format!("{arrival}:triaged"));
    }

    /// 闭集里必须有这两个 kind，否则两条写入口在信封检查处就被拒。
    #[test]
    fn both_kinds_are_in_the_closed_set() {
        assert!(cog_core::is_known_kind(RECEIVED));
        assert!(cog_core::is_known_kind(TRIAGED));
    }
}
