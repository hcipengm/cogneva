//! PostgreSQL-backed ledger of LLM calls that were deliberately not made.
//!
//! The token ledger answers "who burned how much" and it can only ever hold the
//! calls that happened. A call site that was skipped and a call site that
//! stopped being reached are therefore the same row on that table — none — and
//! the two want opposite repairs. This is the other half of the account: the
//! saving, written where the decision to save is taken.
//!
//! **It is not a column on the usage ledger, and it must not become one.** A
//! skipped call produces no usage row by construction, so a verdict column
//! there would write "this was saved" onto a row that does not exist, which
//! reads as "this never happened". The two tables are joined by (stage, window)
//! at the reading end, which is what keeps a saving a saving.
//!
//! **It is not the realtime metric either.** `self_review_verdict_total` is the
//! in-process face a panel scrapes; it starts over at zero on every rollout and
//! is dropped with the scrape retention, so a question asked after a restart
//! ("was this review ever settled last week, or did the call site go away")
//! cannot be answered from it. The two faces carry the same `stage` label and
//! the same word (`reason` here, `decided_by` there) on purpose: they name one
//! cell of the account, read on two clocks.
//!
//! Written by whichever process makes the decision (`cog-collaboration`, today
//! the main application), read by the verdict fold, which joins it against the
//! window's spend. Both are readers of the same database, not of each other.

use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

/// The savings recorded for one `(stage, reason)` over the window asked for.
///
/// `reason` is carried rather than folded into the count: the declared reasons
/// are a closed set that means different things — an upstream that never
/// answered, a stage deliberately outside the review's remit, a gate switched
/// off in this deployment — and a saving whose reason is not readable cannot be
/// told from one nobody decided.
///
/// **`skips` counts decisions, not calls, and the two are not equal.** One
/// skipped review saves the whole loop it did not enter — a critique and the
/// revision it may have asked for — so the calls behind one decision are one or
/// two depending on how the loop would have ended, which nothing here can know.
/// Multiplying by a fixed number would put a figure in the account that no
/// measurement produced; a reader that wants calls has to say how it got there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageSkip {
    pub stage: String,
    pub reason: String,
    pub skips: i64,
}

/// This store's schema, and the one a restore replays.
pub const DDL: &str = r#"
CREATE TABLE IF NOT EXISTS cog_llm_skip (
                id      UUID PRIMARY KEY,
                ts      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
                stage   TEXT NOT NULL,
                reason  TEXT NOT NULL,
                task_id TEXT
            )
;
ALTER TABLE cog_llm_skip ADD COLUMN IF NOT EXISTS task_id TEXT;
CREATE INDEX IF NOT EXISTS idx_cog_llm_skip_ts ON cog_llm_skip (ts);
"#;

/// PostgreSQL store for the saved-call ledger.
#[derive(Clone)]
pub struct LlmSkipStore {
    pool: PgPool,
    /// 事件流的写口；没接上时只写行（读切换之前两者并存）。
    events: Option<std::sync::Arc<dyn cog_core::EventStore>>,
}

/// The table. Named in the `cog_` family rather than the `gateway_` one because
/// the writer is not the gateway: the gateway is where every upstream call
/// converges, while a call that is never made has no reason to pass through it.
pub const SKIP_TABLE: &str = "cog_llm_skip";

impl LlmSkipStore {
    pub async fn connect(database_url: &str) -> anyhow::Result<Self> {
        let pool = PgPool::connect(database_url).await?;
        Ok(Self { pool, events: None })
    }

    /// 接上事件流：每一次「省下」同时落一条事实。
    pub fn with_events(mut self, events: std::sync::Arc<dyn cog_core::EventStore>) -> Self {
        self.events = Some(events);
        self
    }

    pub async fn init_schema(&self, schema: &dyn cog_core::SchemaRunner) -> anyhow::Result<()> {
        schema
            .apply_schema(DDL)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(())
    }

