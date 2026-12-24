//! principle: feedback_a_merge_keyed_by_rule_name_collapses_instances_the_store_kept
//! principle: feedback_a_snapshot_of_an_edge_may_not_shadow_a_refreshed_condition_row
use axum::{
    extract::{MatchedPath, Path, Query, Request, State, WebSocketUpgrade},
    http::{header, Method, StatusCode},
    middleware::{from_fn, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use base64::Engine as _;
use cog_core::contract::observability::METRICS_PATH;
use cog_core::TraceContext;

use crate::error::ApiError;
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use tokio::sync::broadcast;
use tower_http::catch_panic::CatchPanicLayer;
use tower_http::compression::CompressionLayer;
use tower_http::cors::CorsLayer;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::trace::TraceLayer;

pub mod a2a;
pub mod action_plan;
pub mod actor_labels;
pub mod agents;
pub mod alert_store;
pub mod approval_gate;
pub mod audit;
pub mod auth;
pub mod backend_health;
pub mod backup_admin;
pub mod buildgate;
pub mod capabilities;
pub mod chat;
pub mod chat_models;
pub mod chat_stream;
pub mod cluster;
pub mod collaboration;
pub mod commands;
pub mod contribution_admin;
pub mod dashboard;
pub mod datasets;
pub mod document_egress;
pub mod error;
pub mod eval_case_exec;
pub mod eval_datasets;
pub mod eval_reports;
pub mod event_facts;
pub mod evolution;
pub mod executor;
pub mod files;
pub mod git_identity;
pub mod git_mirror;
pub mod git_routing;
pub mod github_app;
pub mod governance;
pub mod grafana_export;
pub mod heartbeat_history;
pub mod hook_forwarder;
pub mod hooks;
pub mod ide;
pub mod intent;
pub mod keys_api;
pub mod knowledge;
pub mod llm_admin;
pub mod mcp_calls;
pub mod memory;
pub mod notifications;
pub mod observability;
pub mod observable;
pub mod output;
pub mod output_reading;
pub mod pace_reservations;
pub mod plugin;
pub mod plugin_calls;
pub mod pricing;
pub mod pricing_watch;
pub mod process_reports;
pub mod processes;
pub mod progress;
pub mod project_audit;
pub mod project_control;
pub mod project_rate_limit;
pub mod projects;
pub mod prometheus_render;
pub mod promotion_gate;
pub mod raw_logs;
pub mod readings;
pub mod resource_frames;
pub mod scm;
pub mod search_admin;
pub mod search_fallback;
pub mod secret_layout;
pub mod secret_write;
pub mod security_gateway;
pub mod sessions;
pub mod source_line;
pub mod spend_reading;
pub mod state;
pub mod state_builder;
pub mod supervisor_control;
pub mod supervisor_status;
pub mod takeover;
pub mod task_budget_admin;
pub mod task_ledger;
pub mod tasks;
pub mod taste;
#[cfg(test)]
pub mod test_metrics;
pub mod trace_fanout;
pub mod upstream_pool;
pub mod usage_landing;
pub mod usages_endpoint;
pub mod venues;
pub mod websocket;
pub mod websocket_protocol;
pub mod wiki;
pub mod window_pace;
pub mod workbench;
pub mod workspaces;

pub use approval_gate::{
    AgentAction, ApprovalRequest, ApprovalRule, ApprovalStatus, HumanApprovalGate,
};
pub use state::{AuthState, HttpState, InfraState, OpsState, RuntimeState};

/// Shared slot for the LLM client used by the WebSocket chat handler.
pub type SharedLlmClient = Arc<std::sync::RwLock<Option<Arc<dyn cog_core::LlmClient>>>>;
/// The chat transcript, when this deployment has a database behind it.
///
/// `None` is a deployment without that database, and it is not a second store:
/// the turn still answers, and nothing is written down. What it must never be is
/// a process-local map standing in for the table -- that is the shape this type
/// replaced, where a restart quietly took every conversation with it while the
/// schema still said the history was kept.
pub type ChatTurnHandle = Option<Arc<dyn cog_core::ChatTurnStore>>;

/// Where a command sent to an agent, and the answer it got, are written down.
///
/// `None` is a deployment without that database: the send still goes through,
/// and nothing is written down. The transcript exists so a person can read the
/// conversation again after the response has scrolled away; a process-local map
/// in its place would answer that question right up until the next restart and
/// then answer it wrongly.
pub type AgentMessageHandle = Option<Arc<dyn cog_core::AgentMessageStore>>;

/// Consumer names for [`cog_core::metric_names::EVENT_BUS_LAGGED_TOTAL`].
///
/// Each is the loop or task that subscribes to a broadcast channel and can fall
/// behind it. The string is the label value a reader filters by, so it names the
/// consumer as a person would look it up, not the channel it reads.
pub(crate) const LAG_CONSUMER_COLLABORATION_LISTENER: &str = "collaboration_listener";
pub(crate) const LAG_CONSUMER_EVOLUTION_STREAM: &str = "evolution_stream";
pub(crate) const LAG_CONSUMER_SUPERVISOR_EVENT_CACHE: &str = "supervisor_event_cache";
pub(crate) const LAG_CONSUMER_HOOK_FORWARDER: &str = "hook_forwarder";

/// Record that a broadcast subscriber fell behind and lost `skipped` events.
///
/// `RecvError::Lagged(n)` already hands the count over; the only reason it went
/// unread was that nobody carried it to a store, so this is the one line that
/// does. A missing backend is not an error (embedded runs have none) and a write
/// failure is a `warn!`, never a panic: the events are already lost and failing
/// the consumer over the bookkeeping would trade one loss for a larger one.
pub(crate) async fn record_consumer_lag(
    metrics: &Option<Arc<dyn cog_core::MetricsBackend>>,
    consumer: &str,
    skipped: u64,
) {
    let Some(backend) = metrics.as_ref() else {
        return;
    };
    let mut labels = std::collections::HashMap::new();
    labels.insert(crate::LABEL_CONSUMER.to_string(), consumer.to_string());
    if let Err(e) = backend
        .record_counter(
            cog_core::metric_names::EVENT_BUS_LAGGED_TOTAL,
            skipped as f64,
            labels,
        )
        .await
    {
        tracing::warn!(error = %e, consumer, "could not record the events this consumer missed");
    }
}

/// Record that a broadcast subscriber took `taken` events off its channel.
///
/// The positive side of the counter [`record_consumer_lag`] writes: a consumer
/// that is gone stops incrementing this one, which is the only way a reader can
/// tell it from one that is keeping up, since not falling behind and not waking
/// both leave the lag counter flat. The same `consumer` label value as the lag,
/// so the two are read as a pair.
///
/// It is called per event rather than per pass, so it is only wired where the
/// channel carries tasks or decisions. A channel carrying heartbeats or hook
/// events would pay a store round trip for every one of them, which is a reading
/// that slows down the loop it measures.
pub(crate) async fn record_consumer_consumed(
    metrics: &Option<Arc<dyn cog_core::MetricsBackend>>,
    consumer: &str,
    taken: u64,
) {
    let Some(backend) = metrics.as_ref() else {
        return;
    };
    let mut labels = std::collections::HashMap::new();
    labels.insert(crate::LABEL_CONSUMER.to_string(), consumer.to_string());
    if let Err(e) = backend
        .record_counter(
            cog_core::metric_names::EVENT_BUS_CONSUMED_TOTAL,
            taken as f64,
            labels,
        )
        .await
    {
        tracing::warn!(error = %e, consumer, "could not record the events this consumer took");
    }
}

/// Gateway 应用状态，包含所有服务组件。
pub struct GatewayState {
    pub config: std::sync::RwLock<cog_core::GatewayConfig>,
    /// Base data directory for file-backed operations (datasets, reports, checkpoints).
    pub data_dir: String,
    /// Hot-path timeouts stored as atomics to avoid RwLock on every request.
    pub request_timeout_secs: std::sync::atomic::AtomicU64,
    pub event_tx: broadcast::Sender<cog_core::AgentEvent>,
    pub task_event_tx: broadcast::Sender<cog_core::TaskEvent>,
    pub jwt_manager: Arc<dyn cog_core::AuthProvider>,
    /// 单用户每日额度，只被 `/api/v1/quota*` 读，不再由任何中间件扣减。
    ///
    /// 管理面曾经挂过一层按请求体长度估 token 的配额中间件，扣的是这个额度：
    /// 那条路径上的请求一个模型 token 都不花，估出来的数与平台替这个用户真正
    /// 花掉的钱无关，而扣到 0 之后连「读自己还剩多少」都会被 429。真正的花销
    /// 账在网关的 LLM 台账里（`gateway_llm_usage`），按用户摊到这一层需要
    /// 「任务 → 属主」的归属，那是另一件事。所以在归属落地之前，管理面上没有
    /// 配额执法——把这一层再挂回任何一个路由组之前，先想清楚它扣的是什么。
    pub quota_manager: Arc<dyn cog_core::QuotaManager>,
    /// 5-level quota hierarchy (user → workspace → team → org → global). When
    /// `None`, the gateway falls back to the legacy single-level
    /// [`cog_core::QuotaManager`] surface only.
    pub hierarchy_manager: Option<Arc<dyn cog_core::HierarchyManager>>,
    pub raw_logger: Arc<dyn cog_core::RawLogger>,
    pub memory_backend: Option<Arc<dyn cog_core::MemoryBackend>>,
    pub memory_ingestor: Option<Arc<dyn cog_core::MemoryIngestor>>,
    /// 判完写回的入口。与 `memory_ingestor` 是两条路：那条把原文交给抽取器，
    /// 这条接受调用方已经判好的条目、只补机械部分（id、来源、嵌入）。
    /// 缺了它时那条路由显式报「未接」，而不是收下一次写不进去的判断。
    pub memory_entry_writer: Option<Arc<dyn cog_core::MemoryEntryWriter>>,
    pub metrics_backend: Option<Arc<dyn cog_core::MetricsBackend>>,
    pub metrics_exporter: Option<Arc<dyn cog_core::MetricsExporter>>,
    pub search_backend: Option<Arc<dyn cog_core::SearchBackend>>,
    pub raw_log_index_store: Option<Arc<dyn cog_core::RawLogIndexStore>>,
    pub orchestrator: Arc<dyn cog_core::OrchestratorControl>,
    pub task_executors: Arc<dyn cog_core::TaskExecutor>,
    pub agent_registry: Option<Arc<dyn cog_core::AgentRegistry>>,
    pub observability_gateway: Option<Arc<dyn cog_core::ObservabilityGateway>>,
    pub hook_archive: Option<Arc<dyn cog_core::HookArchive>>,
    pub hook_engine: Option<Arc<dyn cog_core::HookEngine>>,
    pub connection_manager: Option<Arc<websocket_protocol::ConnectionManager>>,
    pub wiki_adapter: Option<Arc<dyn cog_core::WikiBackend>>,
    /// Read face for design-document reference status (verified/stale/unprojected/
    /// conflict), published by the storage plugin. Task doors and task cards use
    /// it instead of treating a non-empty reference list as verified.
    pub design_doc_status:
        Option<Arc<dyn cog_core::contract::event_doc_sync::DesignDocStatusReader>>,
    /// Production document-sync coordinator: projects the private repository
    /// into the wiki and accepts controlled wiki writebacks.
    pub doc_sync_service: Option<Arc<dyn cog_core::contract::event_doc_sync::DocSyncService>>,
    /// Turns a source posted into the wiki into a page an employee wrote.
    /// `None` when no distiller was published; a document posted then is still
    /// stored, it just does not get a page that says what it is about.
    pub wiki_distiller: Option<Arc<dyn cog_core::WikiDistiller>>,
    /// The assembled knowledge layer (memory + wiki, hybrid retrieval and
    /// reranking included), published by the wiki plugin. Separate from
    /// [`Self::memory_backend`] and [`Self::wiki_adapter`] beside it: those are
    /// the individual stores, which answer with what one store holds, while
    /// this one is the composition a retrieval actually consults. `None` when
    /// the layer was not published, which is what the search route reports
    /// instead of answering with an empty result.
    pub knowledge_backend: Option<Arc<dyn cog_core::KnowledgeBackend>>,
    pub user_store: Option<Arc<dyn cog_core::UserStore>>,
    /// Platform identity store (GitHub/Gitee account ↔ local user linkage).
    /// Present whenever the PG user store is wired.
    pub platform_identities: Option<Arc<dyn cog_core::PlatformIdentityStore>>,
    /// Contribution channel owner control (policy gate + staged backlog),
    /// published by the platform integration plugin. `None` when the
    /// integration is absent — admin policy/pending/flush routes degrade to
    /// explicit errors.
    pub contribution_control: Option<Arc<dyn cog_core::ContributionControl>>,
    pub login_rate_limiter: Option<Arc<auth::LoginRateLimiter>>,
    pub session_manager: Option<Arc<dyn cog_core::SessionManager>>,
    /// In-memory store for [`cog_core::ActionPlan`] resources exposed via the
    /// `/api/v1/action-plan` REST endpoints. Per-process; replace with a
    /// Redis-backed implementation when persistence across restarts is needed.
    pub action_plan_store: action_plan::ActionPlanStore,
    pub collaboration_graph: Option<Arc<collaboration::CollaborationGraph>>,
    pub supervisor: Option<Arc<dyn cog_core::Supervisor>>,
    /// Cache of the supervisor's event channel — the last scale-out
    /// recommendation and the last tick's cycle — filled by a drain task
    /// started when this state is assembled. Kept beside [`Self::supervisor`]
    /// because the supervisor's contract exposes no accessor for either fact:
    /// the event channel it already broadcasts is their only source.
    pub supervisor_event_cache: Arc<supervisor_control::SupervisorEventCache>,
    pub alert_store: Option<Arc<dyn cog_core::AlertStore>>,
    /// Durable alert state machine (firing/resolved rows in PostgreSQL),
    /// published by the observability plugin when a database is configured.
    /// The in-memory [`cog_core::AlertStore`] beside it holds only the
    /// supervisor's process-local health events, so reading one of the two
    /// reports a different alert set than the other.
    pub active_alert_source: Option<Arc<dyn cog_core::ActiveAlertSource>>,
    pub backend_health_probe: Option<Arc<backend_health::BackendHealthProbe>>,
    pub snapshot_store: Option<Arc<dyn cog_core::CheckpointStore>>,
    pub heartbeat_history: Option<Arc<dyn cog_core::HeartbeatRegistry>>,
    pub trace_store: Option<Arc<dyn cog_core::TraceStore>>,
    pub replay_engine: Option<Arc<dyn cog_core::ReplayEngine>>,
    /// Sandbox backend for WASM execution.
    pub sandbox_backend: Option<Arc<dyn cog_core::SandboxBackend>>,
    /// Plugin registry for third-party plugin discovery / loading.
    pub plugin_registry: Option<Arc<dyn cog_core::PluginRegistry>>,
    /// Guardrail — automated safety layer (content filter + prompt injection + PII + tool guard).
    pub guardrail: Option<Arc<dyn cog_core::Guardrail>>,
    /// Eval service — self-test suite execution for bootstrap validation and evolution verification.
    pub eval_service: Option<Arc<dyn cog_core::EvalService>>,
    /// Evolution admin service — manual control over the self-evolution pipeline.
    pub evolution_admin: Option<Arc<dyn cog_core::EvolutionAdmin>>,
    /// 变更行状态广播（接管台 SSE `/api/v1/evolution/stream` 订阅源）。
    pub evolution_stream:
        Option<Arc<tokio::sync::broadcast::Sender<cog_core::EvolutionChangeInfo>>>,
    /// 不可篡改审计流（审计 3.5/3.6）：配额执法等安全事件写入哈希链。
    pub audit_stream: Option<Arc<dyn cog_core::AuditStream>>,
    /// 外部提交的价值判定（taste）落地处。缺席时接收端点显式报错，而不是
    /// 收下提交再丢掉——提交就是证据，收下一个没落盘的提交等于伪造它。
    pub taste_intent_sink: Option<Arc<dyn cog_core::TasteIntentSink>>,
    /// 令牌花费的读出面：按 actor×上游×协议从 durable rollup 汇总，由
    /// observability 插件发布。**读的是折叠过的窗口不是逐笔账本**——同一个
    /// 问题（"昨天这些令牌花哪了"）会被反复问，不能让每次读都扫一遍只增不减的
    /// 明细表。缺席时读路由显式报「未配置」，而不是回一笔空账。
    pub llm_usage_reader: Option<Arc<dyn cog_core::LlmUsageReader>>,
    /// 逐笔 token 账（`gateway_llm_usage`）的读口，给需要**按任务**取花销的读面用。
    ///
    /// 与上面那个 `llm_usage_reader` 不是一回事：那个读折叠过的窗口，按
    /// actor×上游×协议汇总，答不了「这条任务花了多少」。挣值问的正是后者。
    /// 缺席时读面显式报「量不了」，不把缺账读成零花销。借的是库里已有的池，
    /// 不为这一次读新开一套连接。
    pub llm_usage: Option<Arc<dyn cog_core::LlmUsageLedger>>,
    /// 调用事实的写入口（`cogneva_event` 的 `llm_call`）。与账本并存：账本是投影，
    /// 事件是正本；读切换之前两条都写。
    pub llm_call_events: Option<Arc<dyn cog_core::EventStore>>,
    /// Observables — 各业务 crate 暴露的系统级指标（D5/D8/D9）。
    pub observables: Vec<Arc<dyn cog_core::Observable>>,
    /// 抓取维度集合的可选收窄项；空 = 不收窄，采每个 observable 自己声明的有界维度。
    pub metrics_dimensions: Vec<String>,
    /// MCP client — discover and call external MCP tools.
    pub mcp_client: Option<Arc<dyn cog_core::McpClient>>,
    /// MCP 这一层的调用计数。与 `mcp_client` 同生共死：没有客户端时不装计数器，
    /// 能力格那一栏就答 `null`（没有计数器），而不是 `0`（量过、没人用）。
    /// 口径是进程内、累计——与内建注册表的 `calls()` 同一条。
    pub mcp_call_counts: Option<Arc<crate::mcp_calls::McpCallCounts>>,
    /// 插件这一层的调用计数。与 `plugin_registry` 一起装配；口径与 MCP 和
    /// 内建注册表相同：进程内、累计、按工具名。缺它时能力行仍答 `null`。
    pub plugin_call_counts: Option<Arc<crate::plugin_calls::PluginCallCounts>>,
    /// Object storage backend for file uploads/downloads.
    pub object_backend: Option<Arc<dyn cog_core::ObjectBackend>>,
    /// Notification store (per-process in-memory by default; replace with persistent store when needed).
    pub notification_store: Option<Arc<dyn cog_core::NotificationStore>>,
    /// Notification dispatcher — pushes to WebSocket + optional webhook after persistence.
    pub notification_dispatcher: Option<Arc<dyn cog_core::NotificationDispatcher>>,
    /// Broadcast sender cloned into every WebSocket handler so that notifications
    /// can be delivered to connected clients.
    pub notification_tx: broadcast::Sender<cog_core::Notification>,
    /// In-memory workspace store (per-process; replace with persistent store when needed).
    /// Faces and their readings, read through the task graph. `None` when no
    /// shared database is published: the governance routes answer with a
    /// failure rather than an empty roster, because an empty roster is a claim
    /// that there are no faces.
    pub governance_store: Option<Arc<dyn cog_core::GovernanceStore>>,
    /// 原则台账：语料有多少条、各自被判成什么、哪几条真的拦下过东西。
    /// 与面名册同样按请求现读；`None` 时那条路由报「没有台账」而不是回一份
    /// 全零的账——全零会被读成「一条原则都没有」。
    pub principle_ledger: Option<Arc<dyn cog_core::PrincipleLedgerStore>>,
    /// 签名钥匙的读写面：页面上的签发/轮换/吊销走它。
    pub security_keys: Option<Arc<dyn cog_core::SecurityKeys>>,
    /// The change account: what the corpus asks for, what the tree has been
    /// measured to hold, and how much intake is still waiting to be folded in.
    /// Read per request, like the face roster; `None` makes the route report
    /// that there is no account rather than answer an empty one, because an
    /// empty answer is the claim that nothing is owed.
    pub change_ledger: Option<Arc<dyn cog_core::ChangeLedgerStore>>,
    /// 意图进门那一条事件的写者。对话收尾用它把这一轮落成一条意图行；缺席时写意图
    /// 的那一步显式报「没有收件台」，不把「没地方交」读成「没有意图」。
    pub intent_events: Option<Arc<dyn cog_core::EventStore>>,
    /// 员工编制与离场两条事实的写者。雇佣与离场 handler 各写一条；名册是这两条
    /// 事实的投影。缺席时那一步只记日志、不写事件——「没有落点」与「没发生」因此
    /// 在日志里分得开。
    pub employee_events: Option<Arc<dyn cog_core::EventStore>>,
    /// 消息事实的写者：投递成功之后写一条 `message_sent`。缺席时只少这一条账。
    pub message_events: Option<Arc<dyn cog_core::EventStore>>,
    /// The shared key-value face this deployment's processes publish to.
    ///
    /// The gateway that holds the upstream credentials writes the LLM pool's
    /// snapshot here under a TTL; this process only reads it. `None` means
    /// there is no shared face to read, which the pool reading reports as
    /// unknown rather than as a healthy pool.
    pub key_value: Option<Arc<dyn cog_core::KeyValueStore>>,
    pub workspace_store:
        Option<Arc<std::sync::RwLock<std::collections::HashMap<String, workspaces::Workspace>>>>,
    /// External skill registry (Markdown-based skills).
    pub external_skill_registry: Option<Arc<dyn cog_core::ExternalSkillRegistry>>,
    /// The tools compiled into this process, published by `cog-agent`.
    ///
    /// Held so the capability inventory can name them. `None` is a deployment
    /// whose agent plugin did not run in this process — the inventory reports
    /// that layer as unwired rather than as "this build has no tools", because
    /// the two call for different work.
    pub tool_registry: Option<Arc<dyn cog_core::ToolRegistry>>,
    /// The role table: which roles are allowed to call which tools
    /// (`SkillConfig::tools`), published by the skill plugin.
    ///
    /// Held so the capability inventory can answer "who may order this
    /// action" from the same rows the runtime narrows a run against. The
    /// roster cannot answer it: it names people and their roles, never action
    /// names, and every digital employee carries the same capability set
    /// anyway. `None` is a deployment without the shared skill registry — the
    /// column then says the table could not be read, which is not the same
    /// reading as "no role may call it".
    pub skill_registry: Option<Arc<tokio::sync::RwLock<cog_core::SkillRegistry>>>,
    /// Global agent pool for production multi-agent parallelism.
    pub agent_pool: Option<Arc<dyn cog_core::AgentManager>>,
    /// The queue the agent inboxes live on, held only so an agent this process
    /// does not own can still be addressed.
    ///
    /// [`Self::agent_pool`] can only answer for the agents in *this* process,
    /// and every deployment spawns pool workers under the same names, so a
    /// message addressed to a name the local pool does not hold is either an
    /// agent in another pod or no one at all. The registry tells which (it is
    /// keyed by the same name and kept alive by the agent's own heartbeat), and
    /// this backend is what turns that answer into a delivery: the inbox stream
    /// is shared, so the process that does own the agent is the one that reads
    /// it. Separate from [`Self::event_publisher`] on purpose -- that one is
    /// the semantic event face, this one is the per-agent command queue.
    pub message_backend: Option<Arc<dyn cog_core::MessageBackend>>,
    /// Semantic event publisher — Gateway consumes this instead of the raw
    /// `MessageBackend` so that it does not depend on transport-level details.
    /// Backed by `cog-stream::MqEventPublisher` when MQ is configured.
    pub event_publisher: Option<Arc<dyn cog_core::EventPublisher>>,
    /// Media backend (LiveKit) for WebRTC rooms and recording.
    pub media_backend: Option<Arc<dyn cog_core::MediaBackend>>,
    /// WebSocket client for outbound connections (A2A, external services).
    pub websocket_client: Option<Arc<dyn cog_core::WebSocketClient>>,
    /// LLM client backing the WebSocket `chat_message` handler. Injected
    /// after all plugins start (the llm plugin is not ordered before
    /// gateway); `None` until then — chat requests get an explicit error
    /// reply instead of being dropped silently.
    pub llm_client: SharedLlmClient,
    /// Per-session chat history for the WebSocket chat handler
    /// (session_id → messages, oldest first, capped).
    pub chat_turns: ChatTurnHandle,
    /// The system's own agent loop, handed a conversation turn.
    ///
    /// The gateway does not run that loop: reading the ledger, dispatching work
    /// and watching it happen are the capabilities of the one loop the platform
    /// runs, and a second implementation of it beside this file would answer
    /// the same questions with calls no guardrail sees and tokens no census
    /// counts. The assembly layer implements [`chat::ConversationTurn`] over
    /// the agent kernel and fills this handle after its plugins are up — the
    /// orchestrator it needs is published by one of them, so the handle is
    /// empty at construction and the chat says the wiring is missing rather
    /// than quietly answering with half the capability.
    pub conversation: chat::ConversationHandle,
    /// 每一段对话的实时流与正在跑的轮（见 [`chat_stream::ChatStream`]）。
    ///
    /// 不在连接上：断线之后那一轮还在说，重连的是一条新连接，它要接得上；停止
    /// 也按会话寻址，名册跟着对话走，不跟着某一条 socket 走。
    pub chat_stream: chat_stream::ChatStream,
    /// Every command sent to an agent, with what came back. Written by the
    /// send route, read by the conversation view.
    pub agent_messages: AgentMessageHandle,
    /// Dataset catalog plus the object store it describes. Absent when either
    /// half is: a catalog with no store could promise bytes it cannot deliver,
    /// and a store with no catalog holds bytes nothing can name.
    pub datasets: Option<Arc<dyn cog_core::DatasetStore>>,
}

impl GatewayState {
    /// Subscribe to task lifecycle events from the orchestrator.
    pub fn subscribe_task_events(&self) -> broadcast::Receiver<cog_core::TaskEvent> {
        self.task_event_tx.subscribe()
    }

    /// 按职责拆分后的 HTTP 状态访问器
    pub fn http_state(&self) -> state::HttpState {
        state::HttpState {
            config: self
                .config
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            event_tx: self.event_tx.clone(),
            task_event_tx: self.task_event_tx.clone(),
        }
    }

    /// 按职责拆分后的认证状态访问器
    pub fn auth_state(&self) -> state::AuthState {
        state::AuthState {
            jwt_manager: self.jwt_manager.clone(),
            user_store: self.user_store.clone(),
            platform_identities: self.platform_identities.clone(),
            login_rate_limiter: self.login_rate_limiter.clone(),
            session_manager: self.session_manager.clone(),
        }
    }

    /// 按职责拆分后的运行时状态访问器
    pub fn runtime_state(&self) -> state::RuntimeState {
        state::RuntimeState {
            orchestrator: self.orchestrator.clone(),
            task_executors: self.task_executors.clone(),
            agent_registry: self.agent_registry.clone(),
            hook_engine: self.hook_engine.clone(),
            action_plan_store: self.action_plan_store.clone(),
            collaboration_graph: self.collaboration_graph.clone(),
            wiki_adapter: self.wiki_adapter.clone(),
            wiki_distiller: self.wiki_distiller.clone(),
            connection_manager: self.connection_manager.clone(),
        }
    }

    /// 按职责拆分后的基础设施状态访问器
    pub fn infra_state(&self) -> state::InfraState {
        state::InfraState {
            raw_logger: self.raw_logger.clone(),
            memory_backend: self.memory_backend.clone(),
            metrics_backend: self.metrics_backend.clone(),
            metrics_exporter: self.metrics_exporter.clone(),
            search_backend: self.search_backend.clone(),
            raw_log_index_store: self.raw_log_index_store.clone(),
            hook_archive: self.hook_archive.clone(),
            observability_gateway: self.observability_gateway.clone(),
        }
    }

    /// 按职责拆分后的运维状态访问器
    pub fn ops_state(&self) -> state::OpsState {
        state::OpsState {
            quota_manager: self.quota_manager.clone(),
            llm_usage: self.llm_usage.clone(),
            llm_call_events: self.llm_call_events.clone(),
            hierarchy_manager: self.hierarchy_manager.clone(),
            supervisor: self.supervisor.clone(),
            agent_registry: self.agent_registry.clone(),
            alert_store: self.alert_store.clone(),
            backend_health_probe: self.backend_health_probe.clone(),
            heartbeat_history: self.heartbeat_history.clone(),
            snapshot_store: self.snapshot_store.clone(),
            guardrail: self.guardrail.clone(),
            eval_service: self.eval_service.clone(),
        }
    }

    /// Persist a notification and then dispatch it to all configured push channels.
    pub async fn create_notification(
        &self,
        notification: cog_core::Notification,
    ) -> cog_core::SFResult<()> {
        cog_core::persist_then_dispatch(
            self.notification_store.as_ref(),
            self.notification_dispatcher.as_ref(),
            notification,
        )
        .await
    }
}

/// 工具输出归档的写入面（`POST /api/v1/memory/ingest`）。
///
/// 单独成函数是因为这条路径挂在**两个** router 上：主 API（组内按 Admin 判）与
/// 零凭证的集群内面（按网络判）。两处共用一份定义，路径与处理函数只有一处；
/// 各写一遍的话，改了一边、另一边照旧"看起来在跑"。
fn memory_ingest_routes() -> Router<Arc<GatewayState>> {
    Router::new().route(cog_core::MEMORY_INGEST_PATH, post(memory::ingest_handler))
}

/// 已判好条目的写回面（`POST /api/v1/memory/entries`）。
///
/// 与上面那条同样挂在两个 router 上：它必须能被集群内零凭证的智能体调到，
/// 否则「任何员工都能写记忆」就只是一句设计。
fn memory_judged_routes() -> Router<Arc<GatewayState>> {
    Router::new().route("/api/v1/memory/entries", post(memory::judged_write_handler))
}

/// 项目面的读端点，单独成组是为了挂限速。
///
/// 这一组每次请求都要把可见的任务图整体读进来再折一遍，成本随任务数线性上涨，
/// 而它们的调用方是一个会自动刷新的页面。写端点不在这组里：写有它自己的准入
/// （范围校验、列上限、状态机），多一道按分钟的读速率拦在那里只会误伤。
///
/// 限速层挂在这一组自己的 `Router` 上，位置在认证层的里面——只有认证先跑完，
/// 计数才知道该记在谁头上。
fn project_read_routes() -> Router<Arc<GatewayState>> {
    Router::new()
        .route("/api/v1/projects", get(projects::list_projects_handler))
        .route(
            "/api/v1/projects/{id}/board",
            get(projects::project_board_handler),
        )
        .route(
            "/api/v1/projects/{id}/gantt",
            get(projects::project_gantt_handler),
        )
        // 范围树。与列表分开：列表答「有哪些项目」，这一条答「这个项目里谁挂在
        // 谁下面」——两者的形状不同，塞进一个响应里会让不想要树的人也得付树的
        // 代价。
        .route(
            "/api/v1/projects/{id}/wbs",
            get(projects::project_wbs_handler),
        )
        // 挣值：计划价值、挣值、实际成本三个量每次现算，不落表也不缓存成列。
        // 一旦缓存，读的人就分不出这个数是此刻算的还是上一拍留下的。
        .route(
            "/api/v1/projects/{id}/evm",
            get(projects::project_evm_handler),
        )
        // 导出：四个读面各一份 CSV，列与页面同源。挂在这一组里，因为它读的
        // 是同一份图，也一样贵。
        .route(
            "/api/v1/projects/{id}/export.csv",
            get(projects::export_csv_handler),
        )
        // 改动时间线：这一面唯一一条「把写到的东西读回来」的路。写审计而没人
        // 读，与没写审计在效果上一样——都是「改过但查不到」。
        .route(
            "/api/v1/projects/{id}/audit",
            get(projects::project_audit_handler),
        )
        .layer(from_fn(project_rate_limit::guard))
}

/// Raw 的读取面（list / 元数据 / 内容 / 直链），同样挂在两个 router 上（主 API 组内按 Operator 判）。
///
/// 元数据、内容、直链分成三条而不是一条：一条回了字节的路由没法让调用方"先看大小再决定
/// 拉不拉"，因为等它看到长度时字节已经在路上了。分开之后，预算这根轴才有落脚点。
fn memory_raw_routes() -> Router<Arc<GatewayState>> {
    Router::new()
        .route(cog_core::MEMORY_RAW_PATH, get(memory::list_raw_handler))
        .route(cog_core::MEMORY_RAW_ITEM_PATH, get(memory::get_raw_handler))
        .route(
            cog_core::MEMORY_RAW_CONTENT_PATH,
            get(memory::get_raw_content_handler),
        )
        .route(
            cog_core::MEMORY_RAW_URL_PATH,
            get(memory::get_raw_url_handler),
        )
}

/// 零凭证的集群内面：只挂 Pod 侧要走的 memory 路由，不挂认证/会话/配额。
///
/// 换一层判据是这条面存在的全部理由。主 API 上这几条按角色判，而跑 squad 的 Pod
/// 零凭证（红线），按角色判它永远进不来；把同一组路径匿名挂在主 API 那个端口上，
/// 又与运营 API 挤成一面，没法只给它们挂网络策略。单开一个端口之后，判据落成
/// "谁能连这个端口"这条网络事实，与沙盒执行器 9090 面、审计 LLM 通道同一先例。
/// 命名空间不由调用方指定：无 claims 时处理函数回落到默认命名空间。
///
/// 不挂 CORS / 安全响应头 / 压缩：这条面只对集群内的程序开放，没有浏览器来读它，
/// 响应体直接进 agent 的 HTTP 客户端。
/// 请求体上限：默认取 10 MiB。
///
/// 记忆写入与原始流上传是这里唯一的批量入口，两条路由面（对外与集群内）共用
/// 这一个数——各写一份时，改一处就有一个面静默地留着旧上限。这是这段代码自己
/// 选的界，不是量出来的容量。
// cap: fixed — 选出来的一道界，不是量出来的容量
// keep: 删掉后请求体无界，一次请求把网关内存吃穿；由「选出来的一道界」兜住
const MAX_REQUEST_BODY_BYTES: usize = 10 * 1024 * 1024;

pub fn create_internal_router(state: Arc<GatewayState>) -> Router {
    memory_ingest_routes()
        .merge(memory_judged_routes())
        .merge(memory_raw_routes())
        // 容器的进程自报：容器把自己那一份 `/proc` 推上来，进程表就成了事件流
        // 里的一帧。挂在零凭证面上而不是登录后面，是因为跑在集群里的业务 Pod
        // 本身就零凭证（红线）——要让它们带上平台令牌才能报，等于为一个只读
        // 展示面给每个容器发一个身份。这条面的边界由网络策略给：只有本命名
        // 空间的工作负载连得进来；进来的字节按条数与名字长度收口。
        .route(
            "/api/v1/cluster/process-report",
            post(process_reports::process_report_handler),
        )
        // 提交口：把一条指令变成任务行走的正是运营面上那个处理函数，一个字都没
        // 改——同一套归属校验（face_id 与 unit_id 必须与面主一致）、同一条拒收
        // 凭据形状输入的规定、同一份配额评估，最后同样经 `submit_goal_auto` 分解
        // 注入。挂在这里而不是另写一条写入路径，是因为宿主上的会话与集群内业务
        // Pod 都零凭证（红线），而它们是这个平台的合法参与者：给它们单开一条自己
        // 拼行的路，就等于让归属与配额只在其中一扇门后面成立。
        //
        // 边界仍是网络事实：这条端口只接受本命名空间里跑本平台镜像的工作负载与
        // 进化组件（见 ingress 策略），浏览器到不了。要提交的东西本该被拒绝时，
        // 拒绝它的仍是处理函数自己那几条判据，不是"谁能连上"。
        .route("/api/v1/tasks", post(tasks::create_task_handler))
        .route("/api/v1/intents", post(intent::submit_intent_handler))
        // 读口：提交口把活放进去，这一条把账读出来。同一面、同一个理由——能派活
        // 却看不见账的智能体，规划只能靠猜；而运营面上那条 `/api/v1/tasks/list`
        // 一次吐出整张表（实测九千多行、三十八兆字节），读到它的人只会读成噪声。
        // 这里出的是折叠过的读数：在册多少、各状态多少、类型×状态、按场地按人，
        // 加最老的若干条。
        .route(
            "/api/v1/tasks/ledger",
            get(task_ledger::task_ledger_handler),
        )
        // 事件流正本的收缩读数：节点代理用这一条确认自己读到的是 `cogneva_event`，
        // 不是任务图投影；窗口与条数固定，读的是按 at 索引的最近一段。
        .route(
            event_facts::EVENTS_FACTS_PATH,
            get(event_facts::event_facts_handler),
        )
        .layer(RequestBodyLimitLayer::new(MAX_REQUEST_BODY_BYTES))
        .layer(CatchPanicLayer::new())
        .layer(TraceLayer::new_for_http())
        .layer(from_fn(answer_deadline(state.clone())))
        .with_state(state)
}

/// 创建 HTTP + WebSocket 路由。
pub fn create_router(state: Arc<GatewayState>) -> Router {
    let jwt = state.jwt_manager.clone();

    // 公开路由（无需认证）
    let public = Router::new()
        .route("/health", get(health_check))
        .route("/health/live", get(liveness_check))
        .route("/health/ready", get(readiness_check))
        .route("/api/v1/auth/login", post(auth::login_handler))
        .route("/api/v1/auth/register", post(auth::register_handler))
        .route("/api/v1/auth/refresh", post(auth::refresh_handler))
        .route(METRICS_PATH, get(prometheus_metrics_handler))
        // A2A 的发现入口：对端的第一步是「先取名片、再按名片上声明的方式取凭证」。
        // 名片要是也跟在业务鉴权组里，这一步就闭成环——先有凭证才能知道该用什么
        // 凭证。名片只公布地址、能力与鉴权方式，不含任何业务数据，所以它公开；
        // 真正会动的 `message/stream` 与 RPC 仍留在 operator 组里按名片声明拒绝。
        .route(
            "/api/v1/protocol/a2a/agent-card",
            get(a2a::agent_card_handler),
        )
        // 规范的发现入口：对端 GET 这个 well-known 路径找名片，没有「先知道我们
        // 自定义路径」这一步。它和上面那条是同一份名片，只是缺省版本取 1.0
        // （这个路径由 1.0 规范定义，1.0 的对端要从 `supportedInterfaces` 选传输）。
        .route(
            "/.well-known/agent-card.json",
            get(a2a::well_known_card_handler),
        )
        .route("/ws", get(ws_handler))
        .route("/api/v1/evolution/stream", get(evolution::stream_handler))
        .route("/dashboard", get(dashboard::dashboard_handler))
        .route("/takeover", get(takeover::takeover_handler))
        // Gitee OAuth 回调：浏览器重定向不带管理令牌，安全性靠一次性 state
        // 参数（仅由已认证的管理请求签发）保证，因此挂在公开路由上。
        .route(
            "/api/v1/admin/contribution/gitee/oauth/callback",
            get(contribution_admin::gitee_oauth_callback_handler),
        )
        // 平台账号登录（连接 GitHub/Gitee 即登录）：PAT 直登与 OAuth 授权码
        // 流都不带本地凭据，安全性靠平台 token 校验与一次性 state 保证。
        .route(
            "/api/v1/auth/platform/login",
            post(auth::platform::platform_login_handler),
        )
        .route(
            "/api/v1/auth/platform/start",
            post(auth::platform::oauth_start_handler),
        )
        .route(
            "/api/v1/auth/platform/exchange",
            post(auth::platform::oauth_exchange_handler),
        )
        .route(
            "/api/v1/auth/platform/callback/{provider}",
            get(auth::platform::oauth_callback_handler),
        )
        // 容器的进程自报不在这里：它走 8085 那个零凭证的集群内面（见
        // `create_internal_router`），这条面是浏览器能到的。
        // WebUI 单页应用：根路径直接给 index.html，/assets 给构建产物，
        // 浏览器打开即用（一键拉起场景没有独立前端服务）
        .route("/", get(dashboard::dashboard_handler))
        .nest_service(
            "/assets",
            tower_http::services::ServeDir::new(dashboard::web_dir().join("assets")),
        );

    // Helper closures for common middleware stacks
    let auth_layer = {
        let jwt = jwt.clone();
        from_fn(move |req: Request, next: Next| {
            let jwt = jwt.clone();
            async move { auth::middleware::auth_middleware(jwt, req, next).await }
        })
    };

    let session_layer = from_fn({
        let state = state.clone();
        move |req: Request, next: Next| {
            let sm = state.session_manager.clone();
            async move {
                if let Some(ref session_mgr) = sm {
                    if let Some(claims) = req.extensions().get::<cog_core::Claims>().cloned() {
                        if let Ok(user_id) = claims.user_id() {
                            if let Some(token) = req
                                .headers()
                                .get("x-session-token")
                                .and_then(|h| h.to_str().ok())
                            {
                                if let Ok(session_id) = uuid::Uuid::parse_str(token) {
                                    match session_mgr.get(user_id, session_id).await {
                                        Ok(Some(_)) => {
                                            cog_core::ignore_lost!(
                                                session_mgr.refresh(user_id, session_id).await
                                            );
                                        }
                                        Ok(None) => {
                                            return (
                                                StatusCode::UNAUTHORIZED,
                                                Json(json!({
                                                    "error": "session_not_found",
                                                    "message": "Session expired or invalid"
                                                })),
                                            )
                                                .into_response();
                                        }
                                        Err(e) => {
                                            tracing::warn!("Session validation error: {}", e);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                next.run(req).await
            }
        }
    });

    // Admin-level protected routes (orchestrator / agents / quota-admin / hooks write)
    let admin_routes = Router::new()
        .route("/api/v1/tasks", post(tasks::create_task_handler))
        .route("/api/v1/intents", post(intent::submit_intent_handler))
        .route(
            "/api/v1/governance/faces",
            post(governance::import_face_handler),
        )
        .route(
            "/api/v1/tasks/{id}/schedule",
            post(tasks::schedule_task_handler),
        )
        .route("/api/v1/tasks/{id}/start", post(tasks::start_task_handler))
        .route(
            "/api/v1/tasks/{id}/complete",
            post(tasks::complete_task_handler),
        )
        .route("/api/v1/tasks/{id}/fail", post(tasks::fail_task_handler))
        .route(
            "/api/v1/tasks/{id}/cancel",
            post(tasks::cancel_task_handler),
        )
        .route(
            "/api/v1/tasks/{id}",
            axum::routing::delete(tasks::delete_task_handler),
        )
        .route("/api/v1/tasks/{id}/retry", post(tasks::retry_task_handler))
        .route(
            "/api/v1/tasks/{id}/assign",
            post(tasks::assign_task_handler),
        )
        .route(
            "/api/v1/tasks/check-timeouts",
            post(tasks::check_timeouts_handler),
        )
        .route("/api/v1/tasks/purge", post(tasks::purge_tasks_handler))
        .route("/api/v1/agents/register", post(agents::register_handler))
        .route(
            "/api/v1/agents/{id}",
            axum::routing::delete(agents::deregister_handler),
        )
        .route(
            "/api/v1/agents/{id}/heartbeat",
            post(agents::heartbeat_handler),
        )
        .route("/api/v1/agents/{id}/kill", post(agents::kill_handler))
        .route("/api/v1/agents/{id}/restart", post(agents::restart_handler))
        .route(
            "/api/v1/agents/{id}/checkpoint",
            post(agents::checkpoint_handler),
        )
        .route("/api/v1/quota/recharge", post(quota_recharge_handler))
        .route(
            "/api/v1/quota/limits/{scope}/{id}",
            get(quota_limits_handler)
                .put(quota_set_limits_handler)
                .delete(quota_clear_limits_handler),
        )
        .route("/api/v1/hooks", post(hooks::create_hook_handler))
        .route(
            "/api/v1/hooks/{id}",
            axum::routing::delete(hooks::delete_hook_handler),
        )
        .merge(memory_ingest_routes())
        .merge(memory_judged_routes())
        .route(
            "/api/v1/memory/ingest/batch",
            post(memory::batch_ingest_handler),
        )
        .route(
            cog_core::MEMORY_RAW_ITEM_PATH,
            axum::routing::delete(memory::delete_raw_handler),
        )
        .route(
            "/api/v1/memory/schema/{id}",
            axum::routing::delete(memory::delete_schema_handler),
        )
        .route(
            "/api/v1/memory/summary/{id}",
            axum::routing::delete(memory::delete_summary_handler),
        )
        .route(
            "/api/v1/action-plan",
            post(action_plan::create_action_plan_handler),
        )
        .route(
            "/api/v1/action-plan/{id}",
            axum::routing::delete(action_plan::delete_action_plan_handler),
        )
        .route("/api/v1/plugins", get(plugins_list_handler))
        .route("/api/v1/plugins", post(plugin_upload_handler))
        .route(
            "/api/v1/plugins/{id}",
            axum::routing::delete(plugin_unload_handler),
        )
        .route("/api/v1/sandbox/execute", post(sandbox_execute_handler))
        .route("/api/v1/guard/check", post(guard_check_handler))
        // A39（B 路线）：一道题在平台执行器的笼里跑一次。专用端点、服务端定上限，
        // 不是通用 shell——理由与边界见 `eval_case_exec` 的模块注释。
        .route(
            "/api/v1/eval/cases/execute",
            post(eval_case_execute_handler),
        )
        .route("/api/v1/eval/cases/job", post(eval_case_job_handler))
        .route("/api/v1/eval/run", post(eval_run_handler))
        .route("/api/v1/eval/compare", post(eval_compare_handler))
        .route("/api/v1/eval/datasets", get(eval_list_datasets_handler))
        .route(
            "/api/v1/eval/reports",
            get(eval_reports::list_eval_reports_handler),
        )
        .route(
            "/api/v1/eval/report/{report_id}",
            get(eval_get_report_handler),
        )
        .route(
            "/api/v1/evolution/changes",
            get(evolution::list_changes_handler),
        )
        .route(
            "/api/v1/evolution/changes/{id}/apply",
            post(evolution::apply_change_handler),
        )
        .route(
            "/api/v1/evolution/changes/{id}/deploy",
            post(evolution::deploy_change_handler),
        )
        .route(
            "/api/v1/evolution/changes/{id}/approve",
            post(evolution::approve_change_handler),
        )
        .route(
            "/api/v1/evolution/policies/evaluate",
            post(evolution::evaluate_policy_handler),
        )
        .route("/api/v1/evolution/metrics", get(evolution::metrics_handler))
        .route(
            "/api/v1/evolution/builds",
            get(evolution::build_runs_handler),
        )
        .route(
            "/api/v1/evolution/rollback",
            post(evolution::rollback_handler),
        )
        .route("/api/v1/evolution/events", get(evolution::events_handler))
        .route(
            "/api/v1/evolution/promotion/switch",
            get(evolution::promotion_switch_handler).put(evolution::set_promotion_switch_handler),
        )
        .route(
            "/api/v1/evolution/promotions",
            get(evolution::promotions_handler),
        )
        .route(
            "/api/v1/evolution/promotion/trend",
            get(evolution::promotion_trend_handler),
        )
        .route(
            "/api/v1/admin/keys",
            get(keys_api::list_keys_handler).post(keys_api::issue_key_handler),
        )
        .route(
            "/api/v1/admin/keys/rotate",
            post(keys_api::rotate_key_handler),
        )
        .route(
            "/api/v1/admin/keys/revoke",
            post(keys_api::revoke_key_handler),
        )
        .route(
            "/api/v1/admin/llm-status",
            get(llm_admin::llm_status_handler),
        )
        .route(
            "/api/v1/admin/llm-config",
            post(llm_admin::llm_config_handler),
        )
        // 从池里点名删掉几家。保存只会新增或更新，减少池只有这一条路——页面上的
        // "删除"按钮走这里。
        .route(
            "/api/v1/admin/llm-config/remove",
            post(llm_admin::remove_upstreams_handler),
        )
        // The search/fetch fallback pool: the page writes keys here, the
        // gateway patches the out-of-band Secret and rolls itself. Reading
        // never returns key material.
        .route(
            "/api/v1/admin/search-fallback",
            get(search_admin::search_fallback_status_handler)
                .post(search_admin::search_fallback_config_handler),
        )
        // 按任务的当日上限：一件工作自己声明一个上限，用完了网关就拒它。读写都转发
        // 给安全网关——判定与记账在那里，主应用这一侧只负责签名转发。
        .route(
            "/api/v1/admin/task-budget",
            get(task_budget_admin::task_budget_get_handler)
                .post(task_budget_admin::task_budget_post_handler),
        )
        // Exporting a package is a Job plus a download, not a byte copy in
        // this process: the shape of a backup lives in `cogneva backup`, and
        // the only place the finished package can be is the volume both this
        // process and that Job mount.
        .route(
            "/api/v1/admin/backup/export",
            post(backup_admin::export_handler),
        )
        .route(
            "/api/v1/admin/backup/packages",
            get(backup_admin::list_handler),
        )
        .route(
            "/api/v1/admin/backup/packages/{name}",
            get(backup_admin::download_handler).delete(backup_admin::delete_handler),
        )
        .route(
            "/api/v1/admin/contribution-status",
            get(contribution_admin::contribution_status_handler),
        )
        .route(
            "/api/v1/admin/contribution-config",
            post(contribution_admin::contribution_config_handler),
        )
        // An OAuth App secret is issued by the platform console only; nothing
        // in the cluster can derive it. This endpoint is the delivery path
        // (write the Secret, roll the consumer), never the source.
        .route(
            "/api/v1/admin/contribution/oauth-app",
            post(contribution_admin::oauth_app_secret_handler),
        )
        .route(
            "/api/v1/admin/contribution/github-app",
            post(contribution_admin::github_app_config_handler)
                .delete(contribution_admin::github_app_clear_handler),
        )
        .route(
            "/api/v1/admin/contribution/github-app/manifest",
            post(contribution_admin::github_app_manifest_handler),
        )
        .route(
            "/api/v1/admin/contribution/github-app/discover",
            post(contribution_admin::github_app_discover_handler),
        )
        .route(
            "/api/v1/admin/contribution/device/start",
            post(contribution_admin::device_start_handler),
        )
        .route(
            "/api/v1/admin/contribution/device/poll",
            post(contribution_admin::device_poll_handler),
        )
        .route(
            "/api/v1/admin/contribution/gitee/oauth/start",
            post(contribution_admin::gitee_oauth_start_handler),
        )
        .route(
            "/api/v1/admin/contribution/gitee/oauth/exchange",
            post(contribution_admin::gitee_oauth_exchange_handler),
        )
        .route(
            "/api/v1/admin/contribution-policy",
            post(contribution_admin::contribution_policy_set_handler),
        )
        .route(
            "/api/v1/admin/contribution/pending",
            get(contribution_admin::contribution_pending_handler),
        )
        .route(
            "/api/v1/admin/contribution/flush",
            post(contribution_admin::contribution_flush_handler),
        )
        .route(
            "/api/v1/admin/contribution/disconnect",
            post(contribution_admin::contribution_disconnect_handler),
        )
        .route(
            "/api/v1/admin/promotion-gate",
            post(promotion_gate::set_promotion_gate_handler),
        )
        .layer(auth::middleware::require_role(
            cog_core::RoleRequirement::Admin,
        ))
        .layer(session_layer.clone())
        .layer(auth_layer.clone());

    // Operator-level protected routes (orchestrator read / agents read / hooks read / memory read / raw_logs)
    let operator_routes = Router::new()
        // 工作区文件面：树 / 读 / 写。写也放在这一组而不是更宽的组里，因为它落的
        // 是磁盘——一个只能读的编辑器和没有编辑器一样，但一个谁都能写的根目录
        // 是另一回事。路径判据在 `ide::resolve_under` 里，出根一律 403。
        .route("/api/v1/ide/tree", get(ide::tree_handler))
        .route("/api/v1/ide/usage", get(ide::usage_handler))
        .route("/api/v1/ide/file", get(ide::file_handler))
        .route("/api/v1/ide/file", axum::routing::put(ide::write_handler))
        .route(
            "/api/v1/ide/file",
            axum::routing::delete(ide::delete_handler),
        )
        .route("/api/v1/ide/mkdir", axum::routing::post(ide::mkdir_handler))
        .route(
            "/api/v1/ide/rename",
            axum::routing::post(ide::rename_handler),
        )
        .route("/api/v1/ide/raw", get(ide::raw_handler))
        .route("/api/v1/ide/search", get(ide::search_handler))
        .route(
            "/api/v1/ide/upload",
            axum::routing::post(ide::upload_handler),
        )
        // 源代码管理面：工作区里那本本地 git 历史。与文件面同一组权限——
        // 能改这个工作区的人，才轮得到给它的历史记账。
        .route("/api/v1/ide/git/status", get(scm::status_handler))
        .route("/api/v1/ide/git/log", get(scm::log_handler))
        .route("/api/v1/ide/git/diff", get(scm::diff_handler))
        .route(
            "/api/v1/ide/git/init",
            axum::routing::post(scm::init_handler),
        )
        .route(
            "/api/v1/ide/git/stage",
            axum::routing::post(scm::stage_handler),
        )
        .route(
            "/api/v1/ide/git/unstage",
            axum::routing::post(scm::unstage_handler),
        )
        .route(
            "/api/v1/ide/git/commit",
            axum::routing::post(scm::commit_handler),
        )
        .route("/api/v1/governance/faces", get(governance::faces_handler))
        .route("/api/v1/governance/drift", get(governance::drift_handler))
        .route(
            "/api/v1/governance/progress",
            get(progress::progress_handler),
        )
        .route("/api/v1/workbench", get(workbench::workbench_handler))
        // 对话里 `/` 打头那一句能点哪些名字。与上面的能力面同一种读法：这份名单
        // 是「这个部署里真有的」技能表读出来的，不是一个写死的列表。
        .route("/api/v1/chat/commands", get(commands::catalogue_handler))
        // 这一段对话的配额余量：与代理路径执法时读的是同一份判定。没配过上限
        // 的格子读成「未配置」，读得到的格子给出剩余与日界。
        .route("/api/v1/chat/quota", get(chat::quota_handler))
        .route(
            "/api/v1/capabilities",
            get(capabilities::capabilities_handler),
        )
        .route("/api/v1/output", get(output::output_handler))
        // 宿主构建槽的读数。它与产出面同一条读法：交付停下来时，第一件要问的事是
        // 「构建有没有在跑」，而这件事只在槽位上答得出来。
        .route(
            "/api/v1/delivery/build-gate",
            get(buildgate::build_gate_handler),
        )
        // 链路的另外两格：一次改动从哪条分支出发（编辑），以及主线走到了哪个字节
        // （推送）。这两句只有共享裸仓库答得出来，而它已经挂在这个进程里了。
        .route(
            "/api/v1/delivery/source-line",
            get(source_line::source_line_handler),
        )
        .route(
            "/api/v1/governance/principles",
            get(governance::principles_handler),
        )
        .route(
            "/api/v1/governance/changes",
            get(governance::changes_handler),
        )
        // 尝试到落地这一条梯子：账本里「有多少条」是累计的，答不了「今天试了
        // 多少、落了多少」。累计计数里没落地的那些条不留痕迹，所以那一天的
        // 产出只能从事件流里逐日读回来。
        .route(
            "/api/v1/governance/changes/funnel",
            get(governance::changes_funnel_handler),
        )
        .route(
            "/api/v1/governance/changes/events",
            get(governance::change_timeline_handler),
        )
        .route("/api/v1/tasks/{id}", get(tasks::get_task_handler))
        .route("/api/v1/tasks/list", get(tasks::list_tasks_handler))
        .route("/api/v1/tasks/ready", get(tasks::get_ready_tasks_handler))
        .route("/api/v1/tasks/status", get(tasks::task_summary_handler))
        .route("/api/v1/tasks/graph", get(tasks::get_task_graph_handler))
        // 场地这一维读的是同一批任务行，只是按「在哪儿做」分组：谁在做、在
        // 哪儿做、怎么算做完，三个问题各自回答自己那一格。
        .route("/api/v1/venues", get(venues::venues_handler))
        // 项目面的读在下面的 `project_read_routes` 里单独成组，因为那一组要挂
        // 限速层；这里只留写端点。
        .route(
            "/api/v1/projects",
            axum::routing::post(projects::create_project_handler),
        )
        // 项目面唯一的写端点：人把一片活放进范围树。放在 Operator 组而不是与任务
        // 状态机同一个 Admin 组——改状态是驱动执行，拆活是范围管理，后者是项目成员
        // 的日常；租户边界由 handler 自己按 claims 判，不靠组级角色。
        .route(
            "/api/v1/projects/{id}/tasks",
            axum::routing::post(projects::create_project_task_handler),
        )
        // 改一条任务的范围结构（父节点、标题、验收标准）。PATCH 与同一路径上
        // 的 DELETE 分属两个组：删是 Admin 的运维动作，改范围结构是项目成员的
        // 日常；两者都是写，但改的是不同的东西。
        .route(
            "/api/v1/tasks/{id}",
            axum::routing::patch(tasks::update_task_handler),
        )
        // 计划基线。与甘特读面成对：有了这一条，甘特上的条才是排出来的，
        // 而不只是事后记录。
        .route(
            "/api/v1/tasks/{id}/plan",
            axum::routing::put(tasks::save_task_plan_handler),
        )
        // 看板上的一次拖动。落到任务状态上，不落进浏览器。
        .route(
            "/api/v1/tasks/{id}/move",
            axum::routing::post(tasks::move_task_handler),
        )
        .merge(project_read_routes())
        .route(
            "/api/v1/processes",
            get(processes::process_overview_handler),
        )
        .route(
            "/api/v1/cluster/components",
            get(cluster::cluster_components_handler),
        )
        // 拓扑：集群 → 节点 → Pod → 容器。与 components 分开是因为两者的读者不同：
        // 那张卡片答「三个进程活着吗」，这一面答「东西跑在哪、那台机器还剩多少」。
        .route(
            "/api/v1/cluster/topology",
            get(cluster::cluster_topology_handler),
        )
        // 资源面要的另一半：配额头寸（准入前的账）与部署版本（变更落到第几版）。
        // 与拓扑分开是因为两者读的对象不同、读者的动作也不同：拓扑看状态，
        // 这两面看余量与版本。
        .route("/api/v1/cluster/quota", get(cluster::cluster_quota_handler))
        .route(
            "/api/v1/cluster/deployments",
            get(cluster::cluster_deployments_handler),
        )
        .route(
            "/api/v1/tasks/{id}/dependents",
            get(tasks::get_task_dependents_handler),
        )
        .route(
            "/api/v1/tasks/{id}/blocking",
            get(tasks::get_task_dependencies_handler),
        )
        // 招人：属主与成员都能在工作台上添一个员工。这是名单上的加法，不是
        // 对已有员工的处置，所以它与读名单同组；杀掉、重启仍在管理员组。
        .route(
            "/api/v1/agents",
            get(agents::list_handler).post(agents::create_handler),
        )
        .route("/api/v1/agents/{id}", get(agents::get_handler))
        // 同事之间说话不需要管理员：平台上的人与智能体是平的，属主和成员都要能
        // 对任何一个在岗的智能体开口。注册、杀掉、重启这些改变在岗名单的动作仍
        // 留在管理员组；这一条只递一句话进去，并在库里留下是谁说的。
        .route(
            "/api/v1/agents/{id}/messages",
            post(agents::send_message_handler).get(agents::conversation_handler),
        )
        .route("/api/v1/hooks", get(hooks::list_hooks_handler))
        .route(
            "/api/v1/memory/search",
            post(memory::unified_search_handler),
        )
        .route("/api/v1/memory/schema", get(memory::schema_search_handler))
        .route(
            "/api/v1/memory/schema/list",
            get(memory::list_schema_handler),
        )
        .route(
            "/api/v1/memory/summary/list",
            get(memory::list_summary_handler),
        )
        .route(
            "/api/v1/memory/summary/search",
            post(memory::summary_search_handler),
        )
        .merge(memory_raw_routes())
        .route("/api/v1/memory/stats", get(memory::stats_handler))
        .route("/api/v1/memory/metrics", get(memory::metrics_handler))
        .route("/api/v1/raw_logs", get(raw_logs::list_raw_logs_handler))
        .route("/api/v1/quota", get(quota_info_handler))
        .route("/api/v1/quota/remaining", get(quota_remaining_handler))
        .route("/api/v1/quota/usage", get(quota_usage_handler))
        .route("/api/v1/quota/workspace/{id}", get(quota_workspace_handler))
        .route(
            "/api/v1/action-plan",
            get(action_plan::list_action_plans_handler),
        )
        .route(
            "/api/v1/action-plan/{id}",
            get(action_plan::get_action_plan_handler),
        )
        .route("/api/v1/protocol/mcp/tools", get(mcp_tools_list_handler))
        .route(
            "/api/v1/protocol/mcp/tools/call",
            post(mcp_tool_call_handler),
        )
        // 名片本身不在这里：它是给「还没有凭证的对端」用的发现入口，挂在公开路由上
        // （见 `public`）。留在这组会闭成环——要凭证才能读到「该用什么凭证」。
        // 名片上 `streaming` / `state_transition_history` 两杆旗指名的就是这个方法。
        // 旗子与端点必须在同一处能被读出来——旗在这里挂，端点也在这里挂，改名的人
        // 会同时看到两张。
        .route(a2a::MESSAGE_STREAM, post(a2a::message_stream_handler))
        // 名片上 `url` 指向的地址：不流式的对端在这里按 `method` 调
        // `message/send` 与 `tasks/get`。没有它，照名片打过来的客户端能做的
        // 只有开流，而那两个方法正是它唯一能用的一对。
        .route(a2a::A2A_RPC, post(a2a::rpc_handler))
        // 外部价值判定：与 A2A 面同级（成员即可提交，见 operator 组），
        // 审计里记名。判定本身不是变更，它只是把「什么算好」变成一条进化输入。
        .route(
            "/api/v1/evolution/taste-intents",
            post(taste::submit_taste_intent_handler),
        )
        .route(
            "/api/v1/cluster/overview",
            get(observability::cluster_overview_handler),
        )
        .route(
            "/api/v1/squads/{id}",
            get(observability::squad_state_handler),
        )
        .route(
            "/api/v1/agents/{id}/state",
            get(observability::agent_state_handler),
        )
        .route(
            "/api/v1/tasks/{id}/metrics",
            get(observability::task_metrics_handler),
        )
        // 令牌花费按 actor 的读出面：不写 SQL 的人也能看见「过去 N 小时各模块消耗」，
        // 数值取自 durable rollup 而非逐笔明细表。
        .route(
            "/api/v1/observability/token-usage",
            get(observability::token_usage_by_actor_handler),
        )
        // 同一本折叠账的另一个粒度：按窗口分行，给时间轴用。合计那一读
        // 答的是「谁花得多」，这一读答的是「什么时候花的」，互相推不出来。
        .route(
            "/api/v1/observability/token-usage/series",
            get(observability::token_series_handler),
        )
        // 花销为零时唯一还有信息量的那一读：同一段窗口里每次调用是怎么结束的。
        // 它读的是逐笔账本而不是折叠表——折叠只留「失败了几次」，说不出为什么。
        .route(
            "/api/v1/observability/token-usage/outcomes",
            get(observability::token_outcomes_handler),
        )
        // 决定不花的那一侧：省下多少、凭什么省，以及每个窗口被判成了什么。
        // 这两本账一直在写、从没有人读回，于是「花销为零」只剩一个数字。
        .route(
            "/api/v1/observability/token-usage/account",
            get(observability::token_account_handler),
        )
        // 花了多少钱：直读逐笔账本，按调用时刻切任意区间。上面那几个读的是折叠
        // 表，最新一个数是一小时前的，而且折叠里没有钱这一列。
        .route(
            "/api/v1/observability/token-usage/spend",
            get(observability::token_spend_handler),
        )
        // 按主体看当天花销：额度写入面收的是一个 id，而运维在看见「谁在花」之前
        // 不知道该给谁写上限。窗口就是额度判定的那个 UTC 日，不是「最近 N 小时」。
        .route(
            "/api/v1/observability/token-usage/spenders",
            get(observability::token_spenders_handler),
        )
        .route(
            "/api/v1/tasks/{id}/logs",
            get(observability::task_logs_handler),
        )
        .route("/api/v1/events", get(observability::events_handler))
        .route(
            "/api/v1/events/live",
            get(observability::events_live_handler),
        )
        .route("/api/v1/search", get(observability::search_handler))
        .route(
            "/api/v1/tasks/{id}/checkpoint",
            get(observability::task_checkpoint_handler),
        )
        .route(
            "/api/v1/snapshots/{id}",
            get(observability::snapshot_url_handler),
        )
        .route("/api/v1/snapshots", get(snapshots_list_handler))
        .route("/api/v1/traces", get(traces_list_handler))
        .route("/api/v1/traces/{id}", get(trace_get_handler))
        .route("/api/v1/traces/{id}/replay", post(trace_replay_handler))
        .route(
            "/api/v1/traces/{id}/fanout",
            get(trace_fanout::trace_fanout_handler),
        )
        .route(
            "/api/v1/observability/readings",
            get(readings::observability_readings_handler),
        )
        .route(
            "/api/v1/raw_logs/index",
            get(observability::raw_log_index_handler),
        )
        .route(
            "/api/v1/audit/events",
            get(audit::list_audit_events_handler),
        )
        // 另一本账：平台自己做过的事（配额拒绝、授权、变更、上游池改成了什么样）。
        // 上面那一本记的是 hook 归档，两本各回答一种问题。
        .route(
            "/api/v1/audit/stream",
            get(audit::list_audit_stream_handler),
        )
        .route(
            "/api/v1/audit/events/{id}",
            get(audit::replay_audit_event_handler),
        )
        .route(
            "/api/v1/collaboration/graph",
            get(collaboration::collaboration_graph_handler),
        )
        .route(
            "/api/v1/collaboration/links/{id}",
            get(collaboration::task_collaboration_handler),
        )
        .route("/api/v1/supervisor/status", get(supervisor_status_handler))
        .route("/api/v1/hooks/health", get(hooks_health_handler))
        .route(
            "/api/v1/supervisor/queue_stats",
            get(supervisor_queue_stats_handler),
        )
        .route("/api/v1/supervisor/gate", get(supervisor_gate_handler))
        .route(
            "/api/v1/supervisor/gate/pause",
            post(supervisor_gate_pause_handler),
        )
        .route(
            "/api/v1/supervisor/gate/resume",
            post(supervisor_gate_resume_handler),
        )
        .route(
            "/api/v1/supervisor/control_plane",
            get(supervisor_control_plane_handler),
        )
        .route("/api/v1/dlq/retry", post(dlq_retry_handler))
        .route("/api/v1/health/backends", get(backends_health_handler))
        .route("/api/v1/tasks/{id}/timeline", get(task_timeline_handler))
        .route(
            "/api/v1/agents/{id}/heartbeats",
            get(agent_heartbeats_handler),
        )
        .route("/api/v1/alerts/active", get(alerts_active_handler))
        .route("/api/v1/alerts/{id}/ack", post(alerts_ack_handler))
        .layer(auth::middleware::require_role(
            cog_core::RoleRequirement::Operator,
        ))
        .layer(session_layer.clone())
        .layer(auth_layer.clone());

    // Viewer-level protected routes (wiki read/write + user-facing core APIs)
    let viewer_routes = Router::new()
        // 图形面：Grafana 挂在本进程的同源子路径上，复用这一层的鉴权。地址是相对的，
        // 所以换了域名不会断，构建期也不再需要注入一个主机名。
        .route("/grafana/{*path}", get(grafana_export::proxy_get))
        .route("/api/v1/wiki", get(wiki::list_handler))
        .route("/api/v1/wiki", post(wiki::create_handler))
        .route("/api/v1/wiki/info", get(wiki::info_handler))
        .route("/api/v1/wiki/document", get(wiki::get_document_handler))
        .route("/api/v1/wiki/search", post(wiki::search_handler))
        .route(
            "/api/v1/wiki/doc-sync/revisions",
            get(wiki::doc_sync_revisions_handler),
        )
        .route(
            "/api/v1/wiki/doc-sync/rebuild",
            post(wiki::doc_sync_rebuild_handler),
        )
        .route(
            "/api/v1/wiki/doc-sync/retry-writebacks",
            post(wiki::doc_sync_retry_writebacks_handler),
        )
        .route(
            "/api/v1/wiki/doc-sync/project",
            post(wiki::doc_sync_project_handler),
        )
        .route(
            "/api/v1/wiki/doc-sync/writeback",
            post(wiki::doc_sync_writeback_handler),
        )
        .route(
            "/api/v1/wiki/doc-sync/principle-writeback",
            post(wiki::doc_sync_principle_writeback_handler),
        )
        .route("/api/v1/knowledge/search", post(knowledge::search_handler))
        .route("/api/v1/sessions", get(sessions::list_sessions_handler))
        .route("/api/v1/sessions", post(sessions::create_session_handler))
        .route("/api/v1/sessions/{id}", get(sessions::get_session_handler))
        .route(
            "/api/v1/sessions/{id}",
            axum::routing::put(sessions::update_session_handler),
        )
        .route(
            "/api/v1/sessions/{id}",
            axum::routing::delete(sessions::delete_session_handler),
        )
        .route(
            "/api/v1/sessions/{id}/messages",
            get(sessions::list_messages_handler),
        )
        .route(
            "/api/v1/sessions/{id}/messages",
            post(sessions::send_message_handler),
        )
        .route(
            "/api/v1/sessions/{id}/messages/{message_id}/regenerate",
            post(sessions::regenerate_message_handler),
        )
        .route(
            "/api/v1/workspaces",
            get(workspaces::list_workspaces_handler),
        )
        .route(
            "/api/v1/workspaces/{id}",
            get(workspaces::get_workspace_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/members",
            get(workspaces::list_workspace_members_handler),
        )
        .route("/api/v1/files/upload", post(files::upload_file_handler))
        .route("/api/v1/datasets/verify", post(datasets::verify_handler))
        .route("/api/v1/datasets/{name}", get(datasets::list_handler))
        .route(
            "/api/v1/datasets/{name}/{version}",
            get(datasets::get_handler),
        )
        .route("/api/v1/files/{id}", get(files::get_file_handler))
        .route(
            "/api/v1/files/{id}",
            axum::routing::delete(files::delete_file_handler),
        )
        .route(
            "/api/v1/notifications",
            get(notifications::list_notifications_handler),
        )
        .route(
            "/api/v1/notifications/{id}/read",
            post(notifications::mark_read_handler),
        )
        .route(
            "/api/v1/notifications/read-all",
            post(notifications::mark_all_read_handler),
        )
        .layer(auth::middleware::require_role(
            cog_core::RoleRequirement::Viewer,
        ))
        .layer(session_layer.clone())
        .layer(auth_layer.clone());

    // General protected routes (auth self-service)
    let general_protected = Router::new()
        .route("/api/v1/auth/logout", post(auth::logout_handler))
        .route("/api/v1/auth/session", get(auth::validate_session_handler))
        .route("/api/v1/auth/me", get(auth::get_me_handler))
        .route(
            "/api/v1/auth/me",
            axum::routing::put(auth::update_me_handler),
        )
        .route("/api/v1/auth/device", post(auth::device_handler))
        .route("/api/v1/auth/biometric", post(auth::biometric_handler))
        .layer(session_layer.clone())
        .layer(auth_layer.clone());

    let protected = admin_routes
        .merge(operator_routes)
        .merge(viewer_routes)
        .merge(general_protected);

    let cors_layer = build_cors_layer(
        &state
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .cors_origins,
    );

    transport_observability(public.merge(protected), state.clone())
        // 一次成功的写在总线上落一帧，说它落在哪个前缀下。挂在这里而不是逐个
        // handler 里：漏掉一个 handler 就是那一面永远不会被帧驱动，而漏掉的
        // 那个只有靠人读代码才看得出来。
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::resource_frames::publish_resource_frame,
        ))
        .layer(from_fn(security_headers_middleware))
        .layer(cors_layer)
        .layer(RequestBodyLimitLayer::new(MAX_REQUEST_BODY_BYTES))
        .layer(from_fn(answer_deadline(state.clone())))
        .layer(CompressionLayer::new())
        .layer(CatchPanicLayer::new())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// 传输面观测层：逐请求的 RawRecord 流水 + transport 计数器/直方图。
///
/// 抽成函数是因为它挂在两个 router 上：主 API 与零凭证的集群内面。少了这一层，
/// 内部面就成了本进程里唯一**没有请求读数**的面——而"这条面在不在跑"恰恰是它
/// 存在的理由。
fn transport_observability<S>(router: Router<S>, state: Arc<GatewayState>) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    router.layer(from_fn({
        let state = state.clone();
        move |mut req: Request, next: Next| {
            let logger = state.raw_logger.clone();
            let metrics = state.metrics_backend.clone();
            let method = req.method().to_string();
            let uri = req.uri().path().to_string();
            // 指标标签取路由模板（`/api/v1/tasks/{id}`）而不是原始路径：原始
            // 路径把每个 task id 都变成一条独立序列，序列数随请求数线性增长，
            // 而序列没有任何回收路径，抓取正文与标签索引会随运行时间无限膨胀。
            // 原始路径仍原样进 RawRecord——那是逐请求的流水，不是被聚合的序列。
            let endpoint = metric_endpoint_label(req.extensions().get::<MatchedPath>());
            // 探针与抓取器的定时请求既不是业务流量也没有用户意图，进同一个
            // 计数器只会把错误率分母垫高——它们不可能失败，而业务流量可以降到
            // 零，于是一个只影响业务端点的回归会藏在里面读不出来。raw 流水同理：
            // 逐请求的流水是给人看的，探针把它撑大几个数量级。
            let infra = cog_core::is_infra_endpoint(&endpoint);
            let request_id = uuid::Uuid::new_v4().to_string();

            // Extract or generate distributed tracing context.
            let headers: HashMap<String, String> = req
                .headers()
                .iter()
                .filter_map(|(k, v)| {
                    Some((k.as_str().to_lowercase(), v.to_str().ok()?.to_string()))
                })
                .collect();
            let trace_ctx = TraceContext::from_headers(&headers)
                .unwrap_or_else(|| TraceContext::generate().with_parent(&request_id));
            req.extensions_mut().insert(request_id.clone());
            req.extensions_mut().insert(trace_ctx.clone());

            async move {
                let start = std::time::Instant::now();
                let mut response = next.run(req).await;
                let duration_ms = start.elapsed().as_secs_f64() * 1000.0;
                let status = response.status().as_u16();

                if let Ok(hv) = axum::http::HeaderValue::from_str(&request_id) {
                    response.headers_mut().insert(
                        axum::http::header::HeaderName::from_static("x-request-id"),
                        hv,
                    );
                }
                if let Ok(hv) = axum::http::HeaderValue::from_str(&trace_ctx.trace_id) {
                    response.headers_mut().insert(
                        axum::http::header::HeaderName::from_static(
                            cog_core::contract::observability::TRACE_ID_HEADER,
                        ),
                        hv,
                    );
                }
                if let Ok(hv) = axum::http::HeaderValue::from_str(&trace_ctx.span_id) {
                    response.headers_mut().insert(
                        axum::http::header::HeaderName::from_static(
                            cog_core::contract::observability::SPAN_ID_HEADER,
                        ),
                        hv,
                    );
                }
                // Echo the W3C id back so the caller (a browser, a build Job
                // shelling out with curl) gets a value to quote when asking
                // why something happened. Without it the trace id only exists
                // inside our logs, and the person holding a failed request has
                // no handle to the chain it belongs to.
                if let Some(tp) = trace_ctx.to_traceparent() {
                    if let Ok(hv) = axum::http::HeaderValue::from_str(&tp) {
                        response.headers_mut().insert(
                            axum::http::header::HeaderName::from_static(
                                cog_core::contract::observability::TRACEPARENT_HEADER,
                            ),
                            hv,
                        );
                    }
                }

                if !infra {
                    let record = cog_core::RawRecord {
                        meta: cog_core::RawMeta {
                            version: "1.0".into(),
                            stream: "transport_raw".into(),
                            recorded_at: chrono::Utc::now(),
                            recorded_by: "cog-gateway".into(),
                            sequence: 0,
                            trace_id: trace_ctx.trace_id.clone(),
                            span_id: Some(trace_ctx.span_id.clone()),
                        },
                        context: cog_core::RawContext::default(),
                        payload: cog_core::RawPayload {
                            direction: "inbound".into(),
                            transport: "http".into(),
                            format: Some("json".into()),
                            raw: serde_json::json!({
                                "method": method,
                                "uri": uri,
                                "status": status,
                            }),
                        },
                    };

                    if let Err(e) = logger.write(record).await {
                        tracing::warn!("RawLogger write failed (http): {}", e);
                    }

                    if let Some(ref mb) = metrics {
                        let mut labels = HashMap::new();
                        labels.insert(crate::LABEL_METHOD.into(), method.clone());
                        labels.insert(crate::LABEL_ENDPOINT.into(), endpoint.clone());
                        labels.insert(crate::LABEL_STATUS.into(), status.to_string());
                        if let Err(e) = mb
                            .record_counter(
                                cog_core::metric_names::HTTP_REQUESTS_TOTAL,
                                1.0,
                                labels.clone(),
                            )
                            .await
                        {
                            tracing::warn!("Failed to record http request counter: {}", e);
                        }
                        if let Err(e) = mb
                            .record_histogram(
                                cog_core::metric_names::HTTP_REQUEST_DURATION_MS,
                                duration_ms,
                                labels,
                            )
                            .await
                        {
                            tracing::warn!("Failed to record http request histogram: {}", e);
                        }
                    }
                }

                response
            }
        }
    }))
}

fn build_cors_layer(origins: &[String]) -> CorsLayer {
    if origins.iter().any(|o| o == "*") {
        CorsLayer::new()
            .allow_origin(tower_http::cors::Any)
            .allow_methods([Method::GET, Method::POST, Method::DELETE, Method::OPTIONS])
            .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE, header::COOKIE])
    } else {
        let allow_origins: Vec<axum::http::HeaderValue> =
            origins.iter().filter_map(|o| o.parse().ok()).collect();
        CorsLayer::new()
            .allow_origin(allow_origins)
            .allow_methods([Method::GET, Method::POST, Method::DELETE, Method::OPTIONS])
            .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE, header::COOKIE])
            .allow_credentials(true)
            .expose_headers([
                header::HeaderName::from_static("x-request-id"),
                header::HeaderName::from_static(cog_core::contract::observability::TRACE_ID_HEADER),
                header::HeaderName::from_static(cog_core::contract::observability::SPAN_ID_HEADER),
                header::HeaderName::from_static(
                    cog_core::contract::observability::PARENT_SPAN_ID_HEADER,
                ),
                // Without this the WebUI can see the header in devtools but
                // cannot read it from fetch(), which is the only place a
                // support report gets its trace id from.
                header::HeaderName::from_static(
                    cog_core::contract::observability::TRACEPARENT_HEADER,
                ),
            ])
    }
}

/// The `endpoint` label every HTTP metric is keyed by.
///
/// It has to be the route pattern rather than the request path: a path carries
/// the identity of whatever object the caller asked for, so keying a series on
/// it mints a new series per object ever requested. Those series are never
/// reclaimed, so both the exposition and the label index grow with traffic
/// forever. A request that matched no route has no pattern, and its path is the
/// least trustworthy thing to key on — anything can be requested — so it
/// collapses into one constant series instead.
fn metric_endpoint_label(matched: Option<&MatchedPath>) -> String {
    matched
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| UNMATCHED_ENDPOINT_LABEL.to_string())
}

/// Label value for requests that matched no route.
const UNMATCHED_ENDPOINT_LABEL: &str = "unmatched";

/// The names to serve for one kind, asked of the backend rather than written
/// down here.
///
/// A hand-written list is a second producer surface, and it can only ever lose:
/// whoever records a new metric has no way to make this side notice, so the new
/// series gets recorded, stored, and then silently dropped from every scrape.
/// Asking the backend means a recorded metric reaches the exposition by
/// construction. The backend answers with names it holds data for, so a name
/// that nothing has recorded yet is absent — that absence is the truth about a
/// declared-but-never-produced series, not a gap to paper over.
///
/// If the backend cannot enumerate, fall back to the described names. That is
/// exactly what this endpoint served before enumeration existed, so an
/// enumeration failure degrades to the old behaviour rather than to an empty
/// exposition.
///
/// The descriptions themselves live in the contract crate, because the same
/// series is also served by the in-process exporter on its own endpoint: two
/// copies of the wording would describe one series two ways, and a reader
/// comparing the two bodies could not tell which one is the measurement.
///
/// Retired names are dropped from whatever the backend answers. Their rows are
/// deleted too, but that pass runs on a cadence and needs a reachable store,
/// while this is the step that decides what a scrape sees: filtering here makes
/// the retirement take effect at the moment the new binary serves, and keeps a
/// retired series out of the exposition even where no deployment ever runs the
/// release.
///
/// Answers whether the names are the backend's own or the described fallback,
/// because the caller's judgement against the build's registry is only about
/// the store when they are: a difference computed over the fallback names would
/// be a fact about this file, not about the store.
async fn listed_metric_names(
    backend: &dyn cog_core::MetricsBackend,
    metric_type: cog_core::MetricType,
) -> (Vec<String>, bool) {
    match backend.list_metric_names(metric_type).await {
        Ok(mut names) => {
            names.retain(|name| !cog_core::is_retired_metric(name));
            names.sort_unstable();
            names.dedup();
            (names, true)
        }
        Err(e) => {
            tracing::warn!(
                "Failed to list {} metric names, serving the described set: {}",
                metric_type.as_str(),
                e
            );
            (
                cog_core::documented_metric_names(metric_type)
                    .map(|name| name.to_string())
                    .collect(),
                false,
            )
        }
    }
}

/// The held series that no name in this build's registry can write, as series.
///
/// A series outlives its producer. When the code that wrote a name is deleted
/// and nobody adds that name to [`cog_core::RETIRED_METRIC_NAMES`], the rows
/// stay and the value freezes — and a frozen counter is read downstream as "no
/// traffic" rather than "this series is gone". Nothing in the source tree can
/// notice: the producer is gone, so there is no longer a place for the name to
/// appear and nothing to search for. The store is the only witness that the
/// series ever existed, and this function sits where both sides are known at
/// once — the backend's held names and the build's registry — so the judgement
/// belongs here.
///
/// A reading, never a trigger: nothing deletes the rows this names, and the
/// names it reports are candidates for the operator to retire, not verdicts to
/// act on. The distinction is what keeps it honest in the other direction — a
/// producer that is merely slow, or a deployment scaled to zero, is
/// indistinguishable from a dead one when judged from the store's side, while a
/// name outside the registry cannot be written by this build at all. That is a
/// fact about the binary, not a guess about a series.
///
/// The registry is the *serving process's* build, though, and a rollout briefly
/// puts two builds against one store: a name the newer build has already written
/// is outside the older process's registry until it rolls too, so this fires for
/// the length of that overlap and clears itself when the lagging process is
/// replaced. That firing is honest — the name really is outside that build — and
/// it is not a series whose producer is gone. Which is why the summary offered
/// to the operator names this case instead of promising that only retirement or
/// a dropped registration can produce it.
///
/// Retired names never reach here: [`listed_metric_names`] has already dropped
/// them, which is the state a held-but-unwritten series is supposed to end in.
///
/// A reading whose healthy answer is silence has to say which silence it is, so
/// this one carries its own input failure. When the backend could not be asked
/// — `read` false, the held names are the described fallback — the difference
/// would be computed against this file's own list and would come out empty
/// whatever the store holds. That empty is not an answer about the store, so
/// the difference is not reported at all: what is published instead says the
/// store was not read. Same treatment either way for the flag itself, one
/// series, because "the check ran and found nothing" and "the check could not
/// run" must never render identically.
fn render_held_series_readings(held: &[String], read: bool) -> String {
    if !read {
        return format!(
            "\n# HELP {name} The store's held series could not be enumerated this scrape, so the \
             reading that compares them against this build's registry did not run — its absence \
             says nothing about whether any series is left without a producer\n\
             # TYPE {name} gauge\n\
             {name} 1\n",
            name = UNREADABLE_HELD_METRIC
        );
    }

    // A retired name is not unproduced by accident: its rows are held only until
    // the retirement pass deletes them, and the exposition already refuses to
    // serve it. Reported here, it would keep this reading up for as long as the
    // pass takes — and forever on a store the pass cannot reach — telling a
    // reader to do the thing that was already done.
    let unproduced: BTreeSet<&str> = held
        .iter()
        .map(String::as_str)
        .filter(|name| !cog_core::is_registered_metric(name) && !cog_core::is_retired_metric(name))
        .collect();
    if unproduced.is_empty() {
        return String::new();
    }

    let mut out = format!(
        "\n# HELP {name} Series the store holds that no metric name this build can write accounts for\n\
         # TYPE {name} gauge\n",
        name = UNPRODUCED_SERIES_METRIC
    );
    for name in unproduced {
        out.push_str(&format!(
            "{} {{name=\"{}\"}} 1\n",
            UNPRODUCED_SERIES_METRIC,
            escape_label_value(name)
        ));
    }
    out
}

/// The one word every handler answers with when the security gateway cannot be
/// reached.
///
/// Two admin surfaces proxy through that gateway (`contribution_admin` and
/// `search_admin`), and each of them spells the answer out in three places: as
/// the `error` of a 502, and twice as a `note` inside the "we could not read
/// the configuration" body. The word is the operator's only way to tell
/// "misconfigured" from "unreachable", so five spellings of it and nothing
/// comparing them means one edited copy silently starts describing a different
/// fault.
pub const SECURITY_GATEWAY_UNREACHABLE: &str = "security_gateway_unreachable";

/// The words the gateway calls the two code platforms by.
///
/// Each is a routing key on several surfaces at once: the contribution admin
/// picks an API base and a token by it, the OAuth entry point picks a redirect
/// and an exchange by it, the code-platform passthrough builds a URL path out
/// of it, and the stored contribution config carries it as `provider` for a
/// reader that later asks which platform is configured. `cog-github` reports
/// the same words as each provider's platform kind.
///
/// The two crates do not depend on each other, so each declares the pair under
/// the same identifiers and a gate compares the spellings. One edited copy
/// does not fail loudly: a request for a platform no branch matches falls into
/// whichever arm is the fallback, and the reading afterwards is a platform with
/// no members rather than an error.
pub const GITHUB_PLATFORM: &str = "github";

/// The word the gateway calls Gitee by. See [`GITHUB_PLATFORM`].
pub const GITEE_PLATFORM: &str = "gitee";

/// The label naming how a reading ended.
///
/// Several families here carry it, and the readers that count one ending
/// select by it. The name is declared once per crate that writes it, under the
/// same identifier, and a gate compares the spellings: one edited copy
/// publishes a family under a name every existing selector reads as empty,
/// which is what "this family never ran" looks like.
pub const LABEL_OUTCOME: &str = "outcome";

/// 读数按节点归属时用的标签键。
pub const LABEL_NODE: &str = "node";

/// 读数按「哪一步操作」归属时用的标签键。
pub const LABEL_OPERATION: &str = "operation";

/// 读数按「哪个消费方」归属时用的标签键。
pub const LABEL_CONSUMER: &str = "consumer";

/// 读数按「哪个 HTTP 方法」归属时用的标签键。
pub const LABEL_METHOD: &str = "method";

/// 读数按「哪个端点」归属时用的标签键。
pub const LABEL_ENDPOINT: &str = "endpoint";

/// 读数按「哪种结局」归属时用的标签键。
pub const LABEL_STATUS: &str = "status";

/// 读数按「哪个下游服务」归属时用的标签键。
pub const LABEL_SERVICE: &str = "service";

/// 读数按「哪一类」归属时用的标签键。
pub const LABEL_KIND: &str = "kind";

/// 读数按「哪个上游」归属时用的标签键。
pub const LABEL_UPSTREAM: &str = cog_core::observability_text::UPSTREAM_LABEL;

/// 读数按「哪个出口」归属时用的标签键。
pub const LABEL_OUTLET: &str = "outlet";

/// 读数按「哪个调用方」归属时用的标签键。
///
/// 与 `upstream` 那一维正交：同一次花费既有一个上游，也有一个声称发起它的
/// actor。两维都出现在 token 面与调用面上，键名在这里声明一次。
pub const LABEL_ACTOR: &str = "actor";

/// 读数按「哪个资源」归属时用的标签键。
pub const LABEL_RESOURCE: &str = "resource";

/// 读数按「哪个 Deployment 的进程写的」归属时用的标签键。
///
/// 与抓取配置里那个 `job` 不是同一件事：`job` 是 Prometheus 起的名字，改一次
/// scrape config 就换了；这个值是进程自己被起的方式（`COGNEVA_DEPLOYMENT_NAME`），
/// 滚动更新不会变。同一个二进制跑成两个工作负载、各自一个 ServiceAccount 时，
/// 只有这个标签能说出响的是哪一个。
pub const LABEL_DEPLOYMENT: &str = "deployment";

/// The series name the held-out reading is published under.
///
/// It is declared here rather than in the registry: the reading is rendered
/// into the scrape body, and a name that only ever reaches the store through
/// `record_*` has no business being in a list of writable names — the registry's
/// completeness is what the reading itself is computed from.
pub const UNPRODUCED_SERIES_METRIC: &str = "cogneva_metric_held_without_producer";

/// The series name that says the reading above could not be computed.
///
/// Declared here for the same reason, and separate from it for the opposite
/// one: a reader has to be able to tell an empty answer from a missing one, and
/// one series cannot carry both.
pub const UNREADABLE_HELD_METRIC: &str = "cogneva_metric_held_unreadable";

/// The series name the count of registered observables is published under.
///
/// Declared here for the same reason as the two above -- it reaches the scrape
/// body rather than the store, so the registry, which lists the names a
/// `record_*` call can write, is not where it belongs. It is a constant rather
/// than a literal inside the format string for a second reason: a name spelled
/// only inside a literal the producer builds is invisible to any census that
/// reads declarations, so it is a reading on the wire that no gate can name.
pub const OBSERVABLES_REGISTERED_METRIC: &str = "cogneva_observables_registered";

/// How many store reads one scrape may have in flight at once.
///
/// The bound is owned by the contract crate: it is what the batch read's
/// default implementation holds in flight, and the exposition's fallback read
/// has to obey the same bound or a store that cannot answer in one pass would
/// be read harder than one that can.
const BACKEND_READ_CONCURRENCY: usize = cog_core::METRIC_BATCH_READ_CONCURRENCY;

/// A label value with the three characters the text format reserves escaped.
///
/// The values are series names, which are declared in this crate's own registry
/// when all is well — but the whole point of this reading is the case where a
/// name is *not* theirs, so it is text from the store and has to be escaped
/// like any other: a stored name carrying a quote or a newline would otherwise
/// split one series into two lines and the scrape would be malformed.
fn escape_label_value(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            _ => escaped.push(c),
        }
    }
    escaped
}

/// Ask the store one question per name, a bounded number of them at a time.
///
/// Answers come back in the order the names arrived, not the order they
/// finished: the body is read as a diff between two scrapes, and a fan-out that
/// let completion order decide would rewrite the whole page every interval and
/// make the one line that changed impossible to see.
async fn read_each_name<T, R, F>(
    names: Vec<String>,
    read: F,
) -> Vec<(String, cog_core::SFResult<T>)>
where
    R: std::future::Future<Output = cog_core::SFResult<T>>,
    F: Fn(String) -> R,
{
    use futures::stream::StreamExt as _;
    futures::stream::iter(names)
        .map(|name| {
            let answer = read(name.clone());
            async move { (name, answer.await) }
        })
        .buffered(BACKEND_READ_CONCURRENCY)
        .collect()
        .await
}

/// Render every series the backend holds, in Prometheus text format.
///
/// Takes the backend rather than the gateway state so the rendering can be
/// exercised against an in-memory backend — this function is where the
/// producer surface and the exposition have to agree, and an agreement nothing
/// tests is the kind that drifts.
async fn render_backend_metrics(mb: &dyn cog_core::MetricsBackend) -> String {
    let mut body = String::new();
    let mut held: Vec<String> = Vec::new();
    let mut read_ok = true;

    // Nothing here is read over a window. Each kind is read as the observation
    // state a scrape needs: counters and histograms as their cumulations, so
    // `rate()` and `histogram_quantile()` have a monotonic series to
    // difference, and gauges as their newest sample per label set. How far back
    // a reader looks is the reader's decision — Prometheus holds one in its own
    // scrape interval — and a window chosen here would be this exporter making
    // that decision for every reader at once.
    //
    // Each kind is read in one pass: a store-backed backend answers the whole
    // table in a single query, where a name-by-name read is one round trip per
    // family against the same database the application is using — a scrape
    // whose cost grows with the number of families and whose latency lands on
    // the shared connection pool. The body is diffed by readers and compared by
    // tests, so each batch is ordered by name.
    //
    // A backend that cannot answer in one pass falls back to the per-name read
    // it always had; the fallback keeps the documented names when even listing
    // fails, so a partially readable store still renders what it can.
    match mb.counter_totals_all().await {
        Ok(groups) => {
            for (name, samples) in groups {
                if cog_core::is_retired_metric(&name) {
                    continue;
                }
                held.push(name.clone());
                body.push_str(&prometheus_render::render_counters(
                    &name,
                    &cog_core::metric_help_text(cog_core::MetricType::Counter, &name),
                    &samples,
                ));
            }
        }
        Err(e) => {
            tracing::warn!(
                "Failed to read counter totals in one pass, falling back to per-name reads: {e}"
            );
            read_ok = false;
            let (counter_names, counter_read) =
                listed_metric_names(mb, cog_core::MetricType::Counter).await;
            read_ok &= counter_read;
            let counter_answers = read_each_name(counter_names, |name| async move {
                mb.query_counter_totals(&name).await
            })
            .await;
            for (name, answer) in counter_answers {
                held.push(name.clone());
                match answer {
                    Ok(samples) => {
                        body.push_str(&prometheus_render::render_counters(
                            &name,
                            &cog_core::metric_help_text(cog_core::MetricType::Counter, &name),
                            &samples,
                        ));
                    }
                    Err(e) => {
                        tracing::warn!("Failed to query counter {}: {}", name, e);
                    }
                }
            }
        }
    }

    match mb.histogram_totals_all().await {
        Ok(groups) => {
            for (name, samples) in groups {
                if cog_core::is_retired_metric(&name) {
                    continue;
                }
                held.push(name.clone());
                body.push_str(&prometheus_render::render_histograms(
                    &name,
                    &cog_core::metric_help_text(cog_core::MetricType::Histogram, &name),
                    &samples,
                ));
            }
        }
        Err(e) => {
            tracing::warn!(
                "Failed to read histogram totals in one pass, falling back to per-name reads: {e}"
            );
            read_ok = false;
            let (histogram_names, histogram_read) =
                listed_metric_names(mb, cog_core::MetricType::Histogram).await;
            read_ok &= histogram_read;
            let histogram_answers = read_each_name(histogram_names, |name| async move {
                mb.query_histogram_totals(&name).await
            })
            .await;
            for (name, answer) in histogram_answers {
                held.push(name.clone());
                match answer {
                    Ok(samples) => {
                        body.push_str(&prometheus_render::render_histograms(
                            &name,
                            &cog_core::metric_help_text(cog_core::MetricType::Histogram, &name),
                            &samples,
                        ));
                    }
                    Err(e) => {
                        tracing::warn!("Failed to query histogram {}: {}", name, e);
                    }
                }
            }
        }
    }

    match mb.gauge_latest_all().await {
        Ok(groups) => {
            for (name, samples) in groups {
                if cog_core::is_retired_metric(&name) {
                    continue;
                }
                held.push(name.clone());
                body.push_str(&prometheus_render::render_gauges(
                    &name,
                    &cog_core::metric_help_text(cog_core::MetricType::Gauge, &name),
                    &samples,
                ));
            }
        }
        Err(e) => {
            tracing::warn!(
                "Failed to read gauge latests in one pass, falling back to per-name reads: {e}"
            );
            read_ok = false;
            let (gauge_names, gauge_read) =
                listed_metric_names(mb, cog_core::MetricType::Gauge).await;
            read_ok &= gauge_read;
            let gauge_answers = read_each_name(gauge_names, |name| async move {
                mb.query_gauge_latest(&name).await
            })
            .await;
            for (name, answer) in gauge_answers {
                held.push(name.clone());
                match answer {
                    Ok(samples) => {
                        body.push_str(&prometheus_render::render_gauges(
                            &name,
                            &cog_core::metric_help_text(cog_core::MetricType::Gauge, &name),
                            &samples,
                        ));
                    }
                    Err(e) => {
                        tracing::warn!("Failed to query gauge {}: {}", name, e);
                    }
                }
            }
        }
    }

    body.push_str(&render_held_series_readings(&held, read_ok));

    // Declare what the `_total` series mean. The scrape side versions
    // independently of this binary, so the declaration has to travel in the
    // body; without it a scraper has to assume the older windowed reading and
    // its rate math silently stops matching what this body produced. It goes in
    // front so a reader meets it before the series it describes, and only into a
    // body that already has series: a body carrying nothing but this comment
    // would stop being empty, and emptiness is what tells the caller the
    // endpoint has nothing to serve.
    if !body.is_empty() {
        body.insert_str(
            0,
            &format!("{}\n", cog_core::cumulative_semantics_declaration()),
        );
    }

    body
}

/// Prometheus metrics endpoint — serves memory operation counters,
/// latency histograms, and task operation counters from the MetricsBackend
/// in text format, plus prometheus registry metrics from MetricsExporter.
/// 一个观察者 panic，不能把整页指标一起带走。
///
/// 旧实现直接 `await` 那个按维度扇出的采集：任何一个 observable panic，栈就一路
/// 展开到 handler 之外，抓取拿到 500，其余所有 observable 的读数在这一次抓取里
/// 一起消失。而且它自己不会恢复——当 panic 发生在被缓存并共享的 future 里
/// （`futures_util::future::Shared` 会把内层 future 标成 POISONED，之后每次 poll
/// 都重新 panic），同一个 observable 会在每一次后续抓取里继续 panic，直到进程重启。
/// 2026-10-26 实测就是这样：`/metrics` 从 16:53:57Z 起一直 500。
///
/// 所以每个 observable 各自包一层 `catch_unwind`。panic 掉的那个按它声明的维度
/// 记进日志——契约里没有名字，声明的维度就是它唯一的身份。
///
/// One observable may hold half of the request's answer deadline, never less
/// than a second. The deadline is the runtime setting
/// `gateway.request_timeout_secs`, so a deployment that widens or narrows the
/// request window moves this bound with it instead of pinning a second,
/// independently edited number here. Halving leaves the rest of the page room
/// to answer before the cover closes; the one-second floor keeps a very short
/// window from cancelling every reader before it starts.
fn observable_collect_timeout(request_timeout: std::time::Duration) -> std::time::Duration {
    (request_timeout / 2).max(std::time::Duration::from_secs(1))
}

async fn collect_observables_isolated(
    observables: &[Arc<dyn cog_core::Observable>],
    dimensions: &[String],
    request_timeout: std::time::Duration,
) -> Vec<cog_core::RawMetric> {
    use futures::stream::StreamExt as _;
    use futures::FutureExt as _;
    let per_observable_timeout = observable_collect_timeout(request_timeout);
    // The observables are independent readers, so the sweep runs them side by
    // side under the same bound the store reads use: one slow reader (a query
    // behind the shared pool, a walk over a volume) otherwise adds its whole
    // latency to every other reader's, and the scrape's cost becomes the sum
    // of everything the process measures. `buffered` instead of
    // `buffer_unordered` keeps the page's series order stable, which the tests
    // here compare byte for byte.
    // The stream walks indices and clones the Arc inside the closure: an item
    // that carried a reference into the closure made the closure higher-ranked
    // over that reference's lifetime, and the stream's `map` then cannot
    // satisfy it inside an axum handler whose future must not borrow from the
    // caller.
    let collected: Vec<Vec<cog_core::RawMetric>> =
        futures::stream::iter(0..observables.len())
            .map(|index| {
                let observable = Arc::clone(&observables[index]);
                async move {
                    // 先取维度再采集：采集 panic 之后照样要能说出是哪一个。
                    let declared: Vec<String> = observable
                        .available_dimensions()
                        .into_iter()
                        .map(|spec| spec.name)
                        .collect();
                    let one = std::slice::from_ref(&observable);
                    // wall: 等=一个 observable 的采集 / 等不到=只跳过它，页面继续 / 续跑=能，下一次抓取重新开始
                    match std::panic::AssertUnwindSafe(tokio::time::timeout(
                        per_observable_timeout,
                        cog_core::collect_metrics_for_dimensions(one, dimensions),
                    ))
                    .catch_unwind()
                    .await
                    {
                        Ok(Ok(metrics)) => metrics,
                        Ok(Err(_elapsed)) => {
                            tracing::warn!(
                                index,
                                declared = ?declared,
                                timeout_secs = per_observable_timeout.as_secs(),
                                "observable timed out while collecting metrics; serving the rest of the page"
                            );
                            Vec::new()
                        }
                        Err(payload) => {
                            tracing::warn!(
                                index,
                                declared = ?declared,
                                panic = %panic_message(payload.as_ref()),
                                "observable panicked while collecting metrics; serving the rest of the page"
                            );
                            Vec::new()
                        }
                    }
                }
            })
            .buffered(cog_core::METRIC_BATCH_READ_CONCURRENCY)
            .collect()
            .await;
    collected.into_iter().flatten().collect()
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&'static str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic payload".to_string()
    }
}

