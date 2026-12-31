//! PostgreSQL-backed LLM token usage ledger.
//!
//! The gateway is the single point all LLM traffic converges on, which makes it
//! the only place per-call token consumption can be metered. Unlike the quota
//! crate's tenant-billing schema (keyed by user/workspace), this ledger records
//! infrastructure-level usage keyed by upstream+model: it answers "how many
//! tokens did we burn, where, and on what" without needing tenant context that
//! proxied calls do not carry.
//!
//! **This table is the single authoritative ledger for "who burned how much".**
//! Every metered call is also copied to two other places, and each exists for a
//! job this table cannot do well — but none of them is the place a spending
//! question is answered:
//!
//! - the Prometheus `llm_tokens_total` series is the realtime face the panels
//!   read. It lives inside the gateway process and is split per pod, so it
//!   starts over at zero on every gateway rollout and is dropped after the
//!   scrape retention; an answer that has to survive a restart cannot come from
//!   it;
//! - the ClickHouse `llm_usage` event is the high-throughput detail face, an
//!   append-only copy of the same row's attributes.
//!
//! A new reading of token spend must resolve to this ledger rather than adding
//! a fourth copy: three copies already disagree in ways a reader has to be told
//! about, and a fourth would only add a further opinion.
//!
//! One near-copy is deliberately *not* this ledger and must not be folded into
//! it: the quota middleware parses the inbound response's `usage.total_tokens`
//! to charge a tenant. It answers "how much should this caller pay", keyed by
//! user/workspace, and its number may be an estimate when the upstream reported
//! nothing at all. This table answers "what did this upstream serve", keyed by
//! upstream+model+actor, and only ever records the upstream's own reading or a
//! known zero — never an estimate. The two are allowed to disagree on the same
//! call, and the disagreement is not a defect on either side: they count at
//! different layers for different owners.
//!
//! Per-call rows are fine-grained but answered only by scanning a table that
//! grows forever, and a question asked repeatedly ("where did last Tuesday's
//! tokens go") should not make every reader scan it. So the ledger is also
//! folded for reads directly from the event stream, one row per actor × origin × upstream ×
//! protocol per closed hour. The fold is derived — every row in it can be recomputed from
//! this table — which is what makes it legitimate to run from a process that
//! restarts: a window rolled twice lands the same key with the same values, and
//! a window missed while the process was down is rolled on the next pass. The
//! rollup reads *through* this ledger; it is not a second place a spend reading
//! is decided.

use chrono::{DateTime, Utc};
use cog_core::{RefusalKind, UsageResult};
use sqlx::{PgPool, Row};

/// One row of the closed-window usage series: window bounds, the actor ×
/// origin × upstream × api_style key, four token counters, and the optional
/// cache-created count.
type UsageSeriesRow = (
    DateTime<Utc>,
    DateTime<Utc>,
    String,
    String,
    String,
    String,
    i64,
    i64,
    i64,
    i64,
    i64,
    Option<i64>,
);

/// The last measured quota window per upstream.
///
/// A measurement is not a usage row, so it does not belong in the ledger; but
/// it is also not a value the process may keep only in memory. The capacity
/// number here is re-derivable from the ledger whenever the boundary is known,
/// and the boundary is the one thing nothing else remembers once the upstream
/// starts serving again. Kept in its own table so that a restart resumes pacing
/// from the same window instead of silently dropping the bound -- a bound that
/// disappears on the next deploy is worse than no bound, because nothing in the
/// readings says it went away.
pub const WINDOW_TABLE: &str = "gateway_llm_window";

/// Inbound header a caller sets to name the environment a call is made from.
///
/// The ledger's other dimensions say what was called and who called it; this
/// one says where the call was made from, which is the only face that answers
/// "which environment burned these tokens". It rides a header rather than being
/// read off the caller's identity because the same component runs in more than
/// one environment: a table mapping names to environments would go stale the
/// moment a deployment moved, while the caller always knows where it is.
///
/// Defined in the contract layer rather than here, because the crates that set
/// it do not depend on the crate that reads it — spelled out in full at the
/// definition site.
pub use cog_core::LLM_ORIGIN_HEADER;

/// The ledger's environment vocabulary, its pacing evidence and its row shapes
/// live in the contract layer: the process that fills a row and the process
/// that owns the table are different crates, and neither may name the other.
pub use cog_core::contract::usage_ledger::{
    LlmOrigin, LlmUsageRecord, PaceEvidence, PaceUpstreamEvidence, SessionMoney, SessionSpend,
    StoredWindow, UpstreamWindowReading,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActorSpend {
    pub actor: String,
    /// Environment the calls were made from, one of [`LlmOrigin`]'s values.
    /// Carried beside `actor` rather than folded into it: the same component
    /// can call from more than one environment, and a reader asking "which
    /// environment burned this" needs it as its own axis.
    pub origin: String,
    pub upstream: String,
    /// Which face the request asked for. Not which numeric convention the row
    /// is in: the gateway reduces an OpenAI-shaped `prompt_tokens` by its
    /// cached count before recording it, so `tokens_input` is the uncached half
    /// of the prompt on every face and `tokens_input + tokens_cached` is the
    /// whole prompt. A reader may therefore sum across faces and compute one
    /// hit ratio; this column only says who asked.
    pub api_style: String,
    pub calls: i64,
    pub failed_calls: i64,
    pub tokens_input: i64,
    pub tokens_output: i64,
    pub tokens_cached: i64,
    /// The written half of the cache. Null when no call in the group reported
    /// it -- the OpenAI-compatible face never does, and neither did any row
    /// written before the column existed. Zero is a reading and must not be
    /// printed as a missing one; null is the missing one and must not be
    /// summed as a zero.
    pub tokens_cache_created: Option<i64>,
    pub avg_latency_ms: i64,
}

/// One rolled read: the spend, and the range of windows it was summed over.
#[derive(Debug, Clone)]
pub struct RolledSpend {
    /// Start of the oldest window summed, and end of the newest. Both are
    /// `None` — never one without the other — when no closed window fell inside
    /// the range that was asked for.
    ///
    /// Read out of the rollup rather than echoed from the arguments: only
    /// fully-contained windows are summed, so the range the rows cover is in
    /// general narrower than the range asked for, and a caller given only the
    /// second cannot tell "nothing was spent here" from "the fold has not
    /// reached here yet". Those two are the same shape of answer — an empty
    /// list — which is why the range that was actually read has to travel with
    /// it.
    pub covered_since: Option<DateTime<Utc>>,
    pub covered_until: Option<DateTime<Utc>>,
    pub rows: Vec<ActorSpend>,
}

/// One window of one `(actor, origin, upstream, protocol)` line, unsplit from
/// its window.
///
/// The same columns [`ActorSpend`] carries, plus the window they happened in.
/// Kept as its own type rather than as a tuple so that a caller cannot pair one
/// window's counts with another's timestamps by position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpendWindowRow {
    pub window_start: DateTime<Utc>,
    pub window_end: DateTime<Utc>,
    pub actor: String,
    pub origin: String,
    pub upstream: String,
    pub api_style: String,
    pub calls: i64,
    pub failed_calls: i64,
    pub tokens_input: i64,
    pub tokens_output: i64,
    pub tokens_cached: i64,
    /// Same three states as [`ActorSpend::tokens_cache_created`].
    pub tokens_cache_created: Option<i64>,
}

/// One rolled read left at window granularity: the rows, and the range the
/// windows they came from cover.
#[derive(Debug, Clone)]
pub struct WindowSeries {
    /// Oldest window start and newest window end present in the rows. Both are
    /// `None` — never one without the other — when no closed window fell inside
    /// the requested range, for the reason [`RolledSpend`] gives: an empty list
    /// answers "no spend" and "not covered yet" alike, and only the range tells
    /// them apart.
    pub covered_since: Option<DateTime<Utc>>,
    pub covered_until: Option<DateTime<Utc>>,
    pub rows: Vec<SpendWindowRow>,
}

/// One closed accounting window, `[start, end)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RollupWindow {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

/// The windows that are closed at `now` and not yet rolled, oldest first.
///
/// A window is rollable once it has ended, so the newest candidate ends at the
/// grid point at or before `now`. `last_end` is the end of the newest window
/// already in the rollup table, or `None` on a first run — in which case the
/// reach is bounded by `lookback_secs` rather than starting at the beginning of
/// the ledger, because the point of catch-up is the recent holes, not replaying
/// all history. Both bounds are on the window grid, so a rerun of an
/// already-rolled window produces the same `(start, end)` key: the fold's
/// idempotence rests on windows being a function of the grid, not of when a
/// process happened to look.
pub fn windows_to_roll(
    last_end: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    window_secs: i64,
    lookback_secs: i64,
) -> Vec<RollupWindow> {
    let w = window_secs.max(1);
    // Boundary of the currently-open window: the end of the newest closed one.
    let newest_end = now.timestamp() - now.timestamp().rem_euclid(w);
    let lowest = newest_end - lookback_secs.max(w);
    let mut start = match last_end {
        Some(end) => {
            let t = end.timestamp();
            let rem = t.rem_euclid(w);
            if rem == 0 {
                t
            } else {
                t + (w - rem)
            }
        }
        // Only a first run is bounded by the lookback; a run that has a starting
        // point folds everything after it, so a gap longer than the lookback is
        // filled rather than skipped.
        None => lowest,
    };
    let mut windows = Vec::new();
    while start + w <= newest_end {
        // `from_timestamp` only fails outside the representable range, which a
        // window derived from "now" is not.
        let (Some(s), Some(e)) = (
            DateTime::from_timestamp(start, 0),
            DateTime::from_timestamp(start + w, 0),
        ) else {
            break;
        };
        windows.push(RollupWindow { start: s, end: e });
        start += w;
    }
    windows
}

/// The windows just below `first_folded`, oldest first, down to `floor`.
///
/// This store's schema, and the one a restore replays.
///
/// One text because the list has an order: the ledger's additive columns are
/// meaningless without its table, and the rollup's guarded block inspects a
/// table it must find already there. The table names are spelled inline — a
/// const string cannot fold another const into itself — and the test below
/// keeps those spellings and the [`LEDGER_TABLE`]/[`WINDOW_TABLE`]/
/// [`LEDGER_TABLE`] constant from drifting apart.
///
/// The two partial indexes name a word from the ledger's closed sets. A partial
/// index on a spelling no row carries is invisible: it is never chosen, so the
/// reads it was added to make cheap fall back to a sequential scan, and the only
/// sign is that a reading got slow again.
const DDL_TEMPLATE: &str = r#"
-- One row per upstream **and window length**, not one per measurement: the
-- pacer only ever acts on the newest window it has an observation for, and a
-- history of stale boundaries would make "which one is in force" a question the
-- reader has to answer. The window length belongs in the key because an
-- upstream can enforce nested cycles at once — a five-hour limit and a weekly
-- one — and both measurements are true at the same time. Keyed by upstream
-- alone the second measurement overwrites the first, and the pacer is left
-- with whichever limit happened to refuse last.
CREATE TABLE IF NOT EXISTS gateway_llm_window (
    upstream        TEXT NOT NULL,
    window_secs     BIGINT NOT NULL,
    boundary_unix   BIGINT NOT NULL,
    capacity_tokens BIGINT NOT NULL,
    source          TEXT NOT NULL,
    measured_at     TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (upstream, window_secs)
);
-- The instant the upstream said its quota returns, kept apart from
-- `boundary_unix`: the boundary is what pacing anchored on, and it can be a
-- resume bounded from above rather than anything the upstream stated. NULL is
-- "it named no instant", which is the shape measured on 2026-10-19; filling it
-- with the boundary would turn "nobody said" into "it said exactly this".
ALTER TABLE gateway_llm_window ADD COLUMN IF NOT EXISTS declared_reset_unix BIGINT;
-- Retire the rows the `/usages` probe wrote before 2026-12-24: they stored the
-- endpoint's percentage limit (`"limit": "100"` = 100%) as `capacity_tokens`.
-- That was never a measurement; the endpoint now supplies boundary evidence
-- only and measured rows land under `usages_endpoint_measured`, so the old
-- spelling is never written again. Conditional so the steady-state start only
-- reads the table and takes no write lock.
DO $retire$
BEGIN
    IF EXISTS (SELECT 1 FROM gateway_llm_window WHERE source = 'usages_endpoint') THEN
        DELETE FROM gateway_llm_window WHERE source = 'usages_endpoint';
    END IF;
END
$retire$;
-- Installs that predate the window length being part of the key carry a
-- primary key on `upstream` alone, which silently forbids a second ruler.
DO $mig$
BEGIN
    IF EXISTS (
        SELECT 1 FROM pg_constraint
        WHERE conrelid = 'gateway_llm_window'::regclass AND contype = 'p'
          AND pg_get_constraintdef(oid) NOT LIKE '%window_secs%'
    ) THEN
        ALTER TABLE gateway_llm_window DROP CONSTRAINT gateway_llm_window_pkey;
        ALTER TABLE gateway_llm_window
            ADD PRIMARY KEY (upstream, window_secs);
    END IF;
