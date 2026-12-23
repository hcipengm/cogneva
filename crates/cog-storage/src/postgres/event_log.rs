//! 那条流唯一的写口：一份 SQL、一个 id 工厂、一次信封检查。
//!
//! 各族的构造器在 cog-core 里拼信封；这里只落库。新增一族事实时不该再复制一份
//! `INSERT`——复制出来的每一份都要各自与迁移保持逐列一致，而它们不会一起红。

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::PgPool;

use cog_core::{check as check_envelope, EnvelopeFields, EventLog, SFError, SFResult};

const INSERT: &str = "\
INSERT INTO cogneva_event (\
    event_id, at, kind, step, payload_version, agent_id, task_id, causation_id, \
    idempotency_key, session, workspace, writer, attributes, recorded_at) \
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, NOW())";

/// 先占身份槽：一条事实一行、一次重试不写第二遍。分区表上放不下全局唯一键，
/// 这两条唯一性住在 `cogneva_event_identity`（不分区）；写在同一条连接/事务上，
/// 因此「占到槽」与「写上事实」一起成功或一起回滚。
const CLAIM: &str = "\
INSERT INTO cogneva_event_identity (event_id, writer, idempotency_key, at) \
VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING";

/// 一页的占槽：与 [`CLAIM`] 同一条规则，只多一次往返的批量形态。
const CLAIM_BATCH: &str = "\
INSERT INTO cogneva_event_identity (event_id, writer, idempotency_key, at) \
SELECT * FROM UNNEST($1::text[], $2::text[], $3::text[], $4::timestamptz[]) \
ON CONFLICT DO NOTHING RETURNING event_id";

/// 一页写成一条语句：回填的批量形态，与 [`append_on`] 同一份列清单。
///
/// 逐行调用 [`append_on`] 时每行一次往返（2026-11-28 现网实测：一页 500 行一个事务
/// 仍要 1.2–1.8 秒，564k 行约四小时，而安全网关的启动探针 5 分钟就把进程杀掉重来）。
/// 行数不变、列不变、检查不变，少的只是往返。
const INSERT_BATCH: &str = "\
INSERT INTO cogneva_event (\
    event_id, at, kind, step, payload_version, agent_id, task_id, causation_id, \
    idempotency_key, session, workspace, writer, attributes, recorded_at) \
SELECT t.event_id, t.at, t.kind, t.step, t.payload_version, t.agent_id, t.task_id, \
       t.causation_id, t.idempotency_key, t.session, t.workspace, t.writer, t.attributes, NOW() \
  FROM UNNEST($1::text[], $2::timestamptz[], $3::text[], $4::text[], $5::int4[], \
              $6::text[], $7::text[], $8::text[], $9::text[], $10::text[], $11::text[], \
              $12::text[], $13::text[]) \
       AS t(event_id, at, kind, step, payload_version, agent_id, task_id, causation_id, \
            idempotency_key, session, workspace, writer, attributes)";

