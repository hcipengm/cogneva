//! 那条流唯一的写口：一份 SQL、一个 id 工厂、一次信封检查。
//!
//! 各族的构造器在 cog-core 里拼信封；这里只落库。新增一族事实时不该再复制一份
//! `INSERT`——复制出来的每一份都要各自与迁移保持逐列一致，而它们不会一起红。

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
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
}

impl EventLogStore {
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

// cap: fixed — 协议约定：一页事实的条数上限（订阅者不指定 limit 时的默认页，也是单次读取的上界）
const FACT_PAGE_MAX: i64 = 1000;

/// [`cog_core::FactStream`] 的库侧实现：读的是同一条流、同一份列清单。
///
/// 游标是 `event_id` 对应的 `seq`：`at` 会随多写者的钟漂，`seq` 是写入顺序。
/// 游标读不到（被归档或拼错）时报错而不是回空页——空页说的是「后面没有事实了」。
#[async_trait]
impl cog_core::FactStream for EventLogStore {
    fn writer(&self) -> &str {
        &self.writer
    }

    fn next_event_id(&self) -> String {
        <Self as cog_core::EventLog>::next_event_id(self)
    }

    async fn append_fact(&self, fields: EnvelopeFields) -> SFResult<cog_core::AppendOutcome> {
        let key = fields.idempotency_key.clone();
        let event_id = fields.event_id.clone();
        if let Some(existing) = self.identity_event_id(&key).await? {
            return Ok(cog_core::AppendOutcome {
                event_id: existing,
                created: false,
            });
        }
        <Self as cog_core::EventLog>::append(self, fields).await?;
        // 并发下另一次重投可能先占到同一个幂等槽：以库里那一条为准。
        match self.identity_event_id(&key).await? {
            Some(landed) if landed != event_id => Ok(cog_core::AppendOutcome {
                event_id: landed,
                created: false,
            }),
            _ => Ok(cog_core::AppendOutcome {
                event_id,
                created: true,
            }),
        }
    }

    async fn read_facts(&self, query: cog_core::FactQuery) -> SFResult<Vec<EnvelopeFields>> {
        let mut sql = String::from(
            "SELECT event_id, at, kind, step, payload_version, agent_id, task_id, \
                    causation_id, idempotency_key, session, workspace, writer, attributes \
               FROM cogneva_event WHERE seq > $1",
        );
        let since_seq = match query.since.as_deref() {
            Some(cursor) => sqlx::query_scalar::<_, i64>(
                "SELECT seq FROM cogneva_event WHERE event_id = $1 LIMIT 1",
            )
            .bind(cursor)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("read fact cursor: {e}")))?
            .ok_or_else(|| SFError::Validation(format!("unknown fact cursor: {cursor}")))?,
            None => 0,
        };
        let mut next_param = 2;
        let kinds_param = if query.kinds.is_empty() {
            None
        } else {
            sql.push_str(&format!(" AND kind = ANY(${next_param})"));
            next_param += 1;
            Some(query.kinds.clone())
        };
        let workspaces_param = match query.workspaces.as_ref() {
            None => None,
            Some(list) => {
                sql.push_str(&format!(" AND workspace = ANY(${next_param})"));
                next_param += 1;
                Some(list.clone())
            }
        };
        let limit = query
            .limit
            .map(|n| (n.max(1) as i64).min(FACT_PAGE_MAX))
            .unwrap_or(FACT_PAGE_MAX);
        sql.push_str(&format!(" ORDER BY seq ASC LIMIT ${next_param}"));
        let mut statement = sqlx::query(&sql).bind(since_seq);
        if let Some(kinds) = kinds_param {
            statement = statement.bind(kinds);
        }
        if let Some(workspaces) = workspaces_param {
            statement = statement.bind(workspaces);
        }
        let rows = statement
            .bind(limit)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("read facts: {e}")))?;
        use sqlx::Row;
        Ok(rows
            .into_iter()
            .map(|row| EnvelopeFields {
                event_id: row.get("event_id"),
                at: row.get("at"),
                kind: row.get("kind"),
                step: row.get("step"),
                payload_version: row.get("payload_version"),
                agent_id: row.get("agent_id"),
                task_id: row.get("task_id"),
                causation_id: row.get("causation_id"),
                idempotency_key: row.get("idempotency_key"),
                session: row.get("session"),
                workspace: row.get("workspace"),
                writer: row.get("writer"),
                attributes: row.get("attributes"),
            })
            .collect())
    }
}

impl EventLogStore {
    /// 幂等键已经落在哪条事件上；没有就是 `None`。
    async fn identity_event_id(&self, key: &str) -> SFResult<Option<String>> {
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