END
$mig$;
"#;

/// The schema this store owns.
pub fn ddl() -> String {
    DDL_TEMPLATE.to_string()
}

#[derive(Clone)]
pub struct LlmUsageStore {
    pool: PgPool,
}

impl LlmUsageStore {
    pub async fn connect(database_url: &str) -> anyhow::Result<Self> {
        let pool = PgPool::connect(database_url).await?;
        Ok(Self { pool })
    }

    /// 借一个已经连上的池。同一个库上再开一个池只为了读一张表，等于给一次
    /// 读配一套连接预算——调用方手里已经有池时就该用这一条。
    pub fn from_pool(pool: PgPool) -> Self {
        Self { pool }
    }

    /// 借出池本身，给同一个库上另一件要写/删的事用（保留期清扫就是一件）：
    /// 再开一个池等于给一件事配一套连接预算。
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Auto-create every table, column and index this store owns.
    ///
    /// The statements themselves are [`ddl`]: a restore replays that same list
    /// instead of keeping a second copy of the schema that only it would run.
    pub async fn init_schema(&self, schema: &dyn cog_core::SchemaRunner) -> anyhow::Result<()> {
        schema
            .apply_schema(&ddl())
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(())
    }

    /// Everything a window pacer needs about one upstream, read in one pass.
    ///
    /// `burned_window_tokens` is the **capacity** reading: what this upstream
    /// served in the window that ended at its wall. An upstream that refuses
    /// with "you have reached this cycle's limit" has just proved that this sum
    /// is at or below what its plan allows — measured, not claimed. What the
    /// current window has used so far is asked separately
    /// ([`Self::spent_since`]) because its starting instant is what this read
    /// computes.
    ///
    /// `last_quota_refusal_unix` is when the allowance ran out, taken from the
    /// row's own classification rather than guessed from a gap in traffic: only
    /// a `quota_cycle` refusal says the allowance is spent, while an
    /// `entitlement` refusal says the capacity never existed — pacing against
    /// the latter would spread a quota that will never arrive. It is `None` for
    /// rows written before the classification column existed, and then there is
    /// no capacity reading either: `burned_window_tokens` is 0 because nothing
    /// was measured, and the newest successful call is not a substitute for a
    /// boundary. It only says where serving stopped, which is equally true of an
    /// upstream that was throttled and of one nobody called.
    ///
    /// `last_resume_unix` is the reset observation for upstreams that name no
    /// instant: serving cannot resume while a window is spent, so the first
    /// success after each wall bounds when that quota returned. The newest of
    /// those is the phase anchor — window starts repeat from it — and it is
    /// still the anchor while the most recent wall has no success after it yet.
    /// It is not the last success: that one may be days old and says nothing
    /// about the boundary.
    pub async fn upstream_window(
        &self,
        upstream: &str,
        window_secs: u64,
    ) -> anyhow::Result<UpstreamWindowReading> {
        let ok_word = UsageResult::Ok.as_str();
        let wall_word = RefusalKind::QuotaCycle.as_str();
        let row = sqlx::query(
            r#"
            WITH ok AS (
                SELECT at, input_tokens + output_tokens AS tokens
                FROM cogneva_event
                WHERE kind = 'llm_call' AND upstream_name = $1 AND call_result = $3
            ),
            last AS (SELECT MAX(at) AS at FROM ok),
            walls AS (
                SELECT at
                  FROM cogneva_event
                 WHERE kind = 'llm_call' AND upstream_name = $1
                   AND refusal_kind = $4
            ),
            -- 这一格必须叫 at：下面两处把它与别的 CTE 的 at 直接比较（`w.at`），
            -- 起名 ts 会让整句在真库上红成「column w.at does not exist」——而那正是
            -- 「读窗口」这一步，配速会读成没有边界。
            wall AS (SELECT MAX(at) AS at FROM walls),
            -- The latest resume is the first success after the newest wall
            -- that has a success after it -- not after the newest wall as
            -- such, which keeps the previous cycle's resume available while
            -- the current wall has none. A wall has a success after it
            -- exactly when it sits before the last success, so the wall set
            -- collapses to its newest such row once, and the answer is the
            -- first success above it. Pairing every wall with every success
            -- instead (the obvious way to write "one resume per wall, take
            -- the latest") re-materialised the whole success list per wall:
            -- 223 ms over 13.5k successes x 112 walls on 2026-10-22, and it
            -- grows with each cycle because walls only accumulate.
            last_answerable_wall AS (
                SELECT MAX(w.at) AS at
                  FROM walls w
                 WHERE w.at < (SELECT at FROM last)
            ),
            resumes AS (
                SELECT MIN(o.at) AS at
                  FROM ok o, last_answerable_wall w
                 WHERE o.at > w.at
            )
            SELECT
                -- FLOOR, not a bare cast: a cast rounds to the nearest second,
                -- so a row in the second half of a second came back stamped
                -- after itself. A reader that sums from that instant then
                -- starts *after* the row it was told about and loses it —
                -- `spent_since` dropped the newest success half the time,
                -- which reads as a window that served nothing.
                (SELECT FLOOR(EXTRACT(EPOCH FROM at))::BIGINT FROM last) AS last_ok_unix,
                (SELECT FLOOR(EXTRACT(EPOCH FROM at))::BIGINT FROM wall) AS last_quota_refusal_unix,
                -- The latest instant serving resumed after a wall bounds when
                -- that window's quota returned. An upstream that names no
                -- reset (kimi's weekly 403 names only the window's length)
                -- leaves no other observation of it, and the wall itself is
                -- not one: the allowance can run out on the window's first
                -- day.
                (SELECT FLOOR(EXTRACT(EPOCH FROM MAX(at)))::BIGINT
                   FROM resumes) AS last_resume_unix,
                -- Measured around the refusal, and only around it: that row is
                -- the one observation of the allowance running out. There is no
                -- fallback to the last success — that instant only says where
                -- serving stopped, so a sum around it would be a capacity
                -- nobody measured. Without a wall the reading is 0, which the
                -- caller reads as "nothing measured" because the boundary is
                -- NULL in the same row.
                COALESCE(
                    (SELECT SUM(o.tokens) FROM ok o, wall w
                      WHERE w.at IS NOT NULL
                        AND o.at > w.at - make_interval(secs => $2)
                        AND o.at <= w.at),
                    0
                )::BIGINT AS burned_window_tokens
            "#,
        )
        .bind(upstream)
        .bind(window_secs as f64)
        .bind(ok_word)
        .bind(wall_word)
        .fetch_one(&self.pool)
        .await?;
        Ok(UpstreamWindowReading {
            last_ok_unix: row.get("last_ok_unix"),
            last_quota_refusal_unix: row.get("last_quota_refusal_unix"),
            last_resume_unix: row.get("last_resume_unix"),
            burned_window_tokens: row.get::<i64, _>("burned_window_tokens").max(0) as u64,
        })
    }

    /// Tokens this upstream served in `(since_unix, until_unix]`.
    ///
    /// The bounded form exists because a window's end can be known before the
    /// ledger holds a refusal that names it: an upstream tells us when its
    /// quota returns, and the tokens served before that instant are what the
    /// window allowed. Summing against a fixed upper bound also makes the
    /// number stable -- recomputed after the reset, it still counts the same
    /// window rather than sliding forward into the new one.
    pub async fn burned_between(
        &self,
        upstream: &str,
        since_unix: i64,
        until_unix: i64,
    ) -> anyhow::Result<u64> {
        self.burned_between_from_stream(upstream, since_unix, until_unix)
            .await
    }

    /// Durably remember an upstream's measured window.
    ///
    /// Overwrites the previous row: a newer boundary supersedes an older one,
    /// and keeping both would leave the pacing pass to pick. `measured_at` is
    /// refreshed so a reader can tell a window measured today from one measured
    /// two cycles ago.
    pub async fn record_window(&self, w: &StoredWindow) -> anyhow::Result<()> {
        sqlx::query(&format!(
            "INSERT INTO {WINDOW_TABLE}
                 (upstream, boundary_unix, window_secs, capacity_tokens, source,
                  declared_reset_unix, measured_at)
             VALUES ($1, $2, $3, $4, $5, $6, NOW())
             ON CONFLICT (upstream, window_secs) DO UPDATE SET
                 boundary_unix       = EXCLUDED.boundary_unix,
                 window_secs         = EXCLUDED.window_secs,
                 capacity_tokens     = EXCLUDED.capacity_tokens,
                 source              = EXCLUDED.source,
                 declared_reset_unix = EXCLUDED.declared_reset_unix,
                 measured_at         = NOW()"
        ))
        .bind(&w.upstream)
        .bind(w.boundary_unix)
        .bind(w.window_secs as i64)
        .bind(w.capacity_tokens as i64)
        .bind(&w.source)
        .bind(w.declared_reset_unix)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The window measurement last stored for one upstream and window length.
    ///
    /// Both parts name the row: the same upstream can enforce a five-hour and a
    /// weekly limit at once, and each has its own measured boundary and
    /// capacity. Asking by upstream alone would return whichever ruler was
    /// written last.
    pub async fn stored_window(
        &self,
        upstream: &str,
        window_secs: u64,
    ) -> anyhow::Result<Option<StoredWindow>> {
        let row = sqlx::query(&format!(
            "SELECT upstream, boundary_unix, window_secs, capacity_tokens, source,
                    declared_reset_unix
               FROM {WINDOW_TABLE} WHERE upstream = $1 AND window_secs = $2"
        ))
        .bind(upstream)
        .bind(window_secs as i64)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| StoredWindow {
            upstream: r.get("upstream"),
            boundary_unix: r.get("boundary_unix"),
            window_secs: r.get::<i64, _>("window_secs").max(0) as u64,
            capacity_tokens: r.get::<i64, _>("capacity_tokens").max(0) as u64,
            source: r.get("source"),
            declared_reset_unix: r.get("declared_reset_unix"),
        }))
    }