/// 同一份信封检查、同一份列清单，一次往返写一族行。
///
/// 空页是合法的：回填翻到末尾时就是空的一页，不写、也不报错。
pub async fn append_batch_on(
    conn: &mut sqlx::PgConnection,
    rows: &[EnvelopeFields],
) -> cog_core::SFResult<()> {
    for fields in rows {
        check_envelope(fields).map_err(|defect| {
            SFError::Database(format!(
                "{} refused before it was written: {}",
                fields.kind,
                defect.as_str()
            ))
        })?;
    }
    if rows.is_empty() {
        return Ok(());
    }
    // 先占槽：同一批里的重复（同 event_id 或同 writer+key）在一条语句里折成一行；
    // 没占到的行不写事实——那就是「重试不写第二遍」。
    let claimed: Vec<String> = sqlx::query_scalar(CLAIM_BATCH)
        .bind(rows.iter().map(|f| f.event_id.clone()).collect::<Vec<_>>())
        .bind(rows.iter().map(|f| f.writer.clone()).collect::<Vec<_>>())
        .bind(
            rows.iter()
                .map(|f| f.idempotency_key.clone())
                .collect::<Vec<_>>(),
        )
        .bind(rows.iter().map(|f| f.at).collect::<Vec<_>>())
        .fetch_all(&mut *conn)
        .await
        .map_err(|e| SFError::Database(format!("claim a batch of envelopes: {e}")))?;
    if claimed.is_empty() {
        return Ok(());
    }
    let keep: std::collections::HashSet<&str> = claimed.iter().map(String::as_str).collect();
    let rows: Vec<&EnvelopeFields> = rows
        .iter()
        .filter(|f| keep.contains(f.event_id.as_str()))
        .collect();
    let mut event_id = Vec::with_capacity(rows.len());
    let mut at = Vec::with_capacity(rows.len());
    let mut kind = Vec::with_capacity(rows.len());
    let mut step = Vec::with_capacity(rows.len());
    let mut payload_version = Vec::with_capacity(rows.len());
    let mut agent_id = Vec::with_capacity(rows.len());
    let mut task_id = Vec::with_capacity(rows.len());
    let mut causation_id = Vec::with_capacity(rows.len());
    let mut idempotency_key = Vec::with_capacity(rows.len());
    let mut session = Vec::with_capacity(rows.len());
    let mut workspace = Vec::with_capacity(rows.len());
    let mut writer = Vec::with_capacity(rows.len());
    let mut attributes = Vec::with_capacity(rows.len());
    for f in &rows {
        event_id.push(f.event_id.clone());
        at.push(f.at);
        kind.push(f.kind.clone());
        step.push(f.step.clone());
        payload_version.push(f.payload_version);
        agent_id.push(f.agent_id.clone());
        task_id.push(f.task_id.clone());
        causation_id.push(f.causation_id.clone());
        idempotency_key.push(f.idempotency_key.clone());
        session.push(f.session.clone());
        workspace.push(f.workspace.clone());
        writer.push(f.writer.clone());
        attributes.push(f.attributes.clone());
    }
    sqlx::query(INSERT_BATCH)
        .bind(event_id)
        .bind(at)
        .bind(kind)
        .bind(step)
        .bind(payload_version)
        .bind(agent_id)
        .bind(task_id)
        .bind(causation_id)
        .bind(idempotency_key)
        .bind(session)
        .bind(workspace)
        .bind(writer)
        .bind(attributes)
        .execute(&mut *conn)
        .await
        .map_err(|e| SFError::Database(format!("append batch: {e}")))?;
    Ok(())
}

/// 在调用方的事务/连接上写一条。唯一写口在事务路径上的形态。
///
/// 任务是成批写的（定义、转移、尝试在一个事务里），不能用另开的连接——那会让
/// 「这一条事件」与它描述的那次转移分属两个事务。所以写口的 SQL 抽成这个函数，
/// trait 实现与事务路径都走它；知道 `cogneva_event` 列的地方仍然只有这一个文件。
pub async fn append_on(
    conn: &mut sqlx::PgConnection,
    fields: &EnvelopeFields,
) -> cog_core::SFResult<()> {
    check_envelope(fields).map_err(|defect| {
        SFError::Database(format!(
            "{} refused before it was written: {}",
            fields.kind,
            defect.as_str()
        ))
    })?;
    let claimed = sqlx::query(CLAIM)
        .bind(&fields.event_id)
        .bind(&fields.writer)
        .bind(&fields.idempotency_key)
        .bind(fields.at)
        .execute(&mut *conn)
        .await
        .map_err(|e| SFError::Database(format!("claim {}: {e}", fields.kind)))?;
    if claimed.rows_affected() == 0 {
        // 同一条事实的重放：身份槽已经有人，事实不写第二遍。
        return Ok(());
    }
    sqlx::query(INSERT)
        .bind(&fields.event_id)
        .bind(fields.at)
        .bind(&fields.kind)
        .bind(&fields.step)
        .bind(fields.payload_version)
        .bind(&fields.agent_id)
        .bind(&fields.task_id)
        .bind(&fields.causation_id)
        .bind(&fields.idempotency_key)
        .bind(&fields.session)
        .bind(&fields.workspace)
        .bind(&fields.writer)
        .bind(&fields.attributes)
        .execute(&mut *conn)
        .await
        .map_err(|e| SFError::Database(format!("append {}: {e}", fields.kind)))?;
    Ok(())
}

/// 唯一写口的 Postgres 实现。
pub struct EventLogStore {
    pool: PgPool,
    writer: String,
    ids: std::sync::Mutex<cog_core::EventIdFactory>,
    /// 写一条要多久：p99 是「存储还跟不跟得上」的写入面读数。没接指标后端时
    /// 不记，append 的行为不变。
    metrics: Option<Arc<dyn cog_core::MetricsBackend>>,
}

