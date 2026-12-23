//! End-to-end integration tests for the cogneva operational pipeline.
//! These tests exercise the full stack:
//!   HTTP → Gateway → Auth → Quota → DagExecutor → SquadExecutor
//!   → RawLogger → TierMigrator → RawLogIndexStore → MetricsBackend
//! Each test constructs a fresh `GatewayState` backed by memory-only
//! implementations so no external DB or filesystem persistence is required
//! (except for the transient raw-log temp dir). Redis backs the quota manager
//! and has no in-memory stand-in, so a test skips when none is reachable.

use crate::common;

use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
};
use chrono::Utc;
use redis::AsyncCommands;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::sync::broadcast;
use tower::ServiceExt;

use cog_auth::jwt::{JwtConfig, JwtManager};
use cog_core::{
    GatewayConfig, MetricsBackend, ObjectBackend, RawLogger, ShutdownSignal, TierPolicy, User,
    UserStatus, UserType,
};
use cog_gateway::{create_router, GatewayState};
use cog_memory::{
    IngestionPipeline, MemoryMemoryBackend, MetricsInstrumentedMemoryBackend, RuleBasedExtractor,
};
use cog_quota::QuotaManager;
use cog_storage::{
    MemoryMetricsBackend, MemoryObjectBackend, MemoryRawLogIndexStore, MemoryRawLogger,
    TierMigrator,
};

// ─── Test harness ────────────────────────────────────────────────────

/// A fully wired test app. Lives inside the same process so we can
/// inspect internal state (logger records, metrics samples, …).
struct TestApp {
    state: Arc<GatewayState>,
    raw_logger: Arc<MemoryRawLogger>,
    metrics: Arc<dyn MetricsBackend>,
    #[allow(dead_code)]
    index_store: Arc<MemoryRawLogIndexStore>,
    #[allow(dead_code)]
    object_backend: Arc<dyn ObjectBackend>,
    shutdown: ShutdownSignal,
    addr: SocketAddr,
    _server: tokio::task::JoinHandle<()>,
    _migrator: Option<tokio::task::JoinHandle<()>>,
}

#[tokio::test]
async fn unreachable_redis_skips_instead_of_panicking() {
    common::redis::assert_unreachable_skips().await;
}

async fn spawn_app(
    with_tier_migrator: bool,
    raw_log_dir: Option<&std::path::Path>,
) -> Option<TestApp> {
    spawn_app_full(with_tier_migrator, raw_log_dir, true).await
}

