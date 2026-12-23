//! The governance read face answers from the roster it is given, and a task
//! that names a face is checked when it is submitted.
//!
//! The handlers are thin, and that is the reason this file exists: a thin
//! handler is easy to write and easy to leave unwired. `resolve_bindings` has
//! its own unit tests, but a unit test of a function nothing calls is a test of
//! a function nothing calls -- the router is what decides whether the check
//! ever runs. So each case here goes through the router with a store behind it
//! and asks what a caller would see.
//!
//! The store is a stand-in that holds face rows in memory. That is enough for
//! both questions: what the read face prints is exactly what the store returns,
//! and whether the write face consults the store is visible in the answer it
//! gives to a name the store does not have.

use crate::common;

use std::sync::Arc;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use tokio::sync::broadcast;
use tower::ServiceExt;

use cog_auth::jwt::{JwtConfig, JwtManager};
use cog_core::{
    FaceKind, FaceSpec, GatewayConfig, GovernanceStore, PreCheckResult, QuotaManager, QuotaSummary,
    SFResult, Task, TaskStatus, User, UserStatus, UserType,
};
use cog_gateway::{create_router, GatewayState};
use common::orchestrator::control;

/// A roster with no table behind it: the face rows it is handed, and nothing else.
///
/// The write methods are no-ops rather than errors, because none of the cases
/// below is about what a write returns; a refusal here would be a statement
/// about this stand-in and would show up as a failure of the read it is not
/// holding.
struct Roster {
    faces: tokio::sync::Mutex<Vec<Task>>,
}

impl Roster {
    fn new(faces: Vec<Task>) -> Self {
        Self {
            faces: tokio::sync::Mutex::new(faces),
        }
    }
}

#[async_trait::async_trait]
impl GovernanceStore for Roster {
    async fn face_nodes(&self) -> SFResult<Vec<Task>> {
        Ok(self.faces.lock().await.clone())
    }

    async fn open_face_bound_tasks(&self) -> SFResult<Vec<Task>> {
        Ok(Vec::new())
    }

    async fn save_face_node(&self, task: &Task) -> SFResult<()> {
        let mut faces = self.faces.lock().await;
        match faces.iter_mut().find(|face| face.id == task.id) {
            Some(existing) => *existing = task.clone(),
            None => faces.push(task.clone()),
        }
        Ok(())
    }

    async fn save_face_node_if_revision(&self, task: &Task, _expected: i64) -> SFResult<bool> {
        self.save_face_node(task).await?;
        Ok(true)
    }

    async fn governance_nodes(&self, _task_type: &str) -> SFResult<Vec<Task>> {
        Ok(Vec::new())
    }

    async fn save_governance_node(&self, _task: &Task) -> SFResult<()> {
        Ok(())
    }

    async fn save_governance_node_if_status(
        &self,
        _task: &Task,
        _expected: &[TaskStatus],
    ) -> SFResult<bool> {
        Ok(true)
    }

    async fn save_governance_node_with_event(
        &self,
        _event: &Task,
        _node: &Task,
        _expected: &[TaskStatus],
    ) -> SFResult<bool> {
        Ok(true)
    }

    async fn apply_handover(
        &self,
        _handover: &Task,
        _face: &Task,
        _expected_revision: i64,
    ) -> SFResult<Option<usize>> {
        Ok(None)
    }

    async fn reassign_face_work(&self, _face_id: &str, _to_unit: &str) -> SFResult<usize> {
        Ok(0)
    }

    async fn release_face_work(&self, _face_id: &str) -> SFResult<usize> {
        Ok(0)
    }
    async fn ensure_face_duty(&self, _row: &Task) -> SFResult<bool> {
        Ok(false)
    }
}

fn face(face_id: &str, owner: &str, kind: FaceKind) -> Task {
    cog_core::Face {
        face_id: face_id.into(),
        owner_unit: Some(owner.into()),
        bound_by_handover_id: None,
        spec: FaceSpec::first(face_id, kind),
        updated_at: chrono::Utc::now(),
    }
    .to_task(None)
}

