//! 按人写的共用夹具：一条用量事实的写法与落点逐句相同。
//!
//! 读者已经从 `gateway_llm_usage` 切到事件流（`USAGE_READER_SOURCES` 里标 stream 的
//! 那一批口都读 `cogneva_event`），而夹具若只写行，读侧读到的就是「这一发没发生过」：
//! 有的断言以空结果通过，有的红在一句与被判的规则无关的话上。所以写行的用例同时
//! 写一条 `llm_call` 事实，身份由行 id 派生（`record.as_call` + `llm_call_event_id`），
//! 与落点（`cogneva::usage_landing_tx`）和回填是同一份拼法——两条路只有一套身份。

#![allow(dead_code)]

use chrono::{DateTime, Utc};
use sqlx::PgPool;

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

/// 写一条调用事实，与落点同一份拼法。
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
    let fields = payload.envelope(&event_id, "probe");
    let mut conn = pool
        .acquire()
        .await
        .expect("take a connection for the call fact");
    cog_storage::postgres::event_log::append_on(&mut conn, &fields, at)
        .await
        .expect("append the call fact");
}
