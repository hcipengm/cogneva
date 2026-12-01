//! 按人写的共用夹具：把一条用量事实写进事件流，读侧就看得见这一发。
//!
//! 读者已经切到流上（`USAGE_READER_SOURCES` 里标 stream 的口都读 `cogneva_event`），
//! 夹具若只写 `gateway_llm_usage` 行，读到的就是「这一发没发生过」：有的断言以空
//! 结果通过，有的红在一句与被判的规则无关的话上。
//!
//! 信封由 cog-core 的契约类型给（`EventPayload::envelope`），与落点同一份拼法；这里
//! 只带一份 INSERT 的列清单——`cog-storage` 是这个 crate 够不到的边（星形依赖：除
//! 装配件外每个 crate 只许指向 base），所以写口的那一行只能在这里照抄，并由连库
//! 用例自己保证它与迁移的列一致。

#![allow(dead_code)]

use chrono::{DateTime, Utc};
use sqlx::PgPool;

/// 写一条调用事实：身份由行 id 派生（`record.as_call` + `llm_call_event_id`），与落点
/// 和回填是同一份拼法——两条路只有一套身份。
pub async fn append_call(
    pool: &PgPool,
    record: &cog_core::LlmUsageRecord,
    row_id: &str,
    at: DateTime<Utc>,
) {
    let mut call = record.as_call(row_id);
    // 事实发生在哪一刻由夹具说：窗口读的是这一格，拿 `now()` 冒充会让「昨天的那一发」
    // 落进今天。
    call.at = at;
    let payload = cog_core::EventPayload::LlmCall(call.clone());
    let event_id = cog_core::llm_call_event_id(&call.call_id);
    let fields = payload.envelope(&event_id, "probe", chrono::Utc::now());
    append_fields(pool, &fields, at).await;
}

/// 写一份信封：列清单与 `event_log::INSERT` 逐列相同（含 `recorded_at`）。
pub async fn append_fields(pool: &PgPool, f: &cog_core::EnvelopeFields, at: DateTime<Utc>) {
    sqlx::query(
        "INSERT INTO cogneva_event (\
            event_id, kind, subject_kind, subject_id, unit_of_work, step, outcome, attempt, \
            idempotency_key, causation_id, batch_id, session_id, actor, writer, scope, \
            payload_version, attributes, at, recorded_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, \
                 $16, $17, $18, NOW()) \
         ON CONFLICT (writer, idempotency_key) DO NOTHING",
    )
    .bind(&f.event_id)
    .bind(&f.kind)
    .bind(&f.subject_kind)
    .bind(&f.subject_id)
    .bind(&f.unit_of_work)
    .bind(&f.step)
    .bind(&f.outcome)
    .bind(f.attempt)
    .bind(&f.idempotency_key)
    .bind(&f.causation_id)
    .bind(&f.batch_id)
    .bind(&f.session_id)
    .bind(&f.actor)
    .bind(&f.writer)
    .bind(&f.scope)
    .bind(f.payload_version)
    .bind(&f.attributes)
    .bind(at)
    .execute(pool)
    .await
    .expect("append the fact");
}

/// 一个只往库里追加的 [`cog_core::EventStore`]：skip 与 verdict 两处 store 的
/// `with_events` 要给它们一个真写口，而 `cog-storage` 不在这个 crate 的依赖里。
pub struct SqlEventStore {
    pool: PgPool,
    writer: String,
}

impl SqlEventStore {
    pub fn new(pool: PgPool, writer: impl Into<String>) -> Self {
        Self {
            pool,
            writer: writer.into(),
        }
    }
}

#[async_trait::async_trait]
impl cog_core::EventStore for SqlEventStore {
    fn writer(&self) -> &str {
        &self.writer
    }

    fn next_event_id(&self) -> String {
        uuid::Uuid::new_v4().to_string()
    }

    async fn append(&self, event: cog_core::FactEvent) -> cog_core::SFResult<()> {
        let event_id = event
            .event_id
            .clone()
            .unwrap_or_else(|| <Self as cog_core::EventStore>::next_event_id(self));
        let fields = event
            .payload
            .envelope(&event_id, &self.writer, chrono::Utc::now());
        let at = event
            .at
            .or_else(|| event.payload.at())
            .unwrap_or_else(Utc::now);
        append_fields(&self.pool, &fields, at).await;
        Ok(())
    }
}

/// 事件流的写口：要接 `with_events` 那类钩子的夹具用它。
pub fn event_store(
    pool: &PgPool,
    writer: impl Into<String>,
) -> std::sync::Arc<dyn cog_core::EventStore> {
    std::sync::Arc::new(SqlEventStore::new(pool.clone(), writer))
}

/// 一条最小的调用记录：夹具要的是身份、结束词与 token，其余格子取中性值。
pub fn call_record(
    upstream: &str,
    actor: &str,
    result: &str,
    owner: Option<&str>,
    task: Option<&str>,
    tokens_input: u64,
) -> cog_core::LlmUsageRecord {
    cog_core::LlmUsageRecord {
        finish_reason: None,
        ttft_ms: None,
        refused_scope: None,
        upstream: upstream.to_string(),
        api_style: "openai".to_string(),
        model: "test-model".to_string(),
        result: result.to_string(),
        actor: actor.to_string(),
        origin: "gateway_pool".to_string(),
        tokens_input,
        tokens_output: 0,
        tokens_cached: 0,
        tokens_cache_created: None,
        tokens_reasoning: None,
        usage_outcome: None,
        estimated_input: None,
        prompt_manifest: None,
        prompt_dropped: None,
        cost_micros: None,
        price_book: None,
        refusal_kind: None,
        retry_after_secs: None,
        task: task.map(str::to_string),
        owner: owner.map(str::to_string),
        session: None,
        latency_ms: 1,
        pace: None,
    }
}