/// The quota store the state has a slot for, with no store behind it.
///
/// Nothing here spends anything. The slot exists because the gateway state
/// carries one, and the honest filler is one that permits what it is asked.
struct OpenQuota;

#[async_trait::async_trait]
impl QuotaManager for OpenQuota {
    async fn pre_check(
        &self,
        _user_id: &str,
        _workspace_id: Option<&str>,
        _estimated_tokens: u64,
    ) -> PreCheckResult {
        PreCheckResult {
            allowed: true,
            remaining: u64::MAX,
            estimated_cost: 0.0,
        }
    }

    async fn finalize(
        &self,
        _user_id: &str,
        _workspace_id: Option<&str>,
        _estimated_tokens: u64,
        _actual_tokens: u64,
    ) -> SFResult<()> {
        Ok(())
    }

    async fn get_remaining(&self, _user_id: &str) -> u64 {
        u64::MAX
    }

    async fn get_workspace_remaining(&self, _workspace_id: &str) -> u64 {
        u64::MAX
    }

    async fn get_used_today(&self, _user_id: &str) -> u64 {
        0
    }

    async fn get_workspace_used_today(&self, _workspace_id: &str) -> u64 {
        0
    }

    async fn get_request_count_today(&self, _user_id: &str) -> u64 {
        0
    }

    async fn get_user_summary(&self, user_id: &str) -> QuotaSummary {
        QuotaSummary {
            target_id: user_id.to_string(),
            target_type: "user".into(),
            total_quota: u64::MAX,
            remaining: u64::MAX,
            used_today: 0,
        }
    }

    async fn get_workspace_summary(&self, workspace_id: &str) -> QuotaSummary {
        QuotaSummary {
            target_id: workspace_id.to_string(),
            target_type: "workspace".into(),
            total_quota: u64::MAX,
            remaining: u64::MAX,
            used_today: 0,
        }
    }

    async fn recharge(
        &self,
        _user_id: &str,
        _tokens: u64,
        _valid_until: Option<chrono::DateTime<chrono::Utc>>,
    ) -> SFResult<()> {
        Ok(())
    }

    async fn recharge_workspace(
        &self,
        _workspace_id: &str,
        _tokens: u64,
        _valid_until: Option<chrono::DateTime<chrono::Utc>>,
    ) -> SFResult<()> {
        Ok(())
    }
}

/// The gateway state the router is built over. Every component is absent or a
/// stand-in except the one under test.
fn state(governance_store: Option<Arc<dyn GovernanceStore>>) -> Arc<GatewayState> {
    state_with(governance_store, None)
}

fn state_with(
    governance_store: Option<Arc<dyn GovernanceStore>>,
    principle_ledger: Option<Arc<dyn cog_core::PrincipleLedgerStore>>,
) -> Arc<GatewayState> {
    let jwt_manager: Arc<dyn cog_core::AuthProvider> =
        Arc::new(JwtManager::new(JwtConfig::default()));
    let raw_logger: Arc<dyn cog_core::RawLogger> = Arc::new(cog_storage::MemoryRawLogger::new());
    let orchestrator = control("test-workspace");

    Arc::new(GatewayState {
        llm_call_events: None,
        security_keys: None,
        data_dir: "/tmp".into(),
        config: std::sync::RwLock::new(GatewayConfig {
            http_port: 0,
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
        task_event_tx: broadcast::channel(16).0,
        jwt_manager,
        quota_manager: Arc::new(OpenQuota),
        hierarchy_manager: None,
        action_plan_store: Default::default(),
        collaboration_graph: None,
        raw_logger,
        memory_backend: None,
        memory_ingestor: None,
        memory_entry_writer: None,
        metrics_backend: None,
        metrics_exporter: None,
        search_backend: None,
        raw_log_index_store: None,
        hook_archive: None,
        hook_engine: None,
        orchestrator,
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
        governance_store,
        principle_ledger,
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
    })
}

/// A token this router's own signer accepts, so a request reaches a handler
/// instead of stopping at the layer that answers anonymous ones.
async fn bearer(state: &Arc<GatewayState>) -> String {
    let user = User {
        id: uuid::Uuid::new_v4(),
        phone: None,
        email: None,
        username: "governance-route-probe".into(),
        display_name: None,
        avatar_url: None,
        status: UserStatus::Active,
        user_type: UserType::Admin,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };
    state
        .jwt_manager
        .generate_token(&user, vec![], vec![])
        .await
        .expect("the state's signer issues a token")
        .access_token
}

async fn ask(
    app: &axum::Router,
    method: &str,
    path: &str,
    token: &str,
    body: &str,
) -> (StatusCode, serde_json::Value) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("Content-Type", "application/json")
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::from(body.to_owned()))
        .expect("the request is well formed");
    let response = app
        .clone()
        .oneshot(request)
        .await
        .expect("the router answers a request");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("the body is readable");
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json)
}

