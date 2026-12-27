//! 那条流唯一的写口：一份 SQL、一个 id 工厂、一次信封检查。
//!
//! 各族的构造器在 cog-core 里拼信封；这里只落库。新增一族事实时不该再复制一份
//! `INSERT`——复制出来的每一份都要各自与迁移保持逐列一致，而它们不会一起红。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

use cog_core::{check as check_envelope, EnvelopeFields, EventLog, SFError, SFResult};

/// 事实流新行的通知频道：正本的写口在同一个事务里发 `pg_notify`，别的进程的
/// 订阅者经 `LISTEN` 收到 `event_id` 再回正本读整行。通知只是「有新的一行」，
/// 不携带载荷的第二份副本。
const FACT_NOTIFY_CHANNEL: &str = "cogneva_event";

const INSERT: &str = "\
WITH ins AS (\
INSERT INTO cogneva_event (\
    event_id, at, kind, step, payload_version, agent_id, task_id, causation_id, \
    idempotency_key, session, workspace, writer, attributes, recorded_at) \
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, NOW()) \
RETURNING event_id) \
SELECT pg_notify('cogneva_event', event_id) FROM ins";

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
WITH ins AS (\
INSERT INTO cogneva_event (\
    event_id, at, kind, step, payload_version, agent_id, task_id, causation_id, \
    idempotency_key, session, workspace, writer, attributes, recorded_at) \
SELECT t.event_id, t.at, t.kind, t.step, t.payload_version, t.agent_id, t.task_id, \
       t.causation_id, t.idempotency_key, t.session, t.workspace, t.writer, t.attributes, NOW() \
  FROM UNNEST($1::text[], $2::timestamptz[], $3::text[], $4::text[], $5::int4[], \
              $6::text[], $7::text[], $8::text[], $9::text[], $10::text[], $11::text[], \
              $12::text[], $13::text[]) \
       AS t(event_id, at, kind, step, payload_version, agent_id, task_id, causation_id, \
            idempotency_key, session, workspace, writer, attributes) \
RETURNING event_id) \
SELECT pg_notify('cogneva_event', event_id) FROM ins";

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
    // 任务族里的转移/尝试/租约事实由库里按任务 id 派生，构造器只填了 task_id；
    // 工作区是任务的属性，写口在这里从最新定义补齐，否则多租户订阅按 workspace
    // 过滤时会把它们漏掉（它们的 workspace 列是 NULL）。
    let workspace: Option<String> = if fields.workspace.is_none() {
        match fields.task_id.as_deref() {
            Some(task_id) => sqlx::query_scalar::<_, Option<String>>(
                "SELECT NULLIF(workspace, '') FROM cogneva_event \
                  WHERE task_id = $1 AND kind IN ('task.defined', 'task_defined') \
                  ORDER BY at DESC, seq DESC LIMIT 1",
            )
            .bind(task_id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(|e| SFError::Database(format!("derive task workspace: {e}")))?
            .flatten(),
            None => None,
        }
    } else {
        fields.workspace.clone()
    };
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
        .bind(workspace.as_deref())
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
    /// 归档冷段的对象后端：装配时对象后端晚于事件流发布，这里留一个槽，
    /// 装好后 `read_facts` 就能把搬走的月份当同一条流的冷段续读。
    cold: Arc<OnceLock<ColdFacts>>,
    /// 已读过的归档段（归档对象封口后不再改写，按对象键缓存解析结果）。
    cold_cache: Mutex<HashMap<String, Arc<Vec<ColdRow>>>>,
}

/// 归档冷段：归档命令把整月写成 `<prefix>/<YYYY-MM>.ndjson`（每行一行 `to_jsonb`
/// 的整行），读面按同一份对象键把它当同一条流的早段读回来。
pub struct ColdFacts {
    backend: Arc<dyn cog_core::ObjectBackend>,
    prefix: String,
}

impl ColdFacts {
    pub fn new(backend: Arc<dyn cog_core::ObjectBackend>) -> Self {
        let prefix = std::env::var(cog_core::env::FACT_ARCHIVE_PREFIX)
            .unwrap_or_else(|_| cog_core::env::DEFAULT_FACT_ARCHIVE_PREFIX.to_string());
        Self { backend, prefix }
    }
}

struct ColdRow {
    seq: i64,
    envelope: EnvelopeFields,
}