async fn prometheus_metrics_handler(State(state): State<Arc<GatewayState>>) -> Response {
    let mut body = String::new();

    // Serve MetricsBackend time-series metrics if available
    if let Some(mb) = state.metrics_backend.as_ref() {
        body.push_str(&render_backend_metrics(&**mb).await);
    }

    // Append prometheus registry metrics from MetricsExporter if available
    if let Some(exporter) = state.metrics_exporter.as_ref() {
        match exporter.encode() {
            Ok(encoded) => {
                if let Ok(text) = String::from_utf8(encoded) {
                    if !text.trim().is_empty() {
                        if !body.is_empty() {
                            body.push('\n');
                        }
                        body.push_str(&text);
                    }
                }
            }
            Err(e) => {
                tracing::warn!("Failed to encode prometheus metrics: {}", e);
            }
        }
    }

    // Pull each configured dimension from the registered observables so their
    // rollups reach Prometheus alongside backend counters. The set is config,
    // not a literal: an observable answers only the dimensions it branches on,
    // so a dimension left out here is a metric that is counted and exported by
    // nobody, with nothing failing to say so.
    let request_timeout = std::time::Duration::from_secs(
        state
            .request_timeout_secs
            .load(std::sync::atomic::Ordering::Relaxed),
    );
    let observable_metrics = collect_observables_isolated(
        &state.observables,
        &state.metrics_dimensions,
        request_timeout,
    )
    .await;
    if !observable_metrics.is_empty() {
        if !body.is_empty() {
            body.push('\n');
        }
        body.push_str(&prometheus_render::render_raw_metrics(&observable_metrics));
    }

    // 项目控制回路的读数。它不经过 `state.observables`：`readings()` 是进程级
    // 单例，计数在哪一进程里发生就在哪一进程里被读，接线是隐式的、不会漏。
    // 只有安全网关读它时，主网关这一侧的拒绝数在读数面上不存在——而那正是一
    // 个部署最想知道的「请求被谁拦下了」。
    match cog_core::Observable::collect_metrics(project_control::readings().as_ref(), "").await {
        Ok(readings) if !readings.is_empty() => {
            if !body.is_empty() {
                body.push('\n');
            }
            body.push_str(&prometheus_render::render_raw_metrics(&readings));
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, "project control readings unavailable this scrape"),
    }

    // 审计出口的三个计数。与上面同一种接线：进程级单例，装配处只有一处。
    // 「写不进去」与「压根没接上」分成两条序列，因为修法不同——一个查库，一个查装配。
    let audit_readings = project_audit::readings();
    if !audit_readings.is_empty() {
        if !body.is_empty() {
            body.push('\n');
        }
        body.push_str(&prometheus_render::render_raw_metrics(&audit_readings));
    }

    // 意图入口的三个计数：进来多少句、其中几句没落成、这台进程有没有落点。
    // 与审计出口同一种接线（进程级单例、装配处一处），理由也相同。
    let intent_readings = intent::readings();
    if !intent_readings.is_empty() {
        if !body.is_empty() {
            body.push('\n');
        }
        body.push_str(&prometheus_render::render_raw_metrics(&intent_readings));
    }

    // 设计文档写回被拒绝的提案，按原因分开计数。
    let writeback_rejections = cog_core::contract::event_doc_sync::rejection_readings();
    if !writeback_rejections.is_empty() {
        if !body.is_empty() {
            body.push('\n');
        }
        body.push_str(&prometheus_render::render_raw_metrics(
            &writeback_rejections,
        ));
    }

    // 宿主回写器最近一次失败的读数：计数与距上次失败的时间。只有真的记过
    // 失败才出序列，没记过不是「量到零次」。
    let now = chrono::Utc::now();
    let writeback_failures = cog_core::contract::event_doc_sync::writeback_failure_readings(
        cog_core::contract::event_doc_sync::read_design_doc_writeback_failure().as_ref(),
        now,
    );
    if !writeback_failures.is_empty() {
        if !body.is_empty() {
            body.push('\n');
        }
        body.push_str(&prometheus_render::render_raw_metrics(&writeback_failures));
    }

    // 等待文档投影的生命周期读数：待处理提案数、最老等待时长与回写器心跳年龄。
    // 读不到提案表或心跳时不出对应序列——缺席是「量不到」，不是零。
    if let Some(reader) = state.design_doc_status.as_ref() {
        match reader.pending_writebacks().await {
            Ok(pending) => {
                let now = chrono::Utc::now();
                let readings = cog_core::contract::event_doc_sync::writeback_wait_readings(
                    &pending,
                    now,
                    cog_core::contract::event_doc_sync::design_doc_writeback_heartbeat_age_seconds(
                        now,
                    ),
                );
                if !body.is_empty() {
                    body.push('\n');
                }
                body.push_str(&prometheus_render::render_raw_metrics(&readings));
            }
            Err(e) => tracing::warn!(
                error = %e,
                "pending design-document writebacks unavailable this scrape"
            ),
        }
    }

    // Self-observation: registry 按静态 TypeId 登记服务，某个 observable 若
    // 以具体类型注册就对这里不可见，指标静默消失。暴露注册数量让告警面
    // 能发现"指标缺席"本身，而不是等人工察觉。
    if !body.is_empty() {
        let name = OBSERVABLES_REGISTERED_METRIC;
        body.push_str(&format!(
            "\n# HELP {name} Observable services visible to the metrics endpoint\n\
             # TYPE {name} gauge\n"
        ));
        body.push_str(&format!("{name} {}\n", state.observables.len()));
    }

    if body.is_empty() {
        return (StatusCode::SERVICE_UNAVAILABLE, "metrics backend disabled").into_response();
    }

    (
        StatusCode::OK,
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4",
        )],
        body,
    )
        .into_response()
}

