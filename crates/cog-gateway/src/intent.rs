//! 对话作为意图入口：进来的一句先落成一条意图，再去回答。
//!
//! 在此之前，属主在对话里说的话只有一处落点——对话记录。记录回答「这里有过一段
//! 对话」，不回答「这里有一件要办的事」，而两者在库里长得一样：一句「把这批门禁
//! 的归属改回来」与一句「今天几号」都是同样的一行。于是需要有人去做的那句话，只要
//! 属主不再提起，就再没有任何一方会去做它。
//!
//! 所以这一句进门时先落到事件流上（`intent_received`，原文不改写、一句话一行），
//! 由把意图变成待办的那条循环接手（`intent_triaged`）。落不进去也不让这一轮对话
//! 失败——它已经在上游答了一半——但不许静默：失败进计数，计数进 `/metrics`。
//!
//! 接线做成进程级单例而不是 `GatewayState` 的一个槽：那个结构每加一格，生产装配与
//! 五个夹具都要跟着改一遍，而漏掉的那一处不会报错，它会让入口安静地不写。接线在
//! 网关插件里发生一次。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use cog_core::IntentRow;
use tracing::warn;

/// 三个计数。
///
/// `received` 是被要求落下的句数，`failures` 是其中没落成的，`unwired` 是根本没有
/// 写者的。三个分开是因为修法不同：`unwired` 去查装配，`failures` 去查库，
/// `received` 只是分母——没有它，「失败 3 次」说不出是千分之三还是全部。
#[derive(Debug, Default)]
pub struct IntentWrites {
    pub failures: AtomicU64,
    pub unwired: AtomicU64,
}

pub fn counters() -> &'static IntentWrites {
    static C: OnceLock<IntentWrites> = OnceLock::new();
    C.get_or_init(IntentWrites::default)
}

pub const RECEIVED_TOTAL: &str = "cogneva_intent_received_total";
pub const FAILURES_TOTAL: &str = "cogneva_intent_receive_failures_total";
pub const UNWIRED_TOTAL: &str = "cogneva_intent_unwired_total";
pub const UNATTRIBUTED_TOTAL: &str = "cogneva_intent_unattributed_total";

/// 那一组计数的 Prometheus 文本。
pub fn readings() -> Vec<cog_core::contract::observability::RawMetric> {
    let c = counters();
    vec![
        cog_core::contract::observability::RawMetric::new(
            RECEIVED_TOTAL,
            cog_core::contract::intent_events::intent_received_total() as f64,
        ),
        cog_core::contract::observability::RawMetric::new(
            FAILURES_TOTAL,
            c.failures.load(Ordering::Relaxed) as f64,
        ),
        cog_core::contract::observability::RawMetric::new(
            UNWIRED_TOTAL,
            c.unwired.load(Ordering::Relaxed) as f64,
        ),
        cog_core::contract::observability::RawMetric::new(
            UNATTRIBUTED_TOTAL,
            cog_core::contract::intent_events::intent_unattributed_total() as f64,
        ),
    ]
}

/// 把一行意图写到这个进程的同一个落点。
///
/// 写者由调用方交进来（`GatewayState.intent_events`、对话那条路手里的同一份），
/// 这里不再藏一个进程级全局槽：同一份 sink 只有一个入口，漏装时 `None` 会计进
/// `unwired`，不会让某一条路安静地不写。
///
/// 空白的一句不是一次到达；写不进去也不中止调用方那一轮，但失败与未接线分开计数。
pub async fn record(
    sink: Option<&Arc<dyn cog_core::EventStore>>,
    mut row: IntentRow,
    event_id: Option<String>,
) -> Option<String> {
    if row.text.trim().is_empty() {
        return None;
    }
    let c = counters();
    match sink {
        Some(sink) => {
            if event_id.is_none() {
                if let Some(key) = row.idempotency_key.as_deref() {
                    match sink.event_id_for_idempotency(key).await {
                        Ok(Some(existing)) => return Some(existing),
                        Ok(None) => {}
                        Err(e) => {
                            warn!(error = %e, "could not read whether this intent already landed")
                        }
                    }
                }
            }
            // 事件 id 由写口发：这一行没有独立身份，它的键就是这条事实的 id。
            // 入口若已经先要了一个（附件、工具调用要指回它），就用那一个。
            let event_id = event_id.unwrap_or_else(|| sink.next_event_id());
            row.event_id = event_id.clone();
            if let Err(e) = sink
                .append(cog_core::intent_received_event(&row, &event_id))
                .await
            {
                c.failures.fetch_add(1, Ordering::Relaxed);
                warn!(
                    error = %e,
                    source = %row.source,
                    event_id = %row.event_id,
                    "this intent did not land; it stays only where it was said"
                );
                return None;
            }
            Some(event_id)
        }
        None => {
            cog_core::contract::intent_events::note_intent_received(&row.source);
            c.unwired.fetch_add(1, Ordering::Relaxed);
            warn!(
                source = %row.source,
                "no intent sink in this process; this turn stays a conversation only"
            );
            None
        }
    }
}

