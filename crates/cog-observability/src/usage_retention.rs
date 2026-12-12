//! principle: feedback_a_bound_reading_is_not_the_population_it_governs
//! 逐调用账本的规模是一条**读数**，不是一条到期就删的保留期。
//!
//! `gateway_llm_usage` 是平台花了什么的账：一次上游调用一行，带着 token、时延和它是为哪个
//! 任务买的。实测 2026-10-27：312,803 行、32 天、80 MB，并且跟着调用量涨——这里唯一一个
//! 自己不会封顶的量。
//!
//! 从前这里按天删：超过保留期的行删掉，只留小时折叠。那套东西的正确性靠一个两段条件撑着
//! （行过了保留期，**而且**折叠覆盖到它），因为折叠是账本的一次推导——删掉一个没被任何窗口
//! 汇总过的行，删的不是「过期的拷贝」，是那段花费的唯一一份。条件本身是对的，但它说明的
//! 是另一件事：**这张表里哪一行可以删，取决于别的表算到哪儿了**，那是判断，不是保留期。
//!
//! 所以这一族改成**只测量、不删除**：每拍发行数、字节、最老一行多老、折叠的最老窗口、以及
//! 「折叠没覆盖到的那段还有多少行、多老」。最后这一对仍然重要，只是含义变了——它不再是
//! 「删不动的原因」，而是「这一段花费只能从明细里回答」这个事实本身。
//!
//! 保留天数这个数还在，含义变了：它是**这个部署对外承诺的查询窗口**（花费用量读的那一侧
//! 用它当上界），不是删除阈值。它仍然是实测的函数（按卷大小与每天写入量算），量不到时
//! 部署写的那个数顶着。
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use sqlx::{PgPool, Row};
use tracing::{info, warn};

use cog_core::metric_names;
use cog_core::retention::{
    keep_days_against_volume, publish_llm_usage_keep_days, RetentionReadings, UNIT_DAYS,
};
use cog_core::{MetricsBackend, SFError, SFResult, ShutdownSignal};

use crate::usage_store::{LEDGER_TABLE, ROLLUP_TABLE};

/// The loop, as the liveness readings name it.
pub const LOOP: &str = "observability_llm_usage_retention";

/// The label that names the deployment a reading came from: the ledger is
/// shared, and a reading without a name is served by whichever process the
/// scrape happens to reach.
pub const DEPLOYMENT_LABEL: &str = "deployment";

/// How long a per-call row is kept by default.
///
/// Thirty days, the same promise the prompt archive beside it makes. What
/// outlives it is the *aggregate*: the fold keeps the hourly sums indefinitely,
/// so a question about last quarter's spend is still answered after the rows
/// that bought it are gone. What ends at thirty days is the per-call detail —
/// which task bought which tokens — and that is a promise about the ledger
/// rather than a side effect of the table's size.
// cap: fixed — 「哪条任务买了多少 token」是关于这本账的承诺，不是表大小的副作用
// keep: 删掉关于这本账的承诺，保留期变成表大小的副作用；由「哪条任务买了多少 token 是承诺」兜住
pub const DEFAULT_KEEP_DAYS: i64 = cog_core::retention::LLM_USAGE_KEEP_DAYS_DEFAULT;

/// The shortest retention this loop will accept.
///
/// One day. Zero or negative days would erase the ledger every pass, which
/// reads as a working retention while destroying the rows the current hour's
/// fold is computed from — the value falls back rather than being honoured.
// cap: fixed — 更短读作一条在工作的保留期，却把当前小时那个折赖以计算的删掉；低于它的值回退
// keep: 删掉后配置错误把保留期配到删掉当前小时折赖以计算的行；由「低于它的值回退」兜住
pub const MIN_KEEP_DAYS: i64 = cog_core::retention::LLM_USAGE_KEEP_DAYS_MIN;

/// The environment variable that carries the retention.
pub const KEEP_DAYS_ENV: &str = cog_core::retention::LLM_USAGE_KEEP_DAYS_ENV;

/// The registry key this loop's target answers to.
pub const KNOB: &str = "llmUsageRetention.keepDays";