/// The roster route prints the rows it was given, with the counts that separate
/// faces from the lines that cut across them. Two counts rather than a total:
/// a table that lost a face and gained a line still adds up to the same number.
#[tokio::test]
async fn the_face_roster_is_what_the_store_holds() {
    let store: Arc<dyn GovernanceStore> = Arc::new(Roster::new(vec![
        face("任务管理", "c2", FaceKind::Face),
        face("提交门", "变更", FaceKind::Cross),
    ]));
    let state = state(Some(store));
    let app = create_router(state.clone());
    let token = bearer(&state).await;

    let (status, body) = ask(&app, "GET", "/api/v1/governance/faces", &token, "{}").await;
    assert_eq!(status, StatusCode::OK, "the roster route answers: {body}");
    assert_eq!(body["census"]["faces"], 1);
    assert_eq!(body["census"]["cross"], 1);
    let ids: Vec<&str> = body["faces"]
        .as_array()
        .expect("faces is an array")
        .iter()
        .map(|face| face["face_id"].as_str().expect("a face has an id"))
        .collect();
    assert!(
        ids.contains(&"任务管理") && ids.contains(&"提交门"),
        "{ids:?}"
    );
}

/// The drift route recomputes from the roster rather than serving a stored
/// verdict, so its answer names every face in the store.
#[tokio::test]
async fn the_drift_reading_is_computed_for_every_face() {
    let store: Arc<dyn GovernanceStore> = Arc::new(Roster::new(vec![
        face("任务管理", "c2", FaceKind::Face),
        face("提交门", "变更", FaceKind::Cross),
    ]));
    let state = state(Some(store));
    let app = create_router(state.clone());
    let token = bearer(&state).await;

    let (status, body) = ask(&app, "GET", "/api/v1/governance/drift", &token, "{}").await;
    assert_eq!(status, StatusCode::OK, "the drift route answers: {body}");
    assert_eq!(
        body["readings"].as_array().map(|rows| rows.len()),
        Some(2),
        "one reading per face: {body}"
    );
}

