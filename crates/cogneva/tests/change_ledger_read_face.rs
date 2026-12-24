//! The change account is readable from the product, not only from SQL.
//!
//! The ledger's reads existed and its writer ran every pass, and the only way
//! to see what the corpus owes was to connect to the deployment's database by
//! hand: how many demands sit in each state, how the outstanding work is spread
//! across bands, and whether intake had actually been folded in. The owner's
//! only interface is the WebUI, so the account needs a route that answers those
//! questions — and answers them over the whole set, not over the slice it
//! prints.
//!
//! These cases build the router over a stand-in account and ask what a caller
//! sees. The store's own semantics (ordering, the set-once entry revision,
//! the reason columns) are tested against PostgreSQL where they are decided;
//! what is checked here is the route: which cells it promises, where it takes
//! its totals from, and what it says when there is no account at all.

use crate::common;

use std::sync::Arc;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use tokio::sync::broadcast;
use tower::ServiceExt;

use cog_auth::jwt::{JwtConfig, JwtManager};
use cog_core::{
    ChangeBlock, ChangeIdentity, ChangeLedgerEvent, ChangeLedgerRow, ChangeLedgerStore,
    ChangePriority, ChangeReading, ChangeSource, ChangeState, GatewayConfig, PreCheckResult,
    QuotaManager, QuotaSummary, RemeasureBacklog, SFResult, User, UserStatus, UserType,
};
use cog_gateway::{create_router, GatewayState};
use common::orchestrator::control;

/// An account holding rows the cases below describe, with every write path
/// unimplemented on purpose: a read route that writes is a route this stand-in
/// should catch rather than absorb.
struct FakeLedger {
    rows: Vec<ChangeLedgerRow>,
    pending_declarations: u64,
    pending_retirements: u64,
    funnel: Vec<cog_core::ChangeFunnelDay>,
    /// The window the last funnel read asked for. Recorded because "how far
    /// back" is the half of that read the route decides, and a stand-in that
    /// ignores it cannot tell a route that forwards the caller's window from
    /// one that always asks for its own default.
    funnel_days_asked: std::sync::Mutex<Option<u32>>,
}

impl FakeLedger {
    fn new(
        rows: Vec<ChangeLedgerRow>,
        pending_declarations: u64,
        pending_retirements: u64,
    ) -> Self {
        Self {
            rows,
            pending_declarations,
            pending_retirements,
            funnel: Vec::new(),
            funnel_days_asked: std::sync::Mutex::new(None),
        }
    }
}

fn row(state: ChangeState, doc: &str, scope: &str) -> ChangeLedgerRow {
    ChangeLedgerRow {
        identity: ChangeIdentity::new("grep", scope, format!("literal-in-{scope}")),
        state,
        title: Some(format!("a demand from {doc}")),
        assertion: Some(format!("{scope} carries what {doc} asks for")),
        sources: vec![ChangeSource {
            doc: doc.to_string(),
            verdict: Some("adopt".into()),
            priority: ChangePriority::P1,
            block: ChangeBlock::NONE,
        }],
        first_seen_at: chrono::Utc::now(),
        measured_at: None,
        measured_rev: None,
        delivered_rev: None,
        landed_at: None,
        unsettled_reason: None,
        retire_reason: None,
        retired_at: None,
    }
}

#[async_trait::async_trait]
impl ChangeLedgerStore for FakeLedger {
    async fn record_readings(
        &self,
        _readings: &[ChangeReading],
        _first_seen_rev: Option<&str>,
    ) -> SFResult<usize> {
        unimplemented!("the read route does not record readings")
    }

    async fn declare(&self, _readings: &[ChangeReading]) -> SFResult<usize> {
        unimplemented!("the read route does not declare readings")
    }

    async fn fold_declarations(
        &self,
        _limit: usize,
        _first_seen_rev: Option<&str>,
    ) -> SFResult<usize> {
        unimplemented!("the read route does not fold declarations")
    }

    async fn fold_retirements(&self, _limit: usize) -> SFResult<usize> {
        unimplemented!("the read route does not fold retirements")
    }

    async fn pending_declarations(&self) -> SFResult<u64> {
        Ok(self.pending_declarations)
    }

    async fn pending_retirements(&self) -> SFResult<u64> {
        Ok(self.pending_retirements)
    }

    async fn claimed_revisions(
        &self,
        _revisions: &[String],
    ) -> SFResult<std::collections::HashSet<String>> {
        unimplemented!("the read route does not ask which revisions are claimed")
    }

    async fn apply_measurement(&self, _measurement: &cog_core::ChangeMeasurement) -> SFResult<()> {
        unimplemented!("the read route does not measure")
    }

    async fn outstanding(&self, limit: usize) -> SFResult<Vec<ChangeLedgerRow>> {
        Ok(self
            .rows
            .iter()
            .filter(|row| row.state.is_outstanding())
            .take(limit)
            .cloned()
            .collect())
    }