/// How often the loop looks for rows past the retention.
///
/// Five minutes, for the same reason the prompt archive uses it: the readings
/// this loop publishes are what the alert rules read, and Prometheus drops a
/// series it has not seen for five minutes.
// cap: fixed — 这个循环发布的是告警规则读的那些系列，而 Prometheus 五分钟见不到就丢
// keep: 删掉后告警规则读的系列五分钟见不到就丢；由「Prometheus 五分钟丢序列」兜住
pub const PERIOD: Duration = Duration::from_secs(300);

/// What one pass did, so a caller can assert on it rather than infer it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetentionOutcome {
    /// Rows the ledger held after the pass.
    pub held: i64,
    /// The age of the oldest surviving row, in seconds; zero when empty.
    pub oldest_age_secs: i64,
    /// The retention this pass enforced, in seconds.
    pub keep_secs: i64,
    /// Whether `keep_secs` came from this beat's measurements rather than from
    /// the deployment's seed.
    pub keep_derived: bool,
    /// Rows older than the fold's own floor, which this pass may not delete
    /// however old they are.
    pub uncovered: i64,
    /// The age of the oldest uncovered row, in seconds; zero when there is
    /// none.
    pub uncovered_oldest_age_secs: i64,
}

/// The ledger sweep: the table, the pool it lives on, and the age this
/// deployment promises its readers.
#[derive(Clone)]
pub struct UsageRetention {
    pool: PgPool,
    /// The retention this deployment declared. It is what a process with no
    /// measured write volume keeps.
    keep: Duration,
    /// The declared size of the database volume; with it and the measured cost
    /// of a day's writes, every pass recomputes the retention.
    volume_bytes: Option<u64>,
    metrics: Option<Arc<dyn MetricsBackend>>,
    readings: Option<Arc<RetentionReadings>>,
    deployment: String,
}

impl UsageRetention {
    pub fn new(pool: PgPool, keep: Duration) -> Self {
        Self {
            pool,
            keep,
            volume_bytes: None,
            metrics: None,
            readings: None,
            deployment: String::new(),
        }
    }

    /// The declared size of the volume this ledger lives on.
    pub fn with_database_volume(mut self, bytes: Option<u64>) -> Self {
        self.volume_bytes = bytes;
        self
    }

    /// Attach the reading face that carries this loop's target and beat count.
    pub fn with_readings(mut self, readings: Arc<RetentionReadings>) -> Self {
        self.readings = Some(readings);
        self
    }

    pub fn with_metrics(mut self, metrics: Arc<dyn MetricsBackend>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    /// Name the deployment these readings belong to.
    pub fn with_deployment(mut self, deployment: impl Into<String>) -> Self {
        self.deployment = deployment.into();
        self
    }

    /// The retention this sweep enforces.
    pub fn keep(&self) -> Duration {
        self.keep
    }

    /// Spawn the sweep as a supervised loop under this file's own name.
    pub fn spawn(self: Arc<Self>, shutdown: ShutdownSignal) -> tokio::task::JoinHandle<()> {
        cog_core::loop_health::spawn(
            LOOP,
            cog_core::loop_health::Cadence::Periodic(PERIOD),
            shutdown.clone(),
            move |beat| {
                let sweep = Arc::clone(&self);
                let shutdown = shutdown.clone();
                async move { sweep.run(beat, shutdown).await }
            },
        )
    }

    /// Sweep once immediately, then every [`PERIOD`], until shutdown.
    pub async fn run(&self, beat: cog_core::loop_health::Beat, shutdown: ShutdownSignal) {
        let mut interval = tokio::time::interval(PERIOD);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            beat.beat();
            match self.measure_once().await {
                Ok(outcome) => {
                    if outcome.uncovered > 0
                        && outcome.uncovered_oldest_age_secs > outcome.keep_secs
                    {
                        info!(
                            held = outcome.held,
                            uncovered = outcome.uncovered,
                            uncovered_oldest_age_secs = outcome.uncovered_oldest_age_secs,
                            "LLM usage rows older than the fold's floor are still here; nothing                              deletes them, and a spend question about that span is answered from                              these rows rather than from the fold"
                        );
                    }
                    self.report(&outcome).await;
                    self.report_pass_failed(false).await;
                }
                Err(e) => {
                    // A failed pass leaves every value at its last reading, so
                    // a ledger that cannot be swept and one that is not growing
                    // would otherwise be told apart by nothing.
                    self.report_pass_failed(true).await;
                    warn!(error = %e, "LLM usage retention pass failed");
                }
            }
            tokio::select! {
                // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
                _ = interval.tick() => {}
                _ = shutdown.wait() => break,
            }
        }
    }