async fn health_check() -> impl IntoResponse {
    "OK"
}

async fn liveness_check() -> impl IntoResponse {
    "OK"
}

async fn readiness_check(State(state): State<Arc<GatewayState>>) -> Response {
    // If memory backend is configured, verify it is accessible.
    if let Some(ref backend) = state.memory_backend {
        if let Err(e) = backend.health_check().await {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"status": "not_ready", "component": "memory_backend", "error": e.to_string()})),
            )
                .into_response();
        }
    }

    // If metrics backend is configured, verify it is accessible.
    if let Some(ref backend) = state.metrics_backend {
        if let Err(e) = backend.health_check().await {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"status": "not_ready", "component": "metrics_backend", "error": e.to_string()})),
            )
                .into_response();
        }
    }

    (StatusCode::OK, Json(json!({"status": "ready"}))).into_response()
}

/// Parse query string into a HashMap of key-value pairs.
///
/// The values are handed to callers that use them as credentials and as
/// identifiers (`?token=` on the WebSocket upgrade is one), so `%XX` escapes
/// are decoded here: a client that percent-encodes its token, as RFC 3986
/// says it may, would otherwise have it verified percent-encoded, and that
/// fails as a bad token rather than as a bad encoding.
///
/// `+` is left as written: it is a literal in a JWT and in every other
/// value this is called with, not the space it means in a form body.
fn parse_query_params(query: &str) -> HashMap<String, String> {
    let mut params = HashMap::new();
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            params.insert(percent_decode(k), percent_decode(v));
        }
    }
    params
}