async fn hydrate_llm_call_row(
    pool: &PgPool,
    row: Option<sqlx::postgres::PgRow>,
) -> SFResult<Option<cog_core::LlmCall>> {
    let Some(row) = row else { return Ok(None) };
    let call_id: String = row
        .try_get("idempotency_key")
        .map_err(|e| SFError::Database(format!("read call identity: {e}")))?;
    let actor: String = row.try_get("agent_id").unwrap_or_default();
    let text: String = row
        .try_get("attributes")
        .map_err(|e| SFError::Database(format!("read call payload: {e}")))?;
    let at: DateTime<Utc> = row
        .try_get("at")
        .map_err(|e| SFError::Database(format!("read call time: {e}")))?;
    let attributes: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
        SFError::Database(format!(
            "call {call_id} carries a payload that is not JSON: {e}"
        ))
    })?;
    let Some(mut call) = cog_core::LlmCall::from_attributes(call_id, actor, &attributes, at) else {
        return Ok(None);
    };
    if let Some(oid) = call.request_body_oid {
        let bytes = crate::postgres::large_object::read_all(pool, oid).await?;
        call.request_body = Some(String::from_utf8_lossy(&bytes).into_owned());
    }
    if let Some(oid) = call.response_body_oid {
        let bytes = crate::postgres::large_object::read_all(pool, oid).await?;
        call.response_body = Some(String::from_utf8_lossy(&bytes).into_owned());
    }
    Ok(Some(call))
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

    async fn intent_triage_event_id(&self, arrival_event_id: &str) -> SFResult<Option<String>> {
        sqlx::query_scalar::<_, String>(
            "SELECT triage_event_id FROM cogneva_intent_triage \
              WHERE arrival_event_id = $1 LIMIT 1",
        )
        .bind(arrival_event_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("read intent triage claim: {e}")))
    }

    async fn llm_call_by_id(&self, call_id: &str) -> SFResult<Option<cog_core::LlmCall>> {
        let row = sqlx::query(
            "SELECT idempotency_key, agent_id, attributes, at FROM cogneva_event \
              WHERE kind = 'llm_call' AND idempotency_key = $1 \
              ORDER BY at DESC, event_id DESC LIMIT 1",
        )
        .bind(call_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("read llm_call {call_id}: {e}")))?;
        hydrate_llm_call_row(&self.pool, row).await
    }

    async fn latest_llm_call(
        &self,
        actor: &str,
        task_id: Option<&str>,
    ) -> SFResult<Option<cog_core::LlmCall>> {
        let row = sqlx::query(
            "SELECT idempotency_key, agent_id, attributes, at FROM cogneva_event \
              WHERE kind = 'llm_call' AND agent_id = $1 \
                AND (($2::text IS NULL AND task_id IS NULL) OR task_id = $2) \
              ORDER BY at DESC, event_id DESC LIMIT 1",
        )
        .bind(actor)
        .bind(task_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("read latest llm_call for {actor}: {e}")))?;
        hydrate_llm_call_row(&self.pool, row).await
    }

    async fn llm_call_for_stage(&self, stage: &str) -> SFResult<Option<cog_core::LlmCall>> {
        // 与迁移里的部分表达式索引同一份表达式：事件量实测（2026-12-27：
        // 622k 条 llm_call）逐行转 jsonb 扫了 18 秒，索引把这一查压回点查。
        let row = sqlx::query(
            "SELECT idempotency_key, agent_id, attributes, at FROM cogneva_event \
              WHERE kind = 'llm_call' \
                AND (NULLIF(attributes, '')::jsonb ->> 'stage') = $1 \
              ORDER BY at DESC, event_id DESC LIMIT 1",
        )
        .bind(stage)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("read llm_call for stage {stage}: {e}")))?;
        hydrate_llm_call_row(&self.pool, row).await
    }

    async fn stage_tool_call(&self, stage: &str) -> SFResult<Option<cog_core::ToolCallEvent>> {
        let row = sqlx::query(
            "SELECT idempotency_key, agent_id, task_id, session, causation_id, attributes, at \
               FROM cogneva_event \
              WHERE kind = 'tool_call' AND session = $1 \
                AND (NULLIF(attributes, '')::jsonb ->> 'tool') = $2 \
              ORDER BY at DESC, event_id DESC LIMIT 1",
        )
        .bind(stage)
        .bind(cog_core::PGE_HARVEST_TOOL)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("read stage tool call for {stage}: {e}")))?;
        let Some(row) = row else { return Ok(None) };
        let call_id: String = row
            .try_get("idempotency_key")
            .map_err(|e| SFError::Database(format!("read stage tool call identity: {e}")))?;
        let actor: String = row.try_get("agent_id").unwrap_or_default();
        let unit_of_work: Option<String> = row.try_get("task_id").unwrap_or_default();
        let session: Option<String> = row.try_get("session").unwrap_or_default();
        let causation: Option<String> = row.try_get("causation_id").unwrap_or_default();
        let text: String = row
            .try_get("attributes")
            .map_err(|e| SFError::Database(format!("read stage tool call payload: {e}")))?;
        let at: DateTime<Utc> = row
            .try_get("at")
            .map_err(|e| SFError::Database(format!("read stage tool call time: {e}")))?;
        let attributes: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
            SFError::Database(format!(
                "stage tool call {call_id} carries a payload that is not JSON: {e}"
            ))
        })?;
        let Some(mut call) = cog_core::ToolCallEvent::from_attributes(
            call_id,
            unit_of_work.unwrap_or_default(),
            actor,
            &attributes,
            at,
        ) else {
            return Ok(None);
        };
        call.session = session;
        call.causation = causation;
        Ok(Some(call))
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
            cold: Arc::new(OnceLock::new()),
            cold_cache: Mutex::new(HashMap::new()),
        }
    }

    /// 接上指标后端：之后每一次 append 都记一条耗时。
    pub fn with_metrics(mut self, metrics: Option<Arc<dyn cog_core::MetricsBackend>>) -> Self {
        self.metrics = metrics;
        self
    }

    /// 冷段后端的装配槽：对象后端建好后由装配处填进去。
    pub fn with_cold_slot(mut self, slot: Arc<OnceLock<ColdFacts>>) -> Self {
        self.cold = slot;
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
            // One arrival gets one triage fact across every writer and process:
            // the claim slot is the primary key on `cogneva_intent_triage`, so a
            // second `intent_triaged` for the same causation is dropped inside
            // the same transaction that would have written it.
            if fields.kind == "intent_triaged" {
                if let Some(arrival) = fields.causation_id.as_deref() {
                    let claimed: Option<String> = sqlx::query_scalar(
                        "INSERT INTO cogneva_intent_triage (arrival_event_id, triage_event_id, at) \
                         VALUES ($1, $2, $3) \
                         ON CONFLICT (arrival_event_id) DO NOTHING \
                         RETURNING triage_event_id",
                    )
                    .bind(arrival)
                    .bind(&fields.event_id)
                    .bind(fields.at)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(|e| SFError::Database(format!("claim intent triage: {e}")))?;
                    if claimed.is_none() {
                        tx.rollback().await.map_err(|e| {
                            SFError::Database(format!("rollback duplicate triage: {e}"))
                        })?;
                        return Ok(());
                    }
                }
            }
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

// cap: fixed — 协议约定：单页事实的条数固定为 1000（订阅者不指定 limit 时的默认页，也是单次读取的上界）
// keep: 删掉后单页大小退回调用方给多少读多少，一次订阅就可能把整条流拉进内存；由「协议约定的一页」兜住
const FACT_PAGE_SIZE: i64 = 1000;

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

    async fn head(&self) -> SFResult<Option<String>> {
        sqlx::query_scalar::<_, String>(
            "SELECT event_id FROM cogneva_event ORDER BY seq DESC LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("read the fact stream head: {e}")))
    }

    async fn tail(&self) -> SFResult<Box<dyn cog_core::FactTail>> {
        let mut listener = sqlx::postgres::PgListener::connect_with(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("open the fact tail: {e}")))?;
        listener
            .listen(FACT_NOTIFY_CHANNEL)
            .await
            .map_err(|e| SFError::Database(format!("listen on {FACT_NOTIFY_CHANNEL}: {e}")))?;
        Ok(Box::new(PgFactTail {
            listener,
            pool: self.pool.clone(),
        }))
    }

    async fn task_exists(&self, task_id: &str) -> SFResult<bool> {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM task_current_read WHERE task_id = $1)",
        )
        .bind(task_id)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| SFError::Database(format!("check task existence: {e}")))
    }

    async fn read_facts(&self, query: cog_core::FactQuery) -> SFResult<Vec<EnvelopeFields>> {
        let limit = query
            .limit
            .map(|n| (n.max(1) as i64).min(FACT_PAGE_SIZE))
            .unwrap_or(FACT_PAGE_SIZE);
        let mut since_seq: Option<i64> = None;
        let mut cursor_in_cold = false;
        if let Some(cursor) = query.since.as_deref() {
            since_seq = sqlx::query_scalar::<_, i64>(
                "SELECT seq FROM cogneva_event WHERE event_id = $1 LIMIT 1",
            )
            .bind(cursor)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("read fact cursor: {e}")))?;
            if since_seq.is_none() {
                if let Some(cold) = self.cold.get() {
                    since_seq = cold_cursor_seq(cold, &self.cold_cache, cursor).await?;
                    cursor_in_cold = since_seq.is_some();
                }
            }
            if since_seq.is_none() {
                return Err(SFError::Validation(format!(
                    "unknown fact cursor: {cursor}"
                )));
            }
        }
        let after_seq = since_seq.unwrap_or(0);
        let mut result: Vec<EnvelopeFields> = Vec::new();
        // 游标在在线段时，归档段全都早于游标，不必翻；游标为空（从头重放）或落在
        // 归档段时，先透明读冷段，再接着读在线段，调用方看到的仍是一条连续的流。
        if query.since.is_none() || cursor_in_cold {
            if let Some(cold) = self.cold.get() {
                let cold_rows =
                    cold_rows_after(cold, &self.cold_cache, after_seq, &query, limit).await?;
                result.extend(cold_rows.into_iter().map(|row| row.envelope));
            }
        }
        let online_limit = limit - result.len() as i64;
        if online_limit <= 0 {
            return Ok(result);
        }
        let mut sql = String::from(
            "SELECT event_id, at, kind, step, payload_version, agent_id, task_id, \
                    causation_id, idempotency_key, session, workspace, writer, attributes \
               FROM cogneva_event WHERE seq > $1",
        );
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
        sql.push_str(&format!(" ORDER BY seq ASC LIMIT ${next_param}"));
        let mut statement = sqlx::query(&sql).bind(after_seq);
        if let Some(kinds) = kinds_param {
            statement = statement.bind(kinds);
        }
        if let Some(workspaces) = workspaces_param {
            statement = statement.bind(workspaces);
        }
        let rows = statement
            .bind(online_limit)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("read facts: {e}")))?;
        result.extend(rows.into_iter().map(envelope_from_row));
        Ok(result)
    }
}