async fn spawn_app_full(
    with_tier_migrator: bool,
    raw_log_dir: Option<&std::path::Path>,
    with_raw_log_index: bool,
) -> Option<TestApp> {
    // Redis is required for the quota manager. The suite also runs inside the
    // evolution sandbox, which has no Redis; a red run there would be a
    // statement about the sandbox rather than about the change under test.
    let redis_conn = common::redis::open().await?;

    let jwt_manager: Arc<dyn cog_core::AuthProvider> =
        Arc::new(JwtManager::new(JwtConfig::default()));
    // Generous default so a single request doesn't exhaust quota during E2E.
    // The quota view reads the hierarchy's projected cells; it keeps no account
    // of its own, so this ceiling is the same one enforcement would judge a
    // call against.
    let quota_hierarchy = Arc::new(cog_quota::HierarchyManager::new(
        Arc::new(cog_storage::RedisKeyValueStore::new(redis_conn)),
        cog_core::QuotaLimits::new(800_000_000, 1_000_000_000),
    ));
    let quota_manager = Arc::new(QuotaManager::new(quota_hierarchy));

    let raw_logger = Arc::new(MemoryRawLogger::new());
    let raw_logger_clone: Arc<dyn RawLogger> = raw_logger.clone();

    let metrics: Arc<dyn MetricsBackend> = Arc::new(MemoryMetricsBackend::new());
    let inner_mem: Arc<dyn cog_core::MemoryBackend> = Arc::new(MemoryMemoryBackend::new());
    let memory_backend = Arc::new(MetricsInstrumentedMemoryBackend::new(
        inner_mem,
        metrics.clone(),
    ));

    let index_store = Arc::new(MemoryRawLogIndexStore::new());

    let orchestrator = common::orchestrator::control("test-workspace");

    let (task_event_tx, _task_event_rx) = broadcast::channel::<cog_core::TaskEvent>(16);

    let gateway_state = Arc::new(GatewayState {
        llm_call_events: None,
        data_dir: "/tmp".into(),
        config: std::sync::RwLock::new(GatewayConfig {
            http_port: 0, // random
            ws_port: 0,
            metrics_port: 9090,
            cors_origins: vec!["*".into()],
            websocket_timeout_secs: 30,
            websocket_inactivity_timeout_secs: 90,
            notification_limit: 50,
            request_timeout_secs: 30,
            notification_webhook_url: None,
            ..Default::default()
        }),
        request_timeout_secs: std::sync::atomic::AtomicU64::new(30),
        event_tx: broadcast::channel(16).0,
        evolution_stream: None,
        task_event_tx,
        jwt_manager: jwt_manager.clone(),
        quota_manager: quota_manager.clone(),
        hierarchy_manager: None,
        action_plan_store: Default::default(),
        collaboration_graph: None,
        raw_logger: raw_logger_clone,
        memory_backend: Some(memory_backend.clone()),
        memory_ingestor: Some(Arc::new(IngestionPipeline::new(RuleBasedExtractor::new()))),
        memory_entry_writer: None,
        metrics_backend: Some(metrics.clone()),
        metrics_exporter: None,
        search_backend: None,
        raw_log_index_store: if with_raw_log_index {
            Some(index_store.clone())
        } else {
            None
        },
        hook_archive: None,
        hook_engine: None,

        orchestrator: orchestrator.clone(),
        task_executors: Arc::new(cog_orchestrator::TaskExecutorRouter::new()),
        agent_registry: None,
        observability_gateway: None,
        connection_manager: None,
        wiki_adapter: None,
        design_doc_status: None,
        doc_sync_service: None,
        wiki_distiller: None,
        knowledge_backend: None,
        user_store: None,
        platform_identities: None,
        contribution_control: None,
        login_rate_limiter: None,
        session_manager: None,
        heartbeat_history: None,
        snapshot_store: None,
        object_backend: None,
        notification_store: None,
        supervisor: None,
        supervisor_event_cache: Arc::new(
            cog_gateway::supervisor_control::SupervisorEventCache::default(),
        ),
        alert_store: None,
        active_alert_source: None,
        backend_health_probe: None,
        trace_store: None,
        replay_engine: None,
        sandbox_backend: None,
        plugin_registry: None,
        guardrail: None,
        eval_service: None,
        observables: Vec::new(),
        metrics_dimensions: Vec::new(),
        mcp_client: None,
        mcp_call_counts: None,
        plugin_call_counts: None,
        workspace_store: None,
        governance_store: None,
        security_keys: None,
        principle_ledger: None,
        change_ledger: None,
        intent_events: None,
        employee_events: None,
        message_events: None,
        fact_stream: None,
        fact_tx: tokio::sync::broadcast::channel(16).0,
        key_value: None,
        external_skill_registry: None,
        tool_registry: None,
        skill_registry: None,
        notification_dispatcher: None,
        notification_tx: broadcast::channel(16).0,
        agent_pool: None,
        message_backend: None,
        event_publisher: None,
        media_backend: None,
        websocket_client: None,
        evolution_admin: None,
        audit_stream: None,
        taste_intent_sink: None,
        llm_usage_reader: None,
        llm_usage: None,
        llm_client: std::sync::Arc::new(std::sync::RwLock::new(None)),
        chat_turns: None,
        conversation: Default::default(),
        chat_stream: Default::default(),
        agent_messages: None,
        datasets: None,
    });

    let app = create_router(gateway_state.clone());

    // Bind a random localhost port so we can test via real HTTP.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let shutdown = ShutdownSignal::new();
    let shutdown_signal = shutdown.clone();

    let server = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move { shutdown_signal.wait().await })
            .await
            .unwrap();
    });

    // Optionally start TierMigrator pointed at a temp dir.
    let _migrator = if with_tier_migrator {
        let base_dir = raw_log_dir.unwrap().to_path_buf();
        let object_backend: Arc<dyn ObjectBackend> = Arc::new(MemoryObjectBackend::new());
        let migrator = TierMigrator::new(
            &base_dir,
            TierPolicy {
                hot_duration: Duration::from_secs(1), // fast for tests
                warm_duration: Duration::from_secs(60),
                scan_interval: Duration::from_secs(1),
                ..TierPolicy::default()
            },
            object_backend.clone(),
            index_store.clone(),
        )
        .with_metrics(metrics.clone());
        Some(Arc::new(migrator).spawn(shutdown.clone()))
    } else {
        None
    };

    Some(TestApp {
        state: gateway_state,
        raw_logger,
        metrics,
        index_store,
        object_backend: Arc::new(MemoryObjectBackend::new()),
        shutdown,
        addr,
        _server: server,
        _migrator,
    })
}