/// One arrival submitted through the single external entry primitive.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct IntentRequest {
    /// The entry adapter name; registered sources keep their own name.
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub said_by: String,
    #[serde(default)]
    pub addressed_to: String,
    pub text: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub external_id: Option<String>,
}

/// The accepted arrival's identity.
#[derive(Debug, Clone, serde::Serialize)]
pub struct IntentAccepted {
    pub event_id: String,
}

/// `POST /api/v1/intents` — the one external write entry: translate into an
/// [`IntentRow`] and write the arrival fact; triage happens downstream.
pub async fn submit_intent_handler(
    State(state): State<std::sync::Arc<crate::GatewayState>>,
    Json(req): Json<IntentRequest>,
) -> Result<(StatusCode, Json<IntentAccepted>), crate::error::ApiError> {
    if req.text.trim().is_empty() {
        return Err(crate::error::ApiError::bad_request(
            "an empty message is not an arrival",
        ));
    }
    if state.intent_events.is_none() {
        counters().unwired.fetch_add(1, Ordering::Relaxed);
        return Err(crate::error::ApiError::service_unavailable(
            "the intent stream is not wired in this process",
        ));
    }
    let source = if req.source.trim().is_empty() {
        "external".to_string()
    } else {
        req.source.trim().to_string()
    };
    let mut row = IntentRow::new(
        source.clone(),
        req.said_by,
        req.addressed_to,
        req.text,
        req.parent,
    );
    row.session = req.session;
    if let Some(external) = req
        .external_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
    {
        row.idempotency_key = Some(format!("{source}:{}", external.trim()));
    }
    let event_id = record(state.intent_events.as_ref(), row, None)
        .await
        .ok_or_else(|| crate::error::ApiError::internal("the intent arrival did not land"))?;
    Ok((StatusCode::ACCEPTED, Json(IntentAccepted { event_id })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::sync::Mutex;

    /// 三个计数是进程级的：并行用例会把失败数加在别人的分母上。
    fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
        static GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        GATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[derive(Default)]
    struct Recorder {
        rows: Mutex<Vec<IntentRow>>,
        fail: bool,
    }

    #[async_trait]
    impl cog_core::EventStore for Recorder {
        fn writer(&self) -> &str {
            "test"
        }
        fn next_event_id(&self) -> String {
            format!("T{}", self.rows.lock().unwrap().len())
        }
        async fn append(&self, event: cog_core::FactEvent) -> cog_core::SFResult<()> {
            if self.fail {
                return Err(cog_core::SFError::Database("boom".into()));
            }
            if let cog_core::EventPayload::IntentRecorded(row) = event.payload {
                self.rows.lock().unwrap().push(row);
            }
            Ok(())
        }
    }

    fn chat_row(session: &str, owner: &str, addressed_to: &str, text: &str) -> IntentRow {
        let mut row = IntentRow::new("chat", owner, addressed_to, text, None);
        row.event_id = format!("intent-{session}-{text}");
        row
    }

    /// 一行交给同一个落点；写进去的是入口给的收件人，不是空的。
    #[allow(clippy::await_holding_lock)] // 测试串行化：这道守卫故意跨 await 持有
    #[tokio::test]
    async fn a_row_reaches_the_one_sink_with_its_addressee() {
        let _gate = one_at_a_time();
        let recorder = Arc::new(Recorder::default());
        let sink: Arc<dyn cog_core::EventStore> = recorder.clone();
        record(
            Some(&sink),
            chat_row("s1", "owner", "luna-1", "把这批门禁的归属改回来"),
            None,
        )
        .await;
        let rows = recorder.rows.lock().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].source, "chat");
        assert_eq!(rows[0].said_by, "owner");
        assert_eq!(rows[0].addressed_to, "luna-1");
        assert_eq!(rows[0].text, "把这批门禁的归属改回来");
    }

    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn an_unregistered_source_is_counted_by_the_arrival_fact() {
        let _gate = one_at_a_time();
        let recorder = Arc::new(Recorder::default());
        let sink: Arc<dyn cog_core::EventStore> = recorder.clone();
        let before = cog_core::contract::intent_events::intent_unattributed_total();
        let row = cog_core::IntentRow::new("mystery-adapter", "owner", "", "do it", None);
        record(Some(&sink), row, None).await;
        let after = cog_core::contract::intent_events::intent_unattributed_total();
        assert!(
            after > before,
            "an unregistered source must move the counter"
        );
    }

    /// 空白的一句不是到达；写不进去记成失败，不让它静默变成「没有说过」。
    #[allow(clippy::await_holding_lock)] // 测试串行化：这道守卫故意跨 await 持有
    #[tokio::test]
    async fn an_empty_turn_is_not_an_intent_and_a_failure_is_counted() {
        let _gate = one_at_a_time();
        let recorder = Arc::new(Recorder {
            rows: Mutex::default(),
            fail: true,
        });
        let sink: Arc<dyn cog_core::EventStore> = recorder.clone();
        let before = cog_core::contract::intent_events::intent_received_total();
        record(Some(&sink), chat_row("s1", "owner", "luna-1", "   "), None).await;
        assert_eq!(
            cog_core::contract::intent_events::intent_received_total(),
            before
        );
        let failures = counters().failures.load(Ordering::Relaxed);
        record(
            Some(&sink),
            chat_row("s1", "owner", "luna-1", "这是一句话"),
            None,
        )
        .await;
        assert!(counters().failures.load(Ordering::Relaxed) > failures);
        assert!(recorder.rows.lock().unwrap().is_empty());
    }

    /// 写口发的 id 就是这一行的键：调用方拿到它，才能让自己的其它事实指回来。
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn the_writer_hands_back_the_id_it_used() {
        let _gate = one_at_a_time();
        let recorder = Arc::new(Recorder::default());
        let sink: Arc<dyn cog_core::EventStore> = recorder.clone();
        let id = record(
            Some(&sink),
            chat_row("s1", "owner", "luna-1", "把这件事办了"),
            None,
        )
        .await
        .expect("这一行落地了");
        let rows = recorder.rows.lock().unwrap();
        assert_eq!(rows[0].event_id, id, "回执与行上的是同一个 id");
    }

    /// 入口先要了一个 id（附件要先指回来）时，意图行就用那一个。
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn a_caller_supplied_id_is_the_row_key() {
        let _gate = one_at_a_time();
        let recorder = Arc::new(Recorder::default());
        let sink: Arc<dyn cog_core::EventStore> = recorder.clone();
        let id = record(
            Some(&sink),
            chat_row("s1", "owner", "luna-1", "把这件事办了"),
            Some("01INTENTCALLER".into()),
        )
        .await
        .expect("这一行落地了");
        assert_eq!(id, "01INTENTCALLER");
        assert_eq!(recorder.rows.lock().unwrap()[0].event_id, "01INTENTCALLER");
    }

    /// 同一个 external_id 重投：读回已经落下的那条事件 id，不再追加第二条。
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn an_external_id_already_recorded_returns_its_event_without_a_second_append() {
        let _gate = one_at_a_time();
        struct Existing {
            appends: std::sync::atomic::AtomicUsize,
        }
        #[async_trait]
        impl cog_core::EventStore for Existing {
            fn writer(&self) -> &str {
                "test"
            }
            fn next_event_id(&self) -> String {
                "NEW-ID".into()
            }
            async fn append(&self, _: cog_core::FactEvent) -> cog_core::SFResult<()> {
                self.appends.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            async fn event_id_for_idempotency(
                &self,
                key: &str,
            ) -> cog_core::SFResult<Option<String>> {
                Ok((key == "external:issue-7").then(|| "OLD-ID".to_string()))
            }
        }
        let store = Arc::new(Existing {
            appends: std::sync::atomic::AtomicUsize::new(0),
        });
        let sink: Arc<dyn cog_core::EventStore> = store.clone();
        let mut row = chat_row("s1", "owner", "luna-1", "同一条外部消息");
        row.idempotency_key = Some("external:issue-7".into());
        let id = record(Some(&sink), row, None)
            .await
            .expect("the existing id");
        assert_eq!(id, "OLD-ID");
        assert_eq!(store.appends.load(Ordering::Relaxed), 0);
    }

    /// 没有装写者与写失败是两件事：前者是装配，后者是库。
    #[allow(clippy::await_holding_lock)] // 测试串行化：这道守卫故意跨 await 持有
    #[tokio::test]
    async fn an_unwired_process_counts_the_miss() {
        let _gate = one_at_a_time();
        let before = counters().unwired.load(Ordering::Relaxed);
        record(
            None,
            chat_row("s1", "owner", "luna-1", "把这件事办了"),
            None,
        )
        .await;
        assert!(counters().unwired.load(Ordering::Relaxed) > before);
    }
}