    /// Every window measurement this upstream has, shortest first.
    ///
    /// Shortest first is not cosmetic: a pacer that folds the members in this
    /// order keeps the short ruler as the tie-breaker when two rulers leave the
    /// same headroom, and the short ruler refills sooner, so the pair is
    /// decided on the answer that arrives first.
    pub async fn stored_windows(&self, upstream: &str) -> anyhow::Result<Vec<StoredWindow>> {
        let rows = sqlx::query(&format!(
            "SELECT upstream, boundary_unix, window_secs, capacity_tokens, source,
                    declared_reset_unix
               FROM {WINDOW_TABLE} WHERE upstream = $1 ORDER BY window_secs ASC"
        ))
        .bind(upstream)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| StoredWindow {
                upstream: r.get("upstream"),
                boundary_unix: r.get("boundary_unix"),
                window_secs: r.get::<i64, _>("window_secs").max(0) as u64,
                capacity_tokens: r.get::<i64, _>("capacity_tokens").max(0) as u64,
                source: r.get("source"),
                declared_reset_unix: r.get("declared_reset_unix"),
            })
            .collect())
    }

    /// Tokens this upstream served from `since_unix` onwards.
    ///
    /// Asked separately from [`Self::upstream_window`] because the instant to
    /// start from is only known after the capacity reading names the window's
    /// boundary — the same pass cannot answer both without being told a fact it
    /// is the one computing.
    pub async fn spent_since(&self, upstream: &str, since_unix: i64) -> anyhow::Result<u64> {
        self.spent_since_from_stream(upstream, since_unix).await
    }

    /// Tokens the whole ledger spent from `since_unix` onwards, in total and
    /// per actor.
    ///
    /// Every row counts, not only `result = 'ok'` ones, and the difference from
    /// [`Self::spent_since`] is the question, not an oversight. Pacing asks what
    /// an upstream *served* out of a window's quota, and there only a completed
    /// answer was served. A spend ceiling asks what was *sent*, and tokens the
    /// upstream answered and then dropped — a stream that died after the first
    /// frame, a call that came back an error carrying usage — were still
    /// produced on our account. Under a ceiling the two rows that carry no
    /// tokens at all are the refusal rows the gateway writes, so counting them
    /// costs nothing and excluding them would be a filter whose only effect is
    /// to under-report money already spent.
    ///
    /// Refusals land as rows with zero tokens, so a caller that only ever sees
    /// refusals reads zero rather than an error — the honest sum.
    pub async fn spend_by_actor_since(
        &self,
        since_unix: i64,
    ) -> anyhow::Result<(u64, std::collections::BTreeMap<String, u64>)> {
        self.spend_by_actor_since_from_stream(since_unix).await
    }

    /// 一次批量调用花掉的 token：按 `batch_id` 把同批的调用事实加起来。
    ///
    /// 「这 N 条一起打包花的钱」只有流答得出来：行上没有批号，而批号正是写入口在
    /// 同一次打包里盖的那一戳。读不到批号（这一批没落流）就是 `None`——0 会说
    /// 「这一批没花钱」，而它可能是「这一批没记录」。
    pub async fn tokens_by_batch(&self, batch_id: &str) -> anyhow::Result<Option<u64>> {
        let rows: Vec<(String, Option<i64>)> = sqlx::query_as(
            "SELECT batch_id_text AS batch, \
                    SUM(COALESCE(input_tokens, 0) + COALESCE(output_tokens, 0))::BIGINT AS tokens \
               FROM cogneva_event \
              WHERE kind = 'llm_call' AND batch_id_text = $1 \
              GROUP BY 1",
        )
        .bind(batch_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .first()
            .and_then(|(_, tokens)| tokens.map(|t| t.max(0) as u64)))
    }

    /// 同一个读数，**从事件流算**：读切换的第一条，按 kind 扫 `cogneva_event`。
    ///
    /// 与 `spend_by_actor_since` 并排存在一个切换周期：两个数在同一段时间上必须逐行
    /// 相等，相等之后才停掉写行的那一侧。它不是「另一个方便查的口子」——它是正本那一侧
    /// 的读数，行长那一侧是投影。
    ///
    /// 口径两处必须一致：`ok` 与拒绝的调用都计数（拒绝的 token 是 0），这与账本按行
    /// 求和是同一条。时间取 `at`（服务端时刻），与账本的 `ts` 同源。
    pub async fn spend_by_actor_since_from_stream(
        &self,
        since_unix: i64,
    ) -> anyhow::Result<(u64, std::collections::BTreeMap<String, u64>)> {
        let rows = sqlx::query(
            "SELECT agent_id AS actor,
                    COALESCE(SUM(
                        COALESCE((input_tokens)::BIGINT, 0)
                      + COALESCE((output_tokens)::BIGINT, 0)
                    ), 0)::BIGINT AS tokens
               FROM cogneva_event
              WHERE kind = 'llm_call'
                AND at >= to_timestamp($1::DOUBLE PRECISION)
              GROUP BY agent_id
              ORDER BY agent_id",
        )
        .bind(since_unix as f64)
        .fetch_all(&self.pool)
        .await?;
        let mut by_actor = std::collections::BTreeMap::new();
        let mut total = 0u64;
        for row in &rows {
            let tokens = row.get::<i64, _>("tokens").max(0) as u64;
            total = total.saturating_add(tokens);
            by_actor.insert(row.get::<String, _>("actor"), tokens);
        }
        Ok((total, by_actor))
    }

    /// Tokens spent over the whole folded record, split by `(upstream,
    /// api_style, actor)` and kind.
    ///
    /// The wire protocol is part of the key because one endpoint can answer on
    /// more than one face and the faces do not cache alike: an
    /// OpenAI-compatible face is served by the vendor's automatic prefix cache,
    /// an Anthropic face only caches what the request marks. Summing them under
    /// one upstream produces a hit share that names neither face, and that is
    /// the number a reader asks about when spending looks wrong.
    ///
    /// Readers of the metric face get their numbers from here rather than from
    /// a tally kept on the request path. The request path already wrote the row
    /// this came from; a second tally beside it would be a second book, and two
    /// books disagree the first time one of them is lost to a restart.
    ///
    /// Read from the fold rather than the per-call ledger because only a
    /// monotone total gives `max_over_time - min_over_time` one reading per
    /// window: a day-scoped sum resets at midnight, and an envelope across that
    /// reset measures the reset. A caller that wants a day differences the
    /// total across it.
    ///
    /// `failed_calls` is not filtered out for the same reason as
    /// [`Self::spend_by_actor_since`]: an upstream that answered and then
    /// dropped the stream still produced those tokens on our account.
    pub async fn spend_by_upstream_and_actor(
        &self,
    ) -> anyhow::Result<Vec<cog_core::UpstreamActorSpend>> {
        self.spend_by_upstream_and_actor_from_stream().await
    }

    /// 一段对话在账上花了多少，`None` 是「这一格里没有任何一行」。
    ///
    /// 跨整份账本而不是某一天：一段对话的合计是它自己的历史，跨过午夜也还是同一段
    /// 对话；按「今天」读会让一段横跨零点的会话在屏幕上从几千掉回几百，而它下面的
    /// 每一轮还都写着。
    ///
    /// 钱按币种分开，币种从价目名里取（`CNY@2026-11-05` → `CNY`）：两本价目是两个
    /// 数，这里不做汇率。没定价的调用单独计数——`money` 旁边那个不为零，`money`
    /// 就是下界而不是测量。
    ///
    /// 只数真的到了上游的行：被额度拒掉的那一发没有用量帧，也没有落到这里的会话
    /// 归属；它一个 token 都没花，漏掉它不改变任何合计。那段对话被拒过几次由拒绝
    /// 本身在发生的那一刻告诉屏幕。
    pub async fn spend_for_session(&self, session: &str) -> anyhow::Result<Option<SessionSpend>> {
        self.spend_for_session_from_stream(session).await
    }

    /// 一组任务各自花了多少 token。
    ///
    /// 按任务取而不是按窗口取：挣值的实际成本问的是「这些活一共花了多少」，
    /// 与它们横跨几个窗口无关。没花过钱的任务不出现在结果里（不是 0），调用方
    /// 因此能分开「花了 0」与「这笔账上看不到它」——后者是归因缺口，不是省下来的。
    ///
    /// `result` 不过滤：失败的上游调用照样烧掉了输入 token，把它排除会让实际
    /// 成本偏低，而成本绩效只会在这一侧虚高。
    pub async fn spend_by_task(&self, task_ids: &[String]) -> anyhow::Result<Vec<(String, u64)>> {
        self.spend_by_task_from_stream(task_ids).await
    }

    /// 从 `since_unix` 起按人汇总的花销，`(person, tokens)`。
    ///
    /// 一个人的花销有两处证据，两处都是**调用发生时就写下的**：调用方声明了
    /// 属主，行上就有 `owner_id`；调用是为某件任务做的，人就是提交这件任务的人。
    /// 第二种靠与任务表连一次，而不是让每个调用点再抄一遍名字——提交人对一件活
    /// 只写一次，抄在每次调用上就是同一个事实存两份，两份在有人漏抄时开始分叉。
    ///
    /// 花销为零的人不出现（不是 0）：读它的是一份会覆盖额度格子的投影，给图里
    /// 每个闲着的人都写一个 0，等于每天给每个人建一个格子。
    ///
    /// 连任务表那一支走 `LATERAL ... LIMIT 1`，不是普通 join：任务的定义是**按版
    /// 本追加**的，同一个 id 有多版，普通 join 会把那一行的 token 按版本数重复计
    /// ——格子里的数凭空变大，而「这个人今天花了多少」只会表现为他比实际更早被
    /// 拒。取 `rev` 最大的那一版，与 [`Self::task_attribution`] 用同一条规则，两
    /// 处才不会各认一个提交人。
    pub async fn spend_by_person_since(
        &self,
        since_unix: i64,
    ) -> anyhow::Result<Vec<(String, u64)>> {
        self.spend_by_person_since_from_stream(since_unix).await
    }

    /// 同一读数，**从事件流算**：按人汇总。
    ///
    /// 「算在谁头上」的口径三层，从最具体的那一条往下退：
    ///
    /// 1. 行上写了 `owner` 就用它——那是调用方自己声明的付款人（带身份的一次对话）；
    /// 2. 没写就看这一发落在哪一次尝试里：`task_attempt.person` 是派工那一刻写下的
    ///    工号，**座位不是人**——`squad:<任务>-<座位>` 会随任务生灭，按座位记账会让同
    ///    一个人在十件活里变成十个人；
    /// 3. 都没有才退到任务图里这条任务的提交人（`ORDER BY rev DESC`：最新一版，普通
    ///    join 会按版本数重复计数，而按人判预算只会表现为更早被拦）。
    ///
    /// 第二层用 `LATERAL ... LIMIT 1` 取这一发所在的那次尝试（`attempt_no` 最大，
    /// 窗口是 `started_at` 到 `ended_at`，未结束的尝试窗口开到此刻）。一次调用同时
    /// 落在两次尝试的窗口里只会算一次——窗口重叠时账不能被数两遍。
    pub async fn spend_by_person_since_from_stream(
        &self,
        since_unix: i64,
    ) -> anyhow::Result<Vec<(String, u64)>> {
        // 两次逐行 LATERAL 会把每个调用事件变成 2 次对分区事件的索引探针：
        // 2026-12-25 现网 3.4k 行当日调用要跑 68–100 s，而 4 个安全网关副本
        // 每分钟各跑一遍——DB 的常驻负载就从这里来。这里把归属拆成两次集合连接：
        // 尝试窗口先一次性连上（重叠窗口由 `DISTINCT ON (event_id)` 取最大
        // attempt_no，语义与原来的 `LATERAL ... ORDER BY attempt_no DESC LIMIT 1`
        // 相同），提交人只对涉及的 task_id 取一次最新定义（`DISTINCT ON`），
        // 不再对每个事件重算定义视图。层序仍是
        // 声明属主 → 尝试工号 → 任务提交人。
        let rows = sqlx::query(
            "WITH calls AS (
                 SELECT e.event_id, e.task_id, e.at, e.owner_name,
                        (COALESCE((e.input_tokens)::BIGINT, 0)
                       + COALESCE((e.output_tokens)::BIGINT, 0)) AS tokens
                   FROM cogneva_event e
                  WHERE e.kind = 'llm_call'
                    AND e.at >= to_timestamp($1::DOUBLE PRECISION)
             ),
             attempt_facts AS (
                 SELECT e.task_id,
                        (e.attr_attempt_no)::integer AS attempt_no,
                        e.seq AS event_seq, e.event_id,
                        e.attr_started_at AS started_at,
                        e.attr_ended_at AS ended_at,
                        e.attr_person AS person
                   FROM cogneva_event e
                  WHERE e.kind = 'task.attempted'
                    AND e.task_id IN (
                        SELECT DISTINCT task_id FROM calls WHERE task_id IS NOT NULL
                    )
             ),
             attempts AS (
                 SELECT task_id, attempt_no,
                        (array_agg(NULLIF(started_at, '')::timestamptz ORDER BY event_seq DESC, event_id DESC)
                         FILTER (WHERE NULLIF(started_at, '') IS NOT NULL))[1] AS started_at,
                        (array_agg(NULLIF(ended_at, '')::timestamptz ORDER BY event_seq DESC, event_id DESC)
                         FILTER (WHERE NULLIF(ended_at, '') IS NOT NULL))[1] AS ended_at,
                        (array_agg(NULLIF(person, '') ORDER BY event_seq DESC, event_id DESC)
                         FILTER (WHERE NULLIF(person, '') IS NOT NULL))[1] AS person
                   FROM attempt_facts
                  WHERE task_id IS NOT NULL AND attempt_no IS NOT NULL
                  GROUP BY task_id, attempt_no
             ),
             attempted AS (
                 SELECT DISTINCT ON (c.event_id)
                        c.event_id, c.task_id, c.owner_name, c.tokens,
                        NULLIF(a.person, '') AS attempt_person
                   FROM calls c
                   LEFT JOIN attempts a
                     ON a.task_id = c.task_id
                    AND a.started_at IS NOT NULL
                    AND c.at >= a.started_at
                    AND (a.ended_at IS NULL OR c.at <= a.ended_at)
                  ORDER BY c.event_id, a.attempt_no DESC NULLS LAST
             ),
             latest_def AS (
                 SELECT DISTINCT ON (d.task_id)
                        d.task_id, NULLIF(d.submitted_by, '') AS submitted_by
                   FROM task_definition_read d
                  WHERE d.task_id IN (
                        SELECT DISTINCT task_id FROM calls WHERE task_id IS NOT NULL
                  )
                  ORDER BY d.task_id, d.rev DESC
             )
             SELECT person, SUM(tokens)::BIGINT AS tokens
               FROM (
                    SELECT COALESCE(NULLIF(e.owner_name, ''), e.attempt_person, d.submitted_by)
                               AS person,
                           e.tokens
                      FROM attempted e
                      LEFT JOIN latest_def d ON d.task_id = e.task_id
               ) s
              WHERE person IS NOT NULL
              GROUP BY person
              ORDER BY person",
        )
        .bind(since_unix as f64)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| {
                (
                    row.get::<String, _>("person"),
                    row.get::<i64, _>("tokens").max(0) as u64,
                )
            })
            .collect())
    }

    /// 从 `since_unix` 起，按「（人，角色）」汇总的花销，`(person, role, tokens)`。
    ///
    /// 一个人在同一天里可能做两件分工不同的活：上午当 planner、下午当 generator。
    /// 这两段的分工写在 `task_attempt.role` 上，人写在 `task_attempt.person` 上，同一
    /// 行上有两格，所以「这个人今天在哪种分工上花了多少」是一次分组，不是两次读。
    ///
    /// 每一发调用只算一次：先按时间窗把调用落到它那一次尝试（`attempt_no` 最大、
    /// `started_at` 到 `ended_at`）上，再按那一行的（人，角色）分组。窗口重叠时普通
    /// join 会把同一笔数进两行，而这里取 `LIMIT 1`。
    ///
    /// `role` 为空是读数：带外员工报的人形地址没有座位角色，那不是「角色没读到」。
    /// 没有人（`person` 为空）的尝试不出现——与按人那份同一个理由：读它的是一份覆盖
    /// 写的投影，替它编一个名字等于给不存在的人建格子。
    pub async fn spend_by_person_and_role_since(
        &self,
        since_unix: i64,
    ) -> anyhow::Result<Vec<(String, Option<String>, u64)>> {
        let rows = sqlx::query(
            "WITH calls AS (
                 SELECT e.event_id, e.task_id, e.at,
                        (COALESCE((e.input_tokens)::BIGINT, 0)
                       + COALESCE((e.output_tokens)::BIGINT, 0)) AS tokens
                   FROM cogneva_event e
                  WHERE e.kind = 'llm_call'
                    AND e.at >= to_timestamp($1::DOUBLE PRECISION)
             ),
             attempt_facts AS (
                 SELECT e.task_id,
                        (e.attr_attempt_no)::integer AS attempt_no,
                        e.seq AS event_seq, e.event_id,
                        e.attr_started_at AS started_at,
                        e.attr_ended_at AS ended_at,
                        e.attr_person AS person,
                        e.attr_role AS role
                   FROM cogneva_event e
                  WHERE e.kind = 'task.attempted'
                    AND e.task_id IN (
                        SELECT DISTINCT task_id FROM calls WHERE task_id IS NOT NULL
                    )
             ),
             attempts AS (
                 SELECT task_id, attempt_no,
                        (array_agg(NULLIF(started_at, '')::timestamptz ORDER BY event_seq DESC, event_id DESC)
                         FILTER (WHERE NULLIF(started_at, '') IS NOT NULL))[1] AS started_at,
                        (array_agg(NULLIF(ended_at, '')::timestamptz ORDER BY event_seq DESC, event_id DESC)
                         FILTER (WHERE NULLIF(ended_at, '') IS NOT NULL))[1] AS ended_at,
                        (array_agg(NULLIF(person, '') ORDER BY event_seq DESC, event_id DESC)
                         FILTER (WHERE NULLIF(person, '') IS NOT NULL))[1] AS person,
                        (array_agg(NULLIF(role, '') ORDER BY event_seq DESC, event_id DESC)
                         FILTER (WHERE NULLIF(role, '') IS NOT NULL))[1] AS role
                   FROM attempt_facts
                  WHERE task_id IS NOT NULL AND attempt_no IS NOT NULL
                  GROUP BY task_id, attempt_no
             ),
             attributed AS (
                 SELECT DISTINCT ON (c.event_id)
                        NULLIF(a.person, '') AS person, a.role, c.tokens
                   FROM calls c
                   JOIN attempts a
                     ON a.task_id = c.task_id
                    AND a.started_at IS NOT NULL
                    AND c.at >= a.started_at
                    AND (a.ended_at IS NULL OR c.at <= a.ended_at)
                  ORDER BY c.event_id, a.attempt_no DESC
             )
             SELECT person, role, SUM(tokens)::BIGINT AS tokens
               FROM attributed
              WHERE person IS NOT NULL
              GROUP BY person, role
              ORDER BY person, role",
        )
        .bind(since_unix as f64)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| {
                (
                    row.get::<String, _>("person"),
                    row.get::<Option<String>, _>("role"),
                    row.get::<i64, _>("tokens").max(0) as u64,
                )
            })
            .collect())
    }

    /// 从 `since_unix` 起，这些任务各自花掉的 token，`(task_id, tokens)`。
    ///
    /// 与 [`Self::spend_by_task`] 分开而不是加一个可选参数：那一份答的是「这件工作
    /// 到今天一共花了多少」（成本面），这一份答的是「它今天花了多少」（当日预算
    /// 格子）。两者的边界不同，混成一个参数会让调用方要读文档才知道自己该传什么。
    ///
    /// 没有花销的任务不出现，与按人的那份同一个理由：读它的是一份覆盖写的投影，
    /// 没出现的格子由调用方按自己知道的集合补 0，而不是由这里替它编。
    pub async fn spend_by_task_since(
        &self,
        task_ids: &[String],
        since_unix: i64,
    ) -> anyhow::Result<Vec<(String, u64)>> {
        self.spend_by_task_since_from_stream(task_ids, since_unix)
            .await
    }

    /// 同一读数，**从事件流算**：按任务汇总。
    ///
    /// 任务身份在载荷的 `task_id` 里（S39 的载荷就为这件事带上了它）。口径与账本
    /// 那条一致：两向 token 相加、拒绝的调用计 0、时间取服务端 `at`。
    pub async fn spend_by_task_since_from_stream(
        &self,
        task_ids: &[String],
        since_unix: i64,
    ) -> anyhow::Result<Vec<(String, u64)>> {
        if task_ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows = sqlx::query(
            "SELECT task_id AS task_id,
                    COALESCE(SUM(
                        COALESCE((input_tokens)::BIGINT, 0)
                      + COALESCE((output_tokens)::BIGINT, 0)
                    ), 0)::BIGINT AS tokens
               FROM cogneva_event
              WHERE kind = 'llm_call'
                AND task_id = ANY($1)
                AND at >= to_timestamp($2::DOUBLE PRECISION)
              GROUP BY 1
              ORDER BY 1",
        )
        .bind(task_ids)
        .bind(since_unix as f64)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| {
                (
                    row.get::<String, _>("task_id"),
                    row.get::<i64, _>("tokens").max(0) as u64,
                )
            })
            .collect())
    }

    /// 同一读数，**从事件流算**：按上游×协议×人，四列分别求和。
    ///
    /// 与账本那条的差别只有一处，而且是它必须保留的：`cache_created` 不包
    /// `COALESCE`——整组都没量到时它必须是 NULL 而不是 0。0 是一个读数（上游说
    /// 了零），NULL 是「这一组没人量过」，两种形状在度量面上走不同的路。
    pub async fn spend_by_upstream_and_actor_from_stream(
        &self,
    ) -> anyhow::Result<Vec<cog_core::UpstreamActorSpend>> {
        let rows = sqlx::query(
            "SELECT upstream_name  AS upstream,
                    api_style AS api_style,
                    agent_id AS actor,
                    COALESCE(SUM(COALESCE((input_tokens)::BIGINT, 0)), 0)::BIGINT  AS tokens_input,
                    COALESCE(SUM(COALESCE((output_tokens)::BIGINT, 0)), 0)::BIGINT AS tokens_output,
                    COALESCE(SUM(COALESCE((cached_tokens)::BIGINT, 0)), 0)::BIGINT AS tokens_cached,
                    SUM((cache_created_tokens)::BIGINT)::BIGINT AS tokens_cache_created
               FROM cogneva_event
              WHERE kind = 'llm_call'
              GROUP BY 1, 2, actor
              ORDER BY 1, 2, actor",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|row| cog_core::UpstreamActorSpend {
                upstream: row.get::<String, _>("upstream"),
                api_style: row.get::<String, _>("api_style"),
                actor: row.get::<String, _>("actor"),
                input: row.get::<i64, _>("tokens_input").max(0) as u64,
                output: row.get::<i64, _>("tokens_output").max(0) as u64,
                cached: row.get::<i64, _>("tokens_cached").max(0) as u64,
                cache_created: row
                    .get::<Option<i64>, _>("tokens_cache_created")
                    .map(|v| v.max(0) as u64),
            })
            .collect())
    }

    /// 从 `since_unix` 起按工作区汇总的花销，`(workspace_id, tokens)`。
    ///
    /// 一次调用属于哪个工作区，证据与「属于哪个人」是同一行：任务图里那条任务
    /// 记录着它跑在哪个租户里。调用方不声明工作区，任务行只写一次，所以这里连
    /// 一次任务表，而不是让每个调用点各抄一遍。
    ///
    /// 没有任务身份的调用不出现，而不是折进某个占位工作区：它不属于任何租户，
    /// 编一个 id 给它，会让那个「工作区」凭空长出一笔谁都不认的花销。
    ///
    /// 连任务表同样走 `LATERAL ... LIMIT 1`，理由与 [`Self::spend_by_person_since`]
    /// 相同：定义按版本追加，普通 join 会把同一件任务的 token 按版本数重复计，
    /// 而按租户判额度只会表现为它比实际更早被拦。工作区取最新一版上的那一列：
    /// 一件任务换过工作区的说法时，以最后一次写下的为准。
    pub async fn spend_by_workspace_since(
        &self,
        since_unix: i64,
    ) -> anyhow::Result<Vec<(String, u64)>> {
        self.spend_by_workspace_since_from_stream(since_unix).await
    }

    /// 同一读数，**从事件流算**：按工作区汇总。
    ///
    /// 工作区仍然只能从任务图取——事件里没有租户这一格，而「一次调用属于哪个工作区」
    /// 的证据本来就在任务行上。取法与账本那条一致：最新一版（`ORDER BY rev DESC`），
    /// 没有任务身份的调用不出现。
    pub async fn spend_by_workspace_since_from_stream(
        &self,
        since_unix: i64,
    ) -> anyhow::Result<Vec<(String, u64)>> {
        let rows = sqlx::query(
            "WITH calls AS (
                 SELECT e.task_id,
                        (COALESCE((e.input_tokens)::BIGINT, 0)
                       + COALESCE((e.output_tokens)::BIGINT, 0)) AS tokens
                   FROM cogneva_event e
                  WHERE e.kind = 'llm_call'
                    AND e.at >= to_timestamp($1::DOUBLE PRECISION)
             ),
             latest_def AS (
                 SELECT DISTINCT ON (d.task_id) d.task_id, d.workspace_id
                   FROM task_definition_read d
                  WHERE d.task_id IN (
                        SELECT DISTINCT task_id FROM calls WHERE task_id IS NOT NULL
                  )
                  ORDER BY d.task_id, d.rev DESC
             )
             SELECT d.workspace_id, SUM(c.tokens)::BIGINT AS tokens
               FROM calls c
               JOIN latest_def d ON d.task_id = c.task_id
              WHERE d.workspace_id IS NOT NULL
              GROUP BY d.workspace_id
              ORDER BY d.workspace_id",
        )
        .bind(since_unix as f64)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| {
                (
                    row.get::<String, _>("workspace_id"),
                    row.get::<i64, _>("tokens").max(0) as u64,
                )
            })
            .collect())
    }

    /// 今天这个人被自己的上限拒了几发，`(person, refusals)`。
    ///
    /// 只数 `refused_by_owner_budget` 且 `refused_scope = 'user'` 的行：结果词
    /// 一种、两级共用，只说「某个主体今天额度用完了」。不按级筛的话，租户上限
    /// 拒掉的一发也会记进这个人名下，于是这一列读不出「他自己的上限咬没咬到
    /// 人」——而这正是「该给他加额度」这个处置的判据。旁边那几种拒绝各有各的
    /// 格子与修法（任务自己的预算用完、配速、熔断），合在一起数会让读的人去抬
    /// 一个根本没碰过的上限。
    ///
    /// 这是花销汇总看不见的那一半：被拒的一发不花钱，所以一个整天被拒的人
    /// 在花销账上要么不出现，要么是一行 0——而 0 与「今天没来过」长得一模一样。
    /// 拒绝行是唯一记得「上限咬到了」的地方，这一读就是把它按主体摊开。
    ///
    /// 归属规则与 [`Self::spend_by_person_since`] 逐字相同（声明属主 → 这一发所在
    /// 那次尝试的工号 → 任务提交人）：两处各认各的，会出现「按 A 记了花销、按 B
    /// 数了拒绝」，而那张排行里同一行上的两个数会互相矛盾。
    pub async fn refusals_by_person_since(
        &self,
        since_unix: i64,
    ) -> anyhow::Result<Vec<(String, u64)>> {
        self.refusals_by_person_since_from_stream(since_unix).await
    }

    /// 今天这个租户被自己的上限拒了几发，`(workspace_id, refusals)`。
    ///
    /// 与按人那一份同一批行、同一个结果词，两处筛选各按自己这一级
    /// （`refused_scope = 'ws'`），折叠的那个域换成任务行上的工作区——这正是
    /// [`Self::spend_by_workspace_since`] 折叠的那个域。被拒的那一发自己带着
    /// `owner_id`（可能为空），租户身份只能从 `task_id` 连回任务图，与花销账
    /// 同一条规则。
    pub async fn refusals_by_workspace_since(
        &self,
        since_unix: i64,
    ) -> anyhow::Result<Vec<(String, u64)>> {
        self.refusals_by_workspace_since_from_stream(since_unix)
            .await
    }

    /// 今天整个平台花掉多少 token，一个数。
    ///
    /// 与按人、按租户那两份读的是同一张表，但**不按任何身份折叠**：没有提交人、
    /// 没有租户的后台工作（主线程、进化、评测）也在这一个数里。按人那一份天然
    /// 看不见它们——没有主体就没有那一行——所以「平台今天花了多少」问不出这个
    /// 数，只能问这里。
    ///
    /// 口径与那两份逐字相同（`tokens_input + tokens_output`，不含缓存命中）：
    /// 三个格子判的是同一本账，混进第三种口径会让「全局还剩多少」与「个人剩多少」
    /// 相加对不上，而这两个数正是操作者会并排看的那一对。
    pub async fn spend_total_since(&self, since_unix: i64) -> anyhow::Result<u64> {
        self.spend_total_since_from_stream(since_unix).await
    }

    /// 今天全局上限拒了几发。
    ///
    /// 与按人/按租户两份同一批行，筛的是 `refused_scope = 'global'`——结果词
    /// 一级一个，拒绝行自己记得是哪一级咬到的，所以这里不需要再折叠一次身份。
    pub async fn refusals_total_since(&self, since_unix: i64) -> anyhow::Result<u64> {
        self.refusals_total_since_from_stream(since_unix).await
    }

    /// 这件活算在谁头上、跑在哪个租户里，任务图里那一个答案。
    ///
    /// 判额度与记账读的是同一处：`spend_by_person_since` 把为任务做的调用算在提交
    /// 人头上，`spend_by_workspace_since` 算在任务行的那个工作区上；这里让判定也
    /// 拿到同样两个人。两处各认各的，会出现「按 A 记了花销、按 B 判了额度」——
    /// 被判的那个主体永远没花过，被记的那个从来没被拦过。
    ///
    /// 任务图里没有这件活才答 `None`。有的活但没写提交人、或工作区是空串，都是
    /// 「这一格没有主体」：空串在 `spend_by_workspace_since` 里被排除，判定这里
    /// 同样不许把它当成一个工作区。
    pub async fn task_attribution(
        &self,
        task_id: &str,
    ) -> anyhow::Result<Option<cog_core::TaskAttribution>> {
        self.task_attribution_from_stream(task_id).await
    }

    /// 同一窗口里**归不到任何一件任务**的用量合计。
    ///
    /// 这个数不属于任何一个项目，所以它不能并进哪个项目的成本；它要报出来，
    /// 是因为它量的是「成本里有多少看不到出处」。折成 0，成本绩效会把归因缺口
    /// 读成省钱。
    ///
    /// 「没有出处」有两种写法，两种都要算：
    ///
    /// - `task_id` 为空：调用方压根没声明在为谁干活；
    /// - `task_id` 写的是一次运行的 id（2026-10-26 之前全是 `ralph-pipeline-*`），
    ///   这个 id 在任务图里找不到对应的活。它看着像有身份，实际指向的是执行
    ///   这件事的那次运行，不是它花掉的钱该记的那件活——按「有 id」就当成已
    ///   归属，这些行会同时从项目成本和缺口里消失。2026-10-26 实测它们占全部
    ///   花销的 27%（1.17e8 / 4.27e8），是缺口里仅次于「没写身份」的那一桶。
    pub async fn unattributed_between(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> anyhow::Result<u64> {
        self.unattributed_between_from_stream(since, until).await
    }

    /// How the calls in `[since, until)` ended, one line per `(result,
    /// refusal_kind)`, ordered so two reads of the same range compare line for
    /// line after the biggest line.
    ///
    /// This is read off the per-call ledger, not the rollup, and that is the
    /// whole point: the fold answers "how many calls failed", the verdict
    /// columns answer "because of what". A range whose every attempt was
    /// refused before leaving the process lands a row here for each kind,
    /// which is what separates a dead pool from an idle one — on every other
    /// face both read as zero tokens.
    ///
    /// `refusal_kind` is coalesced to the empty string: a row that was not
    /// refused has no kind, and a NULL that reaches a reader as `"null"` is
    /// one more refusal reason nobody declared.
    pub async fn outcomes_between(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> anyhow::Result<Vec<cog_core::OutcomeCount>> {
        self.outcomes_between_from_stream(since, until).await
    }

    /// How many of the successful calls in `[since, until)` carried a usage
    /// reading, and what that reading found.
    ///
    /// The failure and refusal paths never got a body, so their rows are
    /// excluded rather than counted as unmetered: this read exists to say how
    /// far the token totals beside it can be trusted, and a refused call
    /// spends nothing rather than spending an unknown amount.
    ///
    /// Rows written before the column existed come back with an empty outcome
    /// rather than being dropped or guessed at: the window's denominator is
    /// still the number of successful calls, and a reader that left them out
    /// would report a share higher than the one that is true.
    pub async fn metering_between(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> anyhow::Result<Vec<cog_core::MeteringCount>> {
        self.metering_between_from_stream(since, until).await
    }

    /// The savings the call sites recorded in `[since, until)`.
    ///
    /// Read here rather than from [`crate::skip_store::LlmSkipStore`] because
    /// the reader that needs it already holds this store and asks its three
    /// questions in one place; the tables share one owner (this crate) and one
    /// database, so the join across them is a query, not a boundary crossing.
    pub async fn skips_between(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> anyhow::Result<Vec<cog_core::SkippedWorkLine>> {
        Ok(crate::skip_store::skips_between(&self.pool, since, until)
            .await?
            .into_iter()
            .map(|row| cog_core::SkippedWorkLine {
                stage: row.stage,
                reason: row.reason,
                skips: row.skips,
            })
            .collect())
    }

    /// The spend verdicts judged for windows inside `[since, until)`.
    ///
    /// One query with the projection's own read: two statements answering
    /// nearly the same question would drift, and the screen would then disagree
    /// with anything else that asked.
    pub async fn verdicts_between(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> anyhow::Result<Vec<cog_core::SpendVerdictLine>> {
        Ok(
            crate::spend_verdict::verdict_lines(&self.pool, since, until)
                .await?
                .into_iter()
                .map(|row| cog_core::SpendVerdictLine {
                    actor: row.actor,
                    verdict: row.verdict,
                    skip_reason: row.skip_reason,
                    windows: row.cells,
                    skips: row.skips,
                    tokens_input: row.tokens_input,
                    tokens_output: row.tokens_output,
                })
                .collect(),
        )
    }

    /// Whether a job has already put anything on the wire under this identity.
    ///
    /// This is the only question that turns "a task is running" into a reading,
    /// and it is asked before a paced refusal: refusing a job's later calls
    /// strands the tokens it already spent on the work in flight, so the pace
    /// may only hold a job at its start. Rows that name a refusal are not the
    /// job starting — nothing was sent — and counting them would let a paced
    /// job slip through on its own second attempt.
    pub async fn task_has_started(&self, task: &str) -> anyhow::Result<bool> {
        self.task_has_started_from_stream(task).await
    }

    /// A job's whole cost at a quantile, from `result = 'ok'` rows grouped by
    /// the job identity the caller declared.
    ///
    /// A pace that only compares the spend against a line cut by the clock
    /// starts a job whose remaining allowance is a fraction of what the job
    /// costs and strands that fraction mid-flight. The reserve is therefore a
    /// measured job size, and this is where it is measured — the task axis is
    /// what makes it possible at all. `None` when no job has completed inside
    /// the window (a fresh deployment, or a build that predates the column):
    /// no reading, so no reserve, which is the same fail-open the missing
    /// capacity reading gets.
    ///
    /// The answer is `(cost, jobs, oldest_unix)`. The window handed in is a
    /// parameter, not a measurement: a deployment three hours old asked for the
    /// last thirty days gets a percentile over three hours of work and a number
    /// of exactly the same shape as one over the full month. `jobs` is how many
    /// tasks stand behind it and `oldest_unix` is when the earliest of them ran,
    /// so a reader can see that the span it claims is not the span it has. Both
    /// come from the same subquery as the percentile, so none of the three can
    /// describe a different population than the others.
    pub async fn task_cost_quantile(
        &self,
        days: i64,
        quantile: f64,
    ) -> anyhow::Result<Option<(u64, u64, i64)>> {
        self.task_cost_quantile_from_stream(days, quantile).await
    }

    /// The window's token composition, grouped by `(actor, origin, upstream,
    /// api_style)`.
    ///
    /// This is the reader A1 promises: a spend question is answered from the
    /// ledger rather than from a running process's counters. It aggregates over
    /// `[since, until)` and returns one line per group, ordered so two reads of
    /// the same window are comparable line for line.
    ///
    /// Failed calls are counted but not netted out of the totals, so the caller
    /// can layer on `result` (a window of failures is not a window of silence).
    pub async fn usage_by_actor(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> anyhow::Result<Vec<ActorSpend>> {
        self.usage_by_actor_from_stream(since, until).await
    }

    /// 同一个窗口，**从事件流算**：行的读法在这里退休。
    ///
    /// 口径与行的读法逐条对齐：`failed_calls` 仍是「`result <> ok` 的调用」，
    /// `tokens_cache_created` 只要组里有一笔没报就是 NULL（不是 0），
    /// `avg_latency_ms` 只对报了时长的调用取平均。
    pub async fn usage_by_actor_from_stream(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> anyhow::Result<Vec<ActorSpend>> {
        let rows = sqlx::query(
            r#"
            SELECT agent_id AS actor,
                   COALESCE(usage_origin, 'unknown') AS origin,
                   COALESCE(upstream_name, '-') AS upstream,
                   COALESCE(api_style, '-') AS api_style,
                   COUNT(*) AS calls,
                   COUNT(*) FILTER (WHERE call_result IS DISTINCT FROM 'ok') AS failed_calls,
                   COALESCE(SUM(COALESCE(input_tokens, 0)), 0)::BIGINT  AS tokens_input,
                   COALESCE(SUM(COALESCE(output_tokens, 0)), 0)::BIGINT AS tokens_output,
                   COALESCE(SUM(COALESCE(cached_tokens, 0)), 0)::BIGINT AS tokens_cached,
                   CASE WHEN COUNT(*) > COUNT(cache_created_tokens) THEN NULL
                        ELSE SUM(cache_created_tokens)::BIGINT END
                                                        AS tokens_cache_created,
                   COALESCE(AVG(
                       (NULLIF(attributes, '')::jsonb ->> 'latency_ms')::BIGINT), 0
                   )::BIGINT                               AS avg_latency_ms
              FROM cogneva_event
             WHERE kind = 'llm_call' AND at >= $1 AND at < $2
             GROUP BY actor, usage_origin, upstream_name, api_style
             ORDER BY actor, usage_origin, upstream_name, api_style
            "#,
        )
        .bind(since)
        .bind(until)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|r| ActorSpend {
                actor: r.get("actor"),
                origin: r.get("origin"),
                upstream: r.get("upstream"),
                api_style: r.get("api_style"),
                calls: r.get("calls"),
                failed_calls: r.get("failed_calls"),
                tokens_input: r.get("tokens_input"),
                tokens_output: r.get("tokens_output"),
                tokens_cached: r.get("tokens_cached"),
                tokens_cache_created: r.get("tokens_cache_created"),
                avg_latency_ms: r.get("avg_latency_ms"),
            })
            .collect())
    }

    /// What the calls in `[since, until)` cost, grouped by
    /// `(actor, origin, upstream, api_style, price_book)`.
    ///
    /// Two sums travel together and neither can stand for the other:
    /// `SUM(cost_micros)` is the money, and `COUNT(cost_micros)` is how many
    /// calls it covers. The second is what keeps an unpriced range from reading
    /// as an inexpensive one — `SUM` over a group where every row is NULL is
    /// NULL, and `COUNT` says why. A caller that printed the first without the
    /// second would fold "no price list applies" into "cost nothing".
    ///
    /// `price_book` is in the grouping, so the rows of one upstream split at a
    /// price change instead of being summed into a number neither book
    /// produced.
    pub async fn priced_spend_between(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> anyhow::Result<cog_core::PricedSpend> {
        self.priced_spend_between_from_stream(since, until).await
    }

    /// 一台上游在某个窗口里被烧掉的 token，**从事件流算**。
    pub async fn burned_between_from_stream(
        &self,
        upstream: &str,
        since_unix: i64,
        until_unix: i64,
    ) -> anyhow::Result<u64> {
        let row: (i64,) = sqlx::query_as(
            "SELECT COALESCE(SUM(COALESCE(input_tokens,0) + COALESCE(output_tokens,0)), 0)::BIGINT \
               FROM cogneva_event \
              WHERE kind = 'llm_call' AND upstream_name = $1 AND call_result = 'ok' \
                AND at > to_timestamp($2::DOUBLE PRECISION) \
                AND at <= to_timestamp($3::DOUBLE PRECISION)",
        )
        .bind(upstream)
        .bind(since_unix as f64)
        .bind(until_unix as f64)
        .fetch_one(&self.pool)
        .await?;
        Ok(row.0.max(0) as u64)
    }

    /// 没有归属到任何一条已知任务的 token，**从事件流算**。
    pub async fn unattributed_between_from_stream(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> anyhow::Result<u64> {
        let row: (i64,) = sqlx::query_as(
            "SELECT COALESCE(SUM(COALESCE(input_tokens,0) + COALESCE(output_tokens,0)), 0)::BIGINT \
               FROM cogneva_event e \
              WHERE e.kind = 'llm_call' AND e.at >= $1 AND e.at < $2 \
                AND (e.task_id IS NULL \
                     OR NOT EXISTS (SELECT 1 FROM task_definition_read d \
                                     WHERE d.task_id = e.task_id))",
        )
        .bind(since)
        .bind(until)
        .fetch_one(&self.pool)
        .await?;
        Ok(row.0.max(0) as u64)
    }

    /// 一件活的花销记在谁头上（人、租户），**从事件流上最近一版的任务定义读**。
    pub async fn task_attribution_from_stream(
        &self,
        task_id: &str,
    ) -> anyhow::Result<Option<cog_core::TaskAttribution>> {
        let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT NULLIF(submitted_by, '') AS submitter, NULLIF(workspace_id, '') AS workspace_id \
               FROM task_definition_read WHERE task_id = $1 ORDER BY rev DESC LIMIT 1",
        )
        .bind(task_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(
            row.map(|(submitter, workspace_id)| cog_core::TaskAttribution {
                submitter,
                workspace_id,
            }),
        )
    }

    /// 按工作区的额度拒绝，自某时刻、按工作区计，**从事件流算**。
    pub async fn refusals_by_workspace_since_from_stream(
        &self,
        since_unix: i64,
    ) -> anyhow::Result<Vec<(String, u64)>> {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT workspace, COUNT(*)::BIGINT AS refusals FROM ( \
                 SELECT (SELECT d.workspace_id FROM task_definition_read d \
                          WHERE d.task_id = e.task_id \
                          ORDER BY d.rev DESC LIMIT 1) AS workspace \
                   FROM cogneva_event e \
                  WHERE e.kind = 'llm_call' \
                    AND e.at >= to_timestamp($1::DOUBLE PRECISION) \
                    AND e.call_result = 'refused_by_owner_budget' \
                    AND e.refused_scope = 'ws' \
             ) s WHERE workspace IS NOT NULL AND workspace <> '' \
             GROUP BY workspace ORDER BY workspace",
        )
        .bind(since_unix as f64)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(workspace, refusals)| (workspace, refusals.max(0) as u64))
            .collect())
    }

    /// 这件活开跑过没有（有过成功或失败的调用），**从事件流算**。
    pub async fn task_has_started_from_stream(&self, task: &str) -> anyhow::Result<bool> {
        let row: (bool,) = sqlx::query_as(
            "SELECT EXISTS( \
                 SELECT 1 FROM cogneva_event \
                  WHERE kind = 'llm_call' AND task_id = $1 \
                    AND call_result IN ('ok', 'error')) AS started",
        )
        .bind(task)
        .fetch_one(&self.pool)
        .await?;
        Ok(row.0)
    }

    /// 一件活的整本成本的分位数，**从事件流算**；样本是「任务 × 成功调用的总量」。
    pub async fn task_cost_quantile_from_stream(
        &self,
        days: i64,
        quantile: f64,
    ) -> anyhow::Result<Option<(u64, u64, i64)>> {
        let rows: Vec<(f64, i64, i64)> = sqlx::query_as(
            "SELECT PERCENTILE_CONT($2) WITHIN GROUP (ORDER BY total) AS cost, \
                    COUNT(*)::BIGINT AS jobs, \
                    COALESCE(EXTRACT(EPOCH FROM MIN(oldest))::BIGINT, 0) AS oldest_unix \
               FROM (SELECT task_id, \
                            SUM(COALESCE(input_tokens,0) + COALESCE(output_tokens,0))::BIGINT AS total, \
                            MIN(at) AS oldest \
                       FROM cogneva_event \
                      WHERE kind = 'llm_call' AND call_result = 'ok' \
                        AND task_id IS NOT NULL \
                        AND at > NOW() - make_interval(days => $1) \
                      GROUP BY task_id) jobs",
        )
        .bind(days as i32)
        .bind(quantile)
        .fetch_all(&self.pool)
        .await?;
        let Some((cost, jobs, oldest)) = rows.into_iter().next() else {
            return Ok(None);
        };
        if jobs == 0 {
            return Ok(None);
        }
        Ok(Some((cost.max(0.0) as u64, jobs.max(0) as u64, oldest)))
    }

    /// 按人的额度拒绝，自某时刻、按人计，**从事件流算**。
    ///
    /// 归人：先看调用行上的 owner，没有就取它挂的那条任务最近一版的提交人。
    /// 只数 `refused_by_owner_budget` 且 `refused_scope = user` 的那一格——工作区
    /// 那级是另一格，混进来会把一个没被动过的上限读成被顶穿了。
    pub async fn refusals_by_person_since_from_stream(
        &self,
        since_unix: i64,
    ) -> anyhow::Result<Vec<(String, u64)>> {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT person, COUNT(*)::BIGINT AS refusals FROM ( \
                 SELECT COALESCE(NULLIF(e.owner_name, ''), \
                                 (SELECT NULLIF(d.submitted_by, '') FROM task_definition_read d \
                                   WHERE d.task_id = e.task_id \
                                   ORDER BY d.rev DESC LIMIT 1)) AS person \
                   FROM cogneva_event e \
                  WHERE e.kind = 'llm_call' \
                    AND e.at >= to_timestamp($1::DOUBLE PRECISION) \
                    AND e.call_result = 'refused_by_owner_budget' \
                    AND e.refused_scope = 'user' \
             ) s WHERE person IS NOT NULL GROUP BY person ORDER BY person",
        )
        .bind(since_unix as f64)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(person, refusals)| (person, refusals.max(0) as u64))
            .collect())
    }

    /// 某窗口里调用怎么结束的，**从事件流算**。
    pub async fn outcomes_between_from_stream(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> anyhow::Result<Vec<cog_core::OutcomeCount>> {
        let rows: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT COALESCE(call_result, '') AS result, \
                    COALESCE(refusal_kind, '') AS refusal_kind, \
                    COUNT(*)::BIGINT AS calls \
               FROM cogneva_event \
              WHERE kind = 'llm_call' AND at >= $1 AND at < $2 \
              GROUP BY 1, 2 ORDER BY COUNT(*) DESC, 1, 2",
        )
        .bind(since)
        .bind(until)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(result, refusal_kind, calls)| cog_core::OutcomeCount {
                result,
                refusal_kind,
                calls,
            })
            .collect())
    }

    /// 成功调用里，上游到底报没报用量，**从事件流算**。
    pub async fn metering_between_from_stream(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> anyhow::Result<Vec<cog_core::MeteringCount>> {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT COALESCE(usage_outcome, '') AS outcome, \
                    COUNT(*)::BIGINT AS calls \
               FROM cogneva_event \
              WHERE kind = 'llm_call' AND at >= $1 AND at < $2 \
                AND call_result = 'ok' \
              GROUP BY 1 ORDER BY COUNT(*) DESC, 1",
        )
        .bind(since)
        .bind(until)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(outcome, calls)| cog_core::MeteringCount { outcome, calls })
            .collect())
    }

    /// 整本账自某时刻的成功 token，**从事件流算**。
    pub async fn spend_total_since_from_stream(&self, since_unix: i64) -> anyhow::Result<u64> {
        let row: (i64,) = sqlx::query_as(
            "SELECT COALESCE(SUM(COALESCE(input_tokens,0) + COALESCE(output_tokens,0)), 0)::BIGINT \
               FROM cogneva_event \
              WHERE kind = 'llm_call' AND call_result = 'ok' \
                AND at >= to_timestamp($1::DOUBLE PRECISION)",
        )
        .bind(since_unix as f64)
        .fetch_one(&self.pool)
        .await?;
        Ok(row.0.max(0) as u64)
    }

    /// 自某时刻被任何一级额度拒掉的调用数，**从事件流算**。
    pub async fn refusals_total_since_from_stream(&self, since_unix: i64) -> anyhow::Result<u64> {
        let row: (i64,) = sqlx::query_as(
            "SELECT COUNT(*)::BIGINT FROM cogneva_event \
              WHERE kind = 'llm_call' AND call_result LIKE 'refused%' \
                AND at >= to_timestamp($1::DOUBLE PRECISION)",
        )
        .bind(since_unix as f64)
        .fetch_one(&self.pool)
        .await?;
        Ok(row.0.max(0) as u64)
    }

    /// 一组任务各自花了多少 token，**从事件流算**（不设窗口：成本按活算，不按窗算）。
    pub async fn spend_by_task_from_stream(
        &self,
        task_ids: &[String],
    ) -> anyhow::Result<Vec<(String, u64)>> {
        if task_ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT task_id AS task_id, \
                    COALESCE(SUM(COALESCE(input_tokens,0) + COALESCE(output_tokens,0)), 0)::BIGINT \
               FROM cogneva_event \
              WHERE kind = 'llm_call' AND task_id = ANY($1) \
              GROUP BY 1 ORDER BY 1",
        )
        .bind(task_ids)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(task, tokens)| (task, tokens.max(0) as u64))
            .collect())
    }

    /// 一台上游自 `since` 起成功调用烧掉的 token，**从事件流算**。
    pub async fn spent_since_from_stream(
        &self,
        upstream: &str,
        since_unix: i64,
    ) -> anyhow::Result<u64> {
        let row: (i64,) = sqlx::query_as(
            "SELECT COALESCE(SUM(COALESCE(input_tokens,0) + COALESCE(output_tokens,0)), 0)::BIGINT \
               FROM cogneva_event \
              WHERE kind = 'llm_call' AND upstream_name = $1 AND call_result = 'ok' \
                AND at >= to_timestamp($2::DOUBLE PRECISION)",
        )
        .bind(upstream)
        .bind(since_unix as f64)
        .fetch_one(&self.pool)
        .await?;
        Ok(row.0.max(0) as u64)
    }

    /// 一段会话的花销，**从事件流算**；`None` 是这段会话没有调用。
    pub async fn spend_for_session_from_stream(
        &self,
        session: &str,
    ) -> anyhow::Result<Option<cog_core::SessionSpend>> {
        let rows: Vec<(i64, i64, i64, i64, i64)> = sqlx::query_as(
            "SELECT COUNT(*)::BIGINT,
                    COALESCE(SUM(COALESCE(input_tokens,0)),0)::BIGINT,
                    COALESCE(SUM(COALESCE(cached_tokens,0)),0)::BIGINT,
                    COALESCE(SUM(COALESCE(output_tokens,0)),0)::BIGINT,
                    COUNT(*) FILTER (WHERE cost_micros IS NULL OR price_book IS NULL OR price_book = '')::BIGINT \
               FROM cogneva_event WHERE kind = 'llm_call' AND session = $1",
        )
        .bind(session)
        .fetch_all(&self.pool)
        .await?;
        let (calls, input, cached, output, unpriced) = rows[0];
        if calls == 0 {
            return Ok(None);
        }
        let money_rows: Vec<(String, i64, i64)> = sqlx::query_as(
            "SELECT price_book, SUM(cost_micros)::BIGINT, COUNT(*)::BIGINT \
               FROM cogneva_event \
              WHERE kind = 'llm_call' AND session = $1 AND cost_micros IS NOT NULL \
                AND price_book IS NOT NULL AND price_book <> '' \
              GROUP BY price_book",
        )
        .bind(session)
        .fetch_all(&self.pool)
        .await?;
        let mut by_currency: std::collections::BTreeMap<String, (i64, u64)> = Default::default();
        for (book, cost, priced) in money_rows {
            let currency = match book.split_once('@') {
                Some((currency, _)) if !currency.is_empty() => currency.to_string(),
                _ => book,
            };
            let cell = by_currency.entry(currency).or_default();
            cell.0 = cell.0.saturating_add(cost);
            cell.1 = cell.1.saturating_add(priced.max(0) as u64);
        }
        Ok(Some(cog_core::SessionSpend {
            calls: calls as u64,
            tokens_input: input.max(0) as u64,
            tokens_cached: cached.max(0) as u64,
            tokens_output: output.max(0) as u64,
            money: by_currency
                .into_iter()
                .map(
                    |(currency, (cost_micros, priced_calls))| cog_core::SessionMoney {
                        currency,
                        cost_micros,
                        priced_calls,
                    },
                )
                .collect(),
            unpriced_calls: unpriced.max(0) as u64,
        }))
    }

    /// 与 [`Self::priced_spend_between`] 同一问，**从事件流算**：按上游×协议×人×价目分组。
    ///
    /// 两侧的差别只有一处、且必须留着：`cost_micros` 整组都没定价时是 NULL 而不是 0，
    /// 而 `priced_calls` 一起给出——「这些调用没算过价」与「算出来是零」是两句话。
    pub async fn priced_spend_between_from_stream(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> anyhow::Result<cog_core::PricedSpend> {
        let covered: (Option<DateTime<Utc>>, Option<DateTime<Utc>>) = sqlx::query_as(
            "SELECT MIN(at) AS covered_since, MAX(at) AS covered_until \
               FROM cogneva_event WHERE kind = 'llm_call' AND at >= $1 AND at < $2",
        )
        .bind(since)
        .bind(until)
        .fetch_one(&self.pool)
        .await?;
        let rows = sqlx::query(
            r#"
            SELECT agent_id AS actor,
                   COALESCE(usage_origin, 'unknown') AS origin,
                   COALESCE(upstream_name, '-') AS upstream,
                   COALESCE(api_style, '-') AS api_style,
                   price_book,
                   COUNT(*) AS calls,
                   COUNT(*) FILTER (WHERE call_result IS DISTINCT FROM 'ok') AS failed_calls,
                   COALESCE(SUM(COALESCE(input_tokens, 0)), 0)::BIGINT AS tokens_input,
                   COALESCE(SUM(COALESCE(cached_tokens, 0)), 0)::BIGINT AS tokens_cached,
                   COALESCE(SUM(COALESCE(output_tokens, 0)), 0)::BIGINT AS tokens_output,
                   SUM(cost_micros)::BIGINT AS cost_micros,
                   COUNT(cost_micros) AS priced_calls
              FROM cogneva_event
             WHERE kind = 'llm_call' AND at >= $1 AND at < $2
             GROUP BY actor, origin, upstream, api_style, price_book
             ORDER BY SUM(cost_micros) DESC NULLS LAST, calls DESC,
                      actor, origin, upstream, api_style
            "#,
        )
        .bind(since)
        .bind(until)
        .fetch_all(&self.pool)
        .await?;
        Ok(cog_core::PricedSpend {
            covered_since: covered.0,
            covered_until: covered.1,
            rows: rows
                .iter()
                .map(|r| cog_core::PricedSpendRow {
                    actor: r.get("actor"),
                    origin: r.get("origin"),
                    upstream: r.get("upstream"),
                    api_style: r.get("api_style"),
                    price_book: r.get("price_book"),
                    calls: r.get("calls"),
                    failed_calls: r.get("failed_calls"),
                    tokens_input: r.get("tokens_input"),
                    tokens_cached: r.get("tokens_cached"),
                    tokens_output: r.get("tokens_output"),
                    cost_micros: r.get("cost_micros"),
                    priced_calls: r.get("priced_calls"),
                })
                .collect(),
        })
    }

    /// The closed hourly window range fully contained in `[since, until)`.
    ///
    /// Returns `(first_window_start, last_window_end)`: the first UTC hour
    /// boundary at or after `since`, and the last full hour boundary at or
    /// before `until`. `None` when no whole hour fits inside the range.
    fn closed_hour_range(
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        // cap: fixed — seconds in a UTC hour, the closed-window boundary convention
        const HOUR: i64 = 3600;
        let since_ts = since.timestamp();
        let since_floor = since_ts - since_ts.rem_euclid(HOUR);
        let first = if since_ts.rem_euclid(HOUR) == 0 && since.timestamp_subsec_nanos() == 0 {
            since_floor
        } else {
            since_floor + HOUR
        };
        let until_ts = until.timestamp();
        let last_end = until_ts - until_ts.rem_euclid(HOUR);
        if first >= last_end {
            return None;
        }
        Some((
            DateTime::from_timestamp(first, 0)?,
            DateTime::from_timestamp(last_end, 0)?,
        ))
    }

    /// Token spend per `(actor, origin, upstream, api_style)` over the closed
    /// hourly windows inside `[since, until)`, summed across them.
    ///
    /// Reads the event stream directly: the hourly rollup table was a
    /// convenience copy of `llm_call` facts and has been retired, so the one
    /// read path for money is the same stream every other spend question uses.
    /// Only fully-contained UTC-hour windows are summed, and the covered range
    /// is reported in hour-boundary coordinates, so a partially-elapsed hour is
    /// never included and an uncovered tail is distinguishable from an idle one.
    pub async fn usage_by_actor_rolled(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> anyhow::Result<RolledSpend> {
        let Some((first_start, last_end)) = Self::closed_hour_range(since, until) else {
            return Ok(RolledSpend {
                covered_since: None,
                covered_until: None,
                rows: Vec::new(),
            });
        };
        let mut rows = self
            .usage_by_actor_from_stream(first_start, last_end)
            .await?;
        rows.sort_by(|a, b| {
            (b.tokens_input + b.tokens_output)
                .cmp(&(a.tokens_input + a.tokens_output))
                .then_with(|| a.actor.cmp(&b.actor))
                .then_with(|| a.origin.cmp(&b.origin))
                .then_with(|| a.upstream.cmp(&b.upstream))
                .then_with(|| a.api_style.cmp(&b.api_style))
        });
        Ok(RolledSpend {
            covered_since: Some(first_start),
            covered_until: Some(last_end),
            rows,
        })
    }

    /// The same read one row per closed UTC hour per `(actor, origin,
    /// upstream, api_style)`.
    ///
    /// Like the summed read, only hour boundaries fully contained in
    /// `[since, until)` are included; every known combination gets a zero row in
    /// each window it did not use, preserving the distinction between an idle
    /// window and a window the reader could not see.
    pub async fn usage_series(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> anyhow::Result<WindowSeries> {
        let Some((first_start, last_end)) = Self::closed_hour_range(since, until) else {
            return Ok(WindowSeries {
                covered_since: None,
                covered_until: None,
                rows: Vec::new(),
            });
        };
        let rows: Vec<UsageSeriesRow> = sqlx::query_as(
            "WITH windows AS ( \
                 SELECT gs AS window_start, gs + interval '1 hour' AS window_end \
                   FROM generate_series($1::timestamptz, $2::timestamptz - interval '1 hour', \
                                       interval '1 hour') gs \
             ), vocab AS ( \
                 SELECT DISTINCT agent_id::text AS actor, \
                        COALESCE(usage_origin, 'unknown') AS origin, \
                        COALESCE(upstream_name, '-') AS upstream, \
                        COALESCE(api_style, '-') AS api_style \
                   FROM cogneva_event \
                  WHERE kind = 'llm_call' AND at < $2 \
             ), events AS ( \
                 SELECT date_trunc('hour', at, 'UTC') AS window_start, \
                        agent_id::text AS actor, \
                        COALESCE(usage_origin, 'unknown') AS origin, \
                        COALESCE(upstream_name, '-') AS upstream, \
                        COALESCE(api_style, '-') AS api_style, \
                        call_result, input_tokens, output_tokens, cached_tokens, \
                        cache_created_tokens \
                   FROM cogneva_event \
                  WHERE kind = 'llm_call' AND at >= $1 AND at < $2 \
             ) \
             SELECT w.window_start, w.window_end, v.actor, v.origin, v.upstream, v.api_style, \
                    COUNT(e.window_start) AS calls, \
                    COUNT(e.window_start) FILTER (WHERE e.call_result IS DISTINCT FROM 'ok') \
                        AS failed_calls, \
                    COALESCE(SUM(COALESCE(e.input_tokens, 0)), 0)::BIGINT AS tokens_input, \
                    COALESCE(SUM(COALESCE(e.output_tokens, 0)), 0)::BIGINT AS tokens_output, \
                    COALESCE(SUM(COALESCE(e.cached_tokens, 0)), 0)::BIGINT AS tokens_cached, \
                    CASE WHEN COUNT(e.window_start) > COUNT(e.cache_created_tokens) THEN NULL \
                         ELSE COALESCE(SUM(e.cache_created_tokens), 0)::BIGINT END \
                        AS tokens_cache_created \
               FROM windows w \
               CROSS JOIN vocab v \
               LEFT JOIN events e \
                 ON e.window_start = w.window_start \
                AND e.actor = v.actor AND e.origin = v.origin \
                AND e.upstream = v.upstream AND e.api_style = v.api_style \
              GROUP BY 1, 2, 3, 4, 5, 6 \
              ORDER BY window_start, \
                       (COALESCE(SUM(COALESCE(e.input_tokens, 0)), 0) \
                        + COALESCE(SUM(COALESCE(e.output_tokens, 0)), 0)) DESC, \
                       actor, origin, upstream, api_style",
        )
        .bind(first_start)
        .bind(last_end)
        .fetch_all(&self.pool)
        .await?;
        let rows = rows
            .into_iter()
            .map(
                |(
                    window_start,
                    window_end,
                    actor,
                    origin,
                    upstream,
                    api_style,
                    calls,
                    failed_calls,
                    tokens_input,
                    tokens_output,
                    tokens_cached,
                    tokens_cache_created,
                )| SpendWindowRow {
                    window_start,
                    window_end,
                    actor,
                    origin,
                    upstream,
                    api_style,
                    calls,
                    failed_calls,
                    tokens_input,
                    tokens_output,
                    tokens_cached,
                    tokens_cache_created,
                },
            )
            .collect();
        Ok(WindowSeries {
            covered_since: Some(first_start),
            covered_until: Some(last_end),
            rows,
        })
    }

    /// The timeline read: one row per covered hour, summed across every actor
    /// and upstream line, plus the top three actors in that hour.
    ///
    /// Unlike [`Self::usage_series`], this does not expand the actor × upstream
    /// cross-product into zero rows. Every covered hour is still present
    /// (including idle hours) so the chart can tell measured-zero from unseen.
    pub async fn usage_windows(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> anyhow::Result<cog_core::UsageWindows> {
        let Some((first_start, last_end)) = Self::closed_hour_range(since, until) else {
            return Ok(cog_core::UsageWindows {
                covered_since: None,
                covered_until: None,
                rows: Vec::new(),
            });
        };
        type WindowActorRow = (DateTime<Utc>, String, i64, i64, i64, i64, i64, Option<i64>);
        let rows: Vec<WindowActorRow> = sqlx::query_as(
            "SELECT date_trunc('hour', at, 'UTC') AS window_start, \
                    agent_id::text AS actor, \
                    COUNT(*) AS calls, \
                    COUNT(*) FILTER (WHERE call_result IS DISTINCT FROM 'ok') AS failed_calls, \
                    COALESCE(SUM(COALESCE(input_tokens, 0)), 0)::BIGINT AS tokens_input, \
                    COALESCE(SUM(COALESCE(output_tokens, 0)), 0)::BIGINT AS tokens_output, \
                    COALESCE(SUM(COALESCE(cached_tokens, 0)), 0)::BIGINT AS tokens_cached, \
                    CASE WHEN COUNT(*) > COUNT(cache_created_tokens) THEN NULL \
                         ELSE COALESCE(SUM(cache_created_tokens), 0)::BIGINT END \
                        AS tokens_cache_created \
               FROM cogneva_event \
              WHERE kind = 'llm_call' AND at >= $1 AND at < $2 \
              GROUP BY 1, 2 \
              ORDER BY 1, 2",
        )
        .bind(first_start)
        .bind(last_end)
        .fetch_all(&self.pool)
        .await?;

        #[derive(Default)]
        struct WindowBuilder {
            calls: i64,
            failed_calls: i64,
            tokens_input: i64,
            tokens_output: i64,
            tokens_cached: i64,
            cache_created: Option<i64>,
            actors: std::collections::BTreeMap<String, (i64, i64)>,
        }

        let mut windows: std::collections::BTreeMap<DateTime<Utc>, WindowBuilder> =
            std::collections::BTreeMap::new();
        let mut cursor = first_start;
        while cursor < last_end {
            let next = cursor + chrono::Duration::hours(1);
            windows.insert(
                cursor,
                WindowBuilder {
                    cache_created: Some(0),
                    ..WindowBuilder::default()
                },
            );
            cursor = next;
        }

        for (
            window_start,
            actor,
            calls,
            failed_calls,
            tokens_input,
            tokens_output,
            tokens_cached,
            cache_created,
        ) in rows
        {
            let Some(window) = windows.get_mut(&window_start) else {
                continue;
            };
            window.calls += calls;
            window.failed_calls += failed_calls;
            window.tokens_input += tokens_input;
            window.tokens_output += tokens_output;
            window.tokens_cached += tokens_cached;
            window.cache_created = match (window.cache_created, cache_created) {
                (Some(total), Some(row)) => Some(total + row),
                _ => None,
            };
            let entry = window.actors.entry(actor).or_insert((0, 0));
            entry.0 += tokens_input + tokens_cached + tokens_output;
            entry.1 += calls;
        }

        let rows = windows
            .into_iter()
            .map(|(window_start, window)| {
                let mut actors: Vec<(String, i64, i64)> = window
                    .actors
                    .into_iter()
                    .filter(|(_, (_, calls))| *calls > 0)
                    .map(|(actor, (tokens, calls))| (actor, tokens, calls))
                    .collect();
                actors.sort_by(|a, b| {
                    b.1.cmp(&a.1)
                        .then_with(|| b.2.cmp(&a.2))
                        .then_with(|| a.0.cmp(&b.0))
                });
                let top_actors = actors
                    .into_iter()
                    .take(3)
                    .map(|(actor, tokens, _)| cog_core::UsageWindowActor { actor, tokens })
                    .collect();
                cog_core::UsageWindow {
                    window_start,
                    window_end: window_start + chrono::Duration::hours(1),
                    calls: window.calls,
                    failed_calls: window.failed_calls,
                    tokens_input: window.tokens_input,
                    tokens_output: window.tokens_output,
                    tokens_cached: window.tokens_cached,
                    tokens_cache_created: window.cache_created,
                    top_actors,
                }
            })
            .collect();

        Ok(cog_core::UsageWindows {
            covered_since: Some(first_start),
            covered_until: Some(last_end),
            rows,
        })
    }
}

/// The publishing handle for [`cog_core::LlmUsageReader`]: presents the rolled
/// read face of [`LlmUsageStore`] under the contract the gateway consumes, so
/// that the gateway depends on a reading rather than on this crate's storage
/// internals.
#[derive(Clone)]
pub struct RolledUsageReader {
    store: LlmUsageStore,
}

impl RolledUsageReader {
    pub fn new(store: LlmUsageStore) -> Self {
        Self { store }
    }
}

#[async_trait::async_trait]
impl cog_core::LlmUsageReader for RolledUsageReader {
    async fn usage_by_actor_rolled(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> cog_core::SFResult<cog_core::RolledUsage> {
        let spend = self
            .store
            .usage_by_actor_rolled(since, until)
            .await
            .map_err(|e| cog_core::SFError::Database(format!("rolled usage read failed: {e}")))?;
        Ok(cog_core::RolledUsage {
            covered_since: spend.covered_since,
            covered_until: spend.covered_until,
            actors: spend
                .rows
                .into_iter()
                .map(|s| cog_core::ActorUsage {
                    actor: s.actor,
                    origin: s.origin,
                    upstream: s.upstream,
                    api_style: s.api_style,
                    calls: s.calls,
                    failed_calls: s.failed_calls,
                    tokens_input: s.tokens_input,
                    tokens_output: s.tokens_output,
                    tokens_cached: s.tokens_cached,
                    tokens_cache_created: s.tokens_cache_created,
                    avg_latency_ms: s.avg_latency_ms,
                })
                .collect(),
        })
    }

    async fn usage_series(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> cog_core::SFResult<cog_core::UsageSeries> {
        let series =
            self.store.usage_series(since, until).await.map_err(|e| {
                cog_core::SFError::Database(format!("usage series read failed: {e}"))
            })?;
        Ok(cog_core::UsageSeries {
            covered_since: series.covered_since,
            covered_until: series.covered_until,
            rows: series
                .rows
                .into_iter()
                .map(|s| cog_core::WindowSpend {
                    window_start: s.window_start,
                    window_end: s.window_end,
                    actor: s.actor,
                    origin: s.origin,
                    upstream: s.upstream,
                    api_style: s.api_style,
                    calls: s.calls,
                    failed_calls: s.failed_calls,
                    tokens_input: s.tokens_input,
                    tokens_output: s.tokens_output,
                    tokens_cached: s.tokens_cached,
                    tokens_cache_created: s.tokens_cache_created,
                })
                .collect(),
        })
    }

    async fn usage_windows(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> cog_core::SFResult<cog_core::UsageWindows> {
        self.store
            .usage_windows(since, until)
            .await
            .map_err(|e| cog_core::SFError::Database(format!("usage windows read failed: {e}")))
    }
}

/// The contract face of this store.
///
/// The process that meters calls holds the trait object, not this type: it is
/// not allowed to name the crate that owns the table. The inherent methods stay
/// as they are for the reporting side, which is assembled here and can see both.
#[async_trait::async_trait]
impl cog_core::LlmUsageLedger for LlmUsageStore {
    async fn priced_spend_between(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Result<cog_core::PricedSpend, String> {
        LlmUsageStore::priced_spend_between_from_stream(self, since, until)
            .await
            .map_err(|e| e.to_string())
    }

    async fn spend_for_session(&self, session: &str) -> Result<Option<SessionSpend>, String> {
        LlmUsageStore::spend_for_session_from_stream(self, session)
            .await
            .map_err(|e| e.to_string())
    }

    async fn upstream_window(
        &self,
        upstream: &str,
        window_secs: u64,
    ) -> Result<UpstreamWindowReading, String> {
        LlmUsageStore::upstream_window(self, upstream, window_secs)
            .await
            .map_err(|e| e.to_string())
    }

    async fn burned_between(
        &self,
        upstream: &str,
        since_unix: i64,
        until_unix: i64,
    ) -> Result<u64, String> {
        LlmUsageStore::burned_between_from_stream(self, upstream, since_unix, until_unix)
            .await
            .map_err(|e| e.to_string())
    }

    async fn record_window(&self, window: &StoredWindow) -> Result<(), String> {
        LlmUsageStore::record_window(self, window)
            .await
            .map_err(|e| e.to_string())
    }

    async fn stored_window(
        &self,
        upstream: &str,
        window_secs: u64,
    ) -> Result<Option<StoredWindow>, String> {
        LlmUsageStore::stored_window(self, upstream, window_secs)
            .await
            .map_err(|e| e.to_string())
    }

    async fn stored_windows(&self, upstream: &str) -> Result<Vec<StoredWindow>, String> {
        LlmUsageStore::stored_windows(self, upstream)
            .await
            .map_err(|e| e.to_string())
    }

    async fn spent_since(&self, upstream: &str, since_unix: i64) -> Result<u64, String> {
        LlmUsageStore::spent_since_from_stream(self, upstream, since_unix)
            .await
            .map_err(|e| e.to_string())
    }

    async fn spend_by_actor_since(
        &self,
        since_unix: i64,
    ) -> Result<(u64, std::collections::BTreeMap<String, u64>), String> {
        LlmUsageStore::spend_by_actor_since(self, since_unix)
            .await
            .map_err(|e| e.to_string())
    }

    async fn spend_by_upstream_and_actor(
        &self,
    ) -> Result<Vec<cog_core::UpstreamActorSpend>, String> {
        LlmUsageStore::spend_by_upstream_and_actor(self)
            .await
            .map_err(|e| e.to_string())
    }

    async fn task_cost_quantile(
        &self,
        days: i64,
        quantile: f64,
    ) -> Result<Option<(u64, u64, i64)>, String> {
        LlmUsageStore::task_cost_quantile_from_stream(self, days, quantile)
            .await
            .map_err(|e| e.to_string())
    }

    async fn task_has_started(&self, task: &str) -> Result<bool, String> {
        LlmUsageStore::task_has_started_from_stream(self, task)
            .await
            .map_err(|e| e.to_string())
    }

    async fn spend_by_task(&self, task_ids: &[String]) -> Result<Vec<(String, u64)>, String> {
        LlmUsageStore::spend_by_task_from_stream(self, task_ids)
            .await
            .map_err(|e| e.to_string())
    }

    async fn spend_by_person_since(&self, since_unix: i64) -> Result<Vec<(String, u64)>, String> {
        LlmUsageStore::spend_by_person_since(self, since_unix)
            .await
            .map_err(|e| e.to_string())
    }

    async fn spend_by_workspace_since(
        &self,
        since_unix: i64,
    ) -> Result<Vec<(String, u64)>, String> {
        LlmUsageStore::spend_by_workspace_since(self, since_unix)
            .await
            .map_err(|e| e.to_string())
    }

    async fn spend_by_task_since(
        &self,
        task_ids: &[String],
        since_unix: i64,
    ) -> Result<Vec<(String, u64)>, String> {
        LlmUsageStore::spend_by_task_since(self, task_ids, since_unix)
            .await
            .map_err(|e| e.to_string())
    }

    async fn spend_total_since(&self, since_unix: i64) -> Result<u64, String> {
        LlmUsageStore::spend_total_since_from_stream(self, since_unix)
            .await
            .map_err(|e| e.to_string())
    }

    async fn refusals_total_since(&self, since_unix: i64) -> Result<u64, String> {
        LlmUsageStore::refusals_total_since_from_stream(self, since_unix)
            .await
            .map_err(|e| e.to_string())
    }

    async fn refusals_by_person_since(
        &self,
        since_unix: i64,
    ) -> Result<Vec<(String, u64)>, String> {
        LlmUsageStore::refusals_by_person_since_from_stream(self, since_unix)
            .await
            .map_err(|e| e.to_string())
    }

    async fn refusals_by_workspace_since(
        &self,
        since_unix: i64,
    ) -> Result<Vec<(String, u64)>, String> {
        LlmUsageStore::refusals_by_workspace_since_from_stream(self, since_unix)
            .await
            .map_err(|e| e.to_string())
    }

    async fn task_attribution(
        &self,
        task_id: &str,
    ) -> Result<Option<cog_core::TaskAttribution>, String> {
        LlmUsageStore::task_attribution_from_stream(self, task_id)
            .await
            .map_err(|e| e.to_string())
    }

    async fn unattributed_between(
        &self,
        since: chrono::DateTime<chrono::Utc>,
        until: chrono::DateTime<chrono::Utc>,
    ) -> Result<u64, String> {
        LlmUsageStore::unattributed_between_from_stream(self, since, until)
            .await
            .map_err(|e| e.to_string())
    }

    async fn outcomes_between(
        &self,
        since: chrono::DateTime<chrono::Utc>,
        until: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<cog_core::OutcomeCount>, String> {
        LlmUsageStore::outcomes_between_from_stream(self, since, until)
            .await
            .map_err(|e| e.to_string())
    }

    async fn metering_between(
        &self,
        since: chrono::DateTime<chrono::Utc>,
        until: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<cog_core::MeteringCount>, String> {
        LlmUsageStore::metering_between_from_stream(self, since, until)
            .await
            .map_err(|e| e.to_string())
    }

    async fn skips_between(
        &self,
        since: chrono::DateTime<chrono::Utc>,
        until: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<cog_core::SkippedWorkLine>, String> {
        LlmUsageStore::skips_between(self, since, until)
            .await
            .map_err(|e| e.to_string())
    }

    async fn verdicts_between(
        &self,
        since: chrono::DateTime<chrono::Utc>,
        until: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<cog_core::SpendVerdictLine>, String> {
        LlmUsageStore::verdicts_between(self, since, until)
            .await
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The declared origins are the whole closed set, and `unknown` is not
    /// one of them: it reads as "this environment cannot be named", which must
    /// not be counted into any environment's total.
    #[test]
    fn the_declared_set_is_closed_and_unknown_is_outside_it() {
        let declared: Vec<&str> = LlmOrigin::DECLARED.iter().map(|o| o.as_str()).collect();
        assert_eq!(
            declared,
            vec![
                "gateway_pool",
                "resident_worker",
                "interactive",
                "sandbox",
                "eval"
            ]
        );
        assert!(!declared.contains(&LlmOrigin::Unknown.as_str()));
    }

    /// A caller that declares one of the set is read as it declared; anything
    /// else reads as `unknown` rather than being stored as free text, so a
    /// reader that groups by origin never sees a misspelling as its own series.
    #[test]
    fn only_a_declared_name_reads_as_itself() {
        assert_eq!(
            LlmOrigin::declared(Some("gateway_pool")),
            LlmOrigin::GatewayPool
        );
        assert_eq!(
            LlmOrigin::declared(Some("resident_worker")),
            LlmOrigin::ResidentWorker
        );
        assert_eq!(
            LlmOrigin::declared(Some("interactive")),
            LlmOrigin::Interactive
        );
        assert_eq!(LlmOrigin::declared(Some("sandbox")), LlmOrigin::Sandbox);
        assert_eq!(LlmOrigin::declared(Some("eval")), LlmOrigin::Eval);
        // Whitespace is the one repair: a trimmed name still names an origin.
        assert_eq!(LlmOrigin::declared(Some("  sandbox ")), LlmOrigin::Sandbox);
        // Everything else -- absent, empty, case-wrong, or unknown -- is
        // `unknown`, and never a value outside the closed set.
        assert_eq!(LlmOrigin::declared(None), LlmOrigin::Unknown);
        assert_eq!(LlmOrigin::declared(Some("")), LlmOrigin::Unknown);
        assert_eq!(LlmOrigin::declared(Some("Sandbox")), LlmOrigin::Unknown);
        assert_eq!(LlmOrigin::declared(Some("host")), LlmOrigin::Unknown);
        // A caller that names a *run* where an environment is asked for is
        // also outside the set: "eval-pod-77" was the value the evaluation job
        // declared, and it read as nothing at all.
        assert_eq!(LlmOrigin::declared(Some("eval-pod-77")), LlmOrigin::Unknown);
    }
}