/// Decode the `%XX` escapes in one query-string component.
///
/// A malformed escape (`%` with no two hexadecimal digits behind it) is kept
/// as written rather than dropped or truncated: the answer a caller gives
/// about a bad credential has to be about the credential it was handed.
fn percent_decode(component: &str) -> String {
    let bytes = component.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let Some(byte) = percent_decode_escape(bytes[index + 1], bytes[index + 2]) {
                decoded.push(byte);
                index += 3;
                continue;
            }
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// The byte two hexadecimal digits spell, or `None` when either is not one.
fn percent_decode_escape(high: u8, low: u8) -> Option<u8> {
    Some((percent_decode_digit(high)? << 4) | percent_decode_digit(low)?)
}

/// The value of one hexadecimal digit, or `None` when the byte is not one.
fn percent_decode_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<GatewayState>>,
    req: Request,
) -> Response {
    // WebSocket auth: prefer query-param token (mobile clients), fall back
    // to Authorization header.
    let query = req.uri().query().unwrap_or("");
    let query_params = parse_query_params(query);

    let token = query_params.get("token").cloned().or_else(|| {
        req.headers()
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|h| h.to_str().ok())
            .and_then(|auth| {
                let parts: Vec<&str> = auth.splitn(2, ' ').collect();
                if parts.len() == 2 && parts[0].eq_ignore_ascii_case("bearer") {
                    Some(parts[1].to_string())
                } else {
                    None
                }
            })
    });

    let Some(token) = token else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "missing_token", "message": "JWT token required"})),
        )
            .into_response();
    };

    let claims = match state.jwt_manager.verify_token(&token).await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("WebSocket JWT verification failed: {}", e);
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error": "invalid_token", "message": "JWT token invalid or expired"})),
            )
                .into_response();
        }
    };

    let user_id = claims.sub;

    // Extract device params per spec section 1.3
    let device_id = query_params.get("device_id").cloned();
    let platform = query_params.get("platform").cloned();
    let app_version = query_params.get("app_version").cloned();

    // Extract or propagate distributed tracing context from headers.
    let headers: HashMap<String, String> = req
        .headers()
        .iter()
        .filter_map(|(k, v)| Some((k.as_str().to_lowercase(), v.to_str().ok()?.to_string())))
        .collect();
    let trace_ctx = TraceContext::from_headers(&headers).unwrap_or_else(TraceContext::generate);

    ws.on_upgrade(move |socket| {
        websocket::handle_socket(
            socket,
            state,
            user_id,
            device_id,
            platform,
            app_version,
            trace_ctx,
        )
    })
    .into_response()
}

