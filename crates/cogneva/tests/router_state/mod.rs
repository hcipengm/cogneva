// 每个集成测试文件各自编一次这份夹具，只用得到其中一个构造函数的文件不该为此报警。
#![allow(dead_code)]

//! A gateway state with no store behind it, for contract tests about routes.
//!
//! The suites that judge the route table need a [`GatewayState`] and nothing
//! else: they ask whether a path is served and what a handler answers, and both
//! answers come from code that runs before any store is reached. But the state
//! has a slot for every component the gateway can be given, so building one is
//! long, and it has to be rebuilt whenever a slot is added. Three copies of that
//! list already existed, each one breaking the same way when a field appeared.
//! It lives here once instead.
//!
//! Every component is either absent or a stand-in, and the stand-in is never
//! asked anything: a refusal from it would be a statement about this fixture
//! rather than about the route being judged. That is also why the quota
//! stand-in permits everything it is asked -- a test that wants a refusal has to
//! arrange for one, not inherit it from here.
//!
//! A suite that needs a store, an agent pool or a message backend is not this
//! fixture's caller; it builds its own state around the thing it is judging.

// 建执行器、包一层控制面这两行只该写在 `tests/common/orchestrator.rs` 里一处。这里按
// 路径只引那一个文件，而不是把 `common` 整棵摘进来：这个模块会被几十个测试二进制各编
// 一次，多摘十几个模块是白花的编译时间。
// 引用它的二进制里有的已经自己 `mod common;`，于是这一个文件在那几个目标里会被编两次
// ——clippy 因此报 `duplicate_mod`。它建议的改法（留一个 `mod`、其余改成 `use`）在这里
// 不成立：另一份在别的模块树里，`use` 够不着。编两次在这里是安全的，因为这个文件只返回
// `cog_core` 里的 trait 对象，自己不定义任何类型——两份之间没有「同一个名字指两个类型」
// 的可能。加进这个文件的任何东西都得继续满足这一点。
#[allow(clippy::duplicate_mod)]
#[path = "../common/orchestrator.rs"]
mod orchestrator;

use std::sync::Arc;

use tokio::sync::broadcast;

use cog_auth::jwt::{JwtConfig, JwtManager};
use cog_core::{
    GatewayConfig, PreCheckResult, QuotaManager, QuotaSummary, SFResult, User, UserStatus, UserType,
};
use cog_gateway::GatewayState;

/// The quota store the state has a slot for, permitting everything it is asked.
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

/// 一个从不被问到的账本。
///
/// 有的读面要一对「账本 + 额度层级」，却只判其中一面（例如对话里的配额格子只
/// 读层级）。把另一面交给这个替身，它每一条都 `unreachable!()`：一条落到账本上
/// 的读会当场说出是哪一条，而不是悄悄答一个空值让人以为「那就是读数」。
pub struct UnaskedLedger;