/// 冷段对象键的月份段：`<prefix>/YYYY-MM.ndjson` 的文件名就是月份。
fn cold_month_suffix(key: &str) -> Option<&str> {
    let name = key.rsplit('/').next()?;
    let month = name.strip_suffix(".ndjson")?;
    if month.len() == 7
        && month.as_bytes()[4] == b'-'
        && month[..4].bytes().all(|b| b.is_ascii_digit())
        && month[5..].bytes().all(|b| b.is_ascii_digit())
    {
        Some(key)
    } else {
        None
    }
}

fn cold_line_to_row(line: &str) -> Option<ColdRow> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let text = |name: &str| -> Option<String> {
        value.get(name).and_then(|v| v.as_str()).map(str::to_string)
    };
    let opt_text = |name: &str| -> Option<String> {
        match value.get(name) {
            Some(serde_json::Value::String(s)) if !s.is_empty() => Some(s.clone()),
            _ => None,
        }
    };
    let at = chrono::DateTime::parse_from_rfc3339(value.get("at")?.as_str()?)
        .ok()?
        .with_timezone(&Utc);
    let attributes = match value.get("attributes") {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
        None => "{}".to_string(),
    };
    Some(ColdRow {
        seq: value.get("seq")?.as_i64()?,
        envelope: EnvelopeFields {
            event_id: text("event_id")?,
            at,
            kind: text("kind")?,
            step: text("step").unwrap_or_default(),
            payload_version: value
                .get("payload_version")
                .and_then(|v| v.as_i64())
                .unwrap_or(1) as i32,
            agent_id: text("agent_id").unwrap_or_default(),
            task_id: opt_text("task_id"),
            causation_id: opt_text("causation_id"),
            idempotency_key: text("idempotency_key").unwrap_or_default(),
            session: opt_text("session"),
            workspace: opt_text("workspace"),
            writer: text("writer").unwrap_or_default(),
            attributes,
        },
    })
}