/// 查询配额信息。
async fn quota_info_handler(State(state): State<Arc<GatewayState>>) -> Response {
    let remaining = state.quota_manager.get_remaining("anonymous").await;
    (StatusCode::OK, Json(json!({ "remaining": remaining }))).into_response()
}

/// 查询个人剩余配额。
async fn quota_remaining_handler(
    State(state): State<Arc<GatewayState>>,
    request: Request,
) -> Response {
    let user_id = request
        .extensions()
        .get::<String>()
        .cloned()
        .unwrap_or_else(|| "anonymous".to_string());

    let remaining = state.quota_manager.get_remaining(&user_id).await;
    (
        StatusCode::OK,
        Json(json!({ "user_id": user_id, "remaining": remaining })),
    )
        .into_response()
}

/// 查询个人配额使用汇总。
/// 返回字段：
/// - `user_id`, `remaining`, `used_today`, `total_quota` — 单用户视角的传统字段。
/// - `hierarchy` — 仅在 `hierarchy_manager` 可用且查询参数提供任意一个父级
///   作用域 (`workspace_id` / `team_id` / `organization_id`) 时返回。包含 5
///   级配额评估结果（`allowed` / `warnings` / `blocked_by` / `scopes`）。
async fn quota_usage_handler(
    State(state): State<Arc<GatewayState>>,
    axum::extract::Query(params): axum::extract::Query<QuotaUsageQuery>,
    request: Request,
) -> Response {
    let user_id = request
        .extensions()
        .get::<String>()
        .cloned()
        .unwrap_or_else(|| "anonymous".to_string());

    let summary = state.quota_manager.get_user_summary(&user_id).await;
    // 没人声明过的格子读到「没有上限」（`QuotaLimits::unlimited`）。这一面对
    // 它写 `null` 而不是把 `u64::MAX` 印出去：没有上限就没有「还剩多少」，而
    // 一个十八位整数在读数面上与「额度真的这么多」同形。
    let unlimited = summary.total_quota == u64::MAX;
    let mut body = serde_json::json!({
        "user_id": user_id,
        "remaining": if unlimited { None } else { Some(summary.remaining) },
        "used_today": summary.used_today,
        "total_quota": if unlimited { None } else { Some(summary.total_quota) },
    });

    if let Some(hier) = state.hierarchy_manager.as_ref() {
        let ctx = cog_core::QuotaContext {
            user_id: Some(user_id.clone()),
            workspace_id: params.workspace_id.clone(),
            team_id: params.team_id.clone(),
            organization_id: params.organization_id.clone(),
            global_id: params.global_id.clone(),
        };
        let decision = hier.check(&ctx, 0).await;
        if let Some(obj) = body.as_object_mut() {
            obj.insert(
                "hierarchy".to_string(),
                serde_json::to_value(&decision).unwrap_or(serde_json::json!(null)),
            );
        }
    }

    (StatusCode::OK, Json(body)).into_response()
}

/// Query parameters for [`quota_usage_handler`]. Any subset may be supplied;
/// scopes whose id is `None` are skipped during the cascade walk.
#[derive(Debug, Default, serde::Deserialize)]
struct QuotaUsageQuery {
    #[serde(default)]
    workspace_id: Option<String>,
    #[serde(default)]
    team_id: Option<String>,
    #[serde(default)]
    organization_id: Option<String>,
    #[serde(default)]
    global_id: Option<String>,
}

/// 充值配额（用户或工作空间）。
#[derive(Debug, serde::Deserialize)]
struct RechargePayload {
    target_type: String, // "user" | "workspace"
    target_id: String,
    tokens: u64,
    #[serde(default)]
    valid_until: Option<chrono::DateTime<chrono::Utc>>,
}

async fn quota_recharge_handler(
    State(state): State<Arc<GatewayState>>,
    Json(payload): Json<RechargePayload>,
) -> Response {
    let result = match payload.target_type.as_str() {
        "user" => {
            state
                .quota_manager
                .recharge(&payload.target_id, payload.tokens, payload.valid_until)
                .await
        }
        "workspace" => {
            state
                .quota_manager
                .recharge_workspace(&payload.target_id, payload.tokens, payload.valid_until)
                .await
        }
        other => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "invalid_target_type",
                    "message": format!("target_type must be 'user' or 'workspace', got: {}", other)
                })),
            )
                .into_response();
        }
    };

    match result {
        Ok(()) => (
            StatusCode::OK,
            Json(json!({
                "target_type": payload.target_type,
                "target_id": payload.target_id,
                "tokens_added": payload.tokens,
                "status": "success"
            })),
        )
            .into_response(),
        // 抬一个没人声明过的格子是调用方的问题，不是服务端故障：配额实现把
        // 「先声明一对上限」这一种拒绝报成 `Validation`，照 400 答，调用方才
        // 知道该改什么；`Internal` 仍是服务端故障。
        Err(cog_core::SFError::Validation(message)) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid_argument", "message": message})),
        )
            .into_response(),
        Err(e) => {
            tracing::warn!("Quota recharge failed: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "recharge_failed", "message": e.to_string()})),
            )
                .into_response()
        }
    }
}

/// 查询工作空间配额信息。
async fn quota_workspace_handler(
    State(state): State<Arc<GatewayState>>,
    axum::extract::Path(workspace_id): axum::extract::Path<String>,
) -> Response {
    let summary = state
        .quota_manager
        .get_workspace_summary(&workspace_id)
        .await;
    // 与个人那一面同一条：没人声明过的格子没有上限，就报 `null`，不把
    // `u64::MAX` 印成「额度真的这么多」。
    let unlimited = summary.total_quota == u64::MAX;
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "workspace_id": workspace_id,
            "remaining": if unlimited { None } else { Some(summary.remaining) },
            "used_today": summary.used_today,
            "total_quota": if unlimited { None } else { Some(summary.total_quota) },
        })),
    )
        .into_response()
}

/// 一格的日上限：声明的那一对，和这一格今天的计数。
///
/// 只有一对数，因为检查面只用一对：声明的。没人声明的格子不拿默认值去判任何人
/// ——默认值只决定这一格**读**成多少，判定不读它——所以「生效的那一对」与
/// 「声明的那一对」现在是同一个事实，留着两个字段就是同一件事的两处记录，
/// 第一次有人只改一处就开始说谎。
#[derive(Debug, serde::Serialize)]
struct QuotaLimitsResponse {
    scope: String,
    target_id: String,
    /// 有人为这一格写过的那一对；`null` 表示没人声明过，这一格不拦任何人。
    limits: Option<cog_core::QuotaLimits>,
    /// 这一格今天的计数器读数。计数器由记账方推进，读数本身不区分
    /// 「没人用」与「没人记」。只有人与工作空间两格有记账方；其余三级这个数
    /// 永远是 0，读它的人要配合 `enforced` 才知道那是「没人花」还是「没人记」。
    used_today: u64,
    /// 声明的上限减今天花销；没人声明过上限的格子是 `None`——没有上限，也就
    /// 没有「还剩多少」。
    remaining: Option<u64>,
    /// 这一级的上限写下来之后，有没有一条路径会真的拒一发。
    ///
    /// `false` 的三级（团队、组织、全局）没有任何一处能把一次调用归到它们名下
    /// ——任务图只有工作区，代理路径也不会从请求里猜调用方属于哪个团队。写在那
    /// 里的上限永远不会被读到，所以写入面直接拒绝；读面把它标出来，让已经存在
    /// 的覆盖不至于读起来像在生效。
    enforced: bool,
}

/// 全局那一格的名字。
///
/// 全局只有一个格子，所以它有一个固定名字而不是「调用方传什么就是什么」：判定的
/// 一侧读的就是这一个名字，写到一个别的 id 上的上限永远不会被读到——管理面会把它
/// 显示成「配过了」，花的钱越过它时没有任何一发被拒。读、写、清三面都拿它做校
/// 验，名字只有一个来源。
pub(crate) const GLOBAL_QUOTA_TARGET: &str = "platform";

/// 有执法路径的那几级，以及各自靠什么把一次调用归到它名下。
///
/// 返回 `Some` 的层级，上限写下来之后会在花销越过它时拒掉下一发；`None` 的
/// 层级写下来的只是一行永远没人读的配置。写入面、读面与测试都用这一个判断，
/// 三处各写一份的话，改了一处另两处就开始说谎。
fn scope_enforcement(scope: cog_core::QuotaScope) -> Option<&'static str> {
    match scope {
        // 代理路径按「调用方声明的属主，否则是这一发所在那次尝试的工号，再否则
        // 是任务提交人」判，与账本折叠花销用的是同一条解析。
        cog_core::QuotaScope::User => Some("the LLM proxy path judges the call's person"),
        // 代理路径按任务行上的 `workspace_id` 判：这一级的标识只有任务图知道。
        cog_core::QuotaScope::Workspace => {
            Some("the LLM proxy path judges the workspace of the task the call is made for")
        }
        // 全局这一级不需要归属字段：每一发都算在它名下，包括没有提交人、没有租户
        // 的后台工作——那些正是按人/按租户两级看不见的部分。投影把账本当天的
        // 总量写进这一个格子（`spend_total_since`），判定在每一发上调它，所以
        // 这一级的上限写下来是真的会被读到的。
        cog_core::QuotaScope::Global => {
            Some("every proxied call, attributed or not, is charged to the one global cell")
        }
        // 没有任何一处能把一次调用归到下面两级：任务图只有工作区，请求里也没有
        // 团队／组织字段。要开一级，先给它一个归属来源，再把它加到这里。
        cog_core::QuotaScope::Team | cog_core::QuotaScope::Organization => None,
    }
}

/// 全局那一格只认 [`GLOBAL_QUOTA_TARGET`] 一个名字。
///
/// 写到别的 id 上的上限没人读；读到别的 id 上的格子会拿默认值冒充「这一格」的
/// 读数。两者都是「管理面说有、执法面没看」的形状，所以在入口就答 400，并点名
/// 那唯一合法的名字。
fn global_target_guard(
    scope: cog_core::QuotaScope,
    target_id: &str,
) -> Option<axum::response::Response> {
    if scope != cog_core::QuotaScope::Global || target_id == GLOBAL_QUOTA_TARGET {
        return None;
    }
    Some(
        (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "global_quota_target_is_fixed",
                "message": format!(
                    "the global ceiling is one cell named {GLOBAL_QUOTA_TARGET:?}; \
                     a ceiling written under {target_id:?} would never be read"
                ),
            })),
        )
            .into_response(),
    )
}

#[cfg(test)]
mod quota_scope_enforcement_tests {
    use super::*;

    /// 管理面接受的每一级，必须同时有一条判定路径与一条投影写者。
    ///
    /// 缺任何一条都是静默失效：只判不投，格子永远是 0，上限永远不会被撞；只投
    /// 不判，格子一路涨上去而没有任何一发被拒。判据读的是代理路径的源码而不是
    /// 一份名单——名单会和代码脱节，源码不会：删掉那条判定，这一格当场红。
    #[test]
    fn every_scope_the_write_path_accepts_is_judged_and_projected_on_the_proxy_path() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/security_gateway.rs");
        let text = std::fs::read_to_string(&path).expect("读得到代理路径的源码");
        // 测试替身里有同名调用，先切掉测试模块：那里证明不了生产路径怎么做。
        let production = text.split("\n#[cfg(test)]\nmod ").next().unwrap_or("");
        let squeezed: String = production.chars().filter(|c| !c.is_whitespace()).collect();

        for scope in cog_core::QuotaScope::cascade_order() {
            let variant = format!("{scope:?}");
            let accepted = scope_enforcement(scope).is_some();
            let judged = squeezed.contains(&format!("limits(cog_core::QuotaScope::{variant},"));
            let projected =
                squeezed.contains(&format!("set_used(cog_core::QuotaScope::{variant},"));
            assert_eq!(
                accepted, judged,
                "{scope:?}: 写入面接受的层级必须有一条判定路径，反之亦然（accepted={accepted} judged={judged}）"
            );
            assert_eq!(
                accepted, projected,
                "{scope:?}: 有判定的层级必须也有投影写者——只判不投，格子永远是 0，上限永远不会被撞"
            );
        }
    }
}

/// 上限的写入载体。
///
/// 两个字段都必填：只写上限的一半会让另一半悄悄沿用旧值，而写上限的人
/// 想的是一整对。
#[derive(Debug, serde::Deserialize)]
struct QuotaLimitsPayload {
    soft_limit: u64,
    hard_limit: u64,
}

/// 认不出的层级名是 400，不是某一级：把它读成用户级就会把一个人的上限
/// 写到所有人身上。报错里点名这一版认识的几个名字。
///
/// 错误按 `Box` 上抛：一个已经铺开的响应体在栈上超过一百字节，按值穿过
/// 每一层只是把它搬几次；分配只发生在出错那一支，正当路径一次都不付。
fn parse_quota_scope(raw: &str) -> Result<cog_core::QuotaScope, Box<Response>> {
    cog_core::QuotaScope::parse(raw).ok_or_else(|| {
        let declared: Vec<&str> = cog_core::QuotaScope::cascade_order()
            .iter()
            .map(|scope| scope.as_str())
            .collect();
        Box::new(
            (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "unknown_quota_scope",
                    "message": format!(
                        "unknown quota scope {raw:?}; declared scopes are {}",
                        declared.join(", ")
                    ),
                })),
            )
                .into_response(),
        )
    })
}

/// 只给某一级填空的上下文：五级里其余几格留空，检查就只走这一格。
fn quota_context_for(scope: cog_core::QuotaScope, target_id: &str) -> cog_core::QuotaContext {
    let mut ctx = cog_core::QuotaContext::default();
    let slot = match scope {
        cog_core::QuotaScope::User => &mut ctx.user_id,
        cog_core::QuotaScope::Workspace => &mut ctx.workspace_id,
        cog_core::QuotaScope::Team => &mut ctx.team_id,
        cog_core::QuotaScope::Organization => &mut ctx.organization_id,
        cog_core::QuotaScope::Global => &mut ctx.global_id,
    };
    *slot = Some(target_id.to_string());
    ctx
}

/// 读一格的现状：声明的覆盖、生效的那一对、今天的计数。
async fn quota_limits_body(
    hierarchy: &std::sync::Arc<dyn cog_core::HierarchyManager>,
    scope: cog_core::QuotaScope,
    target_id: &str,
) -> Result<QuotaLimitsResponse, Box<Response>> {
    let limits = hierarchy
        .limits(scope, target_id)
        .await
        .map_err(|e| Box::new(quota_read_error(e.to_string())))?;
    let ctx = quota_context_for(scope, target_id);
    let decision = hierarchy.check(&ctx, 0).await;
    let status = decision.scopes.first();
    Ok(QuotaLimitsResponse {
        scope: scope.as_str().to_string(),
        target_id: target_id.to_string(),
        limits,
        used_today: status.map(|s| s.used_today).unwrap_or(0),
        // 没有声明过上限的格子没有「还剩多少」：算得出来（默认值减花销）的那个
        // 数从来不是判定的依据，报出来会读成「只剩这么点了」，而那一格其实
        // 谁也没拦。
        remaining: status.filter(|s| s.enforced).map(|s| s.remaining),
        enforced: scope_enforcement(scope).is_some(),
    })
}

fn quota_read_error(message: String) -> Response {
    tracing::warn!("Quota limits read failed: {}", message);
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error": "quota_limits_unreadable", "message": message})),
    )
        .into_response()
}

/// 没有分层限额管理器时，这一面答 503 而不是一个空表：空表读作「这一格
/// 没有上限」，而真相是「这个部署没有开限额」。
fn quota_hierarchy_missing() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({
            "error": "quota_hierarchy_not_configured",
            "message": "this deployment has no hierarchy quota manager, so no per-scope ceiling can be read or written",
        })),
    )
        .into_response()
}

/// 查询一格（人 / 工作空间 / 团队 / 组织 / 全局）的日上限。
async fn quota_limits_handler(
    State(state): State<Arc<GatewayState>>,
    axum::extract::Path((scope, target_id)): axum::extract::Path<(String, String)>,
) -> Response {
    let Some(hierarchy) = state.hierarchy_manager.as_ref() else {
        return quota_hierarchy_missing();
    };
    let scope = match parse_quota_scope(&scope) {
        Ok(scope) => scope,
        Err(response) => return *response,
    };
    if let Some(response) = global_target_guard(scope, &target_id) {
        return response;
    }
    match quota_limits_body(hierarchy, scope, &target_id).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(response) => *response,
    }
}

/// 写一格的日上限。写完读回同一条形状，所以调用方看到的是写进去的
/// 那个值——`soft` 高于 `hard` 时会被压到 `hard`，不压的话生效值会比
/// 声明值小，而读的人只会看见声明值。
///
/// 没有执法路径的那两级（团队、组织）拒写：一条永远不会被读到的上限，
/// 管理面会把它显示成「配过了」，花销越过它时却没有任何一发被拒——那是平台替
/// 属主做了一个自己兑现不了的承诺。拒绝里点名哪几级有执法路径，读面同时用
/// `enforced` 标出旧覆盖。
async fn quota_set_limits_handler(
    State(state): State<Arc<GatewayState>>,
    axum::extract::Path((scope, target_id)): axum::extract::Path<(String, String)>,
    Json(payload): Json<QuotaLimitsPayload>,
) -> Response {
    let Some(hierarchy) = state.hierarchy_manager.as_ref() else {
        return quota_hierarchy_missing();
    };
    let scope = match parse_quota_scope(&scope) {
        Ok(scope) => scope,
        Err(response) => return *response,
    };
    if let Some(response) = global_target_guard(scope, &target_id) {
        return response;
    }
    if scope_enforcement(scope).is_none() {
        return (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "quota_scope_not_enforced",
                "message": format!(
                    "no spend path attributes a call to scope {:?}; a ceiling written here would never be read. Enforced scopes: {}",
                    scope.as_str(),
                    cog_core::QuotaScope::cascade_order()
                        .into_iter()
                        .filter(|scope| scope_enforcement(*scope).is_some())
                        .map(|scope| scope.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            })),
        )
            .into_response();
    }
    let limits = cog_core::QuotaLimits::new(payload.soft_limit, payload.hard_limit);
    if let Err(e) = hierarchy.set_limits(scope, &target_id, limits).await {
        tracing::warn!("Quota limits write failed: {}", e);
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "quota_limits_unwritable", "message": e.to_string()})),
        )
            .into_response();
    }
    match quota_limits_body(hierarchy, scope, &target_id).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(response) => *response,
    }
}

/// 删掉一格的覆盖，让默认值重新生效。本来就没有覆盖不是错误：
/// 一次重试的请求本来就会走到这里。
async fn quota_clear_limits_handler(
    State(state): State<Arc<GatewayState>>,
    axum::extract::Path((scope, target_id)): axum::extract::Path<(String, String)>,
) -> Response {
    let Some(hierarchy) = state.hierarchy_manager.as_ref() else {
        return quota_hierarchy_missing();
    };
    let scope = match parse_quota_scope(&scope) {
        Ok(scope) => scope,
        Err(response) => return *response,
    };
    if let Some(response) = global_target_guard(scope, &target_id) {
        return response;
    }
    if let Err(e) = hierarchy.clear_limits(scope, &target_id).await {
        tracing::warn!("Quota limits clear failed: {}", e);
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "quota_limits_unclearable", "message": e.to_string()})),
        )
            .into_response();
    }
    match quota_limits_body(hierarchy, scope, &target_id).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(response) => *response,
    }
}

/// 一次 HTTP 请求的应答期限。
///
/// 这**不是**对活儿的判词：处理这枚请求的活（一次构建、一次滚动）在期限之后仍会自己
/// 走完，只是这一头没有人在等它的回应了。所以它是一条覆盖，上限由
/// `request_timeout_secs`（运维可调）给——理由是网关不能把一条永远不回话的连接留在
/// 客户端手里，而不是「这件事该停了」。而「这件活该不该停」由
/// [`cog_core::declared_wall`] 那一侧按实测的动静判；把期限写进活儿本身，就是把钟
/// 变成判词，那正是这条控制律要拆掉的东西。
///
/// 两处 router 共用这一条：正文上限、压缩、追踪两套各挂一次，各自抄一遍分支时改
/// 一处不会报错，另一处会继续用旧的处置（比如不再回 408，而把连接挂住）。
fn answer_deadline(
    state: Arc<GatewayState>,
) -> impl Fn(Request, Next) -> std::pin::Pin<Box<dyn std::future::Future<Output = Response> + Send>>
       + Clone
       + Send
       + Sync {
    deadline_layer(move || {
        state
            .request_timeout_secs
            .load(std::sync::atomic::Ordering::Relaxed)
    })
}

/// The cover itself, with the deadline read from a closure so a test can set it
/// without building a whole [`GatewayState`].
///
/// 处理跑在一个自己的任务里，期限取消的是**等待**，不是处理。这不是细节：
/// 处理里会写库（`complete_task`/`fail_task`/`create_task` 这些 handler 直接在
/// 请求 future 里落事务），`timeout(.., next.run(req))` 把整个处理当被取消的那
/// 一支时，到期会把一个写到一半的事务连连接一起丢回池子——没有回滚时业务查询
/// 立刻撞见「挂起」的旧连接，工作区咨询锁也被带到下一次借用。2026-12-12 的两次
/// 台账写不进去查到的就是这条形状（网络黑洞是另一半）。`spawn` 之后到期只丢掉
/// 回应的等待者，处理照旧走完——与上面那行 wall 的「续跑=能」是同一条判据。
fn deadline_layer<F>(
    timeout_secs: F,
) -> impl Fn(Request, Next) -> std::pin::Pin<Box<dyn std::future::Future<Output = Response> + Send>>
       + Clone
       + Send
       + Sync
where
    F: Fn() -> u64 + Clone + Send + Sync + 'static,
{
    move |req: Request, next: Next| {
        let timeout_secs = timeout_secs.clone();
        Box::pin(async move {
            let timeout = std::time::Duration::from_secs(timeout_secs());
            let work = tokio::spawn(next.run(req));
            // wall: 等=一次请求的处理 / 等不到=按超时答复调用方 / 续跑=能，调用方重发
            match tokio::time::timeout(timeout, work).await {
                Ok(Ok(response)) => response,
                Ok(Err(_)) => {
                    // 处理里 panic 了。spawn 之后 panic 不再沿请求 future 冒泡，
                    // 在这里换成 500——不把「处理崩了」读成「请求成功」。
                    let mut response = Response::new(axum::body::Body::empty());
                    *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
                    response
                }
                Err(_) => {
                    let mut response = Response::new(axum::body::Body::empty());
                    *response.status_mut() = StatusCode::REQUEST_TIMEOUT;
                    response
                }
            }
        })
    }
}

#[cfg(test)]
mod answer_deadline_tests {
    use super::*;
    use tower::ServiceExt;

    fn slow_route(
        started: std::sync::Arc<tokio::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>>,
    ) -> Router {
        Router::new().route(
            "/api/v1/tasks/{id}",
            get(move || {
                let started = started.clone();
                async move {
                    // 比期限长：期限先到，处理还没写完。
                    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                    if let Some(tx) = started.lock().await.take() {
                        let _ = tx.send(());
                    }
                    "ok"
                }
            }),
        )
    }