/// With no shared database there is no roster, and the route says so. Answering
/// an empty list instead would read as "no faces", which is the one verdict a
/// missing store must never produce.
#[tokio::test]
async fn a_missing_store_is_unavailable_rather_than_an_empty_roster() {
    let state = state(None);
    let app = create_router(state.clone());
    let token = bearer(&state).await;

    let (status, _) = ask(&app, "GET", "/api/v1/governance/faces", &token, "{}").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

/// The capability and output faces answer through the router that ships them.
///
/// `capabilities::read` and `output::read` have their own unit tests, and those
/// tests stay green on a handler nothing routes -- a handler that was written
/// and never mounted is dead code whose only symptom is a 404. So this case
/// goes through `create_router` and asks what a caller sees.
///
/// Both must answer 200 in a state where nothing is wired, and say which layer
/// is missing: a zero would read as "this deployment can do nothing and shipped
/// nothing", which is the one verdict a missing layer must never produce.
#[tokio::test]
async fn the_capability_and_output_faces_answer_and_name_their_missing_layers() {
    let state = state(None);
    let app = create_router(state.clone());
    let token = bearer(&state).await;

    let (status, body) = ask(&app, "GET", "/api/v1/capabilities", &token, "{}").await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the capability face answers: {body}"
    );
    let sources = body["sources"].as_array().expect("sources is an array");
    // 按名字判，不按条数判：少一层与多一层都要在这里现形，而条数只看得见后者。
    // 四层是 `Source` 的四个取值——进程级注册表、插件注册表、MCP 对端，以及上一轮
    // 交给模型的那张表。
    let layers: Vec<&str> = sources
        .iter()
        .map(|row| row[0].as_str().expect("each row names its layer"))
        .collect();
    assert_eq!(
        layers,
        ["builtin", "plugin", "mcp", "conversation"],
        "one row per layer, in the order the face publishes them: {body}"
    );
    for row in sources {
        assert_eq!(
            row[1]["state"], "unwired",
            "the fixture wires none of the four layers: {body}"
        );
        assert!(
            row[1]["because"].is_string(),
            "a missing layer names itself: {body}"
        );
    }
    // "Who may order this action" must distinguish "not read" from "no role":
    // the fixture has no role table, so the field is null. An empty list here
    // would read as "no role may call it", which is a different deployment.
    assert!(
        body["unbounded_roles"].is_null(),
        "no skill registry means the role table was not read, not that no role is unbounded: {body}"
    );
    // The roster no longer answers "who declares this action": capability was a
    // per-person column, and every digital employee has the same one. A body
    // that still carries a roster-sourced column is reading a table that no
    // longer exists.
    assert!(
        !body
            .as_object()
            .expect("the inventory is an object")
            .contains_key("roster_caveat"),
        "the capability face no longer reads a roster: {body}"
    );

    let (status, body) = ask(&app, "GET", "/api/v1/output", &token, "{}").await;
    assert_eq!(status, StatusCode::OK, "the output face answers: {body}");
    assert_eq!(
        body["commits"]["state"], "unwired",
        "no change ledger is a missing layer, not zero deliveries: {body}"
    );
    assert!(
        body["commits"]["because"].is_string(),
        "the missing layer says which one it is: {body}"
    );
}

/// The build-slot reading reaches the router, and its verdict is one of three words.
///
/// The handler has its own unit tests against fixture directories; those stay
/// green on a handler nothing routes, whose only symptom is a 404 on the page
/// that asks. So this case goes through `create_router` and asks the caller.
///
/// What it can assert is the closed set, not a value: whether the slot directory
/// exists belongs to the host running the suite, and a case that pinned
/// `measured` would pass only on machines that build for the cluster. The closed
/// set is the part the page keys on — an unknown word falls through every branch
/// and prints nothing, and "nothing" on this panel reads as "no build is
/// running". A non-`measured` verdict must also carry its own reason, because
/// "no slot directory" and "no build running" are the same blank panel otherwise.
#[tokio::test]
async fn the_build_gate_reading_answers_with_one_of_its_three_words() {
    let state = state(None);
    let app = create_router(state.clone());
    let token = bearer(&state).await;

    let (status, body) = ask(&app, "GET", "/api/v1/delivery/build-gate", &token, "{}").await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the build-gate face answers: {body}"
    );

    let verdict = body["state"].as_str().expect("state is a string");
    assert!(
        matches!(verdict, "measured" | "unwired" | "unread"),
        "state is one of the three words the panel keys on, got {verdict}: {body}"
    );
    if verdict != "measured" {
        assert!(
            body["why"].as_str().is_some_and(|why| !why.is_empty()),
            "a {verdict} verdict says why it could not measure: {body}"
        );
        // A missing or unreadable directory is "not measured", never "zero builds":
        // an absent bound is null on the wire, so the page can print "—" instead of 0.
        assert!(
            body["bound"].is_null(),
            "an unmeasured gate reports no bound rather than zero: {body}"
        );
    }
    assert!(
        body["dir"].as_str().is_some_and(|dir| !dir.is_empty()),
        "the reading names the directory it read: {body}"
    );
    assert!(
        body["generated_at"].as_str().is_some(),
        "a reading says when it was taken: {body}"
    );
}