#[async_trait]
impl cog_core::EventStore for EventLogStore {
    fn writer(&self) -> &str {
        &self.writer
    }

    fn next_event_id(&self) -> String {
        <Self as cog_core::EventLog>::next_event_id(self)
    }

    async fn event_id_for_idempotency(&self, key: &str) -> SFResult<Option<String>> {
        sqlx::query_scalar::<_, String>(
            "SELECT event_id FROM cogneva_event_identity \
              WHERE writer = $1 AND idempotency_key = $2 LIMIT 1",
        )
        .bind(&self.writer)
        .bind(key)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("read event identity: {e}")))
    }

    async fn append(&self, event: cog_core::FactEvent) -> SFResult<()> {
        let event_id = event
            .event_id
            .clone()
            .unwrap_or_else(|| <Self as cog_core::EventLog>::next_event_id(self));
        let at = event
            .at
            .or_else(|| event.payload.at())
            .unwrap_or_else(Utc::now);
        let fields = event.payload.envelope(&event_id, &self.writer, at);
        <Self as cog_core::EventLog>::append(self, fields).await
    }

    async fn recent_facts(
        &self,
        window_seconds: i64,
        limit: usize,
    ) -> SFResult<cog_core::EventStreamFacts> {
        self.recent_stream_facts(window_seconds, limit).await
    }
}

impl EventLogStore {
    /// Read a bounded summary directly from `cogneva_event`: the store's own
    /// truth, not a projected task table. The window and row cap keep the read
    /// off the whole stream (which is partitioned by month and grows forever).
    pub async fn recent_stream_facts(
        &self,
        window_seconds: i64,
        limit: usize,
    ) -> SFResult<cog_core::EventStreamFacts> {
        let generated_at = Utc::now();
        let since = generated_at - chrono::Duration::seconds(window_seconds.max(0));
        let limit = limit.max(1) as i64;
        let latest: Vec<(String, String, DateTime<Utc>, Option<String>)> = sqlx::query_as(
            "SELECT event_id, kind, at, task_id FROM cogneva_event \
             ORDER BY at DESC LIMIT $1",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("read latest event stream facts: {e}")))?;
        let task_events: Vec<(String, String, DateTime<Utc>, Option<String>)> = sqlx::query_as(
            "SELECT event_id, kind, at, task_id FROM cogneva_event \
             WHERE at > $1 AND task_id IS NOT NULL ORDER BY at DESC LIMIT $2",
        )
        .bind(since)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("read latest task event facts: {e}")))?;
        let recent_by_kind: Vec<(String, i64)> = sqlx::query_as(
            "SELECT kind, count(*) AS rows FROM cogneva_event \
             WHERE at > $1 GROUP BY kind",
        )
        .bind(since)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("count recent event kinds: {e}")))?;
        let recent_task_by_kind: Vec<(String, i64)> = sqlx::query_as(
            "SELECT kind, count(*) AS rows FROM cogneva_event \
             WHERE at > $1 AND task_id IS NOT NULL GROUP BY kind",
        )
        .bind(since)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("count recent task event kinds: {e}")))?;

        let to_row =
            |(event_id, kind, at, task_id): (String, String, DateTime<Utc>, Option<String>)| {
                cog_core::EventStreamFactRow {
                    event_id,
                    kind,
                    at,
                    task_id,
                }
            };
        let latest: Vec<_> = latest.into_iter().map(to_row).collect();
        let latest_task_events: Vec<_> = task_events.into_iter().map(to_row).collect();
        let latest_event_at = latest.first().map(|row| row.at);
        let latest_task_event_at = latest_task_events.first().map(|row| row.at);
        let recent_by_kind = recent_by_kind
            .into_iter()
            .map(|(kind, rows)| (kind, rows.max(0) as u64))
            .collect();
        let recent_task_by_kind = recent_task_by_kind
            .into_iter()
            .map(|(kind, rows)| (kind, rows.max(0) as u64))
            .collect();
        Ok(cog_core::EventStreamFacts {
            generated_at,
            window_seconds: window_seconds.max(0),
            latest_event_at,
            latest_task_event_at,
            recent_by_kind,
            recent_task_by_kind,
            latest,
            latest_task_events,
        })
    }

    pub fn new(pool: PgPool, writer: impl Into<String>) -> Self {
        let now_ms = Utc::now().timestamp_millis().max(0) as u64;
        let mut seed = [0u8; 10];
        seed.copy_from_slice(&uuid::Uuid::new_v4().into_bytes()[..10]);
        Self {
            pool,
            writer: writer.into(),
            ids: std::sync::Mutex::new(cog_core::EventIdFactory::seeded(now_ms, seed)),
            metrics: None,
        }
    }

    /// 接上指标后端：之后每一次 append 都记一条耗时。
    pub fn with_metrics(mut self, metrics: Option<Arc<dyn cog_core::MetricsBackend>>) -> Self {
        self.metrics = metrics;
        self
    }
}