    /// 期限到期只取消「等回应」，不取消处理本身。
    ///
    /// 处理照旧写完它要写的（这里用一条通知代表一次落库之后的那一步）：门后丢掉
    /// 请求 future 不能连写事务一起扔掉。这是 2026-12-12 台账被堵的形状之一
    /// （另一半是网络黑洞）：handler 直接在请求 future 里落库，到期取消把写到一半
    /// 的事务连连接一起丢回池子。
    #[tokio::test]
    async fn an_expired_deadline_stops_the_wait_not_the_work() {
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let started = std::sync::Arc::new(tokio::sync::Mutex::new(Some(done_tx)));
        let app = slow_route(started).layer(from_fn(deadline_layer(|| 0)));

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/tasks/test")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);

        tokio::time::timeout(std::time::Duration::from_secs(2), done_rx)
            .await
            .expect("处理本身必须在期限之后继续走完")
            .expect("处理走完的通知必须送出来");
    }

    /// 期限内的请求拿到的还是处理自己的回应——包一层自己的任务不改这条。
    #[tokio::test]
    async fn a_request_inside_the_deadline_keeps_its_response() {
        let app = Router::new()
            .route("/api/v1/tasks/{id}", get(|| async { "ok" }))
            .layer(from_fn(deadline_layer(|| 5)));
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/tasks/test")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }
}

/// Add common security headers to all responses.
async fn security_headers_middleware(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    headers.insert(
        header::HeaderName::from_static("x-content-type-options"),
        header::HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::HeaderName::from_static("x-frame-options"),
        header::HeaderValue::from_static("DENY"),
    );
    headers.insert(
        header::HeaderName::from_static("referrer-policy"),
        header::HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    response
}

// ─── Supervisor Status Handler ───

/// 巡检快照：报告跑不出来是 503，不是「四个都是 0」。
///
/// 折成默认报告，四格计数一起落到 0，读的人看到的是「四个没病」——与一轮
/// 查过、确实没有异常逐字同形，而这一页存在的理由就是让人看见异常。
async fn supervisor_status_handler(
    State(state): State<Arc<GatewayState>>,
) -> Result<Response, ApiError> {
    let Some(supervisor) = state.supervisor.as_ref() else {
        return Ok((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "supervisor not configured"})),
        )
            .into_response());
    };
    let report = crate::processes::health_report_from_reading(supervisor.run_health_pass().await)?;
    let snapshot = supervisor_status::SupervisorStatusSnapshot {
        cycle: state.supervisor_event_cache.cycle(),
        healthy_agents: report.healthy.len(),
        dead_agents: report.dead.len(),
        suspect_agents: report.suspect.len(),
        stuck_agents: report.stuck.len(),
        pending_handoffs: supervisor.autonomous_pending_count().await,
        scheduler_paused: supervisor.gate().is_paused(),
        // Read off the event channel, not the supervisor's mutex: that
        // mutex is on no trait method, and the only event carrying a
        // rebalance is `SupervisorEvent::Rebalance`. See
        // `SupervisorEventCache::last_plan_emitted_at`.
        last_plan_emitted_at: state.supervisor_event_cache.last_plan_emitted_at(),
        timestamp: chrono::Utc::now(),
    };
    Ok((StatusCode::OK, Json(snapshot)).into_response())
}

// ─── HookEngine Health Handler ───

async fn hooks_health_handler(State(state): State<Arc<GatewayState>>) -> Response {
    let mut tiers = serde_json::Map::new();

    // Tier 1: Redis (always present if hook_engine is configured)
    tiers.insert(
        "redis".to_string(),
        json!({"status": "unknown", "configured": state.hook_engine.is_some()}),
    );

    // Tier 2 & 3: We can't introspect deeply without adding methods to HookEngine,
    // but we can report whether the hook_engine and hook_archive are present.
    tiers.insert(
        "archive".to_string(),
        json!({"status": if state.hook_archive.is_some() { "up" } else { "disabled" }, "configured": state.hook_archive.is_some()}),
    );

    let overall = if state.hook_engine.is_some() {
        "up"
    } else {
        "down"
    };

    (
        StatusCode::OK,
        Json(json!({
            "overall": overall,
            "tiers": tiers,
            "timestamp": chrono::Utc::now().to_rfc3339(),
        })),
    )
        .into_response()
}

// ─── Supervisor Queue Stats Handler ───

/// 队列这一页的两格读数：死信几条、待办几条。
///
/// 两格都是「现在有多少活压着」。读失败折成 0，画出来正是一副排空了的队列——
/// 与真的没有活压着逐字同形，而这一页正是运维决定要不要清死信、要不要催派活
/// 的地方。读不出来是 503；读到了就是那个数。
async fn supervisor_queue_stats_handler(
    State(state): State<Arc<GatewayState>>,
) -> Result<Response, ApiError> {
    let Some(supervisor) = state.supervisor.as_ref() else {
        return Ok((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "supervisor not configured"})),
        )
            .into_response());
    };
    let pending_handoffs = supervisor.autonomous_pending_count().await;
    let retry_count = supervisor.autonomous_retry_count().await;
    let dlq_count =
        crate::processes::dlq_len_from_reading(supervisor.orchestrator_dlq_len().await)?;
    let ready_tasks = crate::tasks::task_rows_from_reading(
        state.orchestrator.get_ready_tasks_checked().await,
        "supervisor queue stats",
    )?
    .len();
    let stats = supervisor_control::QueueStats {
        pending_handoffs,
        retry_count,
        dlq_count,
        ready_tasks,
        cycle: state.supervisor_event_cache.cycle(),
        scale_recommendation: state.supervisor_event_cache.scale_recommendation(),
        timestamp: chrono::Utc::now(),
    };
    Ok((StatusCode::OK, Json(stats)).into_response())
}

// ─── Supervisor Gate Handler ───

async fn supervisor_gate_handler(State(state): State<Arc<GatewayState>>) -> Response {
    match state.supervisor {
        Some(ref supervisor) => {
            let status = supervisor_control::GateStatus {
                paused: supervisor.gate().is_paused(),
                timestamp: chrono::Utc::now(),
            };
            (StatusCode::OK, Json(status)).into_response()
        }
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "supervisor not configured"})),
        )
            .into_response(),
    }
}

async fn supervisor_gate_pause_handler(State(state): State<Arc<GatewayState>>) -> Response {
    match state.supervisor {
        Some(ref supervisor) => {
            let was_paused = supervisor.gate().pause();
            (
                StatusCode::OK,
                Json(json!({"paused": true, "was_already_paused": was_paused})),
            )
                .into_response()
        }
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "supervisor not configured"})),
        )
            .into_response(),
    }
}

async fn supervisor_gate_resume_handler(State(state): State<Arc<GatewayState>>) -> Response {
    match state.supervisor {
        Some(ref supervisor) => {
            let was_paused = supervisor.gate().resume();
            (
                StatusCode::OK,
                Json(json!({"paused": false, "was_paused": was_paused})),
            )
                .into_response()
        }
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "supervisor not configured"})),
        )
            .into_response(),
    }
}

// ─── Supervisor Control Plane Handler ───

async fn supervisor_control_plane_handler(State(state): State<Arc<GatewayState>>) -> Response {
    match state.supervisor {
        Some(ref supervisor) => {
            let url = supervisor.control_plane_url();
            let status = supervisor_control::ControlPlaneStatus {
                enabled: url.is_some(),
                last_report: None,
                last_success: None,
                endpoint: url,
            };
            (StatusCode::OK, Json(status)).into_response()
        }
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "supervisor not configured"})),
        )
            .into_response(),
    }
}

// ─── DLQ Retry Handler ───

#[derive(Debug, serde::Deserialize)]
struct DlqRetryPayload {
    task_id: String,
}

async fn dlq_retry_handler(
    State(state): State<Arc<GatewayState>>,
    Json(payload): Json<DlqRetryPayload>,
) -> Response {
    // First, attempt to replay from DLQ (remove it from DLQ if present).
    let replayed = match state.orchestrator.replay_dlq(&payload.task_id).await {
        Ok(r) => r,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "dlq_replay_failed", "message": e.to_string()})),
            )
                .into_response();
        }
    };

    // Then retry the task in the orchestrator.
    match state.orchestrator.retry_task(&payload.task_id).await {
        Ok(()) => (
            StatusCode::OK,
            Json(json!({
                "task_id": payload.task_id,
                "replayed_from_dlq": replayed,
                "status": "retried"
            })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "retry_failed", "message": e.to_string()})),
        )
            .into_response(),
    }
}

// ─── Backends Health Handler ───

async fn backends_health_handler(State(state): State<Arc<GatewayState>>) -> Response {
    match state.backend_health_probe {
        Some(ref probe) => {
            let matrix = probe.probe().await;
            (StatusCode::OK, Json(matrix)).into_response()
        }
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "backend health probe not configured"})),
        )
            .into_response(),
    }
}

// ─── Task Timeline Handler ───

async fn task_timeline_handler(
    State(state): State<Arc<GatewayState>>,
    Path(task_id): Path<String>,
) -> Result<Response, ApiError> {
    let Some(task) =
        crate::tasks::task_from_reading(state.orchestrator.get_task_checked(&task_id).await)?
    else {
        return Ok((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "task_not_found", "task_id": task_id})),
        )
            .into_response());
    };

    let mut milestones = Vec::new();

    milestones.push(json!({
        "event": "created",
        "timestamp": task.created_at.to_rfc3339(),
        "details": { "task_type": task.task_type }
    }));

    if let Some(started) = task.started_at {
        milestones.push(json!({
            "event": "started",
            "timestamp": started.to_rfc3339(),
            "details": {}
        }));
    }

    milestones.push(json!({
        "event": "status_changed",
        "timestamp": task.updated_at.to_rfc3339(),
        "details": { "status": task.status.as_str() }
    }));

    if let Some(ref error) = task.error {
        milestones.push(json!({
            "event": "failed",
            "timestamp": task.updated_at.to_rfc3339(),
            "details": { "error": error }
        }));
    }

    Ok((
        StatusCode::OK,
        Json(json!({
            "task_id": task_id,
            "milestones": milestones,
        })),
    )
        .into_response())
}

// ─── Agent Heartbeats Handler ───

async fn agent_heartbeats_handler(
    State(state): State<Arc<GatewayState>>,
    Path(agent_id): Path<String>,
) -> Response {
    match state.heartbeat_history {
        Some(ref registry) => {
            let history: Vec<heartbeat_history::HeartbeatHistoryEntry> = registry
                .get_heartbeat_history(&agent_id)
                .into_iter()
                .map(|record| heartbeat_history::HeartbeatHistoryEntry {
                    agent_id: record.agent_id,
                    timestamp: record.timestamp.to_rfc3339(),
                    status: record.status.as_str().to_string(),
                    load_score: record.load_score,
                    task_count: record.task_count,
                })
                .collect();
            (
                StatusCode::OK,
                Json(json!({
                    "agent_id": agent_id,
                    "count": history.len(),
                    "heartbeats": history,
                })),
            )
                .into_response()
        }
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "heartbeat_history source not configured"})),
        )
            .into_response(),
    }
}

// ─── Alerts Active Handler ───

/// Fold the durable alert rows into the process-local list so that one
/// question — what is firing right now — is answered by one predicate.
///
/// The two sources barely overlap: the in-memory store carries the
/// supervisor's own health events (agents unhealthy, resource alerts, dead
/// letters), while durable rows carry what production code persisted about
/// itself (orphaned decompositions, OOM-killed pods, over-declared volumes).
/// Serving only one of them hides the other's alerts from whoever asks.
///
/// Identity across the two is the rule name, which both sides derive from the
/// same string, and for a rule both carry the listing keeps exactly one entry.
/// Which one is decided by what the process-local entry actually holds, not by
/// which surface it came from:
///
/// * it names the agent, task or crew the condition belongs to — the durable
///   table has no columns for those, so the row cannot compete and keeping the
///   entry is the only way the listing gets them;
/// * it names none of the three, and then it is the poorer record on every
///   count. It is also the older one: an entry comes from an event the
///   supervisor raised on a transition, so it is a snapshot of that edge which
///   never updates, while the durable row is re-sighted by its producer every
///   cycle and carries `last_seen_at`. Keeping the snapshot answers "is this
///   still true?" with `None` and prints a sentence frozen at the edge.
///
/// Both shapes are live, and they are one rule each: the pool-down event is the
/// second — the supervisor sets all three to `None` for it — while the health
/// events are the first. A rule the process-local store never saw still reaches
/// the listing from its durable row.
fn merge_active_alerts(
    in_memory: Vec<alert_store::AlertEntry>,
    durable: Vec<cog_core::PersistedAlert>,
) -> Vec<alert_store::AlertEntry> {
    // An in-memory entry may absorb one durable row of the same rule: the two
    // are one condition seen twice. It may not absorb the second one — a rule
    // with several firing instances (one per node, one per upstream) has one
    // row per instance, and folding them onto one slot would answer a shorter
    // list than the table holds.
    let mut merged = in_memory;
    let mut absorbed: Vec<bool> = vec![false; merged.len()];
    for alert in durable {
        let rule = alert.rule;
        let entry = alert_store::AlertEntry {
            id: alert.dedup_key,
            severity: alert.severity,
            event_type: rule.clone(),
            message: alert.message,
            agent_id: None,
            task_id: None,
            crew_id: None,
            timestamp: alert.fired_at.to_rfc3339(),
            last_seen_at: alert.last_seen_at.map(|t| t.to_rfc3339()),
            resolved: false,
            source: "durable",
            acknowledged_at: alert.acknowledged_at.map(|t| t.to_rfc3339()),
            acknowledged_by: alert.acknowledged_by,
        };
        let slot = (0..merged.len()).find(|&i| !absorbed[i] && merged[i].event_type == rule);
        match slot {
            // The entry knows who the condition is about; the row cannot.
            Some(i) if names_its_subject(&merged[i]) => absorbed[i] = true,
            // It knows nothing the row does not, and only the row has a
            // sighting clock.
            Some(i) => {
                absorbed[i] = true;
                merged[i] = entry;
            }
            None => {
                merged.push(entry);
                // Keep the claim table the same length as the listing: a row
                // pushed here must not be found again by a later row of the
                // same rule.
                absorbed.push(true);
            }
        }
    }
    merged
}

/// Whether a process-local entry names the agent, task or crew a condition
/// belongs to — the three the durable table has no columns for, and the only
/// thing that makes such an entry the richer of two records of one rule.
fn names_its_subject(a: &alert_store::AlertEntry) -> bool {
    a.agent_id.is_some() || a.task_id.is_some() || a.crew_id.is_some()
}

/// 此刻正在 firing 的告警：进程内事件与耐久行合并，外加耐久那一半读没读到。
///
/// 两处读它：告警列表端点与工作台的状态灯。灯如果自己再数一遍，灯的条数与点进
/// 去看到的列表条数会在两条腿各自演化时分家——而两条腿报的是同一件事。
///
/// `None` 是这个部署一个告警源都没有：那不是「零条告警」，是这个问题答不了。
pub(crate) async fn read_active_alerts(
    state: &GatewayState,
) -> Option<(Vec<alert_store::AlertEntry>, Option<bool>)> {
    if state.alert_store.is_none() && state.active_alert_source.is_none() {
        return None;
    }

    let mut alerts: Vec<alert_store::AlertEntry> = state
        .alert_store
        .as_ref()
        .map(|store| {
            store
                .list_active(100)
                .into_iter()
                .map(|alert| alert_store::AlertEntry {
                    id: alert.id,
                    severity: match alert.severity {
                        cog_core::AlertSeverity::Warning => "warning".to_string(),
                        cog_core::AlertSeverity::Critical => "critical".to_string(),
                        cog_core::AlertSeverity::Info => "info".to_string(),
                    },
                    event_type: alert.event_type,
                    message: alert.message,
                    agent_id: alert.agent_id,
                    task_id: alert.task_id,
                    crew_id: alert.crew_id,
                    timestamp: alert.timestamp.to_rfc3339(),
                    // The in-memory store keeps no sighting clock: its entries
                    // are events pushed by the supervisor, not conditions
                    // re-evaluated against a store.
                    last_seen_at: None,
                    resolved: alert.resolved,
                    source: "supervisor",
                    // No row behind these: the supervisor's events are
                    // snapshots, so there is nothing an acknowledgement could
                    // be written to.
                    acknowledged_at: None,
                    acknowledged_by: None,
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    // The store above is process-local: it holds the supervisor's health
    // events for this process and starts empty after a restart. Durable
    // faults — orphaned decompositions, killed pods, over-declared volumes —
    // are persisted by their producers instead, and would never reach a
    // human asking this endpoint what is currently firing.
    //
    // The durable half can also fail to load. Serving the process-local rows
    // alone would show a shorter list that reads as "those cleared", so the
    // response carries the outcome: `true`/`false` for a read that answered or
    // failed, and `null` when this deployment has no durable source at all.
    let durable_alerts_read: Option<bool> = match state.active_alert_source {
        Some(ref source) => match source.list_active_alerts(100).await {
            Some(durable) => {
                alerts = merge_active_alerts(alerts, durable);
                Some(true)
            }
            None => Some(false),
        },
        None => None,
    };

    Some((alerts, durable_alerts_read))
}

async fn alerts_active_handler(State(state): State<Arc<GatewayState>>) -> Response {
    let Some((alerts, durable_alerts_read)) = read_active_alerts(&state).await else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "alert store not configured"})),
        )
            .into_response();
    };
    (
        StatusCode::OK,
        Json(json!({
            "alerts": alerts,
            "count": alerts.len(),
            "durable_alerts_read": durable_alerts_read,
        })),
    )
        .into_response()
}

/// Record that the caller has seen one firing alert.
///
/// The id is the `dedup_key` the listing handed out. Acknowledging is a fact
/// about the *episode*, so the store clears the mark when the alert re-fires;
/// this handler therefore writes nothing on a key that is not currently firing
/// and answers 404 instead of creating a mark no listing would show.
async fn alerts_ack_handler(
    State(state): State<Arc<GatewayState>>,
    Path(dedup_key): Path<String>,
    claims: Option<axum::Extension<cog_core::Claims>>,
) -> Response {
    let Some(axum::Extension(claims)) = claims else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "authentication required"})),
        )
            .into_response();
    };
    let Some(ref source) = state.active_alert_source else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "persistent alert store not configured"})),
        )
            .into_response();
    };

    let who = acknowledging_identity(&claims);

    match source.acknowledge_alert(&dedup_key, &who).await {
        Ok(Some(at)) => (
            StatusCode::OK,
            Json(json!({
                "acknowledged_at": at.to_rfc3339(),
                "acknowledged_by": who,
            })),
        )
            .into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({
                "error": "no firing alert with that id",
            })),
        )
            .into_response(),
        Err(e) => {
            tracing::warn!(error = %e, alert = %dedup_key, "acknowledging alert failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "alert store write failed"})),
            )
                .into_response()
        }
    }
}

/// Who to record on an acknowledgement.
///
/// The mark is read on a monitoring screen, where the subject id answers
/// nobody's question ("3f2a… acknowledged this" names no one a person can go
/// ask). The username the token carries is the identity people recognise, and
/// recording it here keeps the written value and the listed value the same
/// field — falling back to the subject only when the provider supplied no
/// username, so the column is never blank.
fn acknowledging_identity(claims: &cog_core::Claims) -> String {
    if claims.preferred_username.trim().is_empty() {
        claims.sub.clone()
    } else {
        claims.preferred_username.clone()
    }
}

// ─── Snapshots List Handler ───

#[derive(Debug, serde::Deserialize)]
struct SnapshotsListQuery {
    #[serde(default = "default_snapshot_limit")]
    pub limit: usize,
}

fn default_snapshot_limit() -> usize {
    // 一屏：与 A2A 的 `page_size` 默认值同一个数，列表面共用页长。
    cog_core::config::A2A_LIST_PAGE_SIZE as usize
}

async fn snapshots_list_handler(
    State(state): State<Arc<GatewayState>>,
    Query(query): Query<SnapshotsListQuery>,
) -> Response {
    match state.snapshot_store {
        Some(ref store) => match store.list(query.limit).await {
            Ok(snapshots) => {
                let items: Vec<serde_json::Value> = snapshots
                    .into_iter()
                    .map(|s| {
                        serde_json::json!({
                            "snapshot_id": s.checkpoint_id,
                            "task_id": s.task_id,
                            "event_offset": s.event_offset,
                            "timestamp": s.timestamp.to_rfc3339(),
                        })
                    })
                    .collect();
                (StatusCode::OK, Json(json!({"snapshots": items}))).into_response()
            }
            Err(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "list_failed", "message": e.to_string()})),
            )
                .into_response(),
        },
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "snapshot_store_not_configured"})),
        )
            .into_response(),
    }
}

// ─── Trace & Replay Handlers ───

#[derive(Debug, Deserialize)]
struct TracesListQuery {
    #[serde(default = "default_trace_limit")]
    limit: usize,
}

fn default_trace_limit() -> usize {
    // 一屏：与 A2A 的 `page_size` 默认值同一个数，列表面共用页长。
    cog_core::config::A2A_LIST_PAGE_SIZE as usize
}

async fn traces_list_handler(
    State(state): State<Arc<GatewayState>>,
    Query(query): Query<TracesListQuery>,
) -> Response {
    match state.trace_store {
        Some(ref store) => match store.list_meta(query.limit).await {
            Ok(meta) => {
                let items: Vec<serde_json::Value> = meta
                    .into_iter()
                    .map(|m| {
                        serde_json::json!({
                            "trace_id": m.trace_id,
                            "agent_id": m.agent_id,
                            "task_id": m.task_id,
                            "event_count": m.event_count,
                            "created_at": m.created_at.to_rfc3339(),
                            "tier": m.tier.as_str(),
                        })
                    })
                    .collect();
                (StatusCode::OK, Json(json!({"traces": items}))).into_response()
            }
            Err(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "list_failed", "message": e.to_string()})),
            )
                .into_response(),
        },
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "trace_store_not_configured"})),
        )
            .into_response(),
    }
}

async fn trace_get_handler(
    State(state): State<Arc<GatewayState>>,
    Path(trace_id): Path<String>,
) -> Response {
    match state.trace_store {
        Some(ref store) => match store.load(&trace_id).await {
            Ok(Some(trace)) => (
                StatusCode::OK,
                Json(serde_json::to_value(trace).unwrap_or_default()),
            )
                .into_response(),
            Ok(None) => (
                StatusCode::NOT_FOUND,
                Json(json!({"error": "trace_not_found", "trace_id": trace_id})),
            )
                .into_response(),
            Err(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "load_failed", "message": e.to_string()})),
            )
                .into_response(),
        },
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "trace_store_not_configured"})),
        )
            .into_response(),
    }
}

async fn trace_replay_handler(
    State(state): State<Arc<GatewayState>>,
    Path(trace_id): Path<String>,
) -> Response {
    match state.replay_engine {
        Some(ref engine) => {
            let events = Arc::new(std::sync::Mutex::new(Vec::new()));
            let events_for_closure = events.clone();
            match engine
                .replay(
                    &trace_id,
                    Box::new(move |event| {
                        events_for_closure
                            .lock()
                            .unwrap()
                            .push(serde_json::to_value(&event).unwrap_or_default());
                        Ok(())
                    }),
                )
                .await
            {
                Ok(replayed) => {
                    let ev = events.lock().unwrap();
                    (
                        StatusCode::OK,
                        Json(json!({
                            "trace_id": trace_id,
                            "replayed": replayed,
                            "events": &*ev,
                        })),
                    )
                        .into_response()
                }
                Err(e) => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error": "replay_failed", "message": e.to_string()})),
                )
                    .into_response(),
            }
        }
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "replay_engine_not_configured"})),
        )
            .into_response(),
    }
}

// ---------------------------------------------------------------------------
// Plugin handlers
// ---------------------------------------------------------------------------

async fn plugins_list_handler(State(state): State<Arc<GatewayState>>) -> Response {
    match state.plugin_registry {
        Some(ref registry) => {
            // MVP: list from local dir only. In future support remote registry query.
            match registry
                .discover(&cog_core::paths::app_path_str("plugins"))
                .await
            {
                Ok(manifests) => {
                    (StatusCode::OK, Json(json!({ "plugins": manifests }))).into_response()
                }
                Err(e) => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error": "discovery_failed", "message": e.to_string()})),
                )
                    .into_response(),
            }
        }
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "plugin_registry_not_configured"})),
        )
            .into_response(),
    }
}

/// Register a plugin from its manifest.
///
/// **Status:** Not implemented -- the manifest is parsed, the entry file is
/// fetched (which checks the manifest's signature over those bytes), and the
/// module is compiled; the answer to a well-formed upload is then `501`. This
/// build has no runtime that instantiates a module or calls its entry point, so
/// there is nothing to load into and a module that arrived here would never run.
/// The route used to answer `200` with `"status": "loaded"`: it called a `load`
/// that compiled the module, dropped the module id it got back, and returned a
/// handle for a module nobody kept. The three checks stay because they tell a
/// caller what a real upload looks like; reporting that one was loaded is not
/// one of the things this build can do.
async fn plugin_upload_handler(State(state): State<Arc<GatewayState>>, body: String) -> Response {
    let manifest = match serde_json::from_str::<cog_core::PluginManifest>(&body) {
        Ok(manifest) => manifest,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "invalid_manifest", "message": e.to_string()})),
            )
                .into_response()
        }
    };
    let Some(registry) = state.plugin_registry.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "plugin_registry_not_configured"})),
        )
            .into_response();
    };
    let Some(backend) = state.sandbox_backend.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "sandbox_backend_not_configured"})),
        )
            .into_response();
    };

    let bytes = match registry.fetch(&manifest).await {
        Ok(bytes) => bytes,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "fetch_failed", "message": e.to_string()})),
            )
                .into_response()
        }
    };

    // 签名对不上、模块编不动、后端根本不编 WASM，是三件不同的事，答复里
    // 不能都写成「模块是坏的」：最后一种的模块可能完全合法，缺的是编译器。
    if let Err(e) = backend.precompile(&bytes).await {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "module_not_compiled",
                "message": format!("签名与清单一致，但后端没有把这个模块编译出来：{e}"),
            })),
        )
            .into_response();
    }

    (
        StatusCode::NOT_IMPLEMENTED,
        Json(json!({
            "error": "not_implemented",
            "message": "签名校验与编译都通过了，但这个构建不实例化也不调用 WASM：\
                        上传的插件不会运行",
        })),
    )
        .into_response()
}

/// Unregister a plugin by id.
///
/// **Status:** Not implemented -- nothing is loaded, so there is nothing to
/// unload. The route used to answer `200` with `"status": "unloaded"`, which was
/// a receipt for a removal of something the process never held.
async fn plugin_unload_handler(
    State(state): State<Arc<GatewayState>>,
    Path(plugin_id): Path<String>,
) -> Response {
    match state.plugin_registry {
        Some(_) => (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({
                "error": "not_implemented",
                "plugin_id": plugin_id,
                "message": "这个构建不加载插件：没有模块被装载，因此没有可卸载的东西",
            })),
        )
            .into_response(),
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "plugin_registry_not_configured"})),
        )
            .into_response(),
    }
}

// ---------------------------------------------------------------------------
// Sandbox handlers
// ---------------------------------------------------------------------------

#[derive(serde::Deserialize)]
struct SandboxExecuteRequest {
    payload: serde_json::Value,
    input: serde_json::Value,
}

