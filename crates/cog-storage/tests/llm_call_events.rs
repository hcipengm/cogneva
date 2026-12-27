//! The `llm_call` write path against a live PostgreSQL.
//!
//! Two claims, and both are the server's answer rather than the caller's:
//!
//! - one call writes one row, with the envelope the stream's readers select by
//!   (kind, subject, writer, idempotency key) and the payload parseable as JSON
//!   in `attributes`;
//! - replaying the same call writes nothing the second time, because the
//!   identity is the idempotency key -- a retried call is the same spend, not a
//!   second one.
//!
//! Ignored by default; needs `COGNEVA_TEST_DATABASE_URL`. The case owns a schema
//! of its own and drops it, so the live stream is never touched:
//!
//! ```text
//! COGNEVA_TEST_DATABASE_URL=postgres://user:pw@127.0.0.1:5432/throwaway \
//!   cargo test -p cog-storage --test llm_call_events -- --ignored
//! ```

mod common;

use chrono::Utc;
use sqlx::PgPool;

use cog_core::{BodyStore, EventPayload, EventStore, FactEvent, LlmCall};
use cog_storage::postgres::body_store::PostgresBodyStore;
use cog_storage::postgres::event_log::EventLogStore;
use cog_storage::LlmCallEventStore;

/// A schema carrying this run's event table, dropped when the case ends.
struct Scratch {
    pool: PgPool,
    schema: String,
}

impl Scratch {
    async fn new(case: &str) -> Self {
        let schema = cog_test_support::own_schema(
            &cog_test_support::database_url(),
            &format!("probe_llm_call_{case}"),
        )
        .await;
        let pool =
            cog_test_support::schema_pool_with(&cog_test_support::database_url(), &schema, 2).await;
        // 事件表按迁移链建：手搭最小列集会在下一次信封 / 分区迁移之后与真表分叉
        // （2026-12-09：旧列还在、新列没有，写入口报缺列）。
        common::apply_migration_files(
            &pool,
            &[
                "117_event_stream.up.sql",
                "119_event_payload_is_json.up.sql",
                "124_event_payload_query_columns.up.sql",
                "128_event_round_batch_is_text.up.sql",
                "129_event_envelope_position.up.sql",
                "130_event_session_id.up.sql",
                "143_event_attribute_columns.up.sql",
                "150_envelope_terminal_shape.up.sql",
                "151_event_stream_partitioned.up.sql",
                "178_pge_stage_facts.up.sql",
                "179_pge_stage_index.up.sql",
            ],
        )
        .await;
        Self { pool, schema }
    }

    async fn rows(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM cogneva_event")
            .fetch_one(&self.pool)
            .await
            .expect("count the events")
    }

    async fn done(self) {
        cog_test_support::drop_schema(&cog_test_support::database_url(), &self.schema).await;
    }
}