#[async_trait::async_trait]
impl cog_core::LlmUsageLedger for UnaskedLedger {
    async fn record(&self, _: &cog_core::LlmUsageRecord) -> Result<String, String> {
        unreachable!("这一格不该被问到")
    }
    async fn record_exchange(&self, _: &cog_core::LlmExchangeRecord) -> Result<(), String> {
        unreachable!("这一格不该被问到")
    }
    async fn upstream_window(
        &self,
        _: &str,
        _: u64,
    ) -> Result<cog_core::UpstreamWindowReading, String> {
        unreachable!("这一格不该被问到")
    }
    async fn burned_between(&self, _: &str, _: i64, _: i64) -> Result<u64, String> {
        unreachable!("这一格不该被问到")
    }
    async fn record_window(&self, _: &cog_core::StoredWindow) -> Result<(), String> {
        unreachable!("这一格不该被问到")
    }
    async fn stored_window(
        &self,
        _: &str,
        _: u64,
    ) -> Result<Option<cog_core::StoredWindow>, String> {
        unreachable!("这一格不该被问到")
    }
    async fn stored_windows(&self, _: &str) -> Result<Vec<cog_core::StoredWindow>, String> {
        unreachable!("这一格不该被问到")
    }
    async fn spent_since(&self, _: &str, _: i64) -> Result<u64, String> {
        unreachable!("这一格不该被问到")
    }
    async fn spend_by_actor_since(
        &self,
        _: i64,
    ) -> Result<(u64, std::collections::BTreeMap<String, u64>), String> {
        unreachable!("这一格不该被问到")
    }
    async fn spend_by_upstream_and_actor(
        &self,
    ) -> Result<Vec<cog_core::UpstreamActorSpend>, String> {
        unreachable!("这一格不该被问到")
    }
    async fn task_cost_quantile(&self, _: i64, _: f64) -> Result<Option<(u64, u64, i64)>, String> {
        unreachable!("这一格不该被问到")
    }
    async fn task_has_started(&self, _: &str) -> Result<bool, String> {
        unreachable!("这一格不该被问到")
    }
    async fn spend_for_session(
        &self,
        _: &str,
    ) -> Result<Option<cog_core::contract::usage_ledger::SessionSpend>, String> {
        unreachable!("这一格不该被问到")
    }
    async fn spend_by_task(&self, _: &[String]) -> Result<Vec<(String, u64)>, String> {
        unreachable!("这一格不该被问到")
    }
    async fn priced_spend_between(
        &self,
        _: chrono::DateTime<chrono::Utc>,
        _: chrono::DateTime<chrono::Utc>,
    ) -> Result<cog_core::PricedSpend, String> {
        unreachable!("这一格不该被问到")
    }
    async fn spend_by_person_since(&self, _: i64) -> Result<Vec<(String, u64)>, String> {
        unreachable!("这一格不该被问到")
    }
    async fn spend_by_workspace_since(&self, _: i64) -> Result<Vec<(String, u64)>, String> {
        unreachable!("这一格不该被问到")
    }
    async fn spend_by_task_since(
        &self,
        _: &[String],
        _: i64,
    ) -> Result<Vec<(String, u64)>, String> {
        unreachable!("这一格不该被问到")
    }
    async fn task_attribution(&self, _: &str) -> Result<Option<cog_core::TaskAttribution>, String> {
        unreachable!("这一格不该被问到")
    }
    async fn unattributed_between(
        &self,
        _: chrono::DateTime<chrono::Utc>,
        _: chrono::DateTime<chrono::Utc>,
    ) -> Result<u64, String> {
        unreachable!("这一格不该被问到")
    }
    async fn outcomes_between(
        &self,
        _: chrono::DateTime<chrono::Utc>,
        _: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<cog_core::contract::usage_ledger::OutcomeCount>, String> {
        unreachable!("这一格不该被问到")
    }
    async fn metering_between(
        &self,
        _: chrono::DateTime<chrono::Utc>,
        _: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<cog_core::contract::usage_ledger::MeteringCount>, String> {
        unreachable!("这一格不该被问到")
    }
    async fn skips_between(
        &self,
        _: chrono::DateTime<chrono::Utc>,
        _: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<cog_core::contract::usage_ledger::SkippedWorkLine>, String> {
        unreachable!("这一格不该被问到")
    }
    async fn verdicts_between(
        &self,
        _: chrono::DateTime<chrono::Utc>,
        _: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<cog_core::contract::usage_ledger::SpendVerdictLine>, String> {
        unreachable!("这一格不该被问到")
    }
}

/// The gateway state the router is built over: every component either absent or
/// a stand-in, and none of them touched by a request that only has to be routed.
/// 一份只活在测试进程里的意图事件流：记下每条到达并回答幂等键。
///
/// A2A、任务门与对话入口都经统一写口落 `intent_received`；测试要读回「哪条到达
/// 落下来了、同一条 `messageId` 是否落在同一行」，就在这一份上读。
#[derive(Default)]
pub struct MemoryEvents {
    rows: std::sync::Mutex<Vec<cog_core::FactEvent>>,
    idempotency: std::sync::Mutex<std::collections::BTreeMap<String, String>>,
}

impl MemoryEvents {
    pub fn rows(&self) -> Vec<cog_core::FactEvent> {
        self.rows.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

#[async_trait::async_trait]
impl cog_core::EventStore for MemoryEvents {
    fn writer(&self) -> &str {
        "test"
    }
    fn next_event_id(&self) -> String {
        let n = self.rows.lock().unwrap_or_else(|e| e.into_inner()).len();
        format!("01TEST{:020}", n)
    }
    async fn append(&self, event: cog_core::FactEvent) -> SFResult<()> {
        let key = event.payload.idempotency_key();
        let id = event
            .event_id
            .clone()
            .unwrap_or_else(|| self.next_event_id());
        if !key.is_empty() {
            self.idempotency
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .entry(key)
                .or_insert(id);
        }
        self.rows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(event);
        Ok(())
    }
    async fn event_id_for_idempotency(&self, key: &str) -> SFResult<Option<String>> {
        Ok(self
            .idempotency
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned())
    }
}

/// 同一份 stateless 状态，另接一条测试内存事件流；返回状态与流供断言。
pub fn with_intent_events() -> (Arc<GatewayState>, Arc<MemoryEvents>) {
    let events = Arc::new(MemoryEvents::default());
    let mut state = match Arc::try_unwrap(stateless()) {
        Ok(state) => state,
        Err(_) => panic!("the fixture just built it, so this is the only handle"),
    };
    state.intent_events = Some(events.clone());
    (Arc::new(state), events)
}

pub fn stateless() -> Arc<GatewayState> {
    stateless_with_datasets(None)
}

/// The same state, with a dataset store (and so an object store) behind it.
///
/// Separate from [`stateless`] rather than another argument there: the suites
/// that only route a request should not have to name a store they never touch,
/// and a suite that does touch one should be visible in its first line.
pub fn stateless_with_datasets(
    datasets: Option<Arc<dyn cog_storage::DatasetStore>>,
) -> Arc<GatewayState> {
    build(datasets, None, None, None, None, "/tmp".into())
}

/// The same state, with a queue and a roster behind it.
///
/// The routes that put a command on an agent's inbox and wait for its answer
/// reach both: the roster is how a name is resolved, the queue is where the
/// command goes and where the answer comes back. A suite that judges those
/// routes supplies the two and stands in for the agent's own consumer.
pub fn with_messaging(
    backend: Arc<dyn cog_core::MessageBackend>,
    registry: Arc<dyn cog_core::AgentRegistry>,
) -> Arc<GatewayState> {
    build(
        None,
        Some(backend),
        Some(registry),
        None,
        None,
        "/tmp".into(),
    )
}

/// The same state, with somewhere to keep what was said to an agent.
///
/// The transcript is handed in rather than assumed: a suite that judges it
/// needs to read what the route wrote, and a suite that only routes must not
/// have to name a store it never touches.
pub fn with_messaging_and_transcript(
    backend: Arc<dyn cog_core::MessageBackend>,
    registry: Arc<dyn cog_core::AgentRegistry>,
    transcript: Arc<dyn cog_storage::AgentMessageStore>,
) -> Arc<GatewayState> {
    build(
        None,
        Some(backend),
        Some(registry),
        Some(transcript),
        None,
        "/tmp".into(),
    )
}

/// The same state, with an eval service and its own data directory.
///
/// The two travel together on purpose: an eval run writes its report under the
/// state's data directory, so a suite that judges what a run leaves behind must
/// name the directory it will read back, and must get one of its own -- a shared
/// `/tmp` would let one suite see another's reports.
pub fn with_eval_service(
    eval_service: Arc<dyn cog_core::EvalService>,
    data_dir: String,
) -> Arc<GatewayState> {
    build(None, None, None, None, Some(eval_service), data_dir)
}

/// The same state, with the two stores the quota reading faces ask.
///
/// Taken apart and put back rather than threaded through [`build`]: every other
/// slot is already the stand-in this fixture wants, and two more parameters
/// there would have to be passed through four call sites that never ask about
/// quota. The hierarchy store is optional because a deployment without one is a
/// state the reading faces have to describe rather than one they may assume
/// away.
pub fn with_quota_stores(
    llm_usage: Arc<dyn cog_core::LlmUsageLedger>,
    hierarchy_manager: Option<Arc<dyn cog_core::HierarchyManager>>,
) -> Arc<GatewayState> {
    // `GatewayState` is not `Debug`, so `expect` cannot report the handle it
    // failed to take apart; the message is the whole diagnosis anyway.
    let mut state = match Arc::try_unwrap(stateless()) {
        Ok(state) => state,
        Err(_) => panic!("the fixture just built it, so this is the only handle"),
    };
    state.llm_usage = Some(llm_usage);
    state.hierarchy_manager = hierarchy_manager;
    Arc::new(state)
}

/// The same state, with a transcript behind it.
///
/// The suites that judge who may read a conversation need `owner_of` to answer
/// something other than "this deployment keeps no transcript": with no handle
/// the read face answers an empty list, which is a truthful answer to a
/// different question.
pub fn with_chat_turns(turns: cog_gateway::ChatTurnHandle) -> Arc<GatewayState> {
    // `GatewayState` is not `Debug`, so `expect` cannot report the handle it
    // failed to take apart; the message is the whole diagnosis anyway.
    let mut state = match Arc::try_unwrap(stateless()) {
        Ok(state) => state,
        Err(_) => panic!("the fixture just built it, so this is the only handle"),
    };
    state.chat_turns = turns;
    Arc::new(state)
}

/// The same state with the two components the plugin upload route asks for.
///
/// Both are supplied because the route's answer depends on each in turn: the
/// registry is where the bytes come from and the backend is what compiles them.
/// A suite that wants to judge the refusal behind them has to give the route
/// everything a deployed build gives it, or it would be judging the missing
/// component instead.
pub fn with_plugin_pipeline(
    registry: Arc<dyn cog_core::PluginRegistry>,
    backend: Arc<dyn cog_core::SandboxBackend>,
) -> Arc<GatewayState> {
    let mut state = match Arc::try_unwrap(stateless()) {
        Ok(state) => state,
        Err(_) => panic!("the fixture just built it, so this is the only handle"),
    };
    state.plugin_registry = Some(registry);
    state.sandbox_backend = Some(backend);
    Arc::new(state)
}

/// The same state with the session store the logout route acts on.
///
/// Supplied because the route's answer now depends on what that store said:
/// without it the route answers through its "no store configured" branch, and
/// a suite that wants to judge the destroy failure would be judging the missing
/// component instead.
pub fn with_session_manager(sm: Arc<dyn cog_core::SessionManager>) -> Arc<GatewayState> {
    let mut state = match Arc::try_unwrap(stateless()) {
        Ok(state) => state,
        Err(_) => panic!("the fixture just built it, so this is the only handle"),
    };
    state.session_manager = Some(sm);
    Arc::new(state)
}

/// The same state with the two components a learn-ingest route asks for: where
/// the raw bytes and the derived entries are stored, and what extraction makes
/// of a payload.
///
/// Both are supplied because the route's answer now depends on each in turn --
/// the store decides what landed, the extractor decides what was asked to land.
/// A suite that supplies only one would be judging the missing component.
pub fn with_memory_pipeline(
    backend: Arc<dyn cog_core::MemoryBackend>,
    ingestor: Arc<dyn cog_core::MemoryIngestor>,
) -> Arc<GatewayState> {
    let mut state = match Arc::try_unwrap(stateless()) {
        Ok(state) => state,
        Err(_) => panic!("the fixture just built it, so this is the only handle"),
    };
    state.memory_backend = Some(backend);
    state.memory_ingestor = Some(ingestor);
    Arc::new(state)
}

/// The same state with the contribution control wired in.
///
/// Without one, every control-backed reading has no source at all; a suite that
/// asks what the status screen says when the queue cannot be read has to give
/// it a queue first.
pub fn with_contribution_control(
    control: Arc<dyn cog_core::ContributionControl>,
) -> Arc<GatewayState> {
    let mut state = match Arc::try_unwrap(stateless()) {
        Ok(state) => state,
        Err(_) => panic!("the fixture just built it, so this is the only handle"),
    };
    state.contribution_control = Some(control);
    Arc::new(state)
}

/// The same state with the platform's own audit chain switched on.
///
/// Without one the routes append nothing and there is nothing to judge: a
/// suite that asks what a route does when the chain refuses has to hand it a
/// chain first.
pub fn with_audit_stream(stream: Arc<dyn cog_core::AuditStream>) -> Arc<GatewayState> {
    let mut state = match Arc::try_unwrap(stateless()) {
        Ok(state) => state,
        Err(_) => panic!("the fixture just built it, so this is the only handle"),
    };
    state.audit_stream = Some(stream);
    Arc::new(state)
}

/// The same state, with action plans kept in `store` instead of a per-process
/// map. The routes' answers are that store's answers, so this is what a suite
/// supplies to judge them.
pub fn with_action_plan_store(
    store: cog_gateway::action_plan::ActionPlanStore,
) -> Arc<GatewayState> {
    let mut state = match Arc::try_unwrap(stateless()) {
        Ok(state) => state,
        Err(_) => panic!("the fixture just built it, so this is the only handle"),
    };
    state.action_plan_store = store;
    Arc::new(state)
}

fn build(
    datasets: Option<Arc<dyn cog_storage::DatasetStore>>,
    message_backend: Option<Arc<dyn cog_core::MessageBackend>>,
    agent_registry: Option<Arc<dyn cog_core::AgentRegistry>>,
    agent_messages: Option<Arc<dyn cog_storage::AgentMessageStore>>,
    eval_service: Option<Arc<dyn cog_core::EvalService>>,
    data_dir: String,
) -> Arc<GatewayState> {
    let jwt_manager: Arc<dyn cog_core::AuthProvider> =
        Arc::new(JwtManager::new(JwtConfig::default()));
    let raw_logger: Arc<dyn cog_core::RawLogger> = Arc::new(cog_storage::MemoryRawLogger::new());
    let orchestrator = orchestrator::control("test-workspace");

    Arc::new(GatewayState {
        llm_call_events: None,
        data_dir,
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
        agent_registry,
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
        eval_service,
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
        message_backend,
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
        agent_messages,
        datasets,
    })
}

/// A token this router's own signer accepts, so a request reaches routing
/// instead of stopping at the layer that answers every anonymous one.
///
/// The name is the caller's so a failing test says which suite minted the token
/// it used; nothing reads it.
pub async fn admin_bearer(state: &Arc<GatewayState>, username: &str) -> String {
    admin_bearer_scoped_to(state, username, &[]).await
}

/// A token that names the workspaces its caller belongs to.
///
/// An empty list is not "no workspaces"—it is the platform operator, who is not
/// scoped to a tenant at all and sees every one. Suites that judge what a tenant
/// can see need the other shape: the same admin, scoped to named workspaces.
pub async fn admin_bearer_scoped_to(
    state: &Arc<GatewayState>,
    username: &str,
    workspaces: &[&str],
) -> String {
    bearer_for(state, username, workspaces, UserType::Admin).await
}

/// A token for a signed-in person who is not an administrator.
///
/// The platform's owner and its members both land here: whoever runs the
/// instance and whoever was invited into it can look at the workbench and talk
/// to the agents in it, but neither can register, kill or restart one. A suite
/// that judges what a person (rather than an operator) may do mints this.
pub async fn member_bearer(state: &Arc<GatewayState>, username: &str) -> String {
    bearer_for(state, username, &[], UserType::Standard).await
}

/// A token for a visitor: signed in, and below every route that acts on the
/// platform.
pub async fn visitor_bearer(state: &Arc<GatewayState>, username: &str) -> String {
    bearer_for(state, username, &[], UserType::Guest).await
}

async fn bearer_for(
    state: &Arc<GatewayState>,
    username: &str,
    workspaces: &[&str],
    user_type: UserType,
) -> String {
    let user = User {
        id: uuid::Uuid::new_v4(),
        phone: None,
        email: None,
        username: username.into(),
        display_name: None,
        avatar_url: None,
        status: UserStatus::Active,
        user_type,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };
    state
        .jwt_manager
        .generate_token(
            &user,
            workspaces.iter().map(|w| w.to_string()).collect(),
            vec![],
        )
        .await
        .expect("the state's signer issues a token")
        .access_token
}