    /// Read the ledger: how many rows, how far back it reaches, what the fold
    /// covers, and what this deployment promises its readers.
    ///
    /// Nothing is removed. The fold's floor is still read, because it is the
    /// boundary between "a spend question about this span is answered by the
    /// fold" and "it is answered only by these rows" -- a fact a reader needs
    /// and a retention used to hide by making the second case impossible.
    pub async fn measure_once(&self) -> SFResult<RetentionOutcome> {
        let oldest_before = self.oldest_age_secs().await?;
        let bytes = self
            .table_bytes()
            .await
            .ok()
            .map(|bytes| bytes.max(0) as u64);
        let (keep, keep_derived) = self.keep_for(oldest_before, bytes);
        let floor = self.fold_floor().await?;

        let held = self.row_count().await?;
        let oldest_age_secs = self.oldest_age_secs().await?;
        let (uncovered, uncovered_oldest_age_secs) = self.uncovered(floor).await?;
        Ok(RetentionOutcome {
            held,
            oldest_age_secs,
            keep_secs: keep.as_secs() as i64,
            keep_derived,
            uncovered,
            uncovered_oldest_age_secs,
        })
    }

    /// The retention this beat enforces, and whether it came from a
    /// measurement.
    ///
    /// The ledger's own size and the age of its oldest row give the daily write
    /// volume directly: what survived the last pass over the span it covers is
    /// what a day costs. The volume's declared share then buys a number of
    /// days; when any input is missing the deployment's seed stands.
    fn keep_for(&self, oldest_age_secs: i64, bytes: Option<u64>) -> (Duration, bool) {
        // 每拍重新问一次声明量（见 cog_core::retention::database_volume_for_beat）。
        let (days, derived) = keep_days_against_volume(
            self.keep.as_secs() as i64 / 86_400,
            cog_core::retention::database_volume_for_beat(self.volume_bytes),
            oldest_age_secs,
            bytes,
        );
        // 读者问过的窗口是地板：留得比它短，下一次问同一段过去就会读成一个
        // 看起来像「那段时间没有花费」的缺口。体积算出来的天数只是另一半。
        let seed_secs = (days.max(1) as u64).saturating_mul(86_400);
        let (read_floor, _) = cog_core::retention::read_window_secs(
            seed_secs,
            cog_core::retention::longest_read_span(cog_core::retention::LLM_USAGE_READ_WINDOW_KNOB),
        );
        let days = cog_core::retention::kept_days_against_reads(days, read_floor);
        (
            Duration::from_secs((days.max(0) as u64).saturating_mul(86_400)),
            derived,
        )
    }