    /// Land one saving. The row's time is the database's `now()`, not the
    /// caller's clock: a window boundary is compared against this column, and a
    /// writer whose clock drifted would land its saving in a window the spend
    /// was never in — the one way to make a skip unreadable against its spend.
    pub async fn record(&self, record: &cog_core::LlmSkipRecord) -> anyhow::Result<()> {
        let now = chrono::Utc::now();
        sqlx::query(&format!(
            "INSERT INTO {SKIP_TABLE} (id, stage, reason, task_id) VALUES ($1, $2, $3, $4)"
        ))
        .bind(uuid::Uuid::new_v4())
        .bind(&record.stage)
        .bind(record.reason)
        .bind(record.task_id.as_deref())
        .execute(&self.pool)
        .await?;
        // 同一次「省下」也落一条事实：这段为什么没花钱，三面（花销/结局/拒绝）
        // 都答不出，只有它能答。没接写口时只写行——读切换之前两者并存。
        if let Some(events) = self.events.as_ref() {
            let mut event = cog_core::FactEvent::new(cog_core::EventPayload::LlmSkip(
                cog_core::contract::event_spend::LlmSkipFact {
                    stage: record.stage.clone(),
                    reason: record.reason.to_string(),
                    task_id: record.task_id.clone(),
                    at_millis: now.timestamp_millis(),
                },
            ));
            event.at = Some(now);
            events
                .append(event)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
        }
        Ok(())
    }

    /// The savings recorded over `[since, until)`, one line per
    /// `(stage, reason)`, ordered so two reads of the same window compare line
    /// for line.
    pub async fn skips_between(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> anyhow::Result<Vec<StageSkip>> {
        // 读切换：事实已在流上（写者与行同落），这里从流上折同一问。
        skips_between_from_stream(&self.pool, since, until).await
    }
}

/// 同一问，**从事件流算**：每个 `(stage, reason)` 在窗口里的条数。
pub async fn skips_between_from_stream(
    pool: &PgPool,
    since: DateTime<Utc>,
    until: DateTime<Utc>,
) -> anyhow::Result<Vec<StageSkip>> {
    // 不在 SQL 里 cast：读回来的就是那一列文本，按 JSON 在这里解。按某个键
    // **筛行**的写法一律走生成列（见 `a_payload_field_becomes_a_column...` 那道门）；
    // 这一句只取值、不筛，解在 Rust 侧即可。
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT attributes FROM cogneva_event \
          WHERE kind = 'llm_skip' AND at >= $1 AND at < $2",
    )
    .bind(since)
    .bind(until)
    .fetch_all(pool)
    .await?;
    let mut counts: std::collections::BTreeMap<(String, String), i64> = Default::default();
    for (attributes,) in rows {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&attributes) else {
            continue;
        };
        let text = |key: &str| {
            value
                .get(key)
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        *counts.entry((text("stage"), text("reason"))).or_default() += 1;
    }
    Ok(counts
        .into_iter()
        .map(|((stage, reason), skips)| StageSkip {
            stage,
            reason,
            skips,
        })
        .collect())
}

/// The savings recorded over `[since, until)`.
///
/// The query lives beside the table so both readers ask it the same way: the
/// verdict fold and the spend screen must agree about what a window saved, and
/// two hand-written statements are two chances to disagree.
pub async fn skips_between(
    pool: &PgPool,
    since: DateTime<Utc>,
    until: DateTime<Utc>,
) -> anyhow::Result<Vec<StageSkip>> {
    let rows = sqlx::query(&format!(
        r#"
        SELECT stage, reason, COUNT(*) AS skips
        FROM {SKIP_TABLE}
        WHERE ts >= $1 AND ts < $2
        GROUP BY stage, reason
        ORDER BY stage, reason
        "#
    ))
    .bind(since)
    .bind(until)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| StageSkip {
            stage: r.get("stage"),
            reason: r.get("reason"),
            skips: r.get("skips"),
        })
        .collect())
}

/// The sink the call sites write through.
///
/// The error is returned rather than logged and swallowed: a saving that
/// failed to land is indistinguishable from a call site that never skipped
/// anything, and the caller is the only place that still knows a skip
/// happened.
#[async_trait::async_trait]
impl cog_core::LlmSkipSink for LlmSkipStore {
    async fn record_skip(&self, record: &cog_core::LlmSkipRecord) -> cog_core::SFResult<()> {
        self.record(record)
            .await
            .map_err(|e| cog_core::SFError::Database(format!("skip record write failed: {e}")))
    }
}