    async fn events(
        &self,
        identity: &ChangeIdentity,
        limit: usize,
    ) -> SFResult<Vec<ChangeLedgerEvent>> {
        // A history for the rows this account holds, nothing for the rest: the
        // route has to key by the whole identity, and a stand-in that answers
        // for every identity would pass a route that keyed by none of it.
        if !self.rows.iter().any(|row| &row.identity == identity) {
            return Ok(Vec::new());
        }
        Ok(vec![ChangeLedgerEvent {
            observed_at: chrono::Utc::now(),
            from_state: Some(ChangeState::Pending),
            to_state: ChangeState::Landed,
            measured_rev: Some("rev-b".into()),
            retire_reason: None,
            unsettled_reason: None,
        }]
        .into_iter()
        .take(limit)
        .collect())
    }

    async fn owed_by_band(&self) -> SFResult<Vec<(ChangePriority, usize)>> {
        Ok(ChangePriority::ALL
            .into_iter()
            .map(|band| {
                let rows = self
                    .rows
                    .iter()
                    .filter(|row| row.state.is_outstanding())
                    .filter(|row| row.sources.iter().any(|source| source.priority == band))
                    .count();
                (band, rows)
            })
            .collect())
    }

    async fn landed_due(&self, _limit: usize) -> SFResult<Vec<ChangeLedgerRow>> {
        unimplemented!("the read face does not ask this question yet")
    }

    async fn landed_at_revision(
        &self,
        _limit: usize,
    ) -> SFResult<Vec<(ChangeIdentity, Option<String>)>> {
        unimplemented!("the read face does not ask this question yet")
    }

    async fn landed_touching(
        &self,
        _paths: &[String],
        _limit: usize,
    ) -> SFResult<Vec<ChangeLedgerRow>> {
        unimplemented!("the read face does not ask this question yet")
    }

    async fn landed_awaiting_parent_observation(
        &self,
        _limit: usize,
    ) -> SFResult<Vec<(ChangeIdentity, String)>> {
        unimplemented!("the read face does not ask this question yet")
    }

    async fn record_parent_observation(
        &self,
        _identity: &ChangeIdentity,
        _observation: &str,
    ) -> SFResult<bool> {
        unimplemented!("the read route does not backfill")
    }

    async fn record_reopen(&self, _reopen: &cog_core::ChangeReopen) -> SFResult<()> {
        unimplemented!("the read route does not record reopens")
    }

    async fn retired_surface_moved(&self, _limit: usize) -> SFResult<Vec<ChangeLedgerRow>> {
        unimplemented!("the read face does not ask this question yet")
    }

    async fn retired_answered_elsewhere(&self, _limit: usize) -> SFResult<Vec<ChangeLedgerRow>> {
        unimplemented!("the read face does not ask this question yet")
    }

    async fn request_remeasurement(
        &self,
        _identity: &ChangeIdentity,
        _source: &str,
    ) -> SFResult<()> {
        unimplemented!("the read face does not queue measurements")
    }

    async fn pending_remeasurements(&self, _limit: usize) -> SFResult<Vec<ChangeIdentity>> {
        unimplemented!("the read face does not ask this question yet")
    }

    async fn mark_remeasured(&self, _identity: &ChangeIdentity) -> SFResult<()> {
        unimplemented!("the read face does not fold requests")
    }

    async fn remeasurement_backlog(&self) -> SFResult<RemeasureBacklog> {
        unimplemented!("the read face does not count the intake")
    }

    async fn record_delivery(&self, _identity: &ChangeIdentity, _rev: &str) -> SFResult<()> {
        unimplemented!("the read route does not record deliveries")
    }

    async fn stamp_pool_block(&self, _unblock_condition: &str) -> SFResult<u64> {
        unimplemented!("the read route does not write blocks")
    }

    async fn clear_pool_block(&self) -> SFResult<u64> {
        unimplemented!("the read route does not write blocks")
    }

    async fn pool_wait(&self) -> SFResult<cog_core::PoolWait> {
        unimplemented!("the read face does not ask this question yet")
    }

    async fn get(&self, identity: &ChangeIdentity) -> SFResult<Option<ChangeLedgerRow>> {
        Ok(self
            .rows
            .iter()
            .find(|row| &row.identity == identity)
            .cloned())
    }

    async fn census(&self) -> SFResult<Vec<(ChangeState, u64)>> {
        Ok(ChangeState::ALL
            .into_iter()
            .map(|state| {
                let rows = self.rows.iter().filter(|row| row.state == state).count() as u64;
                (state, rows)
            })
            .collect())
    }

    async fn funnel(&self, days: u32) -> SFResult<Vec<cog_core::ChangeFunnelDay>> {
        *self
            .funnel_days_asked
            .lock()
            .expect("the stand-in's own lock") = Some(days);
        Ok(self.funnel.clone())
    }

    async fn record_dispatch_state(&self, _state: &cog_core::DispatchState) -> SFResult<()> {
        unimplemented!("the read route does not write the dispatch state")
    }
}

/// The quota store the state has a slot for, with no store behind it.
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

/// A token ledger that answers one question: what the named task ids spent.
///
/// Every other method panics on purpose. A read route that lands a row or reads
/// a window through this stand-in would be answering a question these cases do
/// not ask, and absorbing that silently is how a read face grows a write.
struct FakeUsage {
    spent: Vec<(String, u64)>,
}

