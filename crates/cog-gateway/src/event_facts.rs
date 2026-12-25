//! 内部零凭证面上的事件流事实摘要。
//!
//! 节点代理要确认自己读到的是 `cogneva_event` 正本，而不是任务图投影。这条读口
//! 挂在与任务账同一面的内部端口上，由持有事件流的存储实现回答；没有存储或读不到
//! 时明确回 503，不返回一张空表冒充「流上什么都没有」。

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::GatewayState;

/// Internal zero-credential path serving the recent event-stream facts.
pub const EVENTS_FACTS_PATH: &str = "/api/v1/events/facts";

// cap: fixed — 节点代理摘要读的窗口是「最近一小时」这个事实的名字，不是可调容量；
// 流按月分区、数据无穷，全量计数不适合每分钟从每个节点读。
pub const EVENT_FACTS_WINDOW_SECONDS: i64 = 3600;
// cap: fixed — 摘要只带回最近这么多条事实/任务事实，够判断「流在不在动、最新任务
// 事实是什么」，不是可调页长；要翻账走别的读面。
pub const EVENT_FACTS_ROWS: usize = 20;

/// 把存储读结果折成 HTTP 应答。单独成函数是为了在测试里用假存储判三种结局：
/// 没有事件流、读失败、读到事实。
pub async fn facts_response(store: Option<&Arc<dyn cog_core::EventStore>>) -> (StatusCode, Value) {
    let Some(store) = store else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "error": "event_stream_unwired",
                "message": "this process has no event stream store to read",
            }),
        );
    };
    match store
        .recent_facts(EVENT_FACTS_WINDOW_SECONDS, EVENT_FACTS_ROWS)
        .await
    {
        Ok(facts) => (
            StatusCode::OK,
            serde_json::to_value(facts).unwrap_or_else(
                |e| json!({"error": "event_stream_serialize", "message": e.to_string()}),
            ),
        ),
        Err(error) => (
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "error": "event_stream_unreadable",
                "message": error.to_string(),
            }),
        ),
    }
}

pub async fn event_facts_handler(State(state): State<Arc<GatewayState>>) -> Response {
    let (status, body) = facts_response(state.intent_events.as_ref()).await;
    (status, Json(body)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use std::collections::BTreeMap;

    struct FakeStore {
        facts: Result<cog_core::EventStreamFacts, String>,
    }

    #[async_trait::async_trait]
    impl cog_core::EventStore for FakeStore {
        fn writer(&self) -> &str {
            "fake"
        }
        fn next_event_id(&self) -> String {
            "e-1".into()
        }
        async fn append(&self, _event: cog_core::FactEvent) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn recent_facts(
            &self,
            _window_seconds: i64,
            _limit: usize,
        ) -> cog_core::SFResult<cog_core::EventStreamFacts> {
            match &self.facts {
                Ok(facts) => Ok(facts.clone()),
                Err(message) => Err(cog_core::SFError::Database(message.clone())),
            }
        }
    }

    fn sample_facts() -> cog_core::EventStreamFacts {
        let now = Utc::now();
        cog_core::EventStreamFacts {
            generated_at: now,
            window_seconds: EVENT_FACTS_WINDOW_SECONDS,
            latest_event_at: Some(now),
            latest_task_event_at: Some(now),
            recent_by_kind: BTreeMap::from([("task.transitioned".to_string(), 2)]),
            recent_task_by_kind: BTreeMap::from([("task.transitioned".to_string(), 2)]),
            latest: vec![cog_core::EventStreamFactRow {
                event_id: "e-1".into(),
                kind: "task.transitioned".into(),
                at: now,
                task_id: Some("t-1".into()),
            }],
            latest_task_events: vec![cog_core::EventStreamFactRow {
                event_id: "e-1".into(),
                kind: "task.transitioned".into(),
                at: now,
                task_id: Some("t-1".into()),
            }],
        }
    }

    #[tokio::test]
    async fn an_unwired_process_reports_unwired_instead_of_an_empty_stream() {
        let (status, body) = facts_response(None).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"], "event_stream_unwired");
    }

    #[tokio::test]
    async fn an_unreadable_stream_reports_unreadable_instead_of_zero_rows() {
        let store: Arc<dyn cog_core::EventStore> = Arc::new(FakeStore {
            facts: Err("db down".into()),
        });
        let (status, body) = facts_response(Some(&store)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"], "event_stream_unreadable");
        assert!(body["message"].as_str().unwrap().contains("db down"));
    }

    #[tokio::test]
    async fn a_readable_stream_returns_the_measured_facts() {
        let store: Arc<dyn cog_core::EventStore> = Arc::new(FakeStore {
            facts: Ok(sample_facts()),
        });
        let (status, body) = facts_response(Some(&store)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["recent_by_kind"]["task.transitioned"], 2);
        assert_eq!(body["latest_task_events"][0]["task_id"], "t-1");
    }
}