/// The source-line reading reaches the router on the same terms as the build
/// slot: its handler is unit-tested against fixture repositories, which stay
/// green on a handler nobody routes, and the only symptom of that is a 404 on
/// the chain panel that asks.
///
/// The closed set is what can be asserted from here, for the same reason as
/// above: whether this host mounts the shared bare repository is a property of
/// the machine running the suite, so a case that pinned `measured` would pass
/// only where one is mounted. A `measured` verdict with no `main` is the fourth
/// fact this face has to keep distinct -- the repository read fine, it just has
/// no main line -- so it must say so rather than leave the panel guessing.
#[tokio::test]
async fn the_source_line_reading_answers_with_one_of_its_three_words() {
    let state = state(None);
    let app = create_router(state.clone());
    let token = bearer(&state).await;

    let (status, body) = ask(&app, "GET", "/api/v1/delivery/source-line", &token, "{}").await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the source-line face answers: {body}"
    );

    let verdict = body["state"].as_str().expect("state is a string");
    assert!(
        matches!(verdict, "measured" | "unwired" | "unread"),
        "state is one of the three words the chain panel keys on, got {verdict}: {body}"
    );
    if verdict != "measured" {
        assert!(
            body["why"].as_str().is_some_and(|why| !why.is_empty()),
            "a {verdict} verdict says why it could not measure: {body}"
        );
        // Nothing measured means no branches claimed either: an empty list here
        // would read on the panel as "no worktree is active" rather than as
        // "nobody could look".
        assert!(
            body["branches"]
                .as_array()
                .is_some_and(|rows| rows.is_empty()),
            "an unmeasured source line lists no branches: {body}"
        );
    }
    if verdict == "measured" && body["main"].is_null() {
        assert!(
            body["why"].as_str().is_some_and(|why| !why.is_empty()),
            "a repository with no main line says that much: {body}"
        );
    }
    assert!(
        body["repo"].as_str().is_some_and(|repo| !repo.is_empty()),
        "the reading names the repository it read: {body}"
    );
    assert!(
        body["generated_at"].as_str().is_some(),
        "a reading says when it was taken: {body}"
    );
}

fn submission(face_id: &str, unit_id: Option<&str>) -> String {
    serde_json::json!({
        "workspace_id": "test-workspace",
        "intent_kind": "task",
        "tasks": [{
            "id": "t1",
            "task_type": "dag_node",
            "input": {},
            "terminal": "面主认领这一行",
            "now": "还没人认领",
            "gap": "还差认领",
            "action_planner_meta": {"verified": true},
            "face_id": face_id,
            "owner_unit": unit_id,
        }],
    })
    .to_string()
}

/// The submission route asks the roster before it queues anything. A name the
/// roster does not have, and a unit that contradicts the face's owner, are both
/// refused at the door -- and the control row, which names a face that does
/// exist with its own owner, is not refused. Without that control the test
/// would pass on a handler that refuses every submission.
#[tokio::test]
async fn a_submission_naming_a_face_is_checked_against_the_roster() {
    let store: Arc<dyn GovernanceStore> =
        Arc::new(Roster::new(vec![face("任务管理", "c2", FaceKind::Face)]));
    let state = state(Some(store));
    let app = create_router(state.clone());
    let token = bearer(&state).await;

    let (unknown, body) = ask(
        &app,
        "POST",
        "/api/v1/tasks",
        &token,
        &submission("不存在的面", None),
    )
    .await;
    assert_eq!(unknown, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "owner_mismatch", "{body}");

    let (mismatch, body) = ask(
        &app,
        "POST",
        "/api/v1/tasks",
        &token,
        &submission("任务管理", Some("not-c2")),
    )
    .await;
    assert_eq!(mismatch, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "owner_mismatch", "{body}");

    let (accepted, body) = ask(
        &app,
        "POST",
        "/api/v1/tasks",
        &token,
        &submission("任务管理", Some("c2")),
    )
    .await;
    assert_ne!(
        accepted,
        StatusCode::CONFLICT,
        "a row naming the face's own owner is not a mismatch: {body}"
    );
}