impl TestApp {
    async fn bearer_token(&self) -> String {
        let user = User {
            id: uuid::Uuid::new_v4(),
            phone: None,
            email: None,
            username: "e2e-tester".into(),
            display_name: None,
            avatar_url: None,
            status: UserStatus::Active,
            user_type: UserType::Admin,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let token_pair = self
            .state
            .jwt_manager
            .generate_token(&user, vec![], vec![])
            .await
            .unwrap();
        let access = token_pair.access_token;
        format!("Bearer {}", access)
    }
}

// Helper: send an HTTP request via oneshot (no real TCP, uses the router).
// Slightly faster than real TCP and works when the listener is not yet ready.
async fn req_oneshot(
    state: Arc<GatewayState>,
    method: &str,
    uri: &str,
    body: Body,
    auth: Option<String>,
) -> (StatusCode, serde_json::Value) {
    let app = create_router(state);
    let mut builder = Request::builder().method(method).uri(uri);
    if method == "POST" || method == "PUT" || method == "PATCH" {
        builder = builder.header("Content-Type", "application/json");
    }
    if let Some(token) = auth {
        builder = builder.header("Authorization", token);
    }
    let res = app.oneshot(builder.body(body).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_else(|_| {
        serde_json::Value::String(String::from_utf8_lossy(&bytes).into_owned())
    });
    (status, json)
}

// ─── Test 1: Health + Liveness (baseline) ────────────────────────────

#[tokio::test]
async fn e2e_health_endpoints() {
    let Some(app) = spawn_app(false, None).await else {
        return;
    };

    let client = reqwest::Client::new();
    let res = client
        .get(format!("http://{}/health", app.addr))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.text().await.unwrap(), "OK");

    let res = client
        .get(format!("http://{}/health/ready", app.addr))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let json: serde_json::Value = res.json().await.unwrap();
    assert_eq!(json["status"], "ready");

    app.shutdown.trigger();
}

// ─── Test 2: Auth → Quota → Task creation flow ───────────────────────

#[tokio::test]
async fn e2e_task_create_then_list() {
    let Some(app) = spawn_app(false, None).await else {
        return;
    };

    // Submitted as a task the planner already verified, so the row is injected
    // as given instead of the goal being decomposed. Decomposition is a model
    // call: a case that needed one would be red wherever no upstream is
    // configured, and what this case is about is the submission surface -- the
    // row the caller asked for reaching the list the caller reads.
    let (status, body) = req_oneshot(
        app.state.clone(),
        "POST",
        "/api/v1/tasks",
        Body::from(
            serde_json::json!({
                "intent_kind": "task",
                "tasks": [
                    {
                        "id": "e2e-task-1",
                        "task_type": "echo",
                        "input": {"payload": "hello e2e"},
                        "terminal": "这一行在列表里读得回来",
                        "now": "还没跑",
                        "gap": "还差跑一次",
                        "blocked_by": [],
                        "priority": 1,
                        "action_planner_meta": {"verified": true}
                    }
                ]
            })
            .to_string(),
        ),
        Some(app.bearer_token().await),
    )
    .await;

    assert!(
        status.is_success(),
        "expected success status, got {}",
        status.as_u16()
    );
    assert_eq!(
        body["goal"], "这一行在列表里读得回来",
        "目标就是根任务的终态：没有第二份目标原文"
    );

    // The handler answers before the row is injected -- it accepts the
    // submission and the injection runs behind it. So the list is polled
    // rather than read once: a single read asserts a scheduling order, and the
    // contract being tested is that the accepted row arrives. The bound is
    // short because nothing slow is on this path; a row that has not arrived
    // by then did not arrive.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    let tasks = loop {
        let (status, body) = req_oneshot(
            app.state.clone(),
            "GET",
            "/api/v1/tasks/list",
            Body::empty(),
            Some(app.bearer_token().await),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let tasks = body.as_array().expect("tasks array").clone();
        if tasks.iter().any(|t| t["id"] == "e2e-task-1") {
            break tasks;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the accepted task never reached the list: {tasks:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    assert!(
        tasks.iter().any(|t| t["id"] == "e2e-task-1"),
        "e2e-task-1 should appear in list"
    );

    app.shutdown.trigger();
}

// ─── Test 3: Raw logger records HTTP traffic ─────────────────────────

#[tokio::test]
async fn e2e_raw_logger_records_http_requests() {
    let Some(app) = spawn_app(false, None).await else {
        return;
    };

    // Trigger some business HTTP traffic. Health probes are excluded from the
    // request log at the middleware, so /health would produce nothing here.
    let _ = req_oneshot(
        app.state.clone(),
        "GET",
        "/api/v1/tasks/list",
        Body::empty(),
        Some(app.bearer_token().await),
    )
    .await;
    // A probe alongside it, to pin what the exclusion must not do: the request
    // still gets served, it just does not become a logged request.
    let (probe_status, _) =
        req_oneshot(app.state.clone(), "GET", "/health", Body::empty(), None).await;
    assert_eq!(probe_status, StatusCode::OK);

    // The RawLogger is MemoryRawLogger; inspect its records.
    let records = app.raw_logger.all_records().unwrap();
    assert!(
        !records.is_empty(),
        "expected at least one raw record from the http middleware"
    );
    assert!(
        !records.iter().any(|r| {
            r.payload
                .raw
                .get("uri")
                .and_then(|u| u.as_str())
                .is_some_and(|u| u.starts_with("/health"))
        }),
        "health probes must not be written to the request log"
    );
    let http_records: Vec<_> = records
        .into_iter()
        .filter(|r| r.meta.stream == "transport_raw")
        .collect();
    assert!(
        !http_records.is_empty(),
        "expected transport_raw stream record"
    );

    app.shutdown.trigger();
}

// ─── Test 4: TierMigrator promotes + /raw_logs query ─────────────────

#[tokio::test]
async fn e2e_tier_migration_and_raw_logs_query() {
    let dir = tempfile::TempDir::new().unwrap();
    let Some(app) = spawn_app(true, Some(dir.path())).await else {
        return;
    };

    // The tier migrator is already running on a 1-second scan interval.
    // Manually drop a "hot" file that is older than hot_duration (1s).
    let stream_dir = dir.path().join("transport_raw");
    std::fs::create_dir_all(&stream_dir).unwrap();
    let log_path = stream_dir.join("2026-03-01.jsonl");
    std::fs::write(
        &log_path,
        b"{\"meta\":{\"version\":\"1.0\",\"stream\":\"transport_raw\",\"recorded_at\":\"2026-03-01T00:00:00Z\",\"recorded_by\":\"cog-gateway\",\"sequence\":0,\"trace_id\":\"test\"},\"context\":{},\"payload\":{\"direction\":\"inbound\",\"transport\":\"http\"}}\n",
    ).unwrap();
    let old = SystemTime::now() - Duration::from_secs(5);
    filetime::set_file_mtime(&log_path, filetime::FileTime::from_system_time(old)).unwrap();

    // Wait for the migrator to pick it up.
    tokio::time::sleep(Duration::from_secs(2)).await;

    // Query via the gateway API.
    let client = reqwest::Client::new();
    let res = client
        .get(format!(
            "http://{}/api/v1/raw_logs?stream=transport_raw&start=2026-02-28T00:00:00Z",
            app.addr
        ))
        .header("Authorization", app.bearer_token().await)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let json: serde_json::Value = res.json().await.unwrap();
    assert_eq!(json["count"], 1, "expected one warm-tier entry: {}", json);

    app.shutdown.trigger();
}

// ─── Test 5: Metrics counter for tier migration ──────────────────────

#[tokio::test]
async fn e2e_tier_migration_increments_prometheus_counter() {
    let dir = tempfile::TempDir::new().unwrap();
    let Some(app) = spawn_app(true, Some(dir.path())).await else {
        return;
    };

    // Seed an old file to trigger migration.
    let stream_dir = dir.path().join("transport_raw");
    std::fs::create_dir_all(&stream_dir).unwrap();
    let log_path = stream_dir.join("2026-03-01.jsonl");
    std::fs::write(&log_path, b"{\"test\":true}\n").unwrap();
    let old = SystemTime::now() - Duration::from_secs(5);
    filetime::set_file_mtime(&log_path, filetime::FileTime::from_system_time(old)).unwrap();

    tokio::time::sleep(Duration::from_secs(2)).await;

    // Query the MemoryMetricsBackend directly — the /metrics handler only
    // renders a fixed set of series, whereas the backend stores everything.
    let from = Utc::now() - chrono::Duration::seconds(60);
    let to = Utc::now() + chrono::Duration::seconds(60);
    let samples = app
        .metrics
        .query_counter_range("tier_migration_total", from, to)
        .await
        .unwrap();
    let total: f64 = samples.iter().map(|s| s.value).sum();
    assert!(
        total >= 1.0,
        "expected tier_migration_total >= 1 in backend, got {}",
        total
    );

    app.shutdown.trigger();
}

// ─── Test 6: A management call is not a token spend ──────────────────

/// A user whose daily token balance reads zero can still use the management
/// API, including the endpoint that reports that balance.
///
/// The quota middleware used to sit on the four management route groups and
/// charge every request by its body length against the daily token allowance.
/// Those calls spend no model tokens, so the balance it drove down measured
/// nothing about the user's spend — and at zero it refused even the request
/// that reads the balance, which is the one call an operator makes to find out
/// why. The balance itself stays readable; nothing on this surface deducts it.
#[tokio::test]
async fn e2e_a_management_call_is_not_refused_by_the_token_allowance() {
    let Some(app) = spawn_app(false, None).await else {
        return;
    };

    let user_id = uuid::Uuid::new_v4().to_string();
    {
        let Some(mut conn) = common::redis::open().await else {
            return;
        };
        // Exhaust the ceiling the way a deployment does: the projection cell
        // carries today's spend, and the ceiling is the declared pair. Seeding
        // a balance of its own would be a second book — and this endpoint used
        // to read exactly such a key, which nothing wrote.
        let limits = format!("quota:user:limits:{user_id}");
        let used = format!("quota:user:used:{user_id}");
        let _: () = conn
            .set_ex(&limits, r#"{"soft_limit":80,"hard_limit":100}"#, 60u64)
            .await
            .unwrap();
        let _: () = conn.set_ex(&used, 100u64, 60u64).await.unwrap();
    }

    // Build a token for that exact user so the middleware matches user_id.
    let user = User {
        id: uuid::Uuid::parse_str(&user_id).unwrap(),
        phone: None,
        email: None,
        username: "e2e-tester".into(),
        display_name: None,
        avatar_url: None,
        status: UserStatus::Active,
        user_type: UserType::Standard,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    let token_pair = app
        .state
        .jwt_manager
        .generate_token(&user, vec![], vec![])
        .await
        .unwrap();
    let access = token_pair.access_token;
    let token = format!("Bearer {}", access);

    // `/api/v1/quota/remaining` is the user-scoped reading: it takes the subject
    // from the token rather than answering for `anonymous`, which is what makes
    // it the call an exhausted user needs to be able to make.
    let (status, body) = req_oneshot(
        app.state.clone(),
        "GET",
        "/api/v1/quota/remaining",
        Body::empty(),
        Some(token),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::OK,
        "reading one's own quota is a management call, not a token spend"
    );
    assert_eq!(
        body["remaining"], 0,
        "the balance is still reported as it is: {body}"
    );

    app.shutdown.trigger();
}

// ─── Test 7: Memory ingest round-trip ────────────────────────────────

#[tokio::test]
async fn e2e_memory_ingest_and_search() {
    let Some(app) = spawn_app(false, None).await else {
        return;
    };

    let token = app.bearer_token().await;
    let client = reqwest::Client::new();

    // Ingest
    let res = client
        .post(format!("http://{}/api/v1/memory/ingest", app.addr))
        .header("Authorization", &token)
        .header("Content-Type", "application/json")
        .body(
            serde_json::json!({
                "id": "e2e-conv-1",
                "text": "Meeting notes:\n@entity:Alice\n@entity:Bob",
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap();
    let ingest_status = res.status();
    let ingest_body = res.text().await.unwrap();
    assert_eq!(
        ingest_status,
        StatusCode::OK,
        "ingest failed: status={} body={}",
        ingest_status,
        ingest_body
    );

    // Search. `limit` is the caller's decision on how many rows to ask for,
    // and the handler requires it rather than inventing a default.
    let res = client
        .get(format!(
            "http://{}/api/v1/memory/schema?query=alice&limit=10",
            app.addr
        ))
        .header("Authorization", &token)
        .send()
        .await
        .unwrap();
    let search_status = res.status();
    let search_body = res.text().await.unwrap();
    assert_eq!(
        search_status,
        StatusCode::OK,
        "search failed: status={} body={}",
        search_status,
        search_body
    );
    let json: serde_json::Value = serde_json::from_str(&search_body).unwrap();
    let results = json["results"].as_array().unwrap();
    assert_eq!(results.len(), 1);

    app.shutdown.trigger();
}

// ─── Test 8: Cold tier upload fails → local retained ─────────────────

#[tokio::test]
async fn e2e_cold_upload_failure_retains_local() {
    // Build an ObjectBackend that always fails on `put` but succeeds on
    // existence checks (so the migrator hits the failure path and bails).
    #[derive(Debug)]
    struct FailingPutBackend;
    #[async_trait::async_trait]
    impl ObjectBackend for FailingPutBackend {
        async fn put(&self, _key: &str, _data: &[u8]) -> cog_core::SFResult<String> {
            Err(cog_core::SFError::IO("simulated put failure".into()))
        }
        async fn get(&self, _key: &str) -> cog_core::SFResult<Option<Vec<u8>>> {
            Ok(None)
        }
        async fn delete(&self, _key: &str) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn presign_url(&self, _key: &str, _expiry_secs: u64) -> cog_core::SFResult<String> {
            Err(cog_core::SFError::IO("no presign".into()))
        }
        async fn exists(&self, _key: &str) -> cog_core::SFResult<bool> {
            Ok(false)
        }
        async fn list(&self, _prefix: Option<&str>) -> cog_core::SFResult<Vec<String>> {
            Ok(vec![])
        }
    }

    let dir = tempfile::TempDir::new().unwrap();
    let index = Arc::new(MemoryRawLogIndexStore::new());
    let backend: Arc<dyn ObjectBackend> = Arc::new(FailingPutBackend);
    let migrator = TierMigrator::new(
        dir.path(),
        TierPolicy {
            hot_duration: Duration::from_secs(1),
            warm_duration: Duration::from_secs(1),
            ..TierPolicy::default()
        },
        backend,
        index.clone(),
    );

    let stream_dir = dir.path().join("agent_raw");
    std::fs::create_dir_all(&stream_dir).unwrap();
    let log_path = stream_dir.join("2026-01-01.jsonl");
    std::fs::write(&log_path, b"data").unwrap();
    let old = SystemTime::now() - Duration::from_secs(5);
    filetime::set_file_mtime(&log_path, filetime::FileTime::from_system_time(old)).unwrap();

    let stats = migrator.run_once().await.unwrap();
    assert_eq!(stats.errors, 1, "expected one upload failure");
    assert!(
        log_path.exists(),
        "local file must be retained on cold-tier upload failure"
    );
    assert_eq!(index.len(), 0, "no index row on failed upload");
}

// ─── Test 9: Raw logs endpoint returns 503 when unconfigured ─────────

#[tokio::test]
async fn e2e_raw_logs_503_when_store_unconfigured() {
    // Build a GatewayState with raw_log_index_store = None.
    let Some(app) = spawn_app_full(false, None, false).await else {
        return;
    };
    let client = reqwest::Client::new();

    let res = client
        .get(format!("http://{}/api/v1/raw_logs", app.addr))
        .header("Authorization", app.bearer_token().await)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);

    app.shutdown.trigger();
}

// ─── Test 10: Prometheus /metrics aggregates counters ────────────────

#[tokio::test]
async fn e2e_metrics_endpoint_surfaces_http_and_memory_counters() {
    let Some(app) = spawn_app(false, None).await else {
        return;
    };

    // Generate a business request so the http counter increments. Probes are
    // kept out of this counter on purpose, so hitting /health would leave it
    // empty — and an empty body is what the endpoint reports as "no backend".
    let client = reqwest::Client::new();
    let _ = client
        .get(format!("http://{}/api/v1/tasks/list", app.addr))
        .header("Authorization", app.bearer_token().await)
        .send()
        .await
        .unwrap();

    // Scrape metrics.
    let res = client
        .get(format!("http://{}/metrics", app.addr))
        .send()
        .await
        .unwrap();
    let body = res.text().await.unwrap();

    assert!(
        body.contains("http_requests_total") || body.contains("memory_operations_total"),
        "expected at least one known counter in /metrics: got {} chars",
        body.len()
    );

    app.shutdown.trigger();
}

// ─── Test 11: Memory batch ingest → list → delete round-trip ─────────

#[tokio::test]
async fn e2e_memory_batch_ingest_and_list() {
    let Some(app) = spawn_app(false, None).await else {
        return;
    };
    let token = app.bearer_token().await;
    let client = reqwest::Client::new();

    // Batch ingest
    let res = client
        .post(format!("http://{}/api/v1/memory/ingest/batch", app.addr))
        .header("Authorization", &token)
        .header("Content-Type", "application/json")
        .body(
            serde_json::json!({
                "items": [
                    {"id": "batch-1", "text": "@entity:Alice\n@entity:Bob\n@relation:Alice->Bob"},
                    {"id": "batch-2", "text": "@event:ProjectAlphaLaunch"},
                ]
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body: serde_json::Value = res.json().await.unwrap();
    assert_eq!(body["processed"], 2);
    assert!(body["errors"].as_array().unwrap().is_empty());

    // List schema
    let res = client
        .get(format!("http://{}/api/v1/memory/schema/list", app.addr))
        .header("Authorization", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let schema_list: serde_json::Value = res.json().await.unwrap();
    let schemas = schema_list["results"].as_array().unwrap_or(&vec![]).clone();
    assert!(
        !schemas.is_empty(),
        "schema list should not be empty after batch ingest"
    );

    // List summary
    let res = client
        .get(format!("http://{}/api/v1/memory/summary/list", app.addr))
        .header("Authorization", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let summary_list: serde_json::Value = res.json().await.unwrap();
    let summaries = summary_list["results"]
        .as_array()
        .unwrap_or(&vec![])
        .clone();
    assert!(
        !summaries.is_empty(),
        "summary list should not be empty after batch ingest"
    );

    // Delete raw
    let res = client
        .delete(format!("http://{}/api/v1/memory/raw/batch-1", app.addr))
        .header("Authorization", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);

    app.shutdown.trigger();
}

// ─── Test 11b: Ingest rejects ids that would fork the object key ─────

#[tokio::test]
async fn e2e_memory_ingest_rejects_ids_that_would_fork_the_key() {
    let Some(app) = spawn_app(false, None).await else {
        return;
    };
    let token = app.bearer_token().await;
    let client = reqwest::Client::new();

    // A separator in the id turns the object key into a subtree. Where the
    // separator lands where a file was expected, the write leaves an empty
    // directory and no object — invisible to every listing, reported by nothing.
    for id in ["https://example.com/report", "nested/id", "back\\slash"] {
        let res = client
            .post(format!("http://{}/api/v1/memory/ingest", app.addr))
            .header("Authorization", &token)
            .header("Content-Type", "application/json")
            .body(serde_json::json!({"id": id, "text": "body"}).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "accepted {id:?}");
    }

    // The batch endpoint reports the reject per item instead of failing the batch.
    let res = client
        .post(format!("http://{}/api/v1/memory/ingest/batch", app.addr))
        .header("Authorization", &token)
        .header("Content-Type", "application/json")
        .body(
            serde_json::json!({
                "items": [
                    {"id": "ok-1", "text": "@entity:Alice"},
                    {"id": "bad/1", "text": "@entity:Bob"},
                ]
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body: serde_json::Value = res.json().await.unwrap();
    assert_eq!(body["processed"], 1);
    let errors = body["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0]["id"], "bad/1");
    assert!(
        errors[0]["error"]
            .as_str()
            .unwrap()
            .contains("invalid raw id"),
        "unexpected error body: {}",
        errors[0]
    );

    app.shutdown.trigger();
}

// ─── Test 12: Memory unified search across schema + summary ──────────

#[tokio::test]
async fn e2e_memory_unified_search() {
    let Some(app) = spawn_app(false, None).await else {
        return;
    };
    let token = app.bearer_token().await;
    let client = reqwest::Client::new();

    // Ingest a document
    let _res = client
        .post(format!("http://{}/api/v1/memory/ingest", app.addr))
        .header("Authorization", &token)
        .header("Content-Type", "application/json")
        .body(
            serde_json::json!({"id": "unified-doc-1", "text": "Charlie deploys to staging."})
                .to_string(),
        )
        .send()
        .await
        .unwrap();

    // Unified search
    let res = client
        .post(format!("http://{}/api/v1/memory/search", app.addr))
        .header("Authorization", &token)
        .header("Content-Type", "application/json")
        .body(serde_json::json!({"query": "Charlie", "top_k": 5}).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body: serde_json::Value = res.json().await.unwrap();
    let results = body["results"].as_array().unwrap();
    assert!(
        !results.is_empty(),
        "unified search should return at least one result"
    );

    app.shutdown.trigger();
}

// ─── Test 13: Memory stats and metrics endpoints ─────────────────────

#[tokio::test]
async fn e2e_memory_stats_and_metrics() {
    let Some(app) = spawn_app(false, None).await else {
        return;
    };
    let token = app.bearer_token().await;
    let client = reqwest::Client::new();

    // Ingest something so stats are non-zero
    let _res = client
        .post(format!("http://{}/api/v1/memory/ingest", app.addr))
        .header("Authorization", &token)
        .header("Content-Type", "application/json")
        .body(
            serde_json::json!({"id": "stats-doc-1", "text": "Performance tuning notes."})
                .to_string(),
        )
        .send()
        .await
        .unwrap();

    // Stats endpoint
    let res = client
        .get(format!("http://{}/api/v1/memory/stats", app.addr))
        .header("Authorization", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let stats: serde_json::Value = res.json().await.unwrap();
    assert!(
        stats.get("raw_archived").is_some() || stats.get("schema_stored").is_some(),
        "stats should contain raw_archived or schema_stored"
    );

    // Metrics endpoint
    let res = client
        .get(format!("http://{}/api/v1/memory/metrics", app.addr))
        .header("Authorization", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let metrics: serde_json::Value = res.json().await.unwrap();
    assert!(
        metrics.get("counters").is_some() || metrics.get("histograms").is_some(),
        "metrics endpoint should return counters or histograms"
    );

    app.shutdown.trigger();
}

// ─── Test 14: Distributed trace context propagation ──────────────────

#[tokio::test]
async fn e2e_trace_context_propagation() {
    let Some(app) = spawn_app(false, None).await else {
        return;
    };
    let client = reqwest::Client::new();

    let injected_trace_id = "aabbccdd11223344";
    let injected_span_id = "eeff55667788";

    // Call a business endpoint with injected trace headers. Probes are
    // excluded from the request log, so /health would echo the headers but
    // leave nothing behind to inspect.
    let res = client
        .get(format!("http://{}/api/v1/tasks/list", app.addr))
        .header("Authorization", app.bearer_token().await)
        .header("x-trace-id", injected_trace_id)
        .header("x-span-id", injected_span_id)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // Response must echo the trace headers back.
    let resp_trace_id = res
        .headers()
        .get("x-trace-id")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let resp_span_id = res
        .headers()
        .get("x-span-id")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    assert_eq!(
        resp_trace_id, injected_trace_id,
        "response x-trace-id must match injected value"
    );
    assert!(
        !resp_span_id.is_empty(),
        "response x-span-id must be present"
    );

    // Verify the RawLogger captured the trace context.
    let records = app.raw_logger.all_records().unwrap();
    let matched = records.iter().any(|r| {
        r.meta.trace_id == injected_trace_id && r.meta.span_id.as_deref() == Some(injected_span_id)
    });
    assert!(
        matched,
        "RawLogger should contain a record with the injected trace_id and span_id"
    );

    app.shutdown.trigger();
}

// ─── Test 15: Knowledge layer search route ───────────────────────────

/// The assembled knowledge layer — the composition of the memory and wiki
/// stores, reranker included — answers on a route of its own. This app wires
/// the two stores but publishes no such layer, and the difference has to stay
/// visible: a caller must not read "the layer was never assembled" as "the
/// layer found nothing".
#[tokio::test]
async fn e2e_knowledge_search_reports_an_unassembled_layer() {
    let Some(app) = spawn_app(false, None).await else {
        return;
    };
    let token = app.bearer_token().await;
    let body = serde_json::json!({"query": "Charlie", "top_k": 5}).to_string();

    let (status, json) = req_oneshot(
        app.state.clone(),
        "POST",
        "/api/v1/knowledge/search",
        Body::from(body.clone()),
        Some(token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "an unassembled layer is a service that cannot answer, not an empty answer"
    );
    assert_eq!(json["error"], "knowledge backend disabled");

    // The same route without credentials: it rides the authenticated face, so
    // an anonymous caller is turned away rather than answered.
    let (status, _) = req_oneshot(
        app.state.clone(),
        "POST",
        "/api/v1/knowledge/search",
        Body::from(body),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "the route must sit behind auth, not beside it"
    );

    app.shutdown.trigger();
}

// ─── Token usage read face (rolled spend) ────────────────────────────

/// The spend face reads the durable rollup through a published reader. In this
/// harness no database is wired, so the reader is absent — and absence has to
/// surface as an explicit error, not an empty actor list. An empty list would
/// read as "the platform spent nothing", which is the one answer a spend face
/// must never invent. The route also rides the authenticated operator face, so
/// an anonymous caller is turned away rather than answered.
#[tokio::test]
async fn e2e_token_usage_reports_unconfigured_and_sits_behind_auth() {
    let Some(app) = spawn_app(false, None).await else {
        return;
    };

    let token = app.bearer_token().await;
    let (status, json) = req_oneshot(
        app.state.clone(),
        "GET",
        "/api/v1/observability/token-usage",
        Body::empty(),
        Some(token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "an unconfigured reader is a service that cannot answer, not a zero spend"
    );
    assert_eq!(json["error"], "InternalServerError");
    assert!(
        json["message"]
            .as_str()
            .unwrap_or_default()
            .contains("token usage reader not configured"),
        "the error names the cause, got: {json}"
    );

    let (status, _) = req_oneshot(
        app.state.clone(),
        "GET",
        "/api/v1/observability/token-usage",
        Body::empty(),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "the route must sit behind auth, not beside it"
    );

    app.shutdown.trigger();
}

/// 逐笔账本那两条读面（结局、决定不花）同样是「答不出来就说答不出来」：
/// 账本没接上时必须是一次明确的失败，而不是一张空表。空表的形状与「这段一次
/// 都没尝试」「这段什么都没省」完全一样，而那正是这两条读面为了区分而存在的
/// 两种情况——一条读面在自己的写者缺席时把另一个答案交出去，比没有这条读面更糟。
#[tokio::test]
async fn e2e_ledger_backed_token_faces_report_unconfigured_and_sit_behind_auth() {
    let Some(app) = spawn_app(false, None).await else {
        return;
    };

    let token = app.bearer_token().await;
    for route in [
        "/api/v1/observability/token-usage/outcomes",
        "/api/v1/observability/token-usage/account",
    ] {
        let (status, json) = req_oneshot(
            app.state.clone(),
            "GET",
            route,
            Body::empty(),
            Some(token.clone()),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "{route}: an unconfigured ledger is a service that cannot answer, not an empty range"
        );
        assert!(
            json["message"]
                .as_str()
                .unwrap_or_default()
                .contains("not configured"),
            "{route}: the error names the cause, got: {json}"
        );

        let (status, _) = req_oneshot(app.state.clone(), "GET", route, Body::empty(), None).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "{route}: the route must sit behind auth, not beside it"
        );
    }

    app.shutdown.trigger();
}
