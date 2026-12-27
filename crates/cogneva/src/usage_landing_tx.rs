//! 用量事件与正文的唯一落点：正文进已有大对象载体，事件进唯一事件流。
//!
//! 网关只拿到 `dyn UsageLanding`，看不到库。这里用同一个池写正文载体
//! （`PostgresBodyStore`）与事件流（`EventLogStore`），事件载荷只带指针与封口读数。

use std::sync::Arc;

use cog_core::{EventPayload, EventStore, FactEvent, LlmUsageRecord, UsageLanding};
use sqlx::PgPool;

/// 一个写者：一个库、一个部署名。
pub struct PostgresUsageLanding {
    pool: PgPool,
    events: cog_storage::postgres::event_log::EventLogStore,
}

impl PostgresUsageLanding {
    pub fn new(pool: PgPool, writer: impl Into<String>) -> Self {
        let events =
            cog_storage::postgres::event_log::EventLogStore::new(pool.clone(), writer.into());
        Self { pool, events }
    }
}

#[async_trait::async_trait]
impl UsageLanding for PostgresUsageLanding {
    async fn land(&self, record: &LlmUsageRecord) -> Result<(), String> {
        let row_id = uuid::Uuid::new_v4().to_string();
        let mut call = record.as_call(&row_id);
        let bodies = cog_storage::postgres::body_store::PostgresBodyStore::new(self.pool.clone());
        if let Some(request) = record.bodies.request.as_deref() {
            let body = cog_core::store_body(&bodies, request.as_bytes())
                .await
                .map_err(|e| format!("store request body: {e}"))?;
            call.request_body_oid = Some(body.oid);
            call.request_sha256 = Some(body.sha256);
            call.request_bytes = Some(body.bytes);
        }
        if let Some(response) = record.bodies.response.as_deref() {
            let body = cog_core::store_body(&bodies, response.as_bytes())
                .await
                .map_err(|e| format!("store response body: {e}"))?;
            call.response_body_oid = Some(body.oid);
            call.response_sha256 = Some(body.sha256);
            call.response_bytes = Some(body.bytes);
            call.response_seen_bytes = record.bodies.response_seen_bytes.or(Some(body.bytes));
        }
        call.request_body = record.bodies.request.clone();
        call.response_body = record.bodies.response.clone();
        self.events
            .append(FactEvent::new(EventPayload::LlmCall(call)))
            .await
            .map_err(|e| e.to_string())
    }
}

/// 装配入口：把同一个池交给这个落点。
pub fn postgres_usage_landing(pool: PgPool, writer: impl Into<String>) -> Arc<dyn UsageLanding> {
    Arc::new(PostgresUsageLanding::new(pool, writer))
}

#[cfg(test)]
mod tests {
    /// 落点只写事件流与大对象正文载体，不再有旧留底/用量表，也不另起正文表。
    #[test]
    fn the_landing_uses_the_event_stream_and_body_carrier_only() {
        let source = include_str!("usage_landing_tx.rs");
        assert!(source.contains("store_body("));
        assert!(source.contains("EventPayload::LlmCall"));
        let land = source
            .split("impl UsageLanding for PostgresUsageLanding")
            .nth(1)
            .unwrap_or("");
        let legacy_body = format!("{}{}", "llm_call", "_body");
        assert!(
            !land.contains("gateway_llm_usage")
                && !land.contains("gateway_llm_exchange")
                && !land.contains(&legacy_body)
        );
    }
}
