//! principle: feedback_the_unit_of_work_is_the_batch_not_the_turn
//! 开工事件：一条 `round_opened`，载荷是这一批的 id 清单。
//!
//! 与带外那一版写的是**同一张表、同一种形状**：那边用一条 `INSERT`，这边用一句
//! 参数化的 SQL；两边把 `ledger_rev` / `code_rev` / `batch` 放在同样的三个键上，于是
//! 谁读都一样。两侧各写一套键名，就等于让「这一轮是什么」有两个答案。
//!
//! 「开着的轮」＝所有还没有配对 `round_closed` 的 `round_opened`。配对按轮次身份，
//! 不按时间远近猜；不同任务/批次可以同时开放，落地阶段才由单一合并写者串行。
//!
//! 读不到与「没有开着的轮」必须分得开：`open_rounds()` 查询失败时返回 `Err`，不返回
//! 空集合——把读失败读成「没人开工」，会让缺口判据随后永远为真。

use async_trait::async_trait;
use chrono::Utc;
use sqlx::{PgPool, Row};

use cog_core::{EventPayload, EventStore, RoundEvents, RoundOpened, SFError, SFResult};

/// 事件流的写入器，只认「一轮」这一种事实。落库走那条流唯一的写口。
pub struct RoundEventStore {
    pool: PgPool,
    store: std::sync::Arc<dyn EventStore>,
}

/// 所有开着的轮：没有配对 `round_closed` 的开工事件。
///
/// 轮次身份在信封的幂等键上：开工那条的键就是这一轮的名字（收工那条是
/// `<round>:closed`）。旧列 `subject_id` 在信封收敛（迁移 150）时退役了，
/// 而这一族的身份本来就没进载荷——它由写入口放在键上。
const OPEN_ROUNDS_SQL: &str = "\
SELECT o.idempotency_key AS round, o.ledger_rev, o.code_rev, \
       o.round_batch AS batch, \
       o.agent_id AS actor, o.at AS opened_at \
  FROM cogneva_event o \
 WHERE o.kind = 'round_opened' \
   AND NOT EXISTS (SELECT 1 FROM cogneva_event c \
                    WHERE c.kind = 'round_closed' \
                      AND c.idempotency_key = o.idempotency_key || ':closed') \
 ORDER BY o.at ASC, o.event_id ASC";

impl RoundEventStore {
    pub fn new(pool: PgPool, writer: impl Into<String>) -> Self {
        let store: std::sync::Arc<dyn EventStore> = std::sync::Arc::new(
            crate::postgres::event_log::EventLogStore::new(pool.clone(), writer),
        );
        Self { pool, store }
    }
}

async fn read_open_rounds_from<'e, E>(executor: E) -> SFResult<Vec<RoundOpened>>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    let rows = sqlx::query(OPEN_ROUNDS_SQL)
        .fetch_all(executor)
        .await
        .map_err(|e| SFError::Database(format!("read open rounds: {e}")))?;
    let mut rounds = Vec::with_capacity(rows.len());
    for row in rows {
        // 这一列是 `TEXT` 的生成列（迁移 128）：载荷里的 `batch` 按文本取出来，
        // 这里再按数组解析。老行里还可能有**双重编码**的形状（一段含数组的字符串），
        // 再解一层就读得回来——那段字节是真实发生过的开工记录，丢掉它等于把那些轮
        // 判成「没有清单」。
        let batch: Vec<String> = match row.try_get::<Option<String>, _>("batch") {
            Ok(Some(text)) => match serde_json::from_str::<Vec<String>>(&text) {
                Ok(items) => items,
                Err(_) => match serde_json::from_str::<String>(&text)
                    .ok()
                    .and_then(|inner| serde_json::from_str::<Vec<String>>(&inner).ok())
                {
                    Some(items) => items,
                    None => {
                        return Err(SFError::Database(
                            "round_opened carries a `batch` value that is not a JSON array \
                             of ids: a round whose batch reads as empty is indistinguishable \
                             from one that is finished"
                                .into(),
                        ))
                    }
                },
            },
            // 老行没有这一格：读成空清单会让「这一轮要做几条」答 0，而 0 条正是
            // 「做完了」的读数。所以这里报错，不答 0。
            Ok(None) => {
                return Err(SFError::Database(
                    "round_opened is missing its `batch` array: a round whose batch reads as \
                     empty is indistinguishable from one that is finished"
                        .into(),
                ))
            }
            Err(e) => return Err(SFError::Database(format!("read the batch column: {e}"))),
        };
        rounds.push(RoundOpened {
            round: row
                .try_get::<String, _>("round")
                .map_err(|e| SFError::Database(format!("read the round identity: {e}")))?,
            ledger_rev: row.try_get("ledger_rev").unwrap_or_default(),
            code_rev: row.try_get("code_rev").unwrap_or_default(),
            batch,
            actor: row.try_get("actor").unwrap_or_default(),
            at: row
                .try_get::<chrono::DateTime<Utc>, _>("opened_at")
                .map_err(|e| SFError::Database(format!("read the round opening time: {e}")))?,
        });
    }
    Ok(rounds)
}

