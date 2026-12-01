//! 用量行与调用事实的同事务落点。
//!
//! 两样东西在同一个库、同一张事件流旁边；把它们放在一个事务里，是为了让「行进了、
//! 事件没进」这个中间态不存在。网关只拿到 `dyn UsageLanding`，看不到两张表。

use std::sync::Arc;

use cog_core::{EventPayload, LlmUsageRecord, UsageLanding};
use sqlx::PgPool;

/// 一个写者：一个库、一个部署名。
pub struct PostgresUsageLanding {
    pool: PgPool,
    writer: String,
}

impl PostgresUsageLanding {
    pub fn new(pool: PgPool, writer: impl Into<String>) -> Self {
        Self {
            pool,
            writer: writer.into(),
        }
    }

    /// 事件 id：与回填同一份拼法（`cog_core::llm_call_event_id`）。
    fn event_id(call_id: &str) -> String {
        cog_core::llm_call_event_id(call_id)
    }
}

#[async_trait::async_trait]
impl UsageLanding for PostgresUsageLanding {
    async fn land(&self, record: &LlmUsageRecord) -> Result<(), String> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| format!("begin usage landing: {e}"))?;
        // 停写行之后只剩事件这一份：读口已经全部从流上取数（`USAGE_READER_SOURCES`
        // 的每个 stream 口都调 `*_from_stream`，门判调用点），回填把历史行搬成了
        // 事件，`usage-parity --require-zero` 在现网归零。此前的部署声明
        // （`COGNEVA_LLM_USAGE_ROWS=stop`）是一次切换用的临时开关；切换已完成，
        // 开关随之退休——「人拍一个值」不是这份记录该有的形态。
        let row_id = uuid::Uuid::new_v4().to_string();
        let call = record.as_call(&row_id);
        let payload = EventPayload::LlmCall(call.clone());
        let event_id = Self::event_id(&call.call_id);
        let at = call.at;
        let fields = payload.envelope(&event_id, &self.writer, at);
        cog_storage::postgres::event_log::append_on(&mut tx, &fields)
            .await
            .map_err(|e| format!("usage event: {e}"))?;
        tx.commit()
            .await
            .map_err(|e| format!("commit usage landing: {e}"))
    }
}

/// 装配入口：把同一个池交给这个落点。
pub fn postgres_usage_landing(pool: PgPool, writer: impl Into<String>) -> Arc<dyn UsageLanding> {
    Arc::new(PostgresUsageLanding::new(pool, writer))
}

#[cfg(test)]
mod tests {
    /// 行不再被写：落点里不许再出现对行表的写口。没有这次改动这条会红——把
    /// `record_on` 放回去，行就又成了第二份记录，而读口已经没有一处读它。
    #[test]
    fn the_landing_writes_only_the_event() {
        let source = include_str!("usage_landing_tx.rs");
        // 落点到文件末尾（它后面只有用例模块）。不按「测试边界」切：那一步只许在
        // `cogneva/tests/common/rust_production.rs` 里算一次。
        let land = source
            .split("impl UsageLanding for PostgresUsageLanding")
            .nth(1)
            .unwrap_or("");
        let forbidden = format!("LlmUsageStore::{}", "record_on");
        assert!(
            !land.contains(&forbidden),
            "落点又在写用量行：读口已全部切到流上，行只会是一份没人读的第二记录"
        );
        assert!(
            land.contains("append_on"),
            "落点没有写事件：两份都不写等于这笔花销没有落在任何地方"
        );
    }
}