fn call(id: &str) -> LlmCall {
    LlmCall {
        call_id: id.to_string(),
        upstream: "probe".into(),
        api_style: "openai".into(),
        model: "probe-model".into(),
        result: "ok".into(),
        input_tokens: 10,
        output_tokens: 20,
        cached_tokens: 0,
        cache_created_tokens: None,
        origin: "gateway_pool".into(),
        owner: None,
        latency_ms: Some(30),
        task_id: Some("task-1".into()),
        actor: "probe-actor".into(),
        cost_micros: None,
        price_book: None,
        session: None,
        batch_id: None,
        pace: None,
        tokens_reasoning: None,
        refusal_kind: None,
        retry_after_secs: None,
        usage_outcome: None,
        estimated_input: None,
        refused_scope: None,
        finish_reason: None,
        ttft_ms: None,
        prompt_manifest: None,
        prompt_dropped: None,
        request_sha256: None,
        request_bytes: None,
        response_sha256: None,
        response_bytes: None,
        response_seen_bytes: None,
        request_body_oid: None,
        response_body_oid: None,
        stage: None,
        request_body: None,
        response_body: None,
        at: Utc::now(),
    }
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn one_call_writes_one_row_with_the_envelope_readers_select_by() {
    let scratch = Scratch::new("envelope").await;
    let store = EventLogStore::new(scratch.pool.clone(), "probe-deployment");
    let body_store = PostgresBodyStore::new(scratch.pool.clone());
    let request_text = "{\"messages\":[{\"role\":\"user\"}]}".to_string();
    let response_text = "{\"content\":[{\"type\":\"text\",\"text\":\"ok\"}]}".to_string();
    let request_ref = cog_core::store_body(&body_store, request_text.as_bytes())
        .await
        .expect("store request body");
    let response_ref = cog_core::store_body(&body_store, response_text.as_bytes())
        .await
        .expect("store response body");
    let mut call = call("call-1");
    call.request_body_oid = Some(request_ref.oid);
    call.request_sha256 = Some(request_ref.sha256.clone());
    call.request_bytes = Some(request_ref.bytes);
    call.response_body_oid = Some(response_ref.oid);
    call.response_sha256 = Some(response_ref.sha256.clone());
    call.response_bytes = Some(response_ref.bytes);
    call.response_seen_bytes = Some(response_ref.bytes);
    call.request_body = Some(request_text.clone());
    call.response_body = Some(response_text.clone());
    store
        .append(FactEvent::new(EventPayload::LlmCall(call)))
        .await
        .expect("append");

    let row = sqlx::query(
        "SELECT kind, agent_id, task_id, writer, idempotency_key, attributes
           FROM cogneva_event WHERE idempotency_key = 'call-1'",
    )
    .fetch_one(&scratch.pool)
    .await
    .expect("the row is there");
    use sqlx::Row;
    assert_eq!(row.get::<String, _>("kind"), "llm_call");
    assert_eq!(row.get::<String, _>("agent_id"), "probe-actor");
    assert_eq!(row.get::<String, _>("writer"), "probe-deployment");
    let payload: serde_json::Value = serde_json::from_str(&row.get::<String, _>("attributes"))
        .expect("attributes has to parse as an object, not as a string holding JSON");
    assert_eq!(payload["model"], "probe-model");
    assert_eq!(payload["input_tokens"], 10);
    assert_eq!(payload["request_body_oid"], request_ref.oid);
    assert_eq!(payload["response_body_oid"], response_ref.oid);
    assert_eq!(payload["response_bytes"], response_ref.bytes);
    assert!(
        payload.get("request_body").is_none() && payload.get("response_body").is_none(),
        "正文不进事件载荷：{payload}"
    );
    let loaded = store
        .llm_call_by_id("call-1")
        .await
        .expect("load")
        .expect("call exists");
    assert_eq!(loaded.request_body.as_deref(), Some(request_text.as_str()));
    assert_eq!(
        loaded.response_body.as_deref(),
        Some(response_text.as_str())
    );
    assert_eq!(
        row.get::<Option<String>, _>("task_id").as_deref(),
        Some("task-1"),
        "the task belongs to the envelope, not the payload"
    );
    cog_storage::postgres::large_object::unlink(&scratch.pool, request_ref.oid)
        .await
        .expect("cleanup request body");
    cog_storage::postgres::large_object::unlink(&scratch.pool, response_ref.oid)
        .await
        .expect("cleanup response body");
    scratch.done().await;
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn replaying_the_same_call_writes_nothing_the_second_time() {
    let scratch = Scratch::new("idempotent").await;
    let store = LlmCallEventStore::new(scratch.pool.clone(), "probe-deployment");
    store.append(&call("call-1")).await.expect("first");
    store.append(&call("call-1")).await.expect("replay");
    assert_eq!(
        scratch.rows().await,
        1,
        "a retried call is the same spend, not a second one"
    );
    scratch.done().await;
}

/// Stages are found from the marker on `llm_call` itself; a harvested tree diff
/// is recorded as a `pge_stage` adoption fact whose body sits in the existing
/// large-object carrier. No stage index table is created or read.
#[tokio::test]
#[ignore = "needs a live PostgreSQL via COGNEVA_TEST_DATABASE_URL"]
async fn stage_markers_and_harvest_facts_are_read_from_the_event_stream() {
    let scratch = Scratch::new("stage").await;
    let store = EventLogStore::new(scratch.pool.clone(), "probe-deployment");
    let body_store = PostgresBodyStore::new(scratch.pool.clone());
    let marker = "task=stage-probe;gen=1;repair=0;stage=generated;req=abc";
    let response_text =
        "{\"content\":[{\"type\":\"text\",\"text\":\"diff --git a/wrong.rs b/wrong.rs\\n\"}]}";
    let response_ref = cog_core::store_body(&body_store, response_text.as_bytes())
        .await
        .expect("store response body");
    let mut call = call("stage-call-1");
    call.task_id = Some("stage-probe".into());
    call.stage = Some(marker.into());
    call.response_body_oid = Some(response_ref.oid);
    call.response_sha256 = Some(response_ref.sha256.clone());
    call.response_bytes = Some(response_ref.bytes);
    call.response_seen_bytes = Some(response_ref.bytes);
    store
        .append(FactEvent::new(EventPayload::LlmCall(call)))
        .await
        .expect("append llm call");
    let found = store
        .llm_call_for_stage(marker)
        .await
        .expect("read by marker")
        .expect("the staged call is found");
    assert_eq!(
        found.response_body.as_deref(),
        Some(response_text),
        "stage lookup hydrates the canonical response"
    );

    let tree = b"diff --git a/x.rs b/x.rs\n";
    let diff_ref = cog_core::store_body(&body_store, tree)
        .await
        .expect("store harvested diff");
    let fact = cog_core::PgeStageFact {
        stage: marker.to_string(),
        call_id: "stage-call-1".into(),
        output_oid: Some(diff_ref.oid),
        output_sha256: Some(diff_ref.sha256.clone()),
        output_bytes: Some(diff_ref.bytes),
    };
    store
        .append(FactEvent::new(EventPayload::PgeStage(fact)))
        .await
        .expect("append stage adoption fact");
    let found = store
        .pge_stage_fact(marker)
        .await
        .expect("read stage fact")
        .expect("the stage fact is found by its marker");
    assert_eq!(found.call_id, "stage-call-1");
    let oid = found.output_oid.expect("body pointer");
    assert_eq!(
        PostgresBodyStore::new(scratch.pool.clone())
            .read(oid)
            .await
            .unwrap(),
        tree
    );
    assert_eq!(
        store
            .llm_call_id_for_stage(marker)
            .await
            .unwrap()
            .as_deref(),
        Some("stage-call-1")
    );
    let indexed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_indexes \
          WHERE schemaname = current_schema() \
            AND indexname IN ('idx_cogneva_event_llm_stage', 'idx_cogneva_event_pge_stage')",
    )
    .fetch_one(&scratch.pool)
    .await
    .expect("read index catalogue");
    assert_eq!(indexed, 2, "both stage marker partial indexes exist");

    cog_storage::postgres::large_object::unlink(&scratch.pool, response_ref.oid)
        .await
        .expect("cleanup response body");
    cog_storage::postgres::large_object::unlink(&scratch.pool, diff_ref.oid)
        .await
        .expect("cleanup harvested body");
    scratch.done().await;
}