async fn load_cold_segments(
    cold: &ColdFacts,
    cache: &Mutex<HashMap<String, Arc<Vec<ColdRow>>>>,
) -> SFResult<Vec<Arc<Vec<ColdRow>>>> {
    let trimmed = cold.prefix.trim_end_matches('/');
    let listing = if trimmed.is_empty() {
        None
    } else {
        Some(format!("{trimmed}/"))
    };
    let mut keys = cold.backend.list(listing.as_deref()).await?;
    keys.sort();
    let mut segments = Vec::new();
    for key in keys {
        if cold_month_suffix(&key).is_none() {
            continue;
        }
        if let Some(hit) = cache
            .lock()
            .map_err(|_| SFError::Database("cold archive cache poisoned".into()))?
            .get(&key)
            .cloned()
        {
            segments.push(hit);
            continue;
        }
        let bytes =
            cold.backend.get(&key).await?.ok_or_else(|| {
                SFError::Database(format!("archived fact segment {key} is missing"))
            })?;
        let text = String::from_utf8(bytes).map_err(|e| {
            SFError::Database(format!("archived fact segment {key} is not UTF-8: {e}"))
        })?;
        let mut rows = Vec::new();
        for (index, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let row = cold_line_to_row(line).ok_or_else(|| {
                SFError::Database(format!(
                    "archived fact segment {key} line {} cannot be decoded",
                    index + 1
                ))
            })?;
            rows.push(row);
        }
        let rows = Arc::new(rows);
        cache
            .lock()
            .map_err(|_| SFError::Database("cold archive cache poisoned".into()))?
            .insert(key, Arc::clone(&rows));
        segments.push(rows);
    }
    Ok(segments)
}