    /// What the ledger costs on disk, when it can be read.
    async fn table_bytes(&self) -> SFResult<i64> {
        let bytes: Option<i64> = sqlx::query_scalar(cog_core::sql::RELATION_BYTES_SQL)
            .bind(LEDGER_TABLE)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| SFError::Database(e.to_string()))?;
        bytes.ok_or_else(|| {
            SFError::Database(format!("relation {LEDGER_TABLE} is not in the database"))
        })
    }

    /// The oldest window the fold holds, or `None` when it holds nothing: with
    /// no floor, every row is uncovered and none may be retired.
    async fn fold_floor(&self) -> SFResult<Option<chrono::DateTime<chrono::Utc>>> {
        sqlx::query(&format!(
            "SELECT MIN(window_start) AS floor FROM {ROLLUP_TABLE}"
        ))
        .fetch_one(&self.pool)
        .await
        .map_err(|e| SFError::Database(e.to_string()))
        .map(|row| row.get::<Option<chrono::DateTime<chrono::Utc>>, _>("floor"))
    }

    /// Rows in the ledger, through the same statement the capacity sweeps use:
    /// this count and theirs are read side by side on one panel, so the two
    /// must be the same measurement rather than two that happen to agree today.
    async fn row_count(&self) -> SFResult<i64> {
        let sql = cog_core::sql::relation_rows_sql(LEDGER_TABLE);
        sqlx::query_scalar(&sql)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| SFError::Database(e.to_string()))
    }

    /// The age of the oldest row in the ledger, in seconds.
    ///
    /// Zero for an empty ledger rather than an absent series: a table nobody
    /// has written to is not a retention that has fallen behind.
    async fn oldest_age_secs(&self) -> SFResult<i64> {
        sqlx::query(&cog_core::sql::relation_oldest_age_sql(LEDGER_TABLE, "ts"))
            .fetch_one(&self.pool)
            .await
            .map_err(|e| SFError::Database(e.to_string()))
            .map(|row| row.get::<Option<i64>, _>("age").unwrap_or(0))
    }

    /// Rows below the fold's floor, and the age of the oldest of them.
    ///
    /// These are the rows the sweep may not touch however far past the
    /// retention they are, and the pair is what the rule reads: a count alone
    /// cannot tell "the fold is two hours behind and catching up" from "the
    /// retention has been defeated for a month".
    async fn uncovered(
        &self,
        floor: Option<chrono::DateTime<chrono::Utc>>,
    ) -> SFResult<(i64, i64)> {
        let row = sqlx::query(&format!(
            "SELECT count(*) AS n,
                    EXTRACT(EPOCH FROM (NOW() - MIN(ts)))::bigint AS age
               FROM {LEDGER_TABLE} WHERE $1::timestamptz IS NULL OR ts < $1"
        ))
        .bind(floor)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
        Ok((
            row.get::<i64, _>("n"),
            row.get::<Option<i64>, _>("age").unwrap_or(0),
        ))
    }

    /// Publish what the ledger holds, how far back it reaches, the retention
    /// this process enforces, and what it may not retire.
    async fn report(&self, outcome: &RetentionOutcome) {
        // The spend read's ceiling is the ledger's retention. Publishing this
        // beat's number into the process makes the sweep and the read one
        // statement: a read asking wider than this is asking for rows the
        // sweep has already deleted.
        if outcome.keep_secs > 0 {
            publish_llm_usage_keep_days(outcome.keep_secs / 86_400);
        }
        if let Some(ref readings) = self.readings {
            readings.evaluate(
                KNOB,
                outcome.keep_secs as f64 / 86_400.0,
                UNIT_DAYS,
                outcome.keep_derived,
            );
        }
        let Some(ref mb) = self.metrics else { return };
        let labels = self.labels();
        let pairs = [
            (metric_names::LLM_USAGE_ROWS, outcome.held as f64),
            (
                metric_names::LLM_USAGE_OLDEST_AGE_SECONDS,
                outcome.oldest_age_secs as f64,
            ),
            (
                metric_names::LLM_USAGE_KEEP_SECONDS,
                outcome.keep_secs as f64,
            ),
            (
                metric_names::LLM_USAGE_UNCOVERED_ROWS,
                outcome.uncovered as f64,
            ),
            (
                metric_names::LLM_USAGE_UNCOVERED_OLDEST_AGE_SECONDS,
                outcome.uncovered_oldest_age_secs as f64,
            ),
        ];
        for (name, value) in pairs {
            self.emit(mb, name, value, labels.clone()).await;
        }
    }

    async fn report_pass_failed(&self, failed: bool) {
        let Some(ref mb) = self.metrics else { return };
        self.emit(
            mb,
            metric_names::LLM_USAGE_SWEEP_FAILED,
            if failed { 1.0 } else { 0.0 },
            self.labels(),
        )
        .await;
    }

    fn labels(&self) -> HashMap<String, String> {
        if self.deployment.is_empty() {
            return HashMap::new();
        }
        HashMap::from([(DEPLOYMENT_LABEL.to_string(), self.deployment.clone())])
    }

    async fn emit(
        &self,
        mb: &Arc<dyn MetricsBackend>,
        name: cog_core::MetricName,
        value: f64,
        labels: HashMap<String, String>,
    ) {
        if let Err(e) = mb.record_gauge(name, value, labels).await {
            warn!(error = %e, metric = %name, "LLM usage retention gauge emit failed");
        }
    }
}

/// The retention this process was told, or the default.
///
/// A value that cannot be read, or that is below [`MIN_KEEP_DAYS`], falls back
/// rather than being honoured: shortening the ledger to nothing turns the table
/// into one that is trivially bounded and the promise to its readers into one
/// that was never kept.
pub fn keep_days_from_env() -> i64 {
    // The seed, not the published effective value: the loop must not read its
    // own last output as the next beat's input.
    cog_core::retention::llm_usage_keep_days_seed()
}