#[async_trait::async_trait]
impl cog_core::LlmUsageLedger for FakeUsage {
    async fn record(&self, _: &cog_core::LlmUsageRecord) -> Result<String, String> {
        unimplemented!("read-only stand-in")
    }
    async fn record_exchange(&self, _: &cog_core::LlmExchangeRecord) -> Result<(), String> {
        unimplemented!("read-only stand-in")
    }
    async fn upstream_window(
        &self,
        _: &str,
        _: u64,
    ) -> Result<cog_core::UpstreamWindowReading, String> {
        unimplemented!("read-only stand-in")
    }
    async fn burned_between(&self, _: &str, _: i64, _: i64) -> Result<u64, String> {
        unimplemented!("read-only stand-in")
    }
    async fn record_window(&self, _: &cog_core::StoredWindow) -> Result<(), String> {
        unimplemented!("read-only stand-in")
    }
    async fn stored_window(
        &self,
        _: &str,
        _: u64,
    ) -> Result<Option<cog_core::StoredWindow>, String> {
        unimplemented!("read-only stand-in")
    }
    async fn stored_windows(&self, _: &str) -> Result<Vec<cog_core::StoredWindow>, String> {
        unimplemented!("read-only stand-in")
    }
    async fn spent_since(&self, _: &str, _: i64) -> Result<u64, String> {
        unimplemented!("read-only stand-in")
    }
    async fn spend_by_actor_since(
        &self,
        _: i64,
    ) -> Result<(u64, std::collections::BTreeMap<String, u64>), String> {
        unimplemented!("read-only stand-in")
    }
    async fn spend_by_upstream_and_actor(
        &self,
    ) -> Result<Vec<cog_core::UpstreamActorSpend>, String> {
        unimplemented!("read-only stand-in")
    }
    async fn task_cost_quantile(&self, _: i64, _: f64) -> Result<Option<(u64, u64, i64)>, String> {
        unimplemented!("read-only stand-in")
    }
    async fn task_has_started(&self, _: &str) -> Result<bool, String> {
        unimplemented!("read-only stand-in")
    }
    /// The one method these cases use: the real store silently drops ids it
    /// has no rows for, and the route has to keep that shape -- an absent id
    /// that came back as a zero row would make "never ran" and "ran free" one
    /// reading here too.
    async fn spend_by_task(&self, task_ids: &[String]) -> Result<Vec<(String, u64)>, String> {
        Ok(self
            .spent
            .iter()
            .filter(|(id, _)| task_ids.contains(id))
            .cloned()
            .collect())
    }
    async fn spend_for_session(
        &self,
        _: &str,
    ) -> Result<Option<cog_core::contract::usage_ledger::SessionSpend>, String> {
        unimplemented!("read-only stand-in")
    }
    async fn priced_spend_between(
        &self,
        _: chrono::DateTime<chrono::Utc>,
        _: chrono::DateTime<chrono::Utc>,
    ) -> Result<cog_core::PricedSpend, String> {
        unimplemented!("read-only stand-in")
    }
    async fn spend_by_person_since(&self, _: i64) -> Result<Vec<(String, u64)>, String> {
        unimplemented!("read-only stand-in")
    }
    async fn spend_by_workspace_since(&self, _: i64) -> Result<Vec<(String, u64)>, String> {
        unimplemented!("read-only stand-in")
    }
    async fn spend_by_task_since(
        &self,
        _: &[String],
        _: i64,
    ) -> Result<Vec<(String, u64)>, String> {
        unimplemented!("read-only stand-in")
    }
    async fn task_attribution(&self, _: &str) -> Result<Option<cog_core::TaskAttribution>, String> {
        unimplemented!("read-only stand-in")
    }
    async fn unattributed_between(
        &self,
        _: chrono::DateTime<chrono::Utc>,
        _: chrono::DateTime<chrono::Utc>,
    ) -> Result<u64, String> {
        unimplemented!("read-only stand-in")
    }
    async fn outcomes_between(
        &self,
        _: chrono::DateTime<chrono::Utc>,
        _: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<cog_core::OutcomeCount>, String> {
        unimplemented!("read-only stand-in")
    }
    async fn metering_between(
        &self,
        _: chrono::DateTime<chrono::Utc>,
        _: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<cog_core::MeteringCount>, String> {
        unimplemented!("read-only stand-in")
    }
    async fn skips_between(
        &self,
        _: chrono::DateTime<chrono::Utc>,
        _: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<cog_core::SkippedWorkLine>, String> {
        unimplemented!("read-only stand-in")
    }
    async fn verdicts_between(
        &self,
        _: chrono::DateTime<chrono::Utc>,
        _: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<cog_core::SpendVerdictLine>, String> {
        unimplemented!("read-only stand-in")
    }
}

/// The gateway state the router is built over. Everything is absent except the
/// account under test.
fn state(change_ledger: Option<Arc<FakeLedger>>) -> Arc<GatewayState> {
    state_with(change_ledger, None)
}

/// The same router with a token ledger behind it, for the cases that read what
/// a change cost. Kept as a second entry point rather than an argument on
/// [`state`] so the cases that never ask about cost keep saying nothing about
/// it.
fn state_with(
    change_ledger: Option<Arc<FakeLedger>>,
    llm_usage: Option<Arc<dyn cog_core::LlmUsageLedger>>,
) -> Arc<GatewayState> {
    let jwt_manager: Arc<dyn cog_core::AuthProvider> =
        Arc::new(JwtManager::new(JwtConfig::default()));
    let raw_logger: Arc<dyn cog_core::RawLogger> = Arc::new(cog_storage::MemoryRawLogger::new());
    let orchestrator = control("test-workspace");
    let state_backend: Arc<dyn cog_core::StateBackend> =
        Arc::new(cog_storage::MemoryStateBackend::new());

    Arc::new(GatewayState {
        llm_call_events: None,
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
        observability_gateway: Some(Arc::new(cog_storage::MemoryObservabilityGateway::new(
            state_backend,
        ))),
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
        change_ledger: change_ledger.map(|ledger| ledger as Arc<dyn ChangeLedgerStore>),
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
        llm_usage,
        llm_client: std::sync::Arc::new(std::sync::RwLock::new(None)),
        chat_turns: None,
        conversation: Default::default(),
        chat_stream: Default::default(),
        agent_messages: None,
        datasets: None,
    })
}

/// A token this router's own signer accepts, so a request reaches the handler
/// instead of stopping at the layer that answers anonymous ones.
async fn bearer(state: &Arc<GatewayState>) -> String {
    let user = User {
        id: uuid::Uuid::new_v4(),
        phone: None,
        email: None,
        username: "change-ledger-probe".into(),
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

fn status_of(error: &cog_gateway::error::ApiError) -> StatusCode {
    match error.error.as_str() {
        "ServiceUnavailable" => StatusCode::SERVICE_UNAVAILABLE,
        "NotFound" => StatusCode::NOT_FOUND,
        "BadRequest" => StatusCode::BAD_REQUEST,
        "Forbidden" => StatusCode::FORBIDDEN,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

fn query_map(query: &str) -> std::collections::HashMap<&str, &str> {
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .collect()
}

/// 治理读面的同源读法直调（契约测试不再走旧 REST 读路由）。
async fn get(
    state: Arc<GatewayState>,
    path: &str,
    token: Option<&str>,
) -> (StatusCode, serde_json::Value) {
    if token.is_none() {
        return (
            StatusCode::UNAUTHORIZED,
            serde_json::json!({"error": "unauthorized"}),
        );
    }
    let (route, query) = path.split_once('?').unwrap_or((path, ""));
    let params = query_map(query);
    match route {
        "/api/v1/governance/changes" => match cog_gateway::governance::read_changes(&state).await {
            Ok(body) => (
                StatusCode::OK,
                serde_json::to_value(body).expect("changes serialize"),
            ),
            Err(error) => (
                status_of(&error),
                serde_json::to_value(error).unwrap_or_default(),
            ),
        },
        "/api/v1/governance/changes/funnel" => {
            let days = match params.get("days") {
                Some(raw) => match raw.parse::<u32>() {
                    Ok(days) => days,
                    Err(_) => {
                        return (
                            StatusCode::BAD_REQUEST,
                            serde_json::json!({"error": "BadRequest"}),
                        )
                    }
                },
                None => 14,
            };
            match cog_gateway::governance::read_funnel(&state, days).await {
                Ok(body) => (
                    StatusCode::OK,
                    serde_json::to_value(body).expect("funnel serialize"),
                ),
                Err(error) => (
                    status_of(&error),
                    serde_json::to_value(error).unwrap_or_default(),
                ),
            }
        }
        "/api/v1/governance/changes/events" => {
            let (Some(kind), Some(scope), Some(literal)) = (
                params.get("kind"),
                params.get("scope"),
                params.get("literal"),
            ) else {
                return (
                    StatusCode::BAD_REQUEST,
                    serde_json::json!({"error": "BadRequest"}),
                );
            };
            let query = cog_gateway::governance::ChangeTimelineQuery {
                kind: (*kind).to_string(),
                scope: (*scope).to_string(),
                literal: (*literal).to_string(),
                limit: params.get("limit").and_then(|raw| raw.parse().ok()),
            };
            match cog_gateway::governance::read_change_timeline(&state, &query).await {
                Ok(body) => (
                    StatusCode::OK,
                    serde_json::to_value(body).expect("timeline serialize"),
                ),
                Err(error) => (
                    status_of(&error),
                    serde_json::to_value(error).unwrap_or_default(),
                ),
            }
        }
        other => (
            StatusCode::NOT_FOUND,
            serde_json::json!({"error": "NotFound", "route": other}),
        ),
    }
}

/// The route answers the same rows to the deployment's own operator.
#[tokio::test]
async fn the_account_is_readable_with_a_token() {
    let ledger = Arc::new(FakeLedger::new(
        vec![
            row(ChangeState::Pending, "doc-a.md", "crates/cog-gateway/src"),
            row(ChangeState::Landed, "doc-b.md", "crates/cog-storage/src"),
        ],
        0,
        0,
    ));
    let state = state(Some(ledger));
    let token = bearer(&state).await;

    let (status, body) = get(state, "/api/v1/governance/changes", Some(&token)).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 2, "{body}");
}

/// A row that was delivered and is still owed reads differently from one that
/// nothing has landed.
///
/// The ledger has known the difference all along -- `delivered_rev` is set once
/// by the reader that finds the landing trailer and never cleared -- and the
/// route did not carry it. Two rows whose states were both `pending` then read
/// the same, one that a commit shipped and whose claim does not hold, one that
/// nobody has ever touched; the first holds up every other row measured at that
/// revision, the second holds up nothing. The band and the face are on the row
/// too, derived from the documents that ask for it, and go the same way: a
/// reader that gets only the state cannot tell what to act on.
#[tokio::test]
async fn a_delivered_row_says_which_revision_said_so_and_that_it_holds_the_line() {
    let mut delivered = row(ChangeState::Pending, "doc-c.md", "crates/cog-gateway/src");
    delivered.delivered_rev = Some("def456".into());
    let mut undecided = row(ChangeState::Pending, "doc-d.md", "crates/cog-storage/src");
    undecided.unsettled_reason = Some("scope_absent_in_revision".into());
    let ledger = Arc::new(FakeLedger::new(
        vec![
            delivered,
            undecided,
            row(ChangeState::Pending, "doc-e.md", "crates/cogneva/src"),
        ],
        0,
        0,
    ));
    let state = state(Some(ledger));
    let token = bearer(&state).await;

    let (status, body) = get(state, "/api/v1/governance/changes", Some(&token)).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let rows = body["outstanding"]
        .as_array()
        .expect("the route answers a list of rows");
    let by_state = |state: &str, delivered: bool| {
        rows.iter()
            .find(|r| r["state"] == state && r["delivered_rev"].is_string() == delivered)
            .unwrap_or_else(|| panic!("no {state} row with delivered_rev={delivered}: {body}"))
    };

    let held = by_state("pending", true);
    assert_eq!(held["delivered_rev"], "def456", "{body}");
    assert_eq!(held["holds_the_line"], true, "{body}");
    assert_eq!(held["priority"], "p1", "{body}");
    assert_eq!(held["block"], "none", "{body}");

    let never = by_state("pending", false);
    assert_eq!(never["delivered_rev"], serde_json::Value::Null, "{body}");
    assert_eq!(never["holds_the_line"], false, "{body}");

    // A row nothing could measure is still `pending`; the reason is what tells
    // it apart from one that was measured and found absent.
    let stuck = rows
        .iter()
        .find(|r| r["unsettled_reason"] == "scope_absent_in_revision")
        .unwrap_or_else(|| panic!("no unmeasurable row: {body}"));
    assert_eq!(
        stuck["unsettled_reason"], "scope_absent_in_revision",
        "{body}"
    );
}

/// One row's history, asked for by the three parts of its identity.
///
/// The request carries `kind`/`scope`/`literal` and not the rendered
/// `kind:scope:literal` key: a literal routinely contains colons, so the key
/// cannot be split back. A route that accepted only the key would answer with an
/// empty history for such a row, and an empty history reads as "this row never
/// moved" instead of "you asked the wrong question".
#[tokio::test]
async fn one_rows_history_is_read_by_the_three_parts_of_its_identity() {
    let ledger = Arc::new(FakeLedger::new(
        vec![row(
            ChangeState::Landed,
            "doc-a.md",
            "crates/cog-gateway/src",
        )],
        0,
        0,
    ));
    let state = state(Some(ledger));
    let token = bearer(&state).await;

    let (status, body) = get(
        state.clone(),
        "/api/v1/governance/changes/events?kind=grep&scope=crates/cog-gateway/src&literal=literal-in-crates/cog-gateway/src",
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let events = body["events"].as_array().expect("events is a list");
    assert_eq!(events.len(), 1, "{body}");
    assert_eq!(events[0]["to_state"], "landed", "{body}");
    assert_eq!(events[0]["measured_rev"], "rev-b", "{body}");

    // 只给渲染键就是没给身份：三个必填段缺一个，请求在解析层就被拒。
    let (status, body) = get(
        state,
        "/api/v1/governance/changes/events?identity=grep:crates/cog-gateway/src:literal",
        Some(&token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a rendered key is not an identity: {body}"
    );
}

/// What one change cost, summed over the handovers its identity fixes.
///
/// The reading this replaces was the fleet's day: spend divided by landings.
/// That is an average over changes that have nothing to do with each other, and
/// it cannot answer what any one of them cost -- two changes a hundredfold
/// apart report the same number. The ledger already keys its rows by task, and
/// a change's task ids are fixed by its identity, so the exact figure is one
/// read: sum the ids. Three things go wrong if this is left to a caller.
///
/// 1. Stopping at generation 0 reports a re-armed change's first attempt as the
///    whole cost -- an undercount that reads like a cheap change.
/// 2. Summing a prefix as a pattern picks up another change whose hash shares
///    the first sixteen hex digits.
/// 3. Letting an unreadable ledger answer zero makes every change free on the
///    day the store is not wired up, which is exactly when the number matters.
#[tokio::test]
async fn a_changes_cost_is_summed_over_its_own_handovers() {
    let identity = ChangeIdentity::new(
        "grep",
        "crates/cog-gateway/src",
        "literal-in-crates/cog-gateway/src",
    );
    let ids = ["task-first".to_string(), "task-rearmed".to_string()];
    let other = ChangeIdentity::new("grep", "crates/cog-gateway/src", "another literal");
    let other_ids = ["task-other".to_string()];

    // Two handovers of this change spent; another change's task did too.
    let usage = Arc::new(FakeUsage {
        spent: vec![
            (ids[0].clone(), 400),
            (ids[1].clone(), 250),
            (other_ids[0].clone(), 9_000),
        ],
    });
    let state = state_with(
        Some(Arc::new(FakeLedger::new(
            vec![row(
                ChangeState::Landed,
                "doc-a.md",
                "crates/cog-gateway/src",
            )],
            0,
            0,
        ))),
        Some(usage),
    );
    for (id, carried) in [
        (ids[0].as_str(), &identity),
        (ids[1].as_str(), &identity),
        (other_ids[0].as_str(), &other),
    ] {
        state
            .orchestrator
            .add_task(task_carrying(id, carried))
            .await
            .expect("the task graph takes the row");
    }
    let token = bearer(&state).await;

    let (status, body) = get(
        state,
        "/api/v1/governance/changes/events?kind=grep&scope=crates/cog-gateway/src&literal=literal-in-crates/cog-gateway/src",
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["cost"]["tokens"], 650, "{body}");
    assert_eq!(body["cost"]["ids_covered"], ids.len(), "{body}");
    assert!(
        body["cost"]["unreadable"].is_null(),
        "a ledger that answered leaves nothing unexplained: {body}"
    );
}

/// No ledger is not a free change.
///
/// The two states this route can be in without a figure are opposite faults: a
/// change that spent nothing is a change nothing picked up, and a process with
/// no ledger will never report a cost again. A zero covers both and hides the
/// second, which is the one that needs a repair.
#[tokio::test]
async fn a_change_with_no_ledger_behind_it_costs_unknown_not_zero() {
    let state = state(Some(Arc::new(FakeLedger::new(
        vec![row(
            ChangeState::Landed,
            "doc-a.md",
            "crates/cog-gateway/src",
        )],
        0,
        0,
    ))));
    let token = bearer(&state).await;

    let (status, body) = get(
        state,
        "/api/v1/governance/changes/events?kind=grep&scope=crates/cog-gateway/src&literal=literal-in-crates/cog-gateway/src",
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["cost"]["tokens"].is_null(),
        "an absent ledger must not read as a change that cost nothing: {body}"
    );
    assert!(
        body["cost"]["unreadable"].is_string(),
        "the missing figure has to say why: {body}"
    );
}

/// Every row on the page carries its own cost, from one read.
///
/// The list is where a person decides what to work on next, and until this
/// column existed the only cost reading on the account was the fleet's day
/// divided by the fleet's landings -- an average that gives two changes a
/// hundredfold apart the same number. A caller told "one read per row" would
/// build a page of a hundred round trips; the rows and their ids are known at
/// once, so the page is one read.
#[tokio::test]
async fn each_row_of_the_page_carries_the_cost_of_that_change() {
    let a = ChangeIdentity::new("grep", "crates/a", "literal-in-crates/a");
    let b = ChangeIdentity::new("grep", "crates/b", "literal-in-crates/b");
    let ids_a = ["task-a".to_string()];
    let ids_b = ["task-b-first".to_string(), "task-b-later".to_string()];

    let usage = Arc::new(FakeUsage {
        spent: vec![
            (ids_a[0].clone(), 700),
            // The other change's figure sits under its later task: a page read
            // that stopped at the first one would report this row as free.
            (ids_b[1].clone(), 300),
        ],
    });
    let state = state_with(
        Some(Arc::new(FakeLedger::new(
            vec![
                row(ChangeState::Pending, "doc-a.md", "crates/a"),
                row(ChangeState::Pending, "doc-b.md", "crates/b"),
            ],
            0,
            0,
        ))),
        Some(usage),
    );
    for (id, carried) in [
        (ids_a[0].as_str(), &a),
        (ids_b[0].as_str(), &b),
        (ids_b[1].as_str(), &b),
    ] {
        state
            .orchestrator
            .add_task(task_carrying(id, carried))
            .await
            .expect("the task graph takes the row");
    }
    let token = bearer(&state).await;

    let (status, body) = get(state, "/api/v1/governance/changes", Some(&token)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["cost_unreadable"].is_null(),
        "a page whose costs were all measured explains nothing: {body}"
    );
    let rows = body["outstanding"].as_array().expect("rows");
    let cost_of = |identity: &str| {
        rows.iter()
            .find(|r| r["identity"] == identity)
            .unwrap_or_else(|| panic!("no row {identity} in {body}"))["cost"]
            .as_u64()
    };
    assert_eq!(cost_of("grep:crates/a:literal-in-crates/a"), Some(700));
    assert_eq!(cost_of("grep:crates/b:literal-in-crates/b"), Some(300));
}

/// A page with no ledger says so once, instead of printing a column of zeros.
///
/// The rows themselves are still readable -- this route answers "what does the
/// account owe" and that question does not depend on the spend ledger -- so the
/// column has to be reported as unmeasured rather than emptied or filled.
#[tokio::test]
async fn a_page_with_no_ledger_says_the_cost_column_is_unmeasured() {
    let state = state(Some(Arc::new(FakeLedger::new(
        vec![row(ChangeState::Pending, "doc-a.md", "crates/a")],
        0,
        0,
    ))));
    let token = bearer(&state).await;

    let (status, body) = get(state, "/api/v1/governance/changes", Some(&token)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["cost_unreadable"].is_string(),
        "the page has to say why the column is empty: {body}"
    );
    let rows = body["outstanding"].as_array().expect("rows");
    assert_eq!(rows.len(), 1, "{body}");
    assert!(
        rows[0]["cost"].is_null(),
        "an unmeasured cost is not zero: {body}"
    );
}

/// Every state is a cell even when it holds nothing, and the two totals are
/// taken over the census rather than over the page.
#[tokio::test]
async fn an_empty_state_is_still_a_cell() {
    let ledger = Arc::new(FakeLedger::new(
        vec![row(
            ChangeState::Landed,
            "doc-a.md",
            "crates/cog-gateway/src",
        )],
        3,
        1,
    ));
    let state = state(Some(ledger));
    let token = bearer(&state).await;

    let (status, body) = get(state, "/api/v1/governance/changes", Some(&token)).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    let census = body["census"].as_array().expect("census is a list");
    assert_eq!(census.len(), 2, "every state is a cell: {body}");
    let pending = census
        .iter()
        .find(|cell| cell["state"] == "pending")
        .expect("pending is a cell even with no rows");
    assert_eq!(pending["rows"], 0, "{body}");
    assert_eq!(pending["outstanding"], true, "{body}");
    let landed = census
        .iter()
        .find(|cell| cell["state"] == "landed")
        .expect("landed is a cell");
    assert_eq!(landed["rows"], 1, "{body}");
    assert_eq!(landed["outstanding"], false, "{body}");
    assert_eq!(body["outstanding_total"], 0, "nothing is owed: {body}");

    let bands = body["owed_by_band"].as_array().expect("bands are a list");
    assert_eq!(bands.len(), 5, "every band is a cell: {body}");
    assert!(
        bands.iter().all(|band| band["rows"] == 0),
        "the only row is landed: {body}"
    );

    assert_eq!(body["pending_declarations"], 3, "{body}");
    assert_eq!(body["pending_retirements"], 1, "{body}");
}

/// The backlog is a count over the whole account, not the length of the list
/// the route prints. A page of 100 out of 150 outstanding rows is a page; the
/// number a reader sizes the work by is the 150.
#[tokio::test]
async fn the_outstanding_total_is_not_the_page_length() {
    let rows: Vec<ChangeLedgerRow> = (0..150)
        .map(|i| {
            row(
                ChangeState::Pending,
                &format!("doc-{i}.md"),
                "crates/cog-gateway/src",
            )
        })
        .collect();
    let ledger = Arc::new(FakeLedger::new(rows, 0, 0));
    let state = state(Some(ledger));
    let token = bearer(&state).await;

    let (status, body) = get(state, "/api/v1/governance/changes", Some(&token)).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    let page = body["outstanding"].as_array().expect("rows are a list");
    assert_eq!(page.len(), 100, "the page is bounded: {body}");
    assert_eq!(
        body["outstanding_total"], 150,
        "the total is the account, not the page: {body}"
    );
    assert_eq!(
        body["owed_by_band"]
            .as_array()
            .expect("bands are a list")
            .iter()
            .map(|band| band["rows"].as_u64().unwrap_or(0))
            .sum::<u64>(),
        150,
        "the band counts are the same population as the total: {body}"
    );
    assert_eq!(body["total"], 150, "{body}");
}

/// An anonymous caller is refused before the account is read.
#[tokio::test]
async fn the_route_is_not_public() {
    let ledger = Arc::new(FakeLedger::new(Vec::new(), 0, 0));
    let state = state(Some(ledger));

    let (status, _body) = get(state, "/api/v1/governance/changes", None).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// No account is not an empty account. Answering zeros here would print the
/// same thing a deployment with nothing owed prints, and the two want opposite
/// work.
#[tokio::test]
async fn without_a_ledger_the_route_says_so() {
    let state = state(None);
    let token = bearer(&state).await;

    let (status, body) = get(state, "/api/v1/governance/changes", Some(&token)).await;

    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "no ledger is not zero rows: {body}"
    );
}

/// The attempt-to-landing ladder is a route, not a query somebody runs by hand.
///
/// The numbers behind it were readable only from the deployment's database: how
/// many changes were attempted on a day, how many rounds that took, how many
/// passes it bought, and how many of them actually became a change. That is the
/// one reading that separates "nothing was produced" from "a great deal was
/// attempted and none of it landed", and the two want opposite work. A reading
/// that needs a person to connect by hand is missing exactly on the days
/// nobody asks, so it lives behind a route the account's own page polls.
#[tokio::test]
async fn the_attempt_to_landing_ladder_is_readable_on_its_own_route() {
    let mut ledger = FakeLedger::new(Vec::new(), 0, 0);
    ledger.funnel = vec![
        cog_core::ChangeFunnelDay {
            day: "2026-11-06".into(),
            attempted: 384,
            rounds: 821,
            passed: 0,
            landed: 2,
            landed_with_rev: 1,
            llm_calls: Some(4100),
            tokens: Some(9_800_000),
            cost_micros: Some(270_000),
            cost_currency: Some("CNY".into()),
            unpriced_calls: Some(9),
        },
        cog_core::ChangeFunnelDay {
            day: "2026-11-07".into(),
            attempted: 13,
            rounds: 15,
            passed: 10,
            landed: 6,
            landed_with_rev: 4,
            // Not measured: the usage read failed for this day. The route must
            // carry that as null, not as a zero-call day.
            llm_calls: None,
            tokens: None,
            cost_micros: None,
            cost_currency: None,
            unpriced_calls: None,
        },
    ];
    let ledger = Arc::new(ledger);
    let state = state(Some(ledger.clone()));
    let token = bearer(&state).await;

    let (status, body) = get(state, "/api/v1/governance/changes/funnel", Some(&token)).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    let days = body["days"].as_array().expect("days are a list");
    assert_eq!(days.len(), 2, "{body}");
    assert_eq!(days[0]["day"], "2026-11-06", "{body}");
    assert_eq!(days[0]["attempted"], 384, "{body}");
    assert_eq!(days[0]["rounds"], 821, "{body}");
    assert_eq!(days[0]["passed"], 0, "{body}");
    assert_eq!(days[0]["landed"], 2, "{body}");
    assert_eq!(
        days[0]["landed_with_rev"], 1,
        "a landing without a delivered revision is not the same row as one that shipped: {body}"
    );
    assert_eq!(
        days[0]["llm_calls"], 4100,
        "what the day cost has to reach the page that asks how much a change costs: {body}"
    );
    assert_eq!(days[0]["tokens"], 9_800_000, "{body}");
    assert_eq!(
        days[0]["cost_micros"], 270_000,
        "the money a delivery cost has to reach the page that shows the ratio: {body}"
    );
    assert_eq!(
        days[0]["cost_currency"], "CNY",
        "the page prints a symbol, so the currency has to travel with the amount: {body}"
    );
    assert_eq!(
        days[0]["unpriced_calls"], 9,
        "a day whose total covers only priced calls has to say how many it left out, \
         or the floor prints as the total: {body}"
    );
    // 「没读到」与「量到是 0」在这一面上必须是两个值。合成一个 0，页面就会在
    // 用量表读不到的那天印一个看起来健康的「0 次调用」。
    assert!(
        days[1]["llm_calls"].is_null(),
        "an unread usage table must travel as null, not as zero: {body}"
    );
    assert!(days[1]["tokens"].is_null(), "{body}");
    assert!(
        days[1]["cost_micros"].is_null(),
        "an unpriced day is not a day that cost nothing: {body}"
    );
    assert!(
        days[1]["cost_currency"].is_null() && days[1]["unpriced_calls"].is_null(),
        "a day the usage table could not be read has no coverage count either: {body}"
    );
    // 合计在路由上，不在页面上。页面自己加的那一版把花销除以「带 rev 的落地」，
    // 分母只有全部落地的零头，同一个花销被放大成十几倍；而两组数各自成立，缺的是
    // 把它们联系起来的覆盖率。所以路由要同时交出两个分母下的单价，外加覆盖率。
    let summary = &body["summary"];
    assert_eq!(
        summary["landed"], 8,
        "the summary sums exactly the days the route returned: {body}"
    );
    assert_eq!(summary["landed_with_rev"], 5, "{body}");
    assert_eq!(
        summary["rev_coverage"], 0.625,
        "the coverage is what tells the two unit costs apart: {body}"
    );
    assert!(
        summary["cost_micros"].is_null() && summary["llm_calls"].is_null(),
        "one unread day makes the window's money unknown, not smaller: {body}"
    );
    assert_eq!(
        summary["cost_unstated"], "usage_unread",
        "the absence carries its cause, so the page does not have to guess which of the \
         three it is: {body}"
    );
    assert!(
        summary["cost_per_landing_micros"].is_null()
            && summary["cost_per_shipped_change_micros"].is_null(),
        "a unit cost over an unknown spend is unknown too: {body}"
    );
}

/// The window is the caller's, and its absence has a named default.
///
/// Two callers want different reach: the overview asks for a fortnight, an
/// investigation asks for the day it is looking at. A route that pins one
/// number answers the second caller with a longer window than it can price,
/// and a route that reads no default at all answers the first with nothing.
#[tokio::test]
async fn the_ladder_reads_the_window_the_caller_asked_for() {
    let ledger = Arc::new(FakeLedger::new(Vec::new(), 0, 0));
    let state = state(Some(ledger.clone()));
    let token = bearer(&state).await;

    let (status, _) = get(
        state.clone(),
        "/api/v1/governance/changes/funnel?days=1",
        Some(&token),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        *ledger
            .funnel_days_asked
            .lock()
            .expect("the stand-in's own lock"),
        Some(1),
        "the caller's window reaches the account"
    );

    let (status, _) = get(state, "/api/v1/governance/changes/funnel", Some(&token)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        *ledger
            .funnel_days_asked
            .lock()
            .expect("the stand-in's own lock"),
        Some(14),
        "no window is a fortnight, not zero days"
    );
}

/// No account is not an empty ladder. An empty series here is the claim that no
/// day had any attempt and no day had any landing, which reads as a quiet
/// system rather than as a route that cannot see.
#[tokio::test]
async fn without_a_ledger_the_ladder_says_so() {
    let state = state(None);
    let token = bearer(&state).await;

    let (status, body) = get(state, "/api/v1/governance/changes/funnel", Some(&token)).await;

    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "no ledger is not an empty ladder: {body}"
    );
}

/// A task row naming one change, under the id a landing commit would name.
fn task_carrying(id: &str, identity: &ChangeIdentity) -> cog_core::Task {
    cog_core::Task::new(
        id.to_string(),
        cog_core::TaskType::Custom("generate-change".into()),
        serde_json::json!({
            (cog_core::INPUT_CHANGE_IDENTITY): {
                "kind": identity.kind,
                "scope": identity.scope,
                "literal": identity.literal,
            },
        }),
    )
}