/// 记下一次 append 的耗时。单独成函数是为了它能被单独判：`append` 走的是库，
/// 而这条读数只关于「记没记」，与库在不在无关。
pub(crate) async fn observe_append(
    metrics: Option<&Arc<dyn cog_core::MetricsBackend>>,
    kind: &str,
    secs: f64,
) {
    let Some(metrics) = metrics else {
        return;
    };
    let labels = HashMap::from([(crate::LABEL_KIND.to_string(), kind.to_string())]);
    if let Err(e) = metrics
        .record_histogram(cog_core::metric_names::EVENT_APPEND_SECONDS, secs, labels)
        .await
    {
        // 记不下来不是 append 的失败：这一条事实仍然写进去了。
        tracing::debug!(error = %e, "append 的耗时没有记下来");
    }
}

#[async_trait]
impl EventLog for EventLogStore {
    fn writer(&self) -> &str {
        &self.writer
    }

    fn next_event_id(&self) -> String {
        let now_ms = Utc::now().timestamp_millis().max(0) as u64;
        self.ids
            .lock()
            .expect("the event id generator is not shared across panics")
            .next(now_ms)
    }

    /// 一条事件的每一列都从 `fields` 落：因果、批号、尝试、版本不再有第二条入口。
    async fn append(&self, fields: EnvelopeFields) -> SFResult<()> {
        let started = std::time::Instant::now();
        let result = async {
            // 占槽与写事实必须同生共死：占到了槽而事实没写进去，重试会被槽挡掉，
            // 那一条事实就永远丢了。单条 append 没有调用方的事务，所以这里自己开。
            let mut tx = self
                .pool
                .begin()
                .await
                .map_err(|e| SFError::Database(format!("begin an append: {e}")))?;
            append_on(&mut tx, &fields).await?;
            tx.commit()
                .await
                .map_err(|e| SFError::Database(format!("commit an append: {e}")))
        }
        .await;
        observe_append(
            self.metrics.as_ref(),
            &fields.kind,
            started.elapsed().as_secs_f64(),
        )
        .await;
        result
    }
}

#[cfg(test)]
mod append_reading_tests {
    use super::observe_append;
    use chrono::{Duration, Utc};
    use std::sync::Arc;

    /// 接上指标后端时，一次 append 的耗时要落成一条带 `kind` 的直方图样本。
    ///
    /// 没有这一条，`append_pressure` 判词要的写入延迟读数在树上是空的——判词
    /// 会把这一条永远记成「量不到」，而「量不到」与「存储跟得上」在面板上是
    /// 两句话。
    #[tokio::test]
    async fn an_append_observation_reaches_the_histogram() {
        let metrics = Arc::new(crate::MemoryMetricsBackend::new());
        let as_trait: Arc<dyn cog_core::MetricsBackend> = metrics.clone();
        observe_append(Some(&as_trait), "change_landed", 0.0123).await;
        let now = Utc::now();
        let samples = as_trait
            .query_histogram_range(
                cog_core::metric_names::EVENT_APPEND_SECONDS.as_str(),
                now - Duration::seconds(5),
                now + Duration::seconds(5),
            )
            .await
            .expect("histogram query");
        assert_eq!(samples.len(), 1, "一次 append 应当落一条样本");
        assert!((samples[0].value - 0.0123).abs() < 1e-9);
        assert_eq!(
            samples[0].labels.get("kind"),
            Some(&"change_landed".to_string())
        );
    }

    /// 没接指标后端时不记，append 的调用点不需要知道这件事。
    #[tokio::test]
    async fn without_a_backend_nothing_is_recorded() {
        observe_append(None, "change_landed", 0.01).await;
    }
}