async fn cold_cursor_seq(
    cold: &ColdFacts,
    cache: &Mutex<HashMap<String, Arc<Vec<ColdRow>>>>,
    cursor: &str,
) -> SFResult<Option<i64>> {
    for segment in load_cold_segments(cold, cache).await? {
        if let Some(row) = segment.iter().find(|row| row.envelope.event_id == cursor) {
            return Ok(Some(row.seq));
        }
    }
    Ok(None)
}

fn cold_row_matches(row: &ColdRow, query: &cog_core::FactQuery) -> bool {
    if !query.kinds.is_empty() && !query.kinds.contains(&row.envelope.kind) {
        return false;
    }
    match query.workspaces.as_ref() {
        None => true,
        Some(list) => row
            .envelope
            .workspace
            .as_ref()
            .map(|w| list.contains(w))
            .unwrap_or(false),
    }
}

async fn cold_rows_after(
    cold: &ColdFacts,
    cache: &Mutex<HashMap<String, Arc<Vec<ColdRow>>>>,
    after_seq: i64,
    query: &cog_core::FactQuery,
    limit: i64,
) -> SFResult<Vec<ColdRow>> {
    let mut rows: Vec<ColdRow> = Vec::new();
    for segment in load_cold_segments(cold, cache).await? {
        for row in segment.iter() {
            if row.seq > after_seq && cold_row_matches(row, query) {
                rows.push(ColdRow {
                    seq: row.seq,
                    envelope: row.envelope.clone(),
                });
            }
        }
    }
    rows.sort_by_key(|row| row.seq);
    rows.truncate(limit.max(0) as usize);
    Ok(rows)
}

/// 正本的一行 → 信封十三列（读面与尾巴共用同一份列名）。
fn envelope_from_row(row: sqlx::postgres::PgRow) -> EnvelopeFields {
    EnvelopeFields {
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
    }
}

/// 跨进程的事实尾巴：`LISTEN` 收到一条 `event_id` 就回正本把整行读回来。
struct PgFactTail {
    listener: sqlx::postgres::PgListener,
    pool: PgPool,
}