/// [`keep_days_from_env`] against an explicit value, so the fallback can be
/// tested without a process environment.
///
/// Zero falls back to the default: the ledger answers what was spent and by
/// which agent, and a ledger swept to nothing every pass reads as a deployment
/// that spent nothing rather than one that stopped keeping the books. Nothing
/// downstream can tell those apart, so `0` is treated as a misconfiguration.
pub fn keep_days_from(raw: Option<&str>) -> i64 {
    cog_core::retention::llm_usage_keep_days_from(raw)
}

/// The deployment this process runs in, for the readings below.
pub fn deployment_name() -> String {
    std::env::var(cog_core::env::DEPLOYMENT_NAME_ENV).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_retention_below_the_floor_falls_back_to_the_default() {
        assert_eq!(keep_days_from(None), DEFAULT_KEEP_DAYS);
        assert_eq!(keep_days_from(Some("0")), DEFAULT_KEEP_DAYS);
        assert_eq!(keep_days_from(Some("-7")), DEFAULT_KEEP_DAYS);
        assert_eq!(keep_days_from(Some("not a number")), DEFAULT_KEEP_DAYS);
    }

    #[test]
    fn a_declared_retention_is_honoured() {
        assert_eq!(keep_days_from(Some("7")), 7);
        assert_eq!(keep_days_from(Some(" 90 ")), 90);
    }

    /// The sweep's period has to be short enough that its own published
    /// readings do not go stale between scrapes.
    #[test]
    fn the_period_is_inside_the_scrape_gap() {
        assert!(PERIOD.as_secs() <= 300);
    }

    /// 保留天数是当拍实测的函数；量不到时 seed 顶着。
    #[tokio::test]
    async fn the_retention_follows_the_measured_daily_write() {
        let sweep = UsageRetention::new(
            PgPool::connect_lazy("postgres://example").expect("a lazy pool"),
            Duration::from_secs(30 * 86_400),
        )
        .with_database_volume(Some(10 * 1024u64.pow(3)));
        assert_eq!(
            sweep.keep_for(10 * 86_400, Some(512 * 1024 * 1024)),
            (Duration::from_secs(10 * 86_400), true)
        );
        assert_eq!(
            sweep.keep_for(10 * 86_400, Some(1024 * 1024 * 1024)),
            (Duration::from_secs(5 * 86_400), true),
            "a doubling daily write halves the days the same volume buys"
        );
        assert_eq!(
            sweep.keep_for(0, Some(1024)),
            (Duration::from_secs(30 * 86_400), false)
        );
        assert_eq!(
            sweep.keep_for(10 * 86_400, None),
            (Duration::from_secs(30 * 86_400), false)
        );
    }

    /// 这个模块里没有删除。保留期是一条读数，不是一个到点执行的语句。
    #[test]
    fn the_module_carries_no_delete_statement() {
        let source = include_str!("usage_retention.rs");
        let forbidden = ["DE", "LETE FROM"].join("");
        assert!(
            !source.to_uppercase().contains(&forbidden),
            "a delete statement came back into the measuring loop"
        );
    }

    /// 目标不变的一拍仍然是一拍：求值计数往上走，目标以天为单位登记，
    /// 并且读侧看到的天数跟着这一拍走。
    #[tokio::test]
    async fn a_beat_whose_target_does_not_move_still_counts() {
        let readings = Arc::new(RetentionReadings::new());
        let sweep = UsageRetention::new(
            PgPool::connect_lazy("postgres://example").expect("a lazy pool"),
            Duration::from_secs(30 * 86_400),
        )
        .with_readings(Arc::clone(&readings));
        let outcome = RetentionOutcome {
            held: 100,
            oldest_age_secs: 86_400,
            keep_secs: 7 * 86_400,
            keep_derived: true,
            uncovered: 0,
            uncovered_oldest_age_secs: 0,
        };
        for expected in 1..=2 {
            sweep.report(&outcome).await;
            let (target, beats, derived) = readings.reading(KNOB).expect("a beat");
            assert_eq!(target, 7.0);
            assert_eq!(beats, expected, "a steady target is still a beat");
            assert_eq!(readings.evaluations(KNOB), expected);
            assert!(derived);
        }
        assert_eq!(
            cog_core::retention::llm_usage_keep_days(),
            7,
            "the read side asks for the days the sweep actually keeps"
        );
    }
}