/// A goal's rows are replaced by what the planner returns, so a binding written
/// on one never reaches the graph. Accepting it tells the submitter the work was
/// bound to a face that will never see it.
#[tokio::test]
async fn a_binding_on_a_row_the_planner_will_replace_is_refused() {
    let store: Arc<dyn GovernanceStore> =
        Arc::new(Roster::new(vec![face("任务管理", "c2", FaceKind::Face)]));
    let state = state(Some(store));
    let app = create_router(state.clone());
    let token = bearer(&state).await;

    let mut body: serde_json::Value =
        serde_json::from_str(&submission("任务管理", Some("c2"))).expect("valid request");
    body["intent_kind"] = serde_json::json!("goal");

    let (status, answer) = ask(&app, "POST", "/api/v1/tasks", &token, &body.to_string()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
}

/// A principle ledger with an account in it and nothing else behind it.
///
/// The three readings the route prints are the three this holds: the state
/// census, the tier census, and the rows a gate has refused something for. The
/// write half is `unimplemented!` because a route test that silently wrote the
/// account would be testing a different route than the one it named.
struct Ledger {
    census: cog_core::PrincipleCensus,
    check_kinds: cog_core::PrincipleCheckKindCensus,
    refused: Vec<cog_core::PrincipleRow>,
}

fn refused_row(slug: &str, refusals: i64) -> cog_core::PrincipleRow {
    cog_core::PrincipleRow {
        slug: slug.into(),
        themes: Vec::new(),
        applies_to_paths: Vec::new(),
        cross_cutting: false,
        lead: Some(format!("{slug} 的那句话")),
        body: None,
        carrier_path: None,
        carrier_sha256: None,
        host_gate: None,
        where_red: None,
        platform_gate: None,
        check_kind: None,
        priority: cog_core::ChangePriority::Unstated,
        state: Some(cog_core::PrincipleState::Enforced),
        refusals,
        last_refused_at: Some(chrono::Utc::now()),
        first_seen_at: chrono::Utc::now(),
        measured_at: None,
        measured_rev: None,
    }
}

#[async_trait::async_trait]
impl cog_core::PrincipleLedgerStore for Ledger {
    async fn record_readings(&self, _: &[cog_core::PrincipleReading]) -> cog_core::SFResult<usize> {
        unimplemented!()
    }
    async fn declare(&self, _: &[cog_core::PrincipleReading]) -> cog_core::SFResult<usize> {
        unimplemented!()
    }
    async fn apply_principle_measurement(
        &self,
        _: &cog_core::PrincipleMeasurement,
    ) -> cog_core::SFResult<()> {
        unimplemented!()
    }
    async fn record_human_only(&self, _: &str, _: Option<&str>) -> cog_core::SFResult<()> {
        unimplemented!()
    }
    async fn unsettled_judgement(
        &self,
        _: usize,
    ) -> cog_core::SFResult<Vec<cog_core::PrincipleRow>> {
        Ok(Vec::new())
    }
    async fn outstanding(&self, _: usize) -> cog_core::SFResult<Vec<cog_core::PrincipleRow>> {
        Ok(Vec::new())
    }
    async fn reopen_platform_gate_drift(
        &self,
        _: &std::collections::HashMap<String, String>,
    ) -> cog_core::SFResult<Vec<String>> {
        Ok(Vec::new())
    }
    async fn refused(&self, limit: usize) -> cog_core::SFResult<Vec<cog_core::PrincipleRow>> {
        Ok(self.refused.iter().take(limit).cloned().collect())
    }
    async fn get(&self, _: &str) -> cog_core::SFResult<Option<cog_core::PrincipleRow>> {
        Ok(None)
    }
    async fn gating_paths(
        &self,
        _: &[String],
        _: usize,
    ) -> cog_core::SFResult<Vec<cog_core::PrincipleRow>> {
        Ok(Vec::new())
    }
    async fn slugs(&self) -> cog_core::SFResult<Vec<String>> {
        Ok(Vec::new())
    }
    async fn census(&self) -> cog_core::SFResult<cog_core::PrincipleCensus> {
        Ok(self.census)
    }
    async fn check_kind_census(&self) -> cog_core::SFResult<cog_core::PrincipleCheckKindCensus> {
        Ok(self.check_kinds)
    }
    async fn report_refusals(&self, _: &[cog_core::PrincipleRefusal]) -> cog_core::SFResult<usize> {
        unimplemented!()
    }
    async fn fold_refusals(&self, _: usize) -> cog_core::SFResult<usize> {
        unimplemented!()
    }
    async fn pending_refusals(&self) -> cog_core::SFResult<u64> {
        unimplemented!()
    }
}

/// The account route prints what the ledger holds, and the two totals describe
/// the whole set rather than the page it prints.
///
/// The ledger here holds more refused principles than the route prints, which
/// is the case that separates "how many were refused" from "how many I showed
/// you". Summing the printed list would answer the second and label it the
/// first.
#[tokio::test]
async fn the_principle_account_is_what_the_ledger_holds() {
    const ROWS: usize = 60;
    let ledger = Ledger {
        census: cog_core::PrincipleCensus {
            enforced: 574,
            unenforced: 1867,
            unmeasured: 767,
            retired: 14,
        },
        check_kinds: cog_core::PrincipleCheckKindCensus {
            shape: 12,
            tree: 900,
            live: 40,
            judgement: 30,
            undeclared: 2240,
        },
        // Descending counts, so the sort the route applies is visible: the
        // store hands them back in the order it was given and the route is what
        // puts the most-refused first.
        refused: (0..ROWS)
            .map(|i| refused_row(&format!("principle_{i:02}"), (ROWS - i) as i64))
            .collect(),
    };
    let state = state_with(None, Some(Arc::new(ledger)));
    let app = create_router(state.clone());
    let token = bearer(&state).await;

    let (status, body) = ask(&app, "GET", "/api/v1/governance/principles", &token, "{}").await;
    assert_eq!(status, StatusCode::OK, "the account route answers: {body}");
    assert_eq!(body["census"]["enforced"], 574);
    assert_eq!(body["census"]["unenforced"], 1867);
    assert_eq!(body["census"]["unmeasured"], 767);
    assert_eq!(body["census"]["retired"], 14);
    assert_eq!(body["check_kinds"]["undeclared"], 2240);
    assert_eq!(
        body["refused_principles"], ROWS,
        "the total counts every refused principle, not the page: {body}"
    );
    assert_eq!(
        body["refusals_total"],
        (1..=ROWS as i64).sum::<i64>(),
        "the refusal total is over the whole set: {body}"
    );
    let listed = body["refused"].as_array().expect("refused is an array");
    assert!(
        listed.len() < ROWS,
        "the route was asked to page the list: {}",
        listed.len()
    );
    assert_eq!(
        listed.first().and_then(|row| row["slug"].as_str()),
        Some("principle_00"),
        "the most refused principle comes first: {body}"
    );
}

/// With no ledger published the route says so. An empty account would read as
/// "this deployment holds no principles", which is the one verdict a missing
/// ledger must never produce.
#[tokio::test]
async fn a_missing_ledger_is_unavailable_rather_than_an_empty_account() {
    let state = state(None);
    let app = create_router(state.clone());
    let token = bearer(&state).await;

    let (status, _) = ask(&app, "GET", "/api/v1/governance/principles", &token, "{}").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}