#[async_trait]
impl cog_core::FactTail for PgFactTail {
    async fn next(&mut self) -> SFResult<EnvelopeFields> {
        loop {
            let notification = self
                .listener
                .recv()
                .await
                .map_err(|e| SFError::Database(format!("fact tail recv: {e}")))?;
            let event_id = notification.payload().to_string();
            let row = sqlx::query(
                "SELECT event_id, at, kind, step, payload_version, agent_id, task_id, \
                        causation_id, idempotency_key, session, workspace, writer, attributes \
                   FROM cogneva_event WHERE event_id = $1 LIMIT 1",
            )
            .bind(&event_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| SFError::Database(format!("read notified fact {event_id}: {e}")))?;
            if let Some(row) = row {
                return Ok(envelope_from_row(row));
            }
        }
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

#[cfg(test)]
mod fact_tail_tests {
    use super::{FACT_NOTIFY_CHANNEL, INSERT, INSERT_BATCH};

    /// 写口的 SQL 与监听端用的是同一个频道名：两处各写一个词，改一处就悄悄没人收。
    #[test]
    fn the_writer_notifies_the_channel_the_tail_listens_on() {
        assert!(INSERT.contains(&format!("pg_notify('{FACT_NOTIFY_CHANNEL}'")));
        assert!(INSERT_BATCH.contains(&format!("pg_notify('{FACT_NOTIFY_CHANNEL}'")));
        assert!(INSERT.contains("RETURNING event_id"));
        assert!(INSERT_BATCH.contains("RETURNING event_id"));
    }
}

#[cfg(test)]
mod cold_archive_tests {
    use super::*;
    use cog_core::{FactQuery, ObjectBackend};

    fn line(seq: i64, id: &str, kind: &str, workspace: Option<&str>) -> String {
        serde_json::json!({
            "seq": seq,
            "event_id": id,
            "at": "2026-01-15T00:00:00+00:00",
            "kind": kind,
            "step": "x",
            "payload_version": 1,
            "agent_id": "agent-1",
            "task_id": null,
            "causation_id": null,
            "idempotency_key": format!("key-{id}"),
            "session": null,
            "workspace": workspace,
            "writer": "w",
            "attributes": "{}",
        })
        .to_string()
    }

    #[tokio::test]
    async fn a_cursor_in_an_archived_month_continues_into_the_next_month() {
        let backend: Arc<dyn ObjectBackend> = Arc::new(crate::MemoryObjectBackend::new());
        let month_one = [
            line(1, "evt-1", "task.defined", Some("ws-a")),
            line(2, "evt-2", "task.transitioned", Some("ws-a")),
        ]
        .join("\n");
        let month_two = [
            line(3, "evt-3", "task.transitioned", Some("ws-b")),
            line(4, "evt-4", "task.transitioned", Some("ws-a")),
        ]
        .join("\n");
        backend
            .put("facts/2026-01.ndjson", month_one.as_bytes())
            .await
            .unwrap();
        backend
            .put("facts/2026-02.ndjson", month_two.as_bytes())
            .await
            .unwrap();
        let cold = ColdFacts::new(backend);
        let cache = Mutex::new(HashMap::new());

        let cursor_seq = cold_cursor_seq(&cold, &cache, "evt-2").await.unwrap();
        assert_eq!(cursor_seq, Some(2), "归档段里的旧游标仍要能定位");

        let query = FactQuery {
            since: Some("evt-2".into()),
            kinds: vec!["task.transitioned".into()],
            workspaces: Some(vec!["ws-a".into()]),
            limit: None,
        };
        let rows = cold_rows_after(&cold, &cache, cursor_seq.unwrap(), &query, 10)
            .await
            .unwrap();
        let ids: Vec<&str> = rows.iter().map(|r| r.envelope.event_id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["evt-4"],
            "要从归档月份接着读下一个月，并守住过滤条件"
        );

        let unfiltered = FactQuery {
            since: Some("evt-2".into()),
            ..Default::default()
        };
        let rows = cold_rows_after(&cold, &cache, 2, &unfiltered, 10)
            .await
            .unwrap();
        let ids: Vec<&str> = rows.iter().map(|r| r.envelope.event_id.as_str()).collect();
        assert_eq!(ids, vec!["evt-3", "evt-4"]);
    }

    #[test]
    fn only_month_named_objects_are_treated_as_fact_segments() {
        assert!(cold_month_suffix("facts/2026-01.ndjson").is_some());
        assert!(cold_month_suffix("facts/notes.ndjson").is_none());
        assert!(cold_month_suffix("facts/2026-1.ndjson").is_none());
    }
}