#[async_trait]
impl RoundEvents for RoundEventStore {
    fn writer(&self) -> &str {
        self.store.writer()
    }

    async fn open(&self, round: &RoundOpened) -> SFResult<()> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| SFError::Database(format!("begin round open: {e}")))?;
        // 这一族的 id 由轮次身份派生：重放同一轮拿到同一个主键。
        let at = if round.at.timestamp() == 0 {
            Utc::now()
        } else {
            round.at
        };
        let event_id = event_id_for(&round.round);
        let fields =
            EventPayload::RoundOpened(round.clone()).envelope(&event_id, self.writer(), at);
        crate::postgres::event_log::append_on(&mut tx, &fields)
            .await
            .map_err(|e| SFError::Database(format!("round_opened: {e}")))?;
        tx.commit()
            .await
            .map_err(|e| SFError::Database(format!("commit round open: {e}")))
    }

    async fn close(&self, round: &str, actor: &str) -> SFResult<()> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| SFError::Database(format!("begin round close: {e}")))?;
        let opened_at: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
            "SELECT at FROM cogneva_event \
              WHERE kind = 'round_opened' AND idempotency_key = $1 \
              ORDER BY at ASC, event_id ASC LIMIT 1",
        )
        .bind(round)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| SFError::Database(format!("read the round to close: {e}")))?;
        if opened_at.is_none() {
            return Err(SFError::Validation(format!(
                "cannot close round {round}: it was never opened"
            )));
        }
        // 这一轮开了多久：从开工那条事件的 `at` 算。读不到就写 `None`
        // ——「不知道开了多久」与「开了 0 毫秒」是两句话。
        let elapsed_ms = opened_at.map(|at| (Utc::now() - at).num_milliseconds().max(0) as u64);
        let payload =
            EventPayload::RoundClosed(cog_core::contract::event_employee::RoundClosedFact {
                round: round.to_string(),
                actor: actor.to_string(),
                status: "closed".to_string(),
                elapsed_ms,
            });
        let event_id = event_id_for(&format!("{round}-closed"));
        let fields = payload.envelope(&event_id, self.writer(), Utc::now());
        crate::postgres::event_log::append_on(&mut tx, &fields)
            .await
            .map_err(|e| SFError::Database(format!("round_closed: {e}")))?;
        tx.commit()
            .await
            .map_err(|e| SFError::Database(format!("commit round close: {e}")))
    }

    async fn open_rounds(&self) -> SFResult<Vec<RoundOpened>> {
        read_open_rounds_from(&self.pool).await
    }
}

/// 事件 id 由这一轮的身份派生：重放得到同一个主键。
fn event_id_for(round: &str) -> String {
    let mut out = String::with_capacity(26);
    for ch in round.chars().filter(|c| c.is_ascii_alphanumeric()) {
        if out.len() == 26 {
            break;
        }
        out.push(ch.to_ascii_uppercase());
    }
    while out.len() < 26 {
        out.push('0');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_event_id_is_a_function_of_the_round_identity() {
        assert_eq!(event_id_for("r1"), event_id_for("r1"));
        assert_ne!(event_id_for("r1"), event_id_for("r2"));
    }

    #[test]
    fn the_event_id_is_always_the_envelope_width() {
        crate::postgres::assert_envelope_width(event_id_for);
    }
}