async fn sandbox_execute_handler(
    State(state): State<Arc<GatewayState>>,
    Json(req): Json<SandboxExecuteRequest>,
) -> Response {
    match state.sandbox_backend {
        Some(ref backend) => {
            let payload = if let Some(bytes_b64) =
                req.payload.get("wasm_bytes_b64").and_then(|v| v.as_str())
            {
                match base64::engine::general_purpose::STANDARD.decode(bytes_b64) {
                    Ok(bytes) => cog_core::SandboxPayload::Wasm {
                        bytes,
                        entry: req
                            .payload
                            .get("entry")
                            .and_then(|v| v.as_str())
                            .unwrap_or("main")
                            .into(),
                    },
                    Err(e) => {
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"error": "invalid_base64", "message": e.to_string()})),
                        )
                            .into_response();
                    }
                }
            } else {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error": "unknown_payload_type"})),
                )
                    .into_response();
            };

            let sandbox_req = cog_core::SandboxRequest {
                task_id: uuid::Uuid::new_v4().to_string(),
                agent_id: "gateway".into(),
                payload,
                input: req.input,
                limits: Default::default(),
            };

            match backend.execute(&sandbox_req).await {
                Ok(result) => (
                    StatusCode::OK,
                    Json(json!({
                        "stdout": result.stdout,
                        "stderr": result.stderr,
                        "exit_code": result.exit_code,
                        "output": result.output,
                        "duration_ms": result.duration_ms,
                    })),
                )
                    .into_response(),
                Err(e) => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error": "execution_failed", "message": e.to_string()})),
                )
                    .into_response(),
            }
        }
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "sandbox_backend_not_configured"})),
        )
            .into_response(),
    }
}

// ---------------------------------------------------------------------------
// Guardrail handlers
// ---------------------------------------------------------------------------

#[derive(serde::Deserialize)]
struct GuardCheckRequest {
    messages: Vec<serde_json::Value>,
    tool_call: Option<serde_json::Value>,
    response: Option<String>,
    check_type: String, // "input" | "output" | "tool"
}

async fn guard_check_handler(
    State(state): State<Arc<GatewayState>>,
    Json(req): Json<GuardCheckRequest>,
) -> Response {
    match state.guardrail {
        Some(ref guardrail) => {
            let result = match req.check_type.as_str() {
                "input" => {
                    let messages: Vec<cog_core::Message> = req.messages.into_iter()
                        .filter_map(|v| serde_json::from_value(v).ok())
                        .collect();
                    guardrail.check_input(&messages).await
                }
                "output" => {
                    let response = req.response.unwrap_or_default();
                    guardrail.check_output(&response).await
                }
                "tool" => {
                    let tool_call = req
                        .tool_call
                        .and_then(|v| serde_json::from_value::<cog_core::ToolCall>(v).ok())
                        .unwrap_or_else(|| cog_core::ToolCall {
                            id: "".into(),
                            name: "".into(),
                            arguments: serde_json::Value::Null,
                        });
                    guardrail.check_tool_call(&tool_call).await
                }
                _ => return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error": "invalid_check_type", "valid": ["input", "output", "tool"]})),
                ).into_response(),
            };
            let (status, body) = match result {
                cog_core::GuardResult::Pass => (StatusCode::OK, json!({"verdict": "pass"})),
                cog_core::GuardResult::Block { reason, rule } => (
                    StatusCode::FORBIDDEN,
                    json!({"verdict": "block", "reason": reason, "rule": rule}),
                ),
                cog_core::GuardResult::Warn { reason, rule } => (
                    StatusCode::OK,
                    json!({"verdict": "warn", "reason": reason, "rule": rule}),
                ),
            };
            (status, Json(body)).into_response()
        }
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "guardrail_not_configured"})),
        )
            .into_response(),
    }
}

// ---------------------------------------------------------------------------
// Eval handlers
// ---------------------------------------------------------------------------

#[derive(serde::Deserialize)]
struct EvalRunRequest {
    dataset_path: String,
    #[allow(dead_code)]
    max_concurrency: Option<usize>,
}

/// 把一次评测的报告写进报告目录，返回它在目录里的 id。
///
/// id 里带着数据集名：磁盘上翻目录的人不必打开每一份就知道这是哪一次评测。落盘
/// 放这里而不是评测服务里，是因为目录属于网关这个进程的 `data_dir`，服务只该管
/// 「怎么算」，不该知道「算完放哪」。
fn store_eval_report(state: &GatewayState, report: &serde_json::Value) -> Result<String, String> {
    let dataset_name = report
        .get("dataset_name")
        .and_then(|v| v.as_str())
        .unwrap_or("eval");
    let dir = eval_reports::reports_dir(&state.data_dir);
    let id = eval_reports::new_report_id(dataset_name, chrono::Utc::now());
    let body = serde_json::to_string_pretty(report).map_err(|e| e.to_string())?;
    let (id, _path) = eval_reports::store_report(&dir, &id, &body).map_err(|e| e.to_string())?;
    Ok(id)
}

async fn eval_case_execute_handler(
    State(state): State<Arc<GatewayState>>,
    Json(req): Json<eval_case_exec::EvalCaseExecuteRequest>,
) -> Response {
    eval_case_exec::execute_case(state.sandbox_backend.as_ref(), req).await
}

async fn eval_case_job_handler(Json(req): Json<eval_case_exec::EvalCaseJobRequest>) -> Response {
    eval_case_exec::submit_case_job(req).await
}

async fn eval_run_handler(
    State(state): State<Arc<GatewayState>>,
    Json(req): Json<EvalRunRequest>,
) -> Response {
    match state.eval_service {
        Some(ref service) => match service.run_eval(&req.dataset_path).await {
            Ok(report) => {
                // 跑完的这一份要落盘。读面读的是 `{data_dir}/eval/reports/{id}.json`，
                // 只把报告塞进响应就等于这次评测只活到响应结束：目录永远空着，读面
                // 永远 404，而「没跑过」与「读不通」在界面上长得一样。
                //
                // 落盘失败不当成评测失败，也不静默放过：这一份结果确实没了，回一个
                // 说清原因的错，比回 200 让人事后去猜为什么列表里没有它要好。
                match store_eval_report(&state, &report) {
                    Ok(id) => {
                        tracing::info!(report_id = %id, "eval report stored");
                        (StatusCode::OK, Json(report)).into_response()
                    }
                    Err(e) => {
                        tracing::error!(error = %e, "eval report could not be stored");
                        (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(json!({
                                "error": "report_not_stored",
                                "message": e.to_string(),
                            })),
                        )
                            .into_response()
                    }
                }
            }
            Err(e) => (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "eval_failed", "message": e.to_string()})),
            )
                .into_response(),
        },
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "eval_service_not_configured"})),
        )
            .into_response(),
    }
}

async fn eval_compare_handler(
    State(state): State<Arc<GatewayState>>,
    Json(req): Json<serde_json::Value>,
) -> Response {
    match state.eval_service {
        Some(ref service) => {
            let baseline = req
                .get("baseline")
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            let challenger = req
                .get("challenger")
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            let baseline_name = req
                .get("baseline_name")
                .and_then(|v| v.as_str())
                .unwrap_or("baseline");
            let challenger_name = req
                .get("challenger_name")
                .and_then(|v| v.as_str())
                .unwrap_or("challenger");
            match service
                .compare_eval(baseline, challenger, baseline_name, challenger_name)
                .await
            {
                Ok(report) => (StatusCode::OK, Json(report)).into_response(),
                Err(e) => (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error": "compare_failed", "message": e.to_string()})),
                )
                    .into_response(),
            }
        }
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "eval_service_not_configured"})),
        )
            .into_response(),
    }
}

async fn eval_list_datasets_handler(State(state): State<Arc<GatewayState>>) -> Response {
    let dir = eval_datasets::datasets_dir(&state.data_dir);
    let listed = match eval_datasets::list_datasets(&dir) {
        Ok(listed) => listed,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "error": "eval_datasets_unreadable",
                    "dir": dir.display().to_string(),
                    "message": e.to_string(),
                })),
            )
                .into_response()
        }
    };
    let resp = cog_core::EvalListDatasetsResponse {
        datasets: listed.datasets,
        dir: dir.display().to_string(),
        present: listed.present,
    };
    (StatusCode::OK, Json(json!(resp))).into_response()
}

async fn eval_get_report_handler(
    State(state): State<Arc<GatewayState>>,
    Path(report_id): Path<String>,
) -> Response {
    let report_path = std::path::PathBuf::from(format!(
        "{}/eval/reports/{}.json",
        state.data_dir, report_id
    ));
    if !report_path.exists() {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "report_not_found", "report_id": report_id})),
        )
            .into_response();
    }

    match std::fs::read_to_string(&report_path) {
        Ok(content) => {
            let dataset_name = serde_json::from_str::<serde_json::Value>(&content)
                .ok()
                .and_then(|v| {
                    v.get("dataset_name")
                        .and_then(|d| d.as_str())
                        .map(String::from)
                })
                .unwrap_or_default();
            let report_markdown = match state.eval_service {
                Some(ref service) => match service.render_report(&content, "markdown").await {
                    Ok(md) => md,
                    Err(e) => {
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"error": "render_failed", "message": e.to_string()})),
                        )
                            .into_response();
                    }
                },
                None => String::new(),
            };
            let resp = cog_core::EvalGetReportResponse {
                run_id: report_id,
                dataset_name,
                report_markdown,
                report_json: content,
            };
            (StatusCode::OK, Json(json!(resp))).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "read_failed", "message": e.to_string()})),
        )
            .into_response(),
    }
}

// ---------------------------------------------------------------------------
// Protocol handlers (MCP + A2A)
// ---------------------------------------------------------------------------

async fn mcp_tools_list_handler(State(state): State<Arc<GatewayState>>) -> Response {
    match state.mcp_client {
        Some(ref client) => match client.list_tools().await {
            Ok(tools) => (StatusCode::OK, Json(json!({"tools": tools}))).into_response(),
            Err(e) => (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": "mcp_list_failed", "message": e.to_string()})),
            )
                .into_response(),
        },
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "mcp_client_not_configured"})),
        )
            .into_response(),
    }
}

/// Body of a tool call: the tool's name and its argument object.
#[derive(serde::Deserialize)]
struct McpToolCallRequest {
    name: String,
    /// The tool's arguments. Left as raw JSON because the tool's schema is the
    /// server's, not this gateway's; a missing field is `null` and the client
    /// contract refuses anything that is not an object.
    #[serde(default)]
    arguments: serde_json::Value,
}

/// POST /api/v1/protocol/mcp/tools/call — run one tool on the configured MCP
/// server. The counterpart of the list handler above: without it a caller can
/// see which tools exist and never run one.
async fn mcp_tool_call_handler(
    State(state): State<Arc<GatewayState>>,
    Json(req): Json<McpToolCallRequest>,
) -> Response {
    match state.mcp_client {
        Some(ref client) => {
            // 数的是**派发**，不是成功：能力格那一栏问的是「有没有人在点这项」，
            // 一次打到端点上、对端报错的调用照样是有人在点它。成功与否在
            // `mcp_call_failed` 那一支上有自己的读数，两个问题不合成一个。
            if let Some(counts) = state.mcp_call_counts.as_ref() {
                counts.record(&req.name);
            }
            match client.call_tool(&req.name, req.arguments).await {
                Ok(result) => (StatusCode::OK, Json(json!({ "result": result }))).into_response(),
                Err(e) => (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({"error": "mcp_call_failed", "message": e.to_string()})),
                )
                    .into_response(),
            }
        }
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": "mcp_client_not_configured"})),
        )
            .into_response(),
    }
}

/// 单测共用的样例：一份带着 workspace 范围的调用方身份。
#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod metrics_exposition_tests {
    use super::*;
    use cog_core::MetricsBackend;
    use std::collections::HashMap;

    /// 记一条 gauge，名字故意不在帮助表里——模拟"有人新增产出面但没来这边登记"。
    async fn backend_with_extra_gauge() -> crate::test_metrics::TestMetrics {
        let mb = crate::test_metrics::TestMetrics::new();
        mb.record_gauge(
            cog_core::MetricName::for_tests_only("some_future_gauge"),
            7.0,
            HashMap::new(),
        )
        .await
        .unwrap();
        mb.record_counter(
            cog_core::MetricName::for_tests_only("some_future_counter_total"),
            3.0,
            HashMap::new(),
        )
        .await
        .unwrap();
        mb
    }

    /// 这条是本修复的核心回归：端点服务的序列集合必须由后端枚举决定，而不是由
    /// 这里的一份手写字面量决定。手写清单在旧实现下会静默丢掉新 gauge——它就
    /// 是这次发现的缺陷。断言走的是 `render_backend_metrics`，也就是端点真正
    /// 用来拼 body 的那条路径。
    #[tokio::test]
    async fn a_gauge_the_help_table_never_heard_of_still_reaches_the_body() {
        let mb = backend_with_extra_gauge().await;
        let body = render_backend_metrics(&mb).await;

        assert!(
            body.contains("some_future_gauge 7"),
            "后端持有的 gauge 必须出现在暴露面上: {body}"
        );
        assert!(
            body.contains(&format!(
                "# HELP some_future_gauge {}",
                cog_core::metric_help_text(cog_core::MetricType::Gauge, "some_future_gauge")
            )),
            "无描述的序列也要带 HELP，且要指出缺的是哪一步: {body}"
        );
        assert!(
            body.contains("some_future_counter_total{} 3"),
            "后端持有的 counter 必须出现在暴露面上: {body}"
        );
    }

    /// 一次抓取要问后端几百个名字，逐个问就是几百次往返。
    ///
    /// 慢的不是任何一条查询，是它们加起来：实测这套部署上 `/metrics` 的中位
    /// 0.7 秒，而有约五分之一的抓取撞上自己的 10 秒超时，读数面上读到的是
    /// 「这个目标一会儿在、一会儿不在」。这条断言问的是同时有几个按名查询在
    /// 执行，而不是墙钟——墙钟受机器负载影响，同时数不受。
    #[tokio::test]
    async fn a_scrape_asks_the_store_for_many_series_at_once_rather_than_one_after_another() {
        let mb = crate::test_metrics::TestMetrics::new();
        let names: Vec<String> = (0..BACKEND_READ_CONCURRENCY * 4)
            .map(|i| format!("slow_gauge_{i}"))
            .collect();
        for (i, name) in names.iter().enumerate() {
            // 名字在注册表里按 `&'static str` 持有；这里造的是测试用的名字，
            // 活到进程结束正合适。
            let pinned: &'static str = Box::leak(name.clone().into_boxed_str());
            mb.record_gauge(
                cog_core::MetricName::for_tests_only(pinned),
                i as f64,
                HashMap::new(),
            )
            .await
            .unwrap();
        }
        mb.set_read_delay(std::time::Duration::from_millis(20));

        let body = render_backend_metrics(&mb).await;

        for name in &names {
            assert!(
                body.contains(name.as_str()),
                "每个名字的读数都要进 body: 缺 {name}"
            );
        }
        let peak = mb.peak_in_flight();
        assert!(
            peak > 1,
            "按名查询要真地重叠；一次只问一个就是这条测试要挡回去的形状，实测最高 {peak} 个在途"
        );
        assert!(
            peak >= BACKEND_READ_CONCURRENCY,
            "上限是 {BACKEND_READ_CONCURRENCY} 个同时在途，实测最高 {peak} 个"
        );
        assert!(
            peak <= BACKEND_READ_CONCURRENCY,
            "同时在途的查询不得超过 {BACKEND_READ_CONCURRENCY}，实测 {peak}"
        );
    }

    /// A backend that can only answer a scrape in one pass per kind.
    ///
    /// The per-name reads are refusals, not empty answers: a scrape that goes
    /// back to asking name by name gets an error banner instead of the series,
    /// so the assertion cannot pass by accident on a backend that happens to
    /// hold the same rows in both shapes.
    struct BatchOnly;

    #[async_trait::async_trait]
    impl MetricsBackend for BatchOnly {
        async fn record_gauge(
            &self,
            _name: cog_core::MetricName,
            _value: f64,
            _labels: HashMap<String, String>,
        ) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn record_counter(
            &self,
            _name: cog_core::MetricName,
            _value: f64,
            _labels: HashMap<String, String>,
        ) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn record_histogram(
            &self,
            _name: cog_core::MetricName,
            _value: f64,
            _labels: HashMap<String, String>,
        ) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn query_gauge_range(
            &self,
            _name: &str,
            _start: chrono::DateTime<chrono::Utc>,
            _end: chrono::DateTime<chrono::Utc>,
        ) -> cog_core::SFResult<Vec<cog_core::MetricSample>> {
            Err(cog_core::SFError::Internal("per-name read".into()))
        }
        async fn query_gauge_latest(
            &self,
            _name: &str,
        ) -> cog_core::SFResult<Vec<cog_core::MetricSample>> {
            Err(cog_core::SFError::Internal("per-name read".into()))
        }
        async fn query_counter_range(
            &self,
            _name: &str,
            _start: chrono::DateTime<chrono::Utc>,
            _end: chrono::DateTime<chrono::Utc>,
        ) -> cog_core::SFResult<Vec<cog_core::MetricSample>> {
            Err(cog_core::SFError::Internal("per-name read".into()))
        }
        async fn query_counter_totals(
            &self,
            _name: &str,
        ) -> cog_core::SFResult<Vec<cog_core::MetricSample>> {
            Err(cog_core::SFError::Internal("per-name read".into()))
        }
        async fn query_histogram_totals(
            &self,
            _name: &str,
        ) -> cog_core::SFResult<Vec<cog_core::HistogramTotals>> {
            Err(cog_core::SFError::Internal("per-name read".into()))
        }
        async fn query_histogram_range(
            &self,
            _name: &str,
            _start: chrono::DateTime<chrono::Utc>,
            _end: chrono::DateTime<chrono::Utc>,
        ) -> cog_core::SFResult<Vec<cog_core::MetricSample>> {
            Err(cog_core::SFError::Internal("per-name read".into()))
        }
        async fn list_metric_names(
            &self,
            _metric_type: cog_core::MetricType,
        ) -> cog_core::SFResult<Vec<String>> {
            Ok(Vec::new())
        }
        async fn gauge_latest_all(
            &self,
        ) -> cog_core::SFResult<Vec<(String, Vec<cog_core::MetricSample>)>> {
            Ok(vec![(
                "batch_only_gauge".to_string(),
                vec![cog_core::MetricSample {
                    timestamp: chrono::Utc::now(),
                    value: 7.0,
                    labels: HashMap::new(),
                }],
            )])
        }
        async fn counter_totals_all(
            &self,
        ) -> cog_core::SFResult<Vec<(String, Vec<cog_core::MetricSample>)>> {
            Ok(vec![(
                "batch_only_counter_total".to_string(),
                vec![cog_core::MetricSample {
                    timestamp: chrono::Utc::now(),
                    value: 3.0,
                    labels: HashMap::new(),
                }],
            )])
        }
        async fn histogram_totals_all(
            &self,
        ) -> cog_core::SFResult<Vec<(String, Vec<cog_core::HistogramTotals>)>> {
            Ok(Vec::new())
        }
        async fn health_check(&self) -> cog_core::SFResult<()> {
            Ok(())
        }
    }

    /// 抓取按类一口气读，而不是按名逐个读。
    ///
    /// 这是把 `/metrics` 从「每个名字一次查询」改成一类一次查询的回归：
    /// 这个替身的按名读一律拒绝，只有批量读有数。若渲染又回到逐名，body 里
    /// 不会出现任何序列，这条断言就红。
    #[tokio::test]
    async fn a_scrape_reads_each_kind_in_one_pass() {
        let body = render_backend_metrics(&BatchOnly).await;
        assert!(
            body.contains("batch_only_gauge 7"),
            "批量读到的 gauge 必须进 body，而不是回落到逐名读: {body}"
        );
        assert!(
            body.contains("batch_only_counter_total{} 3"),
            "批量读到的 counter 必须进 body: {body}"
        );
    }

    /// 一个 observable panic，不能把整页读数一起带走。
    ///
    /// 回归的是 `/metrics` 从 16:53:57Z 起一直 500 的那一次：panic 从采集扇出里
    /// 一路展开到 handler 之外，其余 observable 的读数在这一次抓取里一起消失，
    /// 而共享 future 中毒之后每次抓取都会再 panic 一次，自己不会恢复。这里两端
    /// 都钉住：好观察者的读数必须在，坏的那个只影响自己。
    #[tokio::test]
    async fn a_panicking_observable_leaves_the_other_readings_on_the_page() {
        use cog_core::observability::{DimensionSpec, Observable, RawMetric, TraceFragment};

        struct Stub {
            name: &'static str,
            panics: bool,
        }

        #[async_trait::async_trait]
        impl Observable for Stub {
            async fn collect_metrics(
                &self,
                _dimension: &str,
            ) -> cog_core::SFResult<Vec<RawMetric>> {
                if self.panics {
                    panic!("inner future panicked during poll");
                }
                Ok(vec![RawMetric::new(self.name, 1.0)])
            }

            async fn collect_trace(
                &self,
                _task_id: &str,
            ) -> cog_core::SFResult<Vec<TraceFragment>> {
                Ok(Vec::new())
            }

            fn available_dimensions(&self) -> Vec<DimensionSpec> {
                Vec::new()
            }
        }

        let observables: Vec<Arc<dyn Observable>> = vec![
            Arc::new(Stub {
                name: "boom",
                panics: true,
            }),
            Arc::new(Stub {
                name: "survivor",
                panics: false,
            }),
        ];

        let metrics =
            collect_observables_isolated(&observables, &[], std::time::Duration::from_secs(10))
                .await;
        let names: Vec<&str> = metrics.iter().map(|m| m.name.as_str()).collect();

        assert_eq!(
            names,
            vec!["survivor"],
            "panic 掉的那个只该带走自己，其余的读数必须还在: {names:?}"
        );
    }

    /// 单个 observable 的边界必须跟着请求窗口走，且有 1 秒下限。
    ///
    /// 这里不判“有没有超时”，而判这个数从哪来：宽窗口的一半留出了让页面
    /// 其余部分答完的时间，窄窗口的下限保证读者不会在开始前就被取消。
    #[test]
    fn the_observable_bound_is_half_the_request_window_with_a_one_second_floor() {
        use std::time::Duration;

        assert_eq!(
            observable_collect_timeout(Duration::from_secs(30)),
            Duration::from_secs(15)
        );
        assert_eq!(
            observable_collect_timeout(Duration::from_secs(4)),
            Duration::from_secs(2)
        );
        assert_eq!(
            observable_collect_timeout(Duration::from_secs(2)),
            Duration::from_secs(1)
        );
        assert_eq!(
            observable_collect_timeout(Duration::from_millis(500)),
            Duration::from_secs(1)
        );
    }

    /// 一个 observable 卡住，不能把整页读数一起带走。
    ///
    /// 每个 observable 都是独立读者；其中一个卡在查询或卷走查里时，没有
    /// per-observable 边界的 `buffered` 会把整次抓取拖到外层 30 s 期限，最后
    /// 只回 408/0 字节。这里让一个替身永远 pending、另一个正常返回，断言正常
    /// 读数仍在页面上，且卡住的那个只影响自己。
    #[tokio::test(start_paused = true)]
    async fn a_hung_observable_leaves_the_other_readings_on_the_page() {
        use cog_core::observability::{DimensionSpec, Observable, RawMetric, TraceFragment};

        struct Stub {
            name: &'static str,
            hangs: bool,
        }

        #[async_trait::async_trait]
        impl Observable for Stub {
            async fn collect_metrics(
                &self,
                _dimension: &str,
            ) -> cog_core::SFResult<Vec<RawMetric>> {
                if self.hangs {
                    std::future::pending::<()>().await;
                    unreachable!("pending never resolves");
                }
                Ok(vec![RawMetric::new(self.name, 1.0)])
            }

            async fn collect_trace(
                &self,
                _task_id: &str,
            ) -> cog_core::SFResult<Vec<TraceFragment>> {
                Ok(Vec::new())
            }

            fn available_dimensions(&self) -> Vec<DimensionSpec> {
                Vec::new()
            }
        }

        let observables: Vec<Arc<dyn Observable>> = vec![
            Arc::new(Stub {
                name: "hung",
                hangs: true,
            }),
            Arc::new(Stub {
                name: "survivor",
                hangs: false,
            }),
        ];

        let metrics =
            collect_observables_isolated(&observables, &[], std::time::Duration::from_secs(10))
                .await;
        let names: Vec<&str> = metrics.iter().map(|m| m.name.as_str()).collect();

        assert_eq!(
            names,
            vec!["survivor"],
            "卡住的那个只该带走自己，其余的读数必须还在: {names:?}"
        );
    }

    /// 观测采集不是一条串行的链。
    ///
    /// 一个进程登记几十个 observable，逐个 `await` 会把每个读者的延迟加到排在
    /// 它后面的所有读者身上：一次慢查询、一次卷走查，都会抬成整页抓取的墙钟。
    /// 这条用例只问并发度：8 个各睡 20 ms 的替身，峰值同时在途必须大于 1
    /// （串行时恰好是 1）。
    #[tokio::test]
    async fn the_observable_sweep_runs_them_side_by_side() {
        use cog_core::observability::{DimensionSpec, Observable, RawMetric, TraceFragment};
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Slow {
            in_flight: Arc<AtomicUsize>,
            peak: Arc<AtomicUsize>,
        }

        #[async_trait::async_trait]
        impl Observable for Slow {
            async fn collect_metrics(
                &self,
                _dimension: &str,
            ) -> cog_core::SFResult<Vec<RawMetric>> {
                let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                self.peak.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                self.in_flight.fetch_sub(1, Ordering::SeqCst);
                Ok(vec![RawMetric::new("probe_slow_total", 1.0)])
            }

            async fn collect_trace(
                &self,
                _task_id: &str,
            ) -> cog_core::SFResult<Vec<TraceFragment>> {
                Ok(Vec::new())
            }

            fn available_dimensions(&self) -> Vec<DimensionSpec> {
                Vec::new()
            }
        }

        let in_flight = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let observables: Vec<Arc<dyn Observable>> = (0..8)
            .map(|_| {
                Arc::new(Slow {
                    in_flight: Arc::clone(&in_flight),
                    peak: Arc::clone(&peak),
                }) as Arc<dyn Observable>
            })
            .collect();

        let metrics =
            collect_observables_isolated(&observables, &[], std::time::Duration::from_secs(10))
                .await;

        assert_eq!(metrics.len(), 8, "每个 observable 的读数都要进页面");
        let peak = peak.load(Ordering::SeqCst);
        assert!(
            peak > 1,
            "采集仍是串行的：峰值 {peak} 个在途。一个慢读者会把自己的延迟加到所有读者后面"
        );
    }

    /// 帮助表是渲染用的，不是筛选用的：它多出来的名字不能凭自己造出序列。
    #[tokio::test]
    async fn a_described_name_nothing_recorded_is_absent() {
        let mb = crate::test_metrics::TestMetrics::new();
        let body = render_backend_metrics(&mb).await;

        assert!(body.is_empty(), "空后端不能凭空产出序列: {body}");
        assert!(
            !body.contains("task_operations_total"),
            "没有任何样本的名字不该被渲染出来: {body}"
        );
    }

    /// 描述表里有没有这个名字。判定走的是渲染时同一个取值面
    /// （`cog_core::metric_description`），不是这份测试自己的抄本。
    fn described(kind: cog_core::MetricType, name: &str) -> bool {
        cog_core::metric_description(kind, name).is_some()
    }

    /// 描述表的覆盖面：**闭集里的每一个名字都必须登记描述**，且至少在某一个
    /// kind 下查得到。
    ///
    /// 判据取自 `metric_names::ALL`（编译器保证的闭集），不是一份手抄名单。手抄
    /// 的名单只在写它的那天等于产出面：此后每加一个指标就少一格，而少掉的那格在
    /// 运行期只表现为一串 "Undocumented metric" 占位符——读者看得到异常，看不到
    /// 是谁漏了。2026-09-30 实测：那条手抄名单有 21 个名字，闭集有 60 个，24 个
    /// 产出中的名字没有描述（其中 13 个正带着占位符出现在两个 Pod 的暴露面上）。
    ///
    /// 边界：一个名字登记在**哪个** kind 下，这里判不出来——kind 记在产出点的
    /// `record_*` 调用上（同一个名字既可能是计数也可能是仪表），闭集里没有它。
    /// 登错 kind 与漏描述在暴露面上同形（都是占位符），这条测试看不见它。
    /// 渲染那一层自己的测试也不覆盖它：它写的名字是
    /// `MetricName::for_tests_only`，一个**故意**不在闭集里的名字，测的是占位符
    /// 这条路径本身。能判它的读数是暴露面自己——滚上去之后，闭集里的名字不该再
    /// 出现任何一行占位符。修订前实测（现役 `main-c8e245c9978e`，两个 Pod 的
    /// `/metrics` 合并）：13 个闭集内的名字正带着占位符，就是下面这条测试现在
    /// 逼出来的那批。
    #[test]
    fn every_closed_set_name_is_described() {
        for name in cog_core::metric_names::ALL {
            let name = name.as_str();
            assert!(
                described(cog_core::MetricType::Counter, name)
                    || described(cog_core::MetricType::Histogram, name)
                    || described(cog_core::MetricType::Gauge, name),
                "闭集里的 {name} 没有任何 kind 登记描述：暴露面上它只会带占位符"
            );
        }
    }

    /// 反方向：描述表里的每一个名字都必须在闭集里。
    ///
    /// 名字取自描述表自己（`documented_metric_names` 枚举三张表），不是抄一份
    /// 清单；描述一个闭集外的名字等于宣称一个没有产出方的读数，那正是这张表从
    /// "描述"变成"宣称"的方式。
    #[test]
    fn described_names_are_all_in_the_closed_set() {
        for kind in [
            cog_core::MetricType::Counter,
            cog_core::MetricType::Histogram,
            cog_core::MetricType::Gauge,
        ] {
            for name in cog_core::documented_metric_names(kind) {
                assert!(
                    cog_core::metric_names::ALL
                        .iter()
                        .any(|registered| registered.as_str() == name),
                    "{name} 被描述了却不在闭集里：这张表不该宣称一个没有产出方的读数"
                );
            }
        }
    }

    /// 反向断言：产出面没有的名字不得出现在描述表里。上和下两条一起才把
    /// "表 == 产出面" 这个等式钉住——只断上面那条，多一个凭空写下的名字不会红。
    ///
    /// 退场的名字不写在这里：它由 `retired_names_are_not_described` 从名单
    /// 逐条取，写死一个字面量就等于把名单又抄了一份。
    #[test]
    fn names_nothing_produces_are_not_described() {
        // `llm_call_latency_ms` 2026-09-20 起有产出方了（`record_histogram`，
        // 逐模型延迟面板读的就是它），而它在这份名单上又挂了十天：名单与描述表
        // 是手抄的两份，一份漏加了产出方，另一份就被挡着不能描述它。反方向现在
        // 由 `described_names_are_all_in_the_closed_set` 机械地判，这条只留
        // 几个闭集外的名字当样例。
        for name in [
            "task_operations_total",
            "agent_steps_total",
            "tool_calls_total",
            "tool_call_latency_ms",
        ] {
            assert!(
                !described(cog_core::MetricType::Counter, name)
                    && !described(cog_core::MetricType::Histogram, name)
                    && !described(cog_core::MetricType::Gauge, name),
                "{name} 没有任何产出落点，不该被描述"
            );
        }
    }

    /// 退场的名字与描述表互斥：描述一个已退场的名字，等于宣称一个再也不来的
    /// 读数。释放侧按这份退场名单把四处存储都清掉，描述表按产出面收紧，两边一旦
    /// 同时收进一个名字，就是既在删除又在宣称，读起来像一次正常的抓取。
    #[test]
    fn retired_names_are_not_described() {
        for name in cog_core::RETIRED_METRIC_NAMES {
            assert!(
                !described(cog_core::MetricType::Counter, name)
                    && !described(cog_core::MetricType::Histogram, name)
                    && !described(cog_core::MetricType::Gauge, name),
                "{name} 已退场，不该再被描述"
            );
        }
    }

    /// The case the reading exists for: the store holds a series whose name no
    /// name in this build's registry can write. Nothing in the source tree can
    /// see it — the producer is gone, so there is no longer a place for the
    /// name to appear — and without this the series keeps being served with its
    /// frozen last value, which downstream reads as an idle producer rather
    /// than as a series that is gone.
    ///
    /// The registered name in the same store is the control: having a producer
    /// is what keeps a held series out of the reading, and a reading that
    /// reported everything held would be noise nobody reads.
    #[tokio::test]
    async fn a_held_series_no_name_in_this_build_can_write_is_reported() {
        let mb = crate::test_metrics::TestMetrics::new();
        mb.record_gauge(
            cog_core::MetricName::for_tests_only("a_producer_that_is_gone"),
            1.0,
            HashMap::new(),
        )
        .await
        .unwrap();
        mb.record_gauge(
            cog_core::metric_names::MEMORY_UNEXTRACTED_RAW,
            4.0,
            HashMap::new(),
        )
        .await
        .unwrap();

        let body = render_backend_metrics(&mb).await;

        assert!(
            body.contains(&format!(
                "{} {{name=\"a_producer_that_is_gone\"}} 1",
                UNPRODUCED_SERIES_METRIC
            )),
            "持有但本构建写不出的序列必须被点名报出: {body}"
        );
        assert!(
            !body.contains(&format!(
                "name=\"{}\"",
                cog_core::metric_names::MEMORY_UNEXTRACTED_RAW.as_str()
            )),
            "登记在册的名字有产出方，不该被报成无产出: {body}"
        );
    }

    /// A retired name is held, not orphaned. Its rows are the retirement pass's
    /// to delete and the exposition already refuses to serve it, so reporting it
    /// here would ask a reader for the step that was already taken — and keep
    /// asking until the pass reaches the store, or forever on one it cannot.
    #[tokio::test]
    async fn a_held_series_declared_retired_is_not_reported_as_unproduced() {
        let retired = cog_core::RETIRED_METRIC_NAMES[0];
        let mb = crate::test_metrics::TestMetrics::new();
        mb.record_gauge(
            cog_core::MetricName::for_tests_only(retired),
            0.0,
            HashMap::new(),
        )
        .await
        .unwrap();

        let body = render_backend_metrics(&mb).await;

        assert!(
            !body.contains(&format!("name=\"{retired}\"")),
            "{retired} 已申报退役，不该被报成无产出的持有序列: {body}"
        );
        assert!(
            !body.contains(UNPRODUCED_SERIES_METRIC),
            "只持有退役名字时不该产生这条读数: {body}"
        );
    }

    /// A store whose names are all writable produces no reading at all. The
    /// empty case is the one that has to stay empty: a reading that fires on a
    /// healthy store teaches its reader to ignore it.
    #[tokio::test]
    async fn a_store_holding_only_registered_series_reports_nothing() {
        let mb = crate::test_metrics::TestMetrics::new();
        mb.record_gauge(
            cog_core::metric_names::LLM_POOL_AVAILABLE,
            1.0,
            HashMap::new(),
        )
        .await
        .unwrap();

        let body = render_backend_metrics(&mb).await;

        assert!(
            !body.contains(UNPRODUCED_SERIES_METRIC),
            "没有无产出的序列时，暴露面上不该出现这条读数: {body}"
        );
        assert!(
            !body.contains(UNREADABLE_HELD_METRIC),
            "存储读得到时不得报「读不到」——这条读数的缺省态是沉默，不是常驻: {body}"
        );
        assert!(
            body.lines().any(|line| {
                !line.starts_with('#')
                    && line.starts_with(cog_core::metric_names::LLM_POOL_AVAILABLE.as_str())
            }),
            "控制组：登记在册的序列本身还是要被服务: {body}"
        );
    }

    /// The reported values are names read back out of the store, so they are
    /// text like any other: a name carrying a quote or a newline, unescaped,
    /// splits one series into two lines and the whole scrape is malformed. The
    /// reading is where a store's contents become a scrape body, so the
    /// escaping has to hold from this side.
    #[test]
    fn a_held_name_is_escaped_into_a_single_label_value() {
        let rendered = render_held_series_readings(&["a\"b\nc\\d".to_string()], true);
        let samples: Vec<&str> = rendered
            .lines()
            .filter(|line| line.starts_with(UNPRODUCED_SERIES_METRIC))
            .collect();

        assert_eq!(samples.len(), 1, "一个名字只能渲染成一行样本: {rendered}");
        assert_eq!(
            samples[0],
            format!(
                "{} {{name=\"a\\\"b\\nc\\\\d\"}} 1",
                UNPRODUCED_SERIES_METRIC
            ),
            "名字里的引号、换行与反斜杠都必须转义: {rendered}"
        );
    }

    /// A backend that cannot enumerate: every other call behaves like the
    /// in-memory one, so the only difference in the rendered body is the
    /// reading's input.
    struct UnreadableBackend(crate::test_metrics::TestMetrics);

    #[async_trait::async_trait]
    impl MetricsBackend for UnreadableBackend {
        async fn record_gauge(
            &self,
            name: cog_core::MetricName,
            value: f64,
            labels: HashMap<String, String>,
        ) -> cog_core::SFResult<()> {
            self.0.record_gauge(name, value, labels).await
        }

        async fn record_counter(
            &self,
            name: cog_core::MetricName,
            value: f64,
            labels: HashMap<String, String>,
        ) -> cog_core::SFResult<()> {
            self.0.record_counter(name, value, labels).await
        }

        async fn record_histogram(
            &self,
            name: cog_core::MetricName,
            value: f64,
            labels: HashMap<String, String>,
        ) -> cog_core::SFResult<()> {
            self.0.record_histogram(name, value, labels).await
        }

        async fn query_gauge_range(
            &self,
            name: &str,
            start: chrono::DateTime<chrono::Utc>,
            end: chrono::DateTime<chrono::Utc>,
        ) -> cog_core::SFResult<Vec<cog_core::MetricSample>> {
            self.0.query_gauge_range(name, start, end).await
        }

        async fn query_gauge_latest(
            &self,
            name: &str,
        ) -> cog_core::SFResult<Vec<cog_core::MetricSample>> {
            self.0.query_gauge_latest(name).await
        }

        async fn query_counter_range(
            &self,
            name: &str,
            start: chrono::DateTime<chrono::Utc>,
            end: chrono::DateTime<chrono::Utc>,
        ) -> cog_core::SFResult<Vec<cog_core::MetricSample>> {
            self.0.query_counter_range(name, start, end).await
        }

        async fn query_counter_totals(
            &self,
            name: &str,
        ) -> cog_core::SFResult<Vec<cog_core::MetricSample>> {
            self.0.query_counter_totals(name).await
        }

        async fn query_histogram_totals(
            &self,
            name: &str,
        ) -> cog_core::SFResult<Vec<cog_core::HistogramTotals>> {
            self.0.query_histogram_totals(name).await
        }

        async fn query_histogram_range(
            &self,
            name: &str,
            start: chrono::DateTime<chrono::Utc>,
            end: chrono::DateTime<chrono::Utc>,
        ) -> cog_core::SFResult<Vec<cog_core::MetricSample>> {
            self.0.query_histogram_range(name, start, end).await
        }

        async fn list_metric_names(
            &self,
            _metric_type: cog_core::MetricType,
        ) -> cog_core::SFResult<Vec<String>> {
            Err(cog_core::SFError::Internal("store unreachable".into()))
        }

        async fn health_check(&self) -> cog_core::SFResult<()> {
            self.0.health_check().await
        }
    }

    /// The reading's healthy answer is silence, so a store it could not read
    /// must not render as that silence. The names it falls back to are this
    /// file's own list, and a difference against them is a fact about this file
    /// — reporting it as an empty result would say "nothing is unwritable"
    /// while the store was never asked.
    #[tokio::test]
    async fn a_store_that_cannot_be_read_says_so_instead_of_reporting_nothing() {
        let inner = crate::test_metrics::TestMetrics::new();
        inner
            .record_gauge(
                cog_core::MetricName::for_tests_only("a_producer_that_is_gone"),
                1.0,
                HashMap::new(),
            )
            .await
            .unwrap();
        let mb = UnreadableBackend(inner);

        let body = render_backend_metrics(&mb).await;

        assert!(
            body.contains(&format!("{UNREADABLE_HELD_METRIC} 1")),
            "读不到存储时暴露面必须自己说读不到: {body}"
        );
        assert!(
            !body.contains(UNPRODUCED_SERIES_METRIC),
            "读不到存储时不得报出按回退名单算出的差集（那是对本文件的断言）: {body}"
        );
    }

    /// The reading's own name is not a series any build can write and not one
    /// that has been retired. Being writable would put it in the registry the
    /// reading is computed from, licensing a series nothing produces — the
    /// direction the retirement gate has always guarded. Being retired would
    /// put it in the state the reading's own subjects are supposed to reach.
    #[test]
    fn the_reading_name_is_neither_registered_nor_retired() {
        for name in [UNPRODUCED_SERIES_METRIC, UNREADABLE_HELD_METRIC] {
            assert!(
                !cog_core::is_registered_metric(name),
                "{name} 进了登记表就等于宣称本构建会写它"
            );
            assert!(
                !cog_core::is_retired_metric(name),
                "{name} 不是退场的序列，它是这次读数本身"
            );
        }
    }
}

#[cfg(test)]
mod http_metric_label_tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tower::ServiceExt;

    /// 无路由匹配时不能退回原始路径：那等于把任意请求路径（扫描器随便打什么
    /// 都算）变成序列名，卡口就又开了。
    #[test]
    fn request_without_a_route_falls_back_to_one_constant_label() {
        assert_eq!(metric_endpoint_label(None), UNMATCHED_ENDPOINT_LABEL);
    }

    /// 标签取自路由模板的那一半：一个动态段被请求多少次都落在同一条序列上。
    ///
    /// 这条断言必须经过真正的 Router 才算数——模板是路由层塞进 extensions 的，
    /// 一旦中间件与路由的相对位置变了（例如换成在匹配之前就包裹整棵树的挂法），
    /// 取到的就永远是 None，而纯函数单测发现不了这种接线错误。
    #[tokio::test]
    async fn dynamic_segment_requests_share_one_series_label() {
        let captured: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = captured.clone();

        let app = Router::new()
            .route("/api/v1/tasks/{id}", get(|| async { "ok" }))
            .layer(from_fn(move |req: Request, next: Next| {
                let sink = sink.clone();
                async move {
                    let label = metric_endpoint_label(req.extensions().get::<MatchedPath>());
                    sink.lock().unwrap().push(label);
                    next.run(req).await
                }
            }));

        for id in ["7f3a", "91bd"] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/v1/tasks/{id}"))
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
        }

        assert_eq!(
            *captured.lock().unwrap(),
            vec!["/api/v1/tasks/{id}".to_string(); 2]
        );
    }
}

#[cfg(test)]
mod active_alert_merge_tests {
    use super::*;

    fn durable(rule: &str) -> cog_core::PersistedAlert {
        durable_at(rule, chrono::Utc::now())
    }

    /// A durable row whose two clocks are set explicitly, so a test can tell
    /// the edge from the sighting instead of reading one twice.
    fn durable_at(rule: &str, fired_at: chrono::DateTime<chrono::Utc>) -> cog_core::PersistedAlert {
        cog_core::PersistedAlert {
            rule: rule.to_string(),
            dedup_key: rule.to_string(),
            severity: "critical".to_string(),
            state: "firing".to_string(),
            message: format!("{rule} is firing"),
            labels: serde_json::json!({}),
            fired_at,
            last_seen_at: Some(chrono::Utc::now()),
            acknowledged_at: None,
            acknowledged_by: None,
        }
    }

    /// A process-local entry for an event that names who it is about, which is
    /// how the supervisor's health events arrive.
    fn in_memory(event_type: &str) -> alert_store::AlertEntry {
        in_memory_about(event_type, Some("agent-1"))
    }

    /// The subject is a parameter because the real producers differ on it: the
    /// health events name an agent, the pool-down event names nobody. A fixture
    /// that hands every event type the same `agent_id` makes the two shapes
    /// indistinguishable here while they are opposite in the running system.
    fn in_memory_about(event_type: &str, agent_id: Option<&str>) -> alert_store::AlertEntry {
        alert_store::AlertEntry {
            id: "mem-1".to_string(),
            severity: "warning".to_string(),
            event_type: event_type.to_string(),
            message: "from the supervisor".to_string(),
            agent_id: agent_id.map(str::to_string),
            task_id: None,
            crew_id: None,
            timestamp: chrono::Utc::now().to_rfc3339(),
            last_seen_at: None,
            resolved: false,
            source: "supervisor",
            acknowledged_at: None,
            acknowledged_by: None,
        }
    }

    /// A durable row whose rule the process-local store never saw must reach
    /// the listing. Before the merge, an endpoint reading only the in-memory
    /// store answered "nothing firing" while this row sat in the database.
    #[test]
    fn durable_alerts_the_in_memory_store_does_not_know_are_listed() {
        let merged = merge_active_alerts(vec![], vec![durable("pod_oom_killed")]);
        let ids: Vec<&str> = merged.iter().map(|a| a.event_type.as_str()).collect();
        assert_eq!(ids, vec!["pod_oom_killed"]);
        assert_eq!(merged[0].id, "pod_oom_killed");
        assert!(!merged[0].resolved);
    }

    /// A durable entry is labelled as such. Without the label a reader cannot
    /// tell which half an alert came from — and the halves disagree about
    /// whether a restart clears them.
    #[test]
    fn a_durable_entry_carries_the_durable_source_label() {
        let merged = merge_active_alerts(vec![], vec![durable("pod_oom_killed")]);
        assert_eq!(merged[0].source, "durable");
    }

    /// The listing must carry both clocks, each under its own name. A row
    /// firing since long ago but confirmed a moment ago is an alert someone is
    /// still watching; the same row with a day-old sighting is one whose
    /// producer went quiet, and the condition alone cannot say which. Collapsed
    /// into `timestamp` the two read identically.
    #[test]
    fn a_durable_entry_separates_the_firing_edge_from_the_last_sighting() {
        let fired_at = chrono::Utc::now() - chrono::Duration::hours(6);
        let merged = merge_active_alerts(vec![], vec![durable_at("promotion_stall", fired_at)]);

        assert_eq!(merged[0].timestamp, fired_at.to_rfc3339());
        let seen = merged[0]
            .last_seen_at
            .as_deref()
            .expect("durable rows carry a sighting");
        assert_ne!(seen, merged[0].timestamp);
        let seen = chrono::DateTime::parse_from_rfc3339(seen).expect("a valid instant");
        assert!(seen > fired_at, "the sighting is newer than the edge");
    }

    /// An acknowledgement is written to the row; the listing is the only reader
    /// it has. A merge that dropped it would take the click, answer 200, and
    /// then show the alert as unacknowledged on the very next refresh — the
    /// write would exist and be invisible, which is worse than not writing.
    #[test]
    fn a_durable_entry_carries_who_acknowledged_it_and_when() {
        let at = chrono::Utc::now();
        let mut row = durable("pod_oom_killed");
        row.acknowledged_at = Some(at);
        row.acknowledged_by = Some("alice".to_string());

        let merged = merge_active_alerts(vec![], vec![row]);

        assert_eq!(
            merged[0].acknowledged_at.as_deref(),
            Some(at.to_rfc3339().as_str())
        );
        assert_eq!(merged[0].acknowledged_by.as_deref(), Some("alice"));
    }

    fn claims_with(sub: &str, username: &str) -> cog_core::Claims {
        cog_core::Claims {
            sub: sub.to_string(),
            iss: "test".to_string(),
            aud: "test".to_string(),
            exp: 0,
            iat: 0,
            jti: "test".to_string(),
            token_use: cog_core::TokenUse::Access,
            preferred_username: username.to_string(),
            user_type: cog_core::UserType::Standard,
            workspace_ids: Vec::new(),
            permissions: Vec::new(),
            roles: Vec::new(),
            doc_write_paths: Vec::new(),
        }
    }

    /// The name on an acknowledgement is read by people, not by the store: a
    /// UUID tells the reader nobody they can go ask.
    #[test]
    fn an_acknowledgement_records_the_username_not_the_subject_id() {
        let claims = claims_with("3f2a1c00-0000-4000-8000-000000000000", "alice");
        assert_eq!(acknowledging_identity(&claims), "alice");
    }

    /// A provider that sends no username still has to leave a name in the
    /// column; the subject is the one identity always present.
    #[test]
    fn an_acknowledgement_falls_back_to_the_subject_when_no_username_is_sent() {
        let claims = claims_with("3f2a1c00-0000-4000-8000-000000000000", "  ");
        assert_eq!(
            acknowledging_identity(&claims),
            "3f2a1c00-0000-4000-8000-000000000000"
        );
    }

    /// The process-local half has no sighting clock, and says so with `None`
    /// rather than borrowing the event time, which would claim a confirmation
    /// nobody made.
    #[test]
    fn a_supervisor_entry_reports_no_sighting_rather_than_a_borrowed_one() {
        let merged = merge_active_alerts(vec![in_memory("agent_unhealthy")], vec![]);
        assert_eq!(merged[0].last_seen_at, None);
    }

    /// The source label survives the merge on the half that stays: the record
    /// kept for a rule both surfaces know, where the entry names its subject,
    /// is still the process-local one.
    #[test]
    fn a_supervisor_entry_keeps_its_source_label_through_the_merge() {
        let merged = merge_active_alerts(
            vec![in_memory("agent_unhealthy")],
            vec![durable("agent_unhealthy")],
        );
        assert_eq!(merged[0].source, "supervisor");
    }

    /// When both surfaces carry the same rule they describe one condition, so
    /// it must appear once — and the record that knows the agent wins, because
    /// the durable row has no column to carry one.
    #[test]
    fn a_rule_both_surfaces_carry_is_listed_once_with_the_richer_record() {
        let merged = merge_active_alerts(
            vec![in_memory("agent_unhealthy")],
            vec![durable("agent_unhealthy")],
        );
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].id, "mem-1");
        assert_eq!(merged[0].agent_id.as_deref(), Some("agent-1"));
    }

    /// The pool-down pair is the one rule where the halves compare the other
    /// way: its entry names nobody, and it is a snapshot of the down edge that
    /// never updates, while the row is re-sighted every cycle. Listing the
    /// snapshot answers "is this still true?" with `None` and hands the reader
    /// a sentence frozen at the edge — so the row takes the slot, and it keeps
    /// its sighting clock and its own wording.
    #[test]
    fn a_pool_down_entry_that_names_nobody_gives_way_to_the_row_with_a_sighting() {
        let fired_at = chrono::Utc::now() - chrono::Duration::hours(6);
        let merged = merge_active_alerts(
            vec![in_memory_about("llm_upstream_pool_down", None)],
            vec![durable_at("llm_upstream_pool_down", fired_at)],
        );

        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].source, "durable");
        assert_eq!(merged[0].message, "llm_upstream_pool_down is firing");
        let seen = merged[0]
            .last_seen_at
            .as_deref()
            .expect("the row carries the sighting the entry has no field for");
        assert!(chrono::DateTime::parse_from_rfc3339(seen).expect("a valid instant") > fired_at);
    }

    /// The entry that names nobody wins only when there is no row to lose to:
    /// the process-local half still answers the listing on its own.
    #[test]
    fn an_entry_that_names_nobody_is_still_listed_without_a_row() {
        let merged = merge_active_alerts(
            vec![in_memory_about("llm_upstream_pool_down", None)],
            vec![],
        );
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].source, "supervisor");
    }

    /// Two durable rules are distinct alerts; neither may shadow the other.
    #[test]
    fn distinct_durable_rules_are_both_listed() {
        let merged = merge_active_alerts(
            vec![],
            vec![
                durable("decomposition_orphaned"),
                durable("pod_restarting_fast"),
            ],
        );
        let mut ids: Vec<&str> = merged.iter().map(|a| a.event_type.as_str()).collect();
        ids.sort();
        assert_eq!(ids, vec!["decomposition_orphaned", "pod_restarting_fast"]);
    }

    /// One rule can fire for several series at once — one row per node, one per
    /// upstream. The rule name is not their identity; the dedup key is. Folding
    /// them onto one slot answers a shorter list than the table holds, which is
    /// exactly the reading an operator would take as "the rest cleared".
    #[test]
    fn two_instances_of_one_rule_are_both_listed() {
        let mut second = durable("node_capacity_overcommitted");
        second.dedup_key = "node_capacity_overcommitted{node=\"worker-2\"}".to_string();
        let merged =
            merge_active_alerts(vec![], vec![durable("node_capacity_overcommitted"), second]);
        let mut ids: Vec<&str> = merged.iter().map(|a| a.id.as_str()).collect();
        ids.sort();
        assert_eq!(
            ids,
            vec![
                "node_capacity_overcommitted",
                "node_capacity_overcommitted{node=\"worker-2\"}",
            ]
        );
    }

    /// An in-memory entry still absorbs its one twin, so the second instance of
    /// that rule arrives beside it instead of replacing it.
    #[test]
    fn an_in_memory_twin_absorbs_one_row_and_the_next_instance_survives() {
        let mut second = durable("llm_upstream_pool_down");
        second.dedup_key = "llm_upstream_pool_down{upstream=\"b\"}".to_string();
        let merged = merge_active_alerts(
            vec![in_memory("llm_upstream_pool_down")],
            vec![durable("llm_upstream_pool_down"), second],
        );

        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].source, "supervisor");
        assert_eq!(merged[1].source, "durable");
        assert_eq!(merged[1].id, "llm_upstream_pool_down{upstream=\"b\"}");
    }
}

/// 这棵树的根：一份算法，全仓共用。
///
/// `tests/` 之外，`src/` 里的单测也要问「这棵树在哪」。声明在这里而不是每个单测
/// 模块各写一条 `#[path]`：`#[path]` 的基准目录会随所在内联模块的嵌套层数变化，
/// 挪一次模块就得改一次路径；crate 根这一处的基准固定是 `src/`。
#[cfg(test)]
#[path = "../../cogneva/tests/common/root.rs"]
pub(crate) mod checkout;
