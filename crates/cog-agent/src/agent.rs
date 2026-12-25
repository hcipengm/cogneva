use cog_core::{AgentEvent, AgentState, InboxMessage, SFError, SFResult};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc, oneshot, Mutex};

use crate::agent_kernel::runtime::{AgentHooks, AgentRuntime};
use crate::lifecycle::LifecycleManager;
use crate::tools::ToolRegistry;
use cog_core::RuntimeConfig;

/// How long a retirement waits for the consumer to end.
///
/// Two things set the floor: a backend read blocks for at most one block period
/// (five seconds by default) and the stop flag is only seen between reads, and
/// then the message the handler is inside has to finish. Ten seconds is where
/// an idle consumer always makes it and a busy one is always worth a line — it
/// is a judgement about the wait, not a percentile of task duration.
// cap: fixed — 是对这段等待的判断，不是任务时长的分位数：空闲的消费者总能赶到，忙的那个总值得记一行
// keep: 删掉后一次退役会一直等一个忙着的消费者，退役流程挂住；由「等待只覆盖消费者赶到的窗口」兜住
// wall: 等=忙碌的消费者把手上那条消息处理完 / 等不到=记一行「退役时还有消费者在忙」，然后照常退役——这一格不阻止退役 / 续跑=不适用：退役是一次性的，重来就是第二次退役
const AGENT_RETIRE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// What one call to [`Agent::retire`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetireReport {
    /// Whether this call is the one that retired the object. False on a repeat,
    /// and the other two fields then describe nothing that happened.
    pub performed: bool,
    /// Whether the consumer task ended inside the budget.
    pub consumer_ended: bool,
    /// Whether the agent was running a turn when it was asked to leave.
    ///
    /// Kept apart from `consumer_ended` because the two misses are different
    /// faults: a busy agent that does not stop means the budget is smaller than
    /// its turns, an idle one that does not stop means the read loop never saw
    /// the signal.
    pub was_busy: bool,
}

impl RetireReport {
    fn already_retired() -> Self {
        Self {
            performed: false,
            consumer_ended: true,
            was_busy: false,
        }
    }
}

pub enum AgentCommand {
    Prompt {
        /// DAG task identity to stamp onto tool/sandbox calls. None = legacy
        /// unscoped prompt.
        task_id: Option<String>,
        input: serde_json::Value,
        /// 这一次运行是为哪一句意图做的（同事发来的话的身份）。None = 输入
        /// 自己没带、调用方也没说：运行照跑，只是派出去的活不带这一格。
        intent_id: Option<String>,
        result_tx: oneshot::Sender<SFResult<serde_json::Value>>,
    },
    Continue {
        input: serde_json::Value,
        result_tx: oneshot::Sender<SFResult<serde_json::Value>>,
    },
    Steer {
        instruction: String,
    },
    Reset {
        /// 清完回一句：调用方要的是「清干净了」这件事本身，不是「命令发出去了」。
        /// 排在这条命令后面的那次 prompt 不能跑在一段还没清完的对话上。
        result_tx: oneshot::Sender<SFResult<()>>,
    },
    Snapshot {
        task_id: String,
        result_tx: oneshot::Sender<SFResult<cog_core::AgentCheckpoint>>,
    },
}

/// High-level Agent wrapper with consumer-facing API.
/// Wraps `AgentRuntime` and manages its lifecycle via a background task.
/// Events are broadcast so multiple consumers can subscribe.
/// # Example
/// ```ignore
/// use cog_agent::{Agent, RuntimeConfig, AgentRole};
/// use std::sync::Arc;
/// # async fn example() -> cog_core::SFResult<()> {
/// let agent = Agent::new(
///     RuntimeConfig {
///         agent_id: "my-agent".into(),
///         role: AgentRole::Planner,
///         max_iterations: 10,
///         // None = 没人说过：起点取自 LLM 配置里这只型号公布的窗口
///         // （`cog_core::model_windows`），实测再往两个方向校正。
///         context_window_size: None,
///     },
///     Arc::new(my_llm_provider),
/// );
/// agent.start().await;
/// let mut events = agent.subscribe();
/// let result = agent.prompt(serde_json::json!({"goal": "plan something"})).await?;
/// # Ok(())
/// # }
/// ```
/// Marks this agent object as inside an inbox prompt turn for the whole run,
/// and releases the mark on every exit path, including an early error return.
struct PromptTurnGuard {
    flag: Arc<std::sync::atomic::AtomicBool>,
}

impl PromptTurnGuard {
    fn enter(flag: Arc<std::sync::atomic::AtomicBool>) -> Self {
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
        Self { flag }
    }
}

impl Drop for PromptTurnGuard {
    fn drop(&mut self) {
        self.flag.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Keep the call's own hooks and wrap them with the chat-turn task gate.
///
/// An inbox prompt reaches an employee without a task id. A write tool in that
/// turn changes a checkout the task graph has never heard of: refuse it until
/// `start_task` has returned a task id for this turn. `start_task` itself is an
/// Effect-class tool and is always let through, and read tools stay open so the
/// employee can look before it files. Task-scoped runs are not gated: they
/// already carry their task id.
fn compose_prompt_gate_hooks(
    hooks: AgentHooks,
    in_prompt_turn: Arc<std::sync::atomic::AtomicBool>,
    filed_tasks: Arc<std::sync::Mutex<Vec<String>>>,
) -> AgentHooks {
    let previous_before = hooks.before_tool_call.clone();
    let previous_after = hooks.after_tool_call.clone();
    let before_filed = filed_tasks.clone();
    let after_filed = filed_tasks;
    AgentHooks {
        before_tool_call: Some(Arc::new(
            move |tool: &str, arguments: &mut serde_json::Value| {
                if in_prompt_turn.load(std::sync::atomic::Ordering::SeqCst)
                    && tool != "start_task"
                    && matches!(
                        cog_core::attempt_journal::effect_of(tool),
                        cog_core::attempt_journal::EffectClass::Write
                    )
                    && before_filed
                        .lock()
                        .map(|rows| rows.is_empty())
                        .unwrap_or(true)
                {
                    return Err(cog_core::SFError::Validation(format!(
                    "this chat turn has not filed a task on the task graph yet: call start_task                      first (with terminal/now/gap) and then {tool} — editing the workspace                      directly from the conversation is not a task"
                )));
                }
                match previous_before.as_ref() {
                    Some(previous) => previous(tool, arguments),
                    None => Ok(()),
                }
            },
        )),
        after_tool_call: Some(Arc::new(
            move |tool: &str,
                  arguments: &serde_json::Value,
                  result: &SFResult<serde_json::Value>| {
                if tool == "start_task" {
                    if let Ok(receipt) = result {
                        if let Some(task_id) = receipt
                            .get("task_id")
                            .and_then(serde_json::Value::as_str)
                            .map(str::trim)
                            .filter(|id| !id.is_empty())
                        {
                            if let Ok(mut filed) = after_filed.lock() {
                                if !filed.iter().any(|existing| existing == task_id) {
                                    filed.push(task_id.to_string());
                                }
                            }
                        }
                    }
                }
                if let Some(previous) = previous_after.as_ref() {
                    previous(tool, arguments, result);
                }
            },
        )),
        transform_context: hooks.transform_context,
    }
}

pub struct Agent {
    config: RuntimeConfig,
    tools: ToolRegistry,
    hooks: AgentHooks,
    llm: Arc<dyn cog_core::LlmClient>,
    event_tx: broadcast::Sender<AgentEvent>,
    inner: Arc<Mutex<AgentInner>>,
    wal: Option<Arc<crate::wal::AgentWal>>,
    lifecycle: Option<Arc<LifecycleManager>>,
    raw_logger: Option<Arc<dyn cog_core::RawLogger>>,
    /// Global agent registry for multi-agent discovery.
    registry: Option<Arc<dyn cog_core::AgentRegistry>>,
    /// Registration payload used when enrolling with the registry on startup.
    registration: Option<cog_core::AgentRegistration>,
    /// Message backend for inter-agent communication (Redis Streams).
    message_backend: Option<Arc<dyn cog_core::MessageBackend>>,
    /// State backend for shared ContextBoard read/write.
    state_backend: Option<Arc<dyn cog_core::StateBackend>>,
    /// Cross-session reflection engine for learning detection and promotion.
    reflection_engine: Option<Arc<dyn cog_core::ReflectionEngine>>,
    /// Checkpoint store for agent state persistence.
    checkpoint_store: Option<Arc<dyn cog_core::CheckpointStore>>,
    /// Sandbox backend for WASM tool execution.
    sandbox_backend: Option<Arc<dyn cog_core::SandboxBackend>>,
    /// Plugin registry for fetching WASM tool bytes.
    plugin_registry: Option<Arc<dyn cog_core::PluginRegistry>>,
    /// External skill registry for injecting available_skills into system prompt.
    external_skill_registry: Option<Arc<dyn cog_core::ExternalSkillRegistry>>,
    /// Guardrail for automated safety checks on inputs/outputs/tool calls.
    guardrail: Option<Arc<dyn cog_core::Guardrail>>,
    /// Where each finished run's token census is written, keyed by task.
    observability: Option<Arc<dyn cog_core::ObservabilityGateway>>,
    /// Where the loop reports how an attempt started and what the kill left
    /// unresolved. Passed through to every runtime this agent builds.
    metrics: Option<Arc<dyn cog_core::MetricsBackend>>,
    /// Where the loop sends a tool output too large to fit the context window,
    /// so the bytes it drops stay reachable by the reference in the marker.
    tool_output_archive: Option<Arc<dyn crate::archive::ToolOutputArchive>>,
    tool_call_events: Option<Arc<dyn cog_core::EventStore>>,
    /// Broadcast channel capacity for agent events.
    event_channel_capacity: usize,
    /// 持久事件总线投递口。装上之后 AgentEnd 只写总线（broadcast 由
    /// MultiBackendEventConsumer 回灌一次），其余变体仍只走 broadcast。
    event_bus_sink: Option<crate::EventBusSink>,
    /// mpsc channel capacity for agent commands.
    cmd_channel_capacity: usize,
    /// mpsc channel capacity for loop-internal events.
    loop_event_channel_capacity: usize,
    /// Heartbeat interval in seconds.
    heartbeat_interval_secs: u64,
    /// Poll interval for wait_for_idle in milliseconds.
    wait_for_idle_poll_ms: u64,
    /// Messages in the checkpoint the last restore applied; `usize::MAX` = unknown.
    ///
    /// The consumer asks after a restore whether the snapshot carried a dialogue
    /// at all: `restored` with zero messages and `restored` with a conversation
    /// are different observations, and only this side knows which happened.
    last_restored_messages: AtomicUsize,
    /// Set once this object has been retired, and never cleared.
    ///
    /// It is what keeps a retired object out of circulation: the manager's
    /// create path checks it under the lock it inserts into, so a name whose
    /// object was retired is given a new one instead of the dead consumer that
    /// would accept messages and answer none of them.
    retired: AtomicBool,
    /// Task ids filed through `start_task` during the current chat prompt turn.
    ///
    /// A chat employee gets its words from a bare inbox prompt, not from a task
    /// row. The task graph is still the only place work belongs, so a write
    /// tool in that turn is refused until this fills.
    prompt_filed_tasks: Arc<std::sync::Mutex<Vec<String>>>,
    /// Whether this agent object is inside an inbox prompt run right now.
    in_prompt_turn: Arc<std::sync::atomic::AtomicBool>,
}

struct AgentInner {
    /// 这个对象这一刻的相位：开跑、忙、让位、离开。
    ///
    /// 不是持久面上的那一行。持久面（`LifecycleManager`）记的是「这一位在系统
    /// 里处于什么状态」，读者是监管者、调度与界面；这一格随进程消失而消失，
    /// 只回答「手里这个对象现在能不能派活」。两者同名不同物，混用就会让一次
    /// 失败的尝试把一个人的持久状态写成死的——那是这个字段旁边唯一要守的界线。
    state: AgentState,
    cmd_tx: Option<mpsc::Sender<AgentCommand>>,
    task_handle: Option<tokio::task::JoinHandle<()>>,
    consumer_handle: Option<tokio::task::JoinHandle<()>>,
    registry_heartbeat_handle: Option<tokio::task::JoinHandle<()>>,
}

impl Agent {
    pub fn new(config: RuntimeConfig, llm: Arc<dyn cog_core::LlmClient>) -> Self {
        Self::with_channel_capacities(config, llm, 256, 16, 128)
    }

    /// Create an Agent with explicit channel capacities.
    pub fn with_channel_capacities(
        config: RuntimeConfig,
        llm: Arc<dyn cog_core::LlmClient>,
        event_channel_capacity: usize,
        cmd_channel_capacity: usize,
        loop_event_channel_capacity: usize,
    ) -> Self {
        let (event_tx, _) = broadcast::channel::<AgentEvent>(event_channel_capacity);
        Self {
            config,
            tools: ToolRegistry::new(),
            hooks: AgentHooks::default(),
            llm,
            event_tx,
            inner: Arc::new(Mutex::new(AgentInner {
                state: AgentState::Idle,
                cmd_tx: None,
                task_handle: None,
                consumer_handle: None,
                registry_heartbeat_handle: None,
            })),
            wal: None,
            lifecycle: None,
            raw_logger: None,
            registry: None,
            registration: None,
            message_backend: None,
            state_backend: None,
            reflection_engine: None,
            checkpoint_store: None,
            sandbox_backend: None,
            plugin_registry: None,
            external_skill_registry: None,
            guardrail: None,
            observability: None,
            metrics: None,
            tool_output_archive: None,
            tool_call_events: None,
            event_channel_capacity,
            event_bus_sink: None,
            cmd_channel_capacity,
            loop_event_channel_capacity,
            // not-a-bound: 心跳节拍：读的是「多久没动」，不是「一共跑了多久」
            heartbeat_interval_secs: 10,
            wait_for_idle_poll_ms: 50,
            last_restored_messages: AtomicUsize::new(usize::MAX),
            retired: AtomicBool::new(false),
            prompt_filed_tasks: Arc::new(std::sync::Mutex::new(Vec::new())),
            in_prompt_turn: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    pub fn with_raw_logger(mut self, logger: Arc<dyn cog_core::RawLogger>) -> Self {
        self.raw_logger = Some(logger);
        self
    }

    /// Set broadcast channel capacity for agent events.
    pub fn with_event_channel_capacity(mut self, capacity: usize) -> Self {
        self.event_channel_capacity = capacity;
        self
    }

    /// Publish onto the shared cluster-wide event bus instead of a private
    /// per-agent channel, so live observers (WebSocket clients) see this
    /// agent's turns, streaming output, and tool executions as they happen.
    /// Must be called before `start` — subscribers of the old channel would
    /// silently stop receiving events afterwards.
    pub fn with_event_bus(mut self, tx: broadcast::Sender<AgentEvent>) -> Self {
        self.event_tx = tx;
        self
    }

    /// Attach the durable event bus sink. With it, `AgentEnd` events go to the
    /// bus only (broadcast receives them once via the multi-backend consumer
    /// re-injection); every other variant stays broadcast-only.
    /// Must be called before `start`, like [`Self::with_event_bus`].
    pub fn with_event_bus_sink(mut self, sink: crate::EventBusSink) -> Self {
        self.event_bus_sink = Some(sink);
        self
    }

    /// Set mpsc channel capacity for agent commands.
    pub fn with_cmd_channel_capacity(mut self, capacity: usize) -> Self {
        self.cmd_channel_capacity = capacity;
        self
    }

    /// Set mpsc channel capacity for loop-internal events.
    pub fn with_loop_event_channel_capacity(mut self, capacity: usize) -> Self {
        self.loop_event_channel_capacity = capacity;
        self
    }

    /// Set heartbeat interval in seconds.
    pub fn with_heartbeat_interval(mut self, secs: u64) -> Self {
        self.heartbeat_interval_secs = secs;
        self
    }

    /// Set poll interval for wait_for_idle in milliseconds.
    pub fn with_wait_for_idle_poll_ms(mut self, ms: u64) -> Self {
        self.wait_for_idle_poll_ms = ms;
        self
    }

    pub fn with_lifecycle(mut self, lifecycle: Arc<LifecycleManager>) -> Self {
        self.lifecycle = Some(lifecycle);
        self
    }

    pub fn with_tools(mut self, tools: ToolRegistry) -> Self {
        self.tools = tools;
        self
    }

    pub fn with_hooks(mut self, hooks: AgentHooks) -> Self {
        self.hooks = hooks;
        self
    }

    /// Configure the checkpoint store for agent state persistence.
    pub fn with_checkpoint_store(mut self, store: Arc<dyn cog_core::CheckpointStore>) -> Self {
        self.checkpoint_store = Some(store);
        self
    }

    pub fn with_sandbox_backend(mut self, backend: Arc<dyn cog_core::SandboxBackend>) -> Self {
        self.sandbox_backend = Some(backend);
        self
    }

    pub fn with_plugin_registry(mut self, registry: Arc<dyn cog_core::PluginRegistry>) -> Self {
        self.plugin_registry = Some(registry);
        self
    }

    pub fn with_external_skill_registry(
        mut self,
        registry: Arc<dyn cog_core::ExternalSkillRegistry>,
    ) -> Self {
        self.external_skill_registry = Some(registry);
        self
    }

    pub fn with_guardrail(mut self, guardrail: Arc<dyn cog_core::Guardrail>) -> Self {
        self.guardrail = Some(guardrail);
        self
    }

    /// Attach the observability gateway that receives this agent's per-task
    /// token census. Without it the runs still complete; their token spend is
    /// simply never recorded per task.
    pub fn with_observability(mut self, gateway: Arc<dyn cog_core::ObservabilityGateway>) -> Self {
        self.observability = Some(gateway);
        self
    }

    /// Hand the loop the series a resumed attempt reports itself on.
    pub fn with_metrics(mut self, metrics: Arc<dyn cog_core::MetricsBackend>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    /// Hand the loop the surface that archives a tool output too large for the
    /// context window. Without it the output is still cut to fit; what is lost
    /// is the reference to the dropped bytes, so a reader of the transcript sees
    /// a truncation with no way back to the whole.
    pub fn with_tool_output_archive(
        mut self,
        archive: Arc<dyn crate::archive::ToolOutputArchive>,
    ) -> Self {
        self.tool_output_archive = Some(archive);
        self
    }

    /// Hand the loop the event sink a tool call is recorded in.
    ///
    /// Separate from the archive on purpose: the record of a call is not the body
    /// it carried, and a run with no archive still happened.
    pub fn with_tool_call_events(mut self, events: Arc<dyn cog_core::EventStore>) -> Self {
        self.tool_call_events = Some(events);
        self
    }

    pub fn with_wal(mut self, wal: Arc<crate::wal::AgentWal>) -> Self {
        self.wal = Some(wal);
        self
    }

    /// Configure the global agent registry.
    /// When set, `start()` will automatically register this agent.
    pub fn with_registry(mut self, registry: Arc<dyn cog_core::AgentRegistry>) -> Self {
        self.registry = Some(registry);
        self
    }

    /// Configure the registration payload for global registry enrollment.
    pub fn with_registration(mut self, registration: cog_core::AgentRegistration) -> Self {
        self.registration = Some(registration);
        self
    }

    /// Configure the message backend for inter-agent communication.
    pub fn with_message_backend(mut self, backend: Arc<dyn cog_core::MessageBackend>) -> Self {
        self.message_backend = Some(backend);
        self
    }

    /// Configure the state backend for shared ContextBoard access.
    pub fn with_state_backend(mut self, backend: Arc<dyn cog_core::StateBackend>) -> Self {
        self.state_backend = Some(backend);
        self
    }

    /// Attach a reflection engine for cross-session learning and
    /// self-improvement.  When configured, the agent automatically
    /// detects learnings from events, tool results, and context windows.
    pub fn with_reflection_engine(mut self, engine: Arc<dyn cog_core::ReflectionEngine>) -> Self {
        self.reflection_engine = Some(engine);
        self
    }

    /// Start the background agent task. Idempotent.
    /// When a [`LifecycleManager`] is configured this also drives the
    /// state machine: `Init → Registered → Idle`.
    pub async fn start(&self) {
        let mut inner = self.inner.lock().await;
        if inner.cmd_tx.is_some() {
            return;
        }

        let (cmd_tx, cmd_rx) = mpsc::channel(self.cmd_channel_capacity);
        let event_tx = self.event_tx.clone();
        let config = self.config.clone();
        let mut tools = self.tools.clone();
        if let Some(ref sb) = self.sandbox_backend {
            tools.set_sandbox_backend(sb.clone());
        }
        if let Some(ref gr) = self.guardrail {
            tools.set_guardrail(gr.clone());
        }
        if let Some(ref pr) = self.plugin_registry {
            tools.set_plugin_registry(pr.clone());
        }
        let hooks = compose_prompt_gate_hooks(
            self.hooks.clone(),
            self.in_prompt_turn.clone(),
            self.prompt_filed_tasks.clone(),
        );
        let llm = self.llm.clone();
        let wal = self.wal.clone();
        let raw_logger = self.raw_logger.clone();
        let reflection_engine = self.reflection_engine.clone();
        let checkpoint_store = self.checkpoint_store.clone();
        let sandbox_backend = self.sandbox_backend.clone();
        let plugin_registry = self.plugin_registry.clone();
        let external_skill_registry = self.external_skill_registry.clone();
        let event_bus_sink = self.event_bus_sink.clone();
        let observability = self.observability.clone();
        let metrics = self.metrics.clone();
        let tool_output_archive = self.tool_output_archive.clone();
        let tool_call_events = self.tool_call_events.clone();
        // 名册交给运行时的循环：它自己的工号与名字从那一行读。登记在下面
        // 发生，晚于这里——运行时每轮开头才问一次，问到之前不编名字。
        let roster = self.registry.clone();

        let loop_event_cap = self.loop_event_channel_capacity;
        let handle = tokio::spawn(async move {
            let (loop_event_tx, mut loop_event_rx) = mpsc::channel(loop_event_cap);
            let mut agent_loop = AgentRuntime::new(config, loop_event_tx)
                .with_tools(tools)
                .with_hooks(hooks);
            if let Some(ref roster) = roster {
                agent_loop = agent_loop.with_roster(roster.clone());
            }
            if let Some(ref sb) = sandbox_backend {
                agent_loop = agent_loop.with_sandbox_backend(sb.clone());
            }
            if let Some(ref pr) = plugin_registry {
                agent_loop = agent_loop.with_plugin_registry(pr.clone());
                if let Some(ref esr) = external_skill_registry {
                    agent_loop = agent_loop.with_external_skill_registry(esr.clone());
                }
            }
            if let Some(ref w) = wal {
                agent_loop = agent_loop.with_wal(w.clone());
            }
            if let Some(ref rl) = raw_logger {
                agent_loop = agent_loop.with_raw_logger(rl.clone());
            }
            if let Some(ref re) = reflection_engine {
                agent_loop = agent_loop.with_reflection_engine(re.clone());
                let _reviewer_handle = re.start_reviewer();
            }
            if let Some(ref cp) = checkpoint_store {
                agent_loop = agent_loop.with_checkpoint_store(cp.clone());
            }
            if let Some(ref ob) = observability {
                agent_loop = agent_loop.with_observability(ob.clone());
            }
            if let Some(ref m) = metrics {
                agent_loop = agent_loop.with_metrics(m.clone());
            }
            if let Some(ref ar) = tool_output_archive {
                agent_loop = agent_loop.with_tool_output_archive(ar.clone());
            }
            if let Some(ref events) = tool_call_events {
                agent_loop = agent_loop.with_tool_call_events(events.clone());
            }

            // Forward events from AgentRuntime mpsc to Agent broadcast
            let forward_event_tx = event_tx.clone();
            let forward_sink = event_bus_sink.clone();
            let forward_handle = tokio::spawn(async move {
                while let Some(event) = loop_event_rx.recv().await {
                    forward_event(event, &forward_event_tx, forward_sink.as_ref());
                }
            });

            run_agent_task(&mut agent_loop, cmd_rx, event_tx, llm).await;

            forward_handle.abort();
        });

        inner.cmd_tx = Some(cmd_tx);
        inner.task_handle = Some(handle);
        inner.state = AgentState::Idle;

        // Lifecycle integration: Init → Registered → Idle。
        //
        // 登记失败要说出来：这一位会在持久面上没有行，而它照样会跑、照样花钱
        // ——读面看到的是「这位员工不在任何一格上」，一个沉默的缺口。
        if let Some(ref lifecycle) = self.lifecycle {
            let agent_id = &self.config.agent_id;
            if let Err(e) = lifecycle.register(agent_id).await {
                tracing::warn!(
                    agent_id,
                    error = %e,
                    "this employee could not be put on the lifecycle row; it will run without one"
                );
            }
            cog_core::ignore_lost!(lifecycle.transition(agent_id, AgentState::Registered).await);
            cog_core::ignore_lost!(lifecycle.transition(agent_id, AgentState::Idle).await);
        }

        // Global registry integration: register this agent so supervisors
        // and orchestrators can discover it.
        if let Some(ref registry) = self.registry {
            if let Some(ref registration) = self.registration {
                cog_core::ignore_lost!(registry.register(registration).await);
                // Spawn periodic heartbeat to keep the registration alive.
                // A lost key (TTL expiry, Redis flush, another replica's
                // shutdown) must not silence this agent forever: re-register
                // on the next beat instead of warning until restart.
                let agent_id = registration.agent_id.clone();
                let registration = registration.clone();
                let registry = registry.clone();
                let interval = std::time::Duration::from_secs(self.heartbeat_interval_secs);
                let heartbeat_handle = tokio::spawn(async move {
                    let mut ticker = tokio::time::interval(interval);
                    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    loop {
                        ticker.tick().await;
                        if let Err(e) = registry.heartbeat(&agent_id).await {
                            if let Err(re) = registry.register(&registration).await {
                                tracing::warn!(
                                    "Registry heartbeat+re-register failed for {}: {} / {}",
                                    agent_id,
                                    e,
                                    re
                                );
                            }
                        }
                    }
                });
                inner.registry_heartbeat_handle = Some(heartbeat_handle);
            }
        }
    }

    /// Subscribe to agent lifecycle events.
    pub fn subscribe(&self) -> broadcast::Receiver<AgentEvent> {
        self.event_tx.subscribe()
    }

    /// Send a new prompt and start a fresh agent run.
    /// State machine: `Idle → Active → Completing → Idle` on success,
    /// `Active → Dead` on failure.
    pub async fn prompt(&self, input: serde_json::Value) -> SFResult<serde_json::Value> {
        self.dispatch_prompt(None, input, None).await
    }

    /// Inherent counterpart of [`cog_core::Agent::prompt_for_task`] for callers
    /// holding the concrete type.
    pub async fn prompt_for_task(
        &self,
        task_id: &str,
        input: serde_json::Value,
    ) -> SFResult<serde_json::Value> {
        self.dispatch_prompt(Some(task_id.to_string()), input, None)
            .await
    }

    /// 为一句已知的意图跑一轮：派出去的活会挂上那个身份。
    pub async fn prompt_for_intent(
        &self,
        input: serde_json::Value,
        intent_id: Option<String>,
    ) -> SFResult<serde_json::Value> {
        self.dispatch_prompt(None, input, intent_id).await
    }

    /// The change this task's checkout holds, as git prints it.
    ///
    /// The tree a run was given is the one it edited, so a diff taken from it
    /// is what the run did rather than what it said it did: git derives the
    /// path headers, the context and the hunk counts from the files themselves.
    /// `git add -N` first, so a file the run created is part of the diff rather
    /// than an untracked leftover the diff would silently omit.
    ///
    /// `exclude` names files to leave out. A run that writes its own answer into
    /// the tree — which is what a run told to take its answer from `git diff`
    /// may well do — leaves a file that is a copy of a change, and a diff that
    /// carried it would be applied as a change that creates it. Excluding it
    /// here is the only place the file can be left out: downstream, it is
    /// indistinguishable from a file the round meant to add.
    ///
    /// No backend, a failed command, an empty answer or a name that is not a
    /// plain file name is `Ok(None)`, not an error: a change that cannot be read
    /// from a tree is the caller's typed artifact to keep, and failing here
    /// would turn "no checkout" into "the round produced nothing". What the text
    /// means is the caller's to judge — this crate runs commands, it does not
    /// know what a change artifact is.
    pub async fn workspace_change(
        &self,
        task_id: &str,
        exclude: &[String],
    ) -> SFResult<Option<String>> {
        let Some(backend) = self.sandbox_backend.as_ref() else {
            return Err(SFError::Agent(
                "no sandbox backend to read the run's checkout".into(),
            ));
        };
        let Some(command) = workspace_change_command(exclude) else {
            tracing::warn!(
                task_id,
                "a name to leave out of the checkout's diff is not a plain file name; keeping \
                 the generated artifact rather than running a command that would carry it"
            );
            return Ok(None);
        };
        let req = cog_core::SandboxRequest {
            task_id: task_id.to_string(),
            agent_id: self.config.agent_id.clone(),
            payload: cog_core::SandboxPayload::Command { command },
            input: serde_json::Value::Null,
            limits: Default::default(),
        };
        let result = backend.execute(&req).await?;
        if result.exit_code != 0 {
            tracing::warn!(
                task_id,
                exit_code = result.exit_code,
                stderr = %result.stderr,
                "could not read the run's change from its checkout; keeping the generated artifact"
            );
        }
        Ok(workspace_change_from(&result))
    }

    async fn dispatch_prompt(
        &self,
        task_id: Option<String>,
        input: serde_json::Value,
        intent_id: Option<String>,
    ) -> SFResult<serde_json::Value> {
        self.start().await;
        let (result_tx, result_rx) = oneshot::channel();

        {
            let mut inner = self.inner.lock().await;
            inner.state = AgentState::Active;
            let cmd_tx = inner
                .cmd_tx
                .as_ref()
                .ok_or_else(|| SFError::Agent("Agent not started".into()))?;
            cmd_tx
                .send(AgentCommand::Prompt {
                    task_id,
                    input,
                    intent_id,
                    result_tx,
                })
                .await
                .map_err(|_| SFError::Agent("Command channel closed".into()))?;
        }

        if let Some(ref lifecycle) = self.lifecycle {
            let _ = lifecycle
                .transition(&self.config.agent_id, AgentState::Active)
                .await;
        }

        match result_rx.await {
            Ok(result) => {
                let mut inner = self.inner.lock().await;
                if result.is_ok() {
                    inner.state = AgentState::Idle;
                    if let Some(ref lifecycle) = self.lifecycle {
                        let agent_id = &self.config.agent_id;
                        cog_core::ignore_lost!(
                            lifecycle.transition(agent_id, AgentState::Completing).await
                        );
                        cog_core::ignore_lost!(
                            lifecycle.transition(agent_id, AgentState::Idle).await
                        );
                    }
                } else {
                    // 这一条没答上来，不等于是个死人：循环还在，下一次派发照样
                    // 能接活。把持久面写成 Dead 会让监管者把它报成死的、再平衡
                    // 把它排除在外——一次失败的尝试就把一个活着的员工永久请出
                    // 名册。真正死掉的是通道那一侧（下面 `Err(_)` 分支）：命令都
                    // 没人接了，那才说明这个对象完了。
                    inner.state = AgentState::Idle;
                    if let Some(ref lifecycle) = self.lifecycle {
                        let agent_id = &self.config.agent_id;
                        cog_core::ignore_lost!(
                            lifecycle.transition(agent_id, AgentState::Completing).await
                        );
                        cog_core::ignore_lost!(
                            lifecycle.transition(agent_id, AgentState::Idle).await
                        );
                    }
                }
                result
            }
            Err(_) => {
                let cause = self.note_unanswered().await;
                if let Some(ref lifecycle) = self.lifecycle {
                    let _ = lifecycle
                        .transition(&self.config.agent_id, AgentState::Dead)
                        .await;
                }
                Err(cause)
            }
        }
    }

    /// Continue the conversation with additional input.
    /// Context is preserved across calls.
    pub async fn continue_(&self, input: serde_json::Value) -> SFResult<serde_json::Value> {
        self.start().await;
        let (result_tx, result_rx) = oneshot::channel();

        {
            let mut inner = self.inner.lock().await;
            inner.state = AgentState::Active;
            let cmd_tx = inner
                .cmd_tx
                .as_ref()
                .ok_or_else(|| SFError::Agent("Agent not started".into()))?;
            cmd_tx
                .send(AgentCommand::Continue { input, result_tx })
                .await
                .map_err(|_| SFError::Agent("Command channel closed".into()))?;
        }

        if let Some(ref lifecycle) = self.lifecycle {
            let _ = lifecycle
                .transition(&self.config.agent_id, AgentState::Active)
                .await;
        }

        match result_rx.await {
            Ok(result) => {
                let mut inner = self.inner.lock().await;
                if result.is_ok() {
                    inner.state = AgentState::Idle;
                    if let Some(ref lifecycle) = self.lifecycle {
                        let agent_id = &self.config.agent_id;
                        cog_core::ignore_lost!(
                            lifecycle.transition(agent_id, AgentState::Completing).await
                        );
                        cog_core::ignore_lost!(
                            lifecycle.transition(agent_id, AgentState::Idle).await
                        );
                    }
                } else {
                    // 这一条没答上来，不等于是个死人：循环还在，下一次派发照样
                    // 能接活。把持久面写成 Dead 会让监管者把它报成死的、再平衡
                    // 把它排除在外——一次失败的尝试就把一个活着的员工永久请出
                    // 名册。真正死掉的是通道那一侧（下面 `Err(_)` 分支）：命令都
                    // 没人接了，那才说明这个对象完了。
                    inner.state = AgentState::Idle;
                    if let Some(ref lifecycle) = self.lifecycle {
                        let agent_id = &self.config.agent_id;
                        cog_core::ignore_lost!(
                            lifecycle.transition(agent_id, AgentState::Completing).await
                        );
                        cog_core::ignore_lost!(
                            lifecycle.transition(agent_id, AgentState::Idle).await
                        );
                    }
                }
                result
            }
            Err(_) => {
                let cause = self.note_unanswered().await;
                if let Some(ref lifecycle) = self.lifecycle {
                    let _ = lifecycle
                        .transition(&self.config.agent_id, AgentState::Dead)
                        .await;
                }
                Err(cause)
            }
        }
    }

    /// 一次没人回答之后，把这个对象恢复成「下一条命令还能接着跑」的样子，并把原因交回去。
    ///
    /// 把手（`task_handle`）与命令通道（`cmd_tx`）此前是一起被当成一次性的：错误路径
    /// 把把手取走，于是这个对象之后每一次失败都只能写「没有人留下把手说为什么」——
    /// 真正的原因（一次 panic 的 payload）从第一次之后就再也读不到了。
    ///
    /// 反过来，循环已经退出的那一档留着 `cmd_tx` 更糟：`start()` 只看 `cmd_tx` 在不在，
    /// 于是它直接返回，此后每一次派发都在一个没有循环的对象上瞬间失败，一次模型调用
    /// 都不会发生。集群库实测（2026-11-06）一条 CI 修复单正是这样连着办完八轮：
    /// `-fix` 到 `-fix-r8`，两小时四十分、每一轮都是同一句「Task ended without
    /// answering」，而根因两个字都没留下。
    ///
    /// 所以这里按「循环还在不在」分开处置：还在跑的最多只是这一条没答，把手放回去，
    /// 下一次失败仍能说出是谁没答；已经退出的清掉 `cmd_tx`，让下一次 `start()` 重新
    /// 拉起一个循环——死掉的循环不该被当成活的对象继续派活。
    async fn note_unanswered(&self) -> SFError {
        let mut handle = { self.inner.lock().await.task_handle.take() };
        let cause = unanswered_run(&mut handle).await;
        let mut inner = self.inner.lock().await;
        if loop_is_gone(handle.as_ref()) {
            inner.cmd_tx = None;
        } else {
            inner.task_handle = handle;
        }
        inner.state = AgentState::Dead;
        cause
    }

    /// Send a steering instruction (injected as a system message).
    pub async fn steer(&self, instruction: String) -> SFResult<()> {
        self.start().await;
        let inner = self.inner.lock().await;
        let cmd_tx = inner
            .cmd_tx
            .as_ref()
            .ok_or_else(|| SFError::Agent("Agent not started".into()))?;
        cmd_tx
            .send(AgentCommand::Steer { instruction })
            .await
            .map_err(|_| SFError::Agent("Command channel closed".into()))?;
        Ok(())
    }

    /// Abort the current run and reset to idle.
    /// State machine: `Active → Completing → Inactive → Init → Registered → Idle`.
    pub async fn abort(&self) -> SFResult<()> {
        if let Some(ref lifecycle) = self.lifecycle {
            let agent_id = &self.config.agent_id;
            cog_core::ignore_lost!(lifecycle.transition(agent_id, AgentState::Completing).await);
            cog_core::ignore_lost!(lifecycle.transition(agent_id, AgentState::Inactive).await);
        }

        {
            let mut inner = self.inner.lock().await;
            if let Some(handle) = inner.task_handle.take() {
                handle.abort();
            }
            if let Some(handle) = inner.consumer_handle.take() {
                handle.abort();
            }
            if let Some(handle) = inner.registry_heartbeat_handle.take() {
                handle.abort();
            }
            inner.cmd_tx = None;
            inner.state = AgentState::Inactive;
        }

        // Restart the background task
        self.start().await;
        Ok(())
    }

    /// Whether [`Self::retire`] has been called on this object.
    pub fn is_retired(&self) -> bool {
        self.retired.load(Ordering::SeqCst)
    }

    /// Leave for good: stop the consumer, stop the heartbeat, deregister, and
    /// mark the object so no caller is ever handed it again.
    ///
    /// This is not [`Self::abort`]. `abort` cancels the current run and then
    /// starts the agent again — it resets, it does not leave. Everything that
    /// makes an agent cost something (a consumer, a socket, a registry entry)
    /// survives it. `retire` is the one-way door.
    ///
    /// The consumer is stopped by telling its read loop to finish, not by
    /// dropping the loop's future. A cancelled `XREADGROUP` may already have
    /// been answered — the server put the message in the group's pending list
    /// while the client threw the answer away without acking it — and nothing
    /// in this tree reclaims a pending entry. The flag is read between reads,
    /// so leaving costs at most one block period and loses nothing.
    ///
    /// Idempotent: the second call reports `performed: false` and touches
    /// nothing, so a task that reaches its terminal state twice does not pay
    /// for the same retirement twice.
    ///
    /// A consumer that outlasts the budget is reported, not raised: the object
    /// has left the roster by then either way, and an error would leave the
    /// caller unable to tell "the message outlived the wait" from "the
    /// retirement did not happen".
    pub async fn retire(&self) -> RetireReport {
        if self.retired.swap(true, Ordering::SeqCst) {
            return RetireReport::already_retired();
        }

        // Read before anything is torn down: afterwards the state says Inactive
        // no matter what the agent was doing, and "it was busy" is the
        // difference between a retirement that waited for a turn and one that
        // gave up on it.
        let was_busy = {
            let inner = self.inner.lock().await;
            matches!(inner.state, AgentState::Active | AgentState::Completing)
        };

        let consumer_stopped = self.stop_consumer().await;

        if let Some(ref lifecycle) = self.lifecycle {
            let agent_id = &self.config.agent_id;
            cog_core::ignore_lost!(lifecycle.transition(agent_id, AgentState::Inactive).await);
        }
        if let Some(ref registry) = self.registry {
            if let Err(e) = registry.deregister(&self.config.agent_id).await {
                // A registry that cannot drop the entry is worth a line, but it
                // does not make the object live again: the local roster is what
                // decides who is handed out, and it is about to lose this one.
                tracing::warn!(
                    agent_id = %self.config.agent_id,
                    "retire could not deregister the agent: {e}"
                );
            }
        }

        {
            let mut inner = self.inner.lock().await;
            if let Some(handle) = inner.registry_heartbeat_handle.take() {
                handle.abort();
            }
            if let Some(handle) = inner.task_handle.take() {
                handle.abort();
            }
            inner.cmd_tx = None;
            inner.state = AgentState::Inactive;
        }

        if !consumer_stopped {
            // The loop is told either way; what timed out is only the wait for
            // it to finish, which means the handler it is inside is still
            // running. This is a reading, not a failure of the retirement: the
            // object is out of the roster either way, and a caller that turned
            // it into an error would have no way to say which of "the message
            // outlived the budget" and "the retirement did not happen" it saw.
            tracing::warn!(
                agent_id = %self.config.agent_id,
                busy = was_busy,
                budget_secs = AGENT_RETIRE_TIMEOUT.as_secs(),
                "agent retired, but its consumer was still running when the budget ran out"
            );
        }
        RetireReport {
            performed: true,
            consumer_ended: consumer_stopped,
            was_busy,
        }
    }

    /// Tell this agent's read loop to finish and wait for its task to end.
    ///
    /// Returns whether the loop ended inside the retirement budget. A backend
    /// the agent never attached has no loop to stop, which counts as stopped:
    /// there is nothing left running behind the object.
    async fn stop_consumer(&self) -> bool {
        let Some(backend) = self.message_backend.clone() else {
            return true;
        };
        let consumer = crate::consumer::AgentConsumer::new(&self.config.agent_id, backend.clone());
        let inbox = consumer.inbox_stream().to_string();
        let group = format!("agent-{}", self.config.agent_id);

        let handle = {
            let mut inner = self.inner.lock().await;
            inner.consumer_handle.take()
        };
        backend.stop_stream(&inbox, &group).await;
        let Some(handle) = handle else {
            return true;
        };
        // wall: 等=一个忙着的消费者走到空闲 / 等不到=这一趟退役不再等，回收照常交回 / 续跑=不适用：退役是一次性的，重来就是第二次退役
        tokio::time::timeout(AGENT_RETIRE_TIMEOUT, handle)
            .await
            .is_ok()
    }

    /// Wait until the agent is no longer active or completing.
    pub async fn wait_for_idle(&self) -> SFResult<()> {
        loop {
            let state = {
                let inner = self.inner.lock().await;
                inner.state
            };
            if !matches!(state, AgentState::Active | AgentState::Completing) {
                return Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(self.wait_for_idle_poll_ms)).await;
        }
    }

    /// Capture a snapshot of the current agent state.
    /// Returns a [`cog_core::AgentCheckpoint`] that can be persisted and later
    /// restored via [`Self::restore`].
    pub async fn snapshot(
        &self,
        task_id: impl Into<String>,
    ) -> SFResult<cog_core::AgentCheckpoint> {
        self.start().await;
        let (result_tx, result_rx) = oneshot::channel();

        let inner = self.inner.lock().await;
        let cmd_tx = inner
            .cmd_tx
            .as_ref()
            .ok_or_else(|| SFError::Agent("Agent not started".into()))?;
        cmd_tx
            .send(AgentCommand::Snapshot {
                task_id: task_id.into(),
                result_tx,
            })
            .await
            .map_err(|_| SFError::Agent("Command channel closed".into()))?;
        drop(inner);

        result_rx
            .await
            .map_err(|_| SFError::Agent("Snapshot task aborted".into()))?
    }

    /// Restore agent state from a snapshot.
    /// Aborts any in-flight work, restores context and state from the
    /// snapshot, and restarts the background task so that execution
    /// can continue.
    pub async fn restore(&self, snapshot: &cog_core::AgentCheckpoint) -> SFResult<()> {
        // Abort current task and reset channels
        {
            let mut inner = self.inner.lock().await;
            if let Some(handle) = inner.task_handle.take() {
                handle.abort();
            }
            if let Some(handle) = inner.registry_heartbeat_handle.take() {
                handle.abort();
            }
            inner.cmd_tx = None;
            inner.state = AgentState::Idle;
        }

        self.last_restored_messages.store(
            snapshot.context_window.len(),
            std::sync::atomic::Ordering::Relaxed,
        );
        // Restart background task with restored snapshot
        self.start_with_snapshot(snapshot.clone()).await;
        Ok(())
    }

    /// Restore agent state from a persisted checkpoint by id.
    /// Loads the checkpoint from the configured store, then restores
    /// the agent state and replays events from the stored offset.
    pub async fn restore_from_id(&self, checkpoint_id: &str) -> SFResult<()> {
        let store = self
            .checkpoint_store
            .as_ref()
            .ok_or_else(|| SFError::Agent("No checkpoint store configured".into()))?;
        let checkpoint = store
            .load(checkpoint_id)
            .await
            .map_err(|e| SFError::Agent(format!("Checkpoint load failed: {e}")))?
            .ok_or_else(|| SFError::Agent(format!("Checkpoint not found: {checkpoint_id}")))?;
        self.restore(&checkpoint).await
    }

    /// Start the background agent task with a pre-restored snapshot.
    /// This is like [`start`](Self::start) but seeds the `AgentRuntime`
    /// with state from a snapshot instead of a blank slate.
    async fn start_with_snapshot(&self, snapshot: cog_core::AgentCheckpoint) {
        let mut inner = self.inner.lock().await;
        if inner.cmd_tx.is_some() {
            return;
        }

        let (cmd_tx, cmd_rx) = mpsc::channel(self.cmd_channel_capacity);
        let event_tx = self.event_tx.clone();
        let config = self.config.clone();
        let mut tools = self.tools.clone();
        if let Some(ref sb) = self.sandbox_backend {
            tools.set_sandbox_backend(sb.clone());
        }
        if let Some(ref gr) = self.guardrail {
            tools.set_guardrail(gr.clone());
        }
        if let Some(ref pr) = self.plugin_registry {
            tools.set_plugin_registry(pr.clone());
        }
        let hooks = compose_prompt_gate_hooks(
            self.hooks.clone(),
            self.in_prompt_turn.clone(),
            self.prompt_filed_tasks.clone(),
        );
        let llm = self.llm.clone();
        let wal = self.wal.clone();
        let raw_logger = self.raw_logger.clone();
        let reflection_engine = self.reflection_engine.clone();
        let checkpoint_store = self.checkpoint_store.clone();
        let sandbox_backend = self.sandbox_backend.clone();
        let plugin_registry = self.plugin_registry.clone();
        let event_bus_sink = self.event_bus_sink.clone();
        let observability = self.observability.clone();
        let metrics = self.metrics.clone();
        let tool_output_archive = self.tool_output_archive.clone();
        let tool_call_events = self.tool_call_events.clone();
        // 与 `start` 同一条理由：恢复出来的这个对象也是名册上的同一个人。
        let roster = self.registry.clone();

        let loop_event_cap = self.loop_event_channel_capacity;
        let handle = tokio::spawn(async move {
            let (loop_event_tx, mut loop_event_rx) = mpsc::channel(loop_event_cap);
            let mut agent_loop = AgentRuntime::new(config, loop_event_tx)
                .with_tools(tools)
                .with_hooks(hooks);
            if let Some(ref roster) = roster {
                agent_loop = agent_loop.with_roster(roster.clone());
            }
            if let Some(ref sb) = sandbox_backend {
                agent_loop = agent_loop.with_sandbox_backend(sb.clone());
            }
            if let Some(ref pr) = plugin_registry {
                agent_loop = agent_loop.with_plugin_registry(pr.clone());
            }
            if let Some(ref w) = wal {
                agent_loop = agent_loop.with_wal(w.clone());
            }
            if let Some(ref rl) = raw_logger {
                agent_loop = agent_loop.with_raw_logger(rl.clone());
            }
            if let Some(ref re) = reflection_engine {
                agent_loop = agent_loop.with_reflection_engine(re.clone());
                let _reviewer_handle = re.start_reviewer();
            }
            if let Some(ref cp) = checkpoint_store {
                agent_loop = agent_loop.with_checkpoint_store(cp.clone());
            }
            if let Some(ref ob) = observability {
                agent_loop = agent_loop.with_observability(ob.clone());
            }
            if let Some(ref m) = metrics {
                agent_loop = agent_loop.with_metrics(m.clone());
            }
            if let Some(ref ar) = tool_output_archive {
                agent_loop = agent_loop.with_tool_output_archive(ar.clone());
            }
            if let Some(ref events) = tool_call_events {
                agent_loop = agent_loop.with_tool_call_events(events.clone());
            }

            // Restore state from snapshot before running
            if let Err(e) = agent_loop.restore(&snapshot) {
                tracing::error!("Failed to restore snapshot: {}", e);
            }

            // Replay events after snapshot offset if WAL is available.
            // 重放直发 broadcast 做本地状态重建，不过运行时 mpsc——mpsc 下游
            // 的总线投递只认活体流量，重放事件再进总线会被摄取侧当成新事件
            // 重复建档。
            if snapshot.event_offset > 0 {
                if let Err(e) = agent_loop
                    .replay_events(snapshot.event_offset, &event_tx)
                    .await
                {
                    tracing::warn!("Event replay failed: {}", e);
                }
            }

            // Forward events from AgentRuntime mpsc to Agent broadcast
            let forward_event_tx = event_tx.clone();
            let forward_sink = event_bus_sink.clone();
            let forward_handle = tokio::spawn(async move {
                while let Some(event) = loop_event_rx.recv().await {
                    forward_event(event, &forward_event_tx, forward_sink.as_ref());
                }
            });

            run_agent_task(&mut agent_loop, cmd_rx, event_tx, llm).await;

            forward_handle.abort();
        });

        inner.cmd_tx = Some(cmd_tx);
        inner.task_handle = Some(handle);
    }

    /// Reset the agent, clearing all context and state.
    ///
    /// The reset runs on the agent's own command loop instead of tearing that
    /// loop down and building another. The command channel and the inbox
    /// consumer are what make this object reachable: a reset that drops both
    /// leaves an agent that still answers a prompt and receives nothing, because
    /// the consumer is gone and only `start_consumer` brings one back — and
    /// nothing calls it on a live agent. An employee waiting between work items
    /// is exactly that object.
    pub async fn reset(&self) -> SFResult<()> {
        self.start().await;
        let (result_tx, result_rx) = oneshot::channel();
        {
            let inner = self.inner.lock().await;
            let cmd_tx = inner
                .cmd_tx
                .as_ref()
                .ok_or_else(|| SFError::Agent("Agent not started".into()))?;
            cmd_tx
                .send(AgentCommand::Reset { result_tx })
                .await
                .map_err(|_| SFError::Agent("Command channel closed".into()))?;
        }
        let result = result_rx
            .await
            .map_err(|_| SFError::Agent("reset channel closed".into()))?;
        if result.is_ok() {
            self.inner.lock().await.state = AgentState::Idle;
        }
        result
    }

    /// Get the current agent state.
    pub async fn state(&self) -> AgentState {
        let inner = self.inner.lock().await;
        inner.state
    }

    /// Direct streaming access to the underlying LLM provider.
    /// Bypasses AgentRuntime, tool execution, and state management.
    /// Use this when you need raw LLM streaming without agent behavior
    /// (e.g., simple one-shot completions, UI text streaming).
    pub async fn chat_stream(
        &self,
        messages: &[cog_core::Message],
        options: &cog_core::ChatOptions,
    ) -> SFResult<cog_core::AssistantMessageEventStream> {
        self.llm.chat_stream(messages, options).await
    }

    /// Direct streaming completion access to the underlying LLM provider.
    /// Bypasses AgentRuntime, tool execution, and state management.
    pub async fn complete_stream(
        &self,
        prompt: &str,
        options: &cog_core::CompleteOptions,
    ) -> SFResult<cog_core::AssistantMessageEventStream> {
        self.llm.complete_stream(prompt, options).await
    }

    /// Review an output string using the agent's self-review capability.
    /// Delegates to [`crate::SelfReviewLoop`] internally.
    pub async fn review_output(
        &self,
        output: &str,
        config: &cog_core::SelfReviewConfig,
    ) -> SFResult<cog_core::SelfReviewResult> {
        let loop_ = self.self_review_loop(config);
        loop_
            .review(output, self.llm.as_ref())
            .await
            .map(|(_, result)| result)
    }

    /// 这个 agent 的自审循环：花销记在它头上，判据按它手上这份活交什么挑。
    ///
    /// 两个入口一个构造点：`actor` 是归因（谁的账），`deliverable` 是判据
    /// （判的什么物），`stated_directions` 是有人就这件活说过的方向（往哪儿
    /// 算好）。三者分开是因为它们此前共用「角色名」这一个词，同一个人换个
    /// 任务就判错；方向则根本没有入口，人说的话到不了判活的那一侧。
    fn self_review_loop(
        &self,
        config: &cog_core::SelfReviewConfig,
    ) -> crate::self_review::SelfReviewLoop {
        crate::self_review::SelfReviewLoop::new(config.clone())
            .with_actor(self.review_actor())
            .with_deliverable(self.config.deliverable)
            .with_stated_directions(self.config.stated_directions.clone())
    }

    /// Token-attribution label for reviews this agent runs on its own output.
    /// The role is part of the label so review spend lands in the same
    /// per-agent bucket as the rest of the agent's calls.
    fn review_actor(&self) -> String {
        crate::self_review::self_review_actor(&self.config.role)
    }

    /// Review an output and return the (possibly revised) text along with the
    /// review result, preserving the SelfReviewLoop revision.
    pub async fn review_and_revise(
        &self,
        output: &str,
        config: &cog_core::SelfReviewConfig,
    ) -> SFResult<(String, cog_core::SelfReviewResult)> {
        let loop_ = self.self_review_loop(config);
        loop_.review(output, self.llm.as_ref()).await
    }

    /// Review an output that belongs to DAG task `task_id`.
    ///
    /// The label and the task are two cells on the ledger, so both travel: the
    /// actor says which role spent the tokens, the task says which piece of
    /// work they were spent on. Without the second, a change's own review cost
    /// is not part of that change's cost.
    pub async fn review_and_revise_for_task(
        &self,
        output: &str,
        config: &cog_core::SelfReviewConfig,
        task_id: &str,
    ) -> SFResult<(String, cog_core::SelfReviewResult)> {
        let loop_ = self.self_review_loop(config).with_task(task_id);
        loop_.review(output, self.llm.as_ref()).await
    }

    /// Start a background consumer that listens for [`InboxMessage`]s on
    /// this agent's Redis Streams inbox.
    /// Idempotent: if a consumer is already running this returns immediately.
    pub async fn start_consumer<F, Fut>(&self, handler: F) -> SFResult<()>
    where
        F: FnMut(InboxMessage) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = SFResult<()>> + Send,
    {
        let mut inner = self.inner.lock().await;
        if inner.consumer_handle.is_some() {
            return Ok(());
        }

        let backend = self
            .message_backend
            .clone()
            .ok_or_else(|| SFError::Agent("MessageBackend not configured".into()))?;
        let agent_id = self.config.agent_id.clone();
        let started_id = agent_id.clone();

        // Returning before the consumer reads would hand the caller an object
        // that is on the roster, answers prompts and hears nothing — the one
        // failure mode nobody can see from outside. So this waits for the
        // instant the group exists and the read is subscribed, and reports a
        // consumer that died before it got there instead of storing a handle
        // to a loop that is already gone.
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();

        let handle = tokio::spawn(async move {
            // 收件箱的全部责任都在 `AgentConsumer` 里：建组、读新消息、交给
            // handler、按 handler 的结果决定 ack 还是留 pending、把上一条命
            // 留在挂起列表里的消息认领回来。这里曾经另写了一份只读的循环，
            // 少了最后那一步——而少的那一步恰好是唯一能把「上一个进程读到、
            // 还没 ack 就死了」的消息接过来的人。实测 2026-11-07：一条发给员工
            // 的消息从 11-05 21:58 一直挂在挂起列表上，1.8 天里没有任何一个人
            // 读它；它在滞后读数里也看不见，因为挂起不是滞后。
            let consumer = crate::consumer::AgentConsumer::new(&agent_id, backend);
            if let Err(e) = consumer.run_announcing_ready(handler, Some(ready_tx)).await {
                // 这条循环只在起步失败时返回：收件箱从此没人读，而对象仍然
                // 在名册上、心跳照打——那正是「在线但永远不回话」的样子。
                tracing::error!(
                    agent_id = %agent_id,
                    error = %e,
                    "the inbox consumer stopped: nothing delivered to this agent \
                 will run until the pool rebuilds it"
                );
            }
        });

        inner.consumer_handle = Some(handle);
        drop(inner);

        if ready_rx.await.is_err() {
            let mut inner = self.inner.lock().await;
            inner.consumer_handle = None;
            return Err(SFError::Agent(format!(
                "the inbox consumer for {started_id} stopped before it began reading; \
                 nothing published to this agent would run"
            )));
        }
        Ok(())
    }

    /// Send an [`InboxMessage`] to another agent's inbox.
    pub async fn send_message(
        to_agent_id: &str,
        message: InboxMessage,
        backend: &dyn cog_core::MessageBackend,
    ) -> SFResult<()> {
        crate::consumer::AgentConsumer::send_message(to_agent_id, message, backend).await
    }

    /// Execute one message delivered to this agent's inbox.
    ///
    /// The inbox subscription used to receive every message and drop it, so an
    /// agent could be addressed but never answered. Running the command here is
    /// what turns the subscription into a delivery channel.
    ///
    /// A `Prompt` that names a `reply_stream` publishes its result there, so
    /// the sender reads the answer with the same backend API it published
    /// with. A prompt without one still runs for its side effects: the run's
    /// events reach the broadcast and the event plane as any other run does.
    /// Errors propagate to the consumer, which leaves the message pending
    /// instead of acking a run that never happened.
    pub async fn handle_inbox(&self, msg: InboxMessage) -> SFResult<()> {
        match msg {
            InboxMessage::Prompt {
                goal,
                reply_stream,
                from_agent,
                intent,
            } => {
                // 一条 Prompt 是「开始一次新的运行」，不是「接着说」——后者是
                // `Continue`，下面那一条。员工无状态：上一轮留在窗口里的对话
                // 不属于这一次，这一次从账（尝试日志）与这条消息重建。要接着
                // 中断的那次尝试往下跑，靠的是日志续跑——日志按员工 id 记，
                // 交付过的上一段已关闭，没交付的那一段留开着，铺回的是那份账，
                // 不是这个窗口。
                //
                // 不清的话，同一个对象连着收到的两条活会接成一段对话：模型读到
                // 上一件活的请求与它工具的结果，并把那些当成这一件的前提——它不
                // 报错，它只是照着别人的活说。
                self.reset().await?;
                // 这一轮的第一句话是这条消息，出处由消息自己带着走：收件人手里
                // 只有它，查不到第二处。渲染与对话员工那一条路共用一份（见
                // `crate::inbox`），两条路上的同一条消息因此读起来一模一样。
                let spoken = match &goal {
                    serde_json::Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                let input = serde_json::Value::String(crate::inbox::with_sender(
                    from_agent.as_deref(),
                    &spoken,
                ));
                if let Ok(mut filed) = self.prompt_filed_tasks.lock() {
                    filed.clear();
                }
                let _prompt_turn = PromptTurnGuard::enter(self.in_prompt_turn.clone());
                let out = self.prompt_for_intent(input, intent).await?;
                if let Some(stream) = reply_stream {
                    publish_inbox_reply(self.message_backend.as_ref(), &stream, &out).await?;
                }
                Ok(())
            }
            InboxMessage::Continue {
                instruction,
                from_agent,
                ..
            } => {
                let input = serde_json::Value::String(crate::inbox::with_sender(
                    from_agent.as_deref(),
                    &instruction,
                ));
                self.continue_(input).await.map(|_| ())
            }
            InboxMessage::Abort => self.abort().await,
            InboxMessage::Reset => self.reset().await,
            InboxMessage::Steering { instruction, .. } => self.steer(instruction).await,
        }
    }

    /// Read a field from the shared `ContextBoard` for the given task.
    pub async fn read_board(&self, task_id: &str, field: &str) -> SFResult<Option<String>> {
        let backend = self
            .state_backend
            .clone()
            .ok_or_else(|| SFError::Agent("StateBackend not configured".into()))?;
        let board = backend.get_board(task_id).await?;
        Ok(board.and_then(|b| b.fields.get(field).cloned()))
    }

    /// Write a field to the shared `ContextBoard` for the given task.
    pub async fn write_board(&self, task_id: &str, field: &str, value: &str) -> SFResult<()> {
        let backend = self
            .state_backend
            .clone()
            .ok_or_else(|| SFError::Agent("StateBackend not configured".into()))?;
        backend.set_board_field(task_id, field, value).await
    }
}

#[async_trait::async_trait]
impl cog_core::Agent for Agent {
    async fn prompt(&self, input: serde_json::Value) -> cog_core::SFResult<serde_json::Value> {
        self.prompt(input).await
    }

    async fn prompt_for_task(
        &self,
        task_id: &str,
        input: serde_json::Value,
    ) -> cog_core::SFResult<serde_json::Value> {
        self.prompt_for_task(task_id, input).await
    }

    async fn workspace_change(
        &self,
        task_id: &str,
        exclude: &[String],
    ) -> cog_core::SFResult<Option<String>> {
        self.workspace_change(task_id, exclude).await
    }

    async fn start(&self) {
        self.start().await;
    }

    async fn snapshot(&self, task_id: String) -> cog_core::SFResult<cog_core::AgentCheckpoint> {
        self.snapshot(task_id).await
    }

    async fn restore(&self, snapshot: &cog_core::AgentCheckpoint) -> cog_core::SFResult<()> {
        self.restore(snapshot).await
    }

    async fn continue_(&self, input: serde_json::Value) -> cog_core::SFResult<serde_json::Value> {
        self.continue_(input).await
    }

    async fn steer(&self, instruction: String) -> cog_core::SFResult<()> {
        self.steer(instruction).await
    }

    async fn abort(&self) -> cog_core::SFResult<()> {
        self.abort().await
    }

    async fn reset(&self) -> cog_core::SFResult<()> {
        self.reset().await
    }

    async fn state(&self) -> cog_core::SFResult<cog_core::AgentState> {
        Ok(self.state().await)
    }

    async fn wait_for_idle(&self) -> cog_core::SFResult<()> {
        self.wait_for_idle().await
    }

    async fn restore_from_id(&self, checkpoint_id: &str) -> cog_core::SFResult<()> {
        self.restore_from_id(checkpoint_id).await
    }

    fn restored_messages(&self) -> Option<usize> {
        let messages = self
            .last_restored_messages
            .load(std::sync::atomic::Ordering::Relaxed);
        (messages != usize::MAX).then_some(messages)
    }

    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<cog_core::AgentEvent> {
        self.subscribe()
    }

    async fn chat_stream(
        &self,
        messages: &[cog_core::Message],
        options: &cog_core::ChatOptions,
    ) -> cog_core::SFResult<cog_core::AssistantMessageEventStream> {
        self.chat_stream(messages, options).await
    }

    async fn complete_stream(
        &self,
        prompt: &str,
        options: &cog_core::CompleteOptions,
    ) -> cog_core::SFResult<cog_core::AssistantMessageEventStream> {
        self.complete_stream(prompt, options).await
    }

    async fn read_board(&self, task_id: &str, field: &str) -> cog_core::SFResult<Option<String>> {
        self.read_board(task_id, field).await
    }

    async fn write_board(&self, task_id: &str, field: &str, value: &str) -> cog_core::SFResult<()> {
        self.write_board(task_id, field, value).await
    }

    async fn receive_message(&self, msg: cog_core::InboxMessage) -> cog_core::SFResult<()> {
        match self.message_backend {
            Some(ref backend) => {
                Agent::send_message(&self.config.agent_id, msg, backend.as_ref()).await
            }
            None => Err(cog_core::SFError::Agent(
                "No message backend configured for receive_message".into(),
            )),
        }
    }

    async fn review_output(
        &self,
        output: &str,
        config: &cog_core::SelfReviewConfig,
    ) -> cog_core::SFResult<cog_core::SelfReviewResult> {
        self.review_output(output, config).await
    }

    async fn review_and_revise(
        &self,
        output: &str,
        config: &cog_core::SelfReviewConfig,
    ) -> cog_core::SFResult<(String, cog_core::SelfReviewResult)> {
        Agent::review_and_revise(self, output, config).await
    }

    async fn review_and_revise_for_task(
        &self,
        output: &str,
        config: &cog_core::SelfReviewConfig,
        task_id: &str,
    ) -> cog_core::SFResult<(String, cog_core::SelfReviewResult)> {
        Agent::review_and_revise_for_task(self, output, config, task_id).await
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        // Abort consumer and heartbeat tasks if present.
        if let Ok(inner) = self.inner.try_lock() {
            if let Some(ref handle) = inner.consumer_handle {
                handle.abort();
            }
            if let Some(ref handle) = inner.consumer_handle {
                handle.abort();
            }
            if let Some(ref handle) = inner.registry_heartbeat_handle {
                handle.abort();
            }
        }

        if let Some(ref lifecycle) = self.lifecycle {
            let agent_id = self.config.agent_id.clone();
            let lifecycle = lifecycle.clone();
            finish_off_thread(async move {
                cog_core::ignore_lost!(lifecycle.transition(&agent_id, AgentState::Inactive).await);
            });
        }

        // Best-effort deregister from global registry.
        if let Some(ref registry) = self.registry {
            let agent_id = self.config.agent_id.clone();
            let registry = registry.clone();
            finish_off_thread(async move {
                cog_core::ignore_lost!(registry.deregister(&agent_id).await);
            });
        }
    }
}

/// Finish a store-reaching cleanup without blocking the drop.
///
/// The work has to reach backends -- the heartbeat, the registry -- whose
/// connections are shared with the rest of the process: a clone of a redis
/// connection manager is the same connection manager, and the reconnect future
/// every clone shares is the same future. A runtime built here for that work is
/// a runtime the shared future outlives, and a timer it registered on the way
/// out is a timer polled afterwards by a runtime that has no such driver. That
/// poll panics inside the shared future, so every other holder of that
/// connection panics with it -- permanently, since a poisoned shared future
/// re-panics on every poll. None of that is visible from the drop that started
/// it: the task that dies is somebody else's loop, minutes later.
///
/// So the work goes where the process's own runtime can pick it up. When there
/// is no ambient runtime there is nothing to hand it to and nothing sharing the
/// connection either, which is why building one there is safe and why that is
/// the only place this still builds one.
fn finish_off_thread<F>(work: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(work);
        return;
    }
    let _ = std::thread::spawn(move || {
        if let Ok(rt) = tokio::runtime::Runtime::new() {
            rt.block_on(work);
        }
    });
}

/// forward 循环的分发规则：装上总线投递口时 `AgentEnd` 只写总线——broadcast
/// 由 MultiBackendEventConsumer 从总线回灌恰好一次，本地实时消费者经回灌看到；
/// 直发+回灌会让 broadcast 订阅者看到两次。其余变体只写 broadcast。
fn forward_event(
    event: AgentEvent,
    broadcast_tx: &broadcast::Sender<AgentEvent>,
    sink: Option<&crate::EventBusSink>,
) {
    if let Some(s) = sink {
        if matches!(event, AgentEvent::AgentEnd { .. }) {
            s.send(event);
            return;
        }
    }
    cog_core::ignore_lost!(broadcast_tx.send(event));
}

async fn run_agent_task(
    agent_loop: &mut AgentRuntime,
    mut cmd_rx: mpsc::Receiver<AgentCommand>,
    _event_tx: broadcast::Sender<AgentEvent>,
    llm: Arc<dyn cog_core::LlmClient>,
) {
    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
            AgentCommand::Prompt {
                task_id,
                input,
                intent_id,
                result_tx,
            } => {
                let result = agent_loop
                    .run_scoped_for_intent(
                        input,
                        llm.as_ref(),
                        task_id.as_deref(),
                        intent_id.as_deref(),
                    )
                    .await;
                cog_core::ignore_lost!(result_tx.send(result));
            }
            AgentCommand::Continue { input, result_tx } => {
                // AgentRuntime::run() appends the user message to existing context,
                // so continuing is the same as prompting on the same loop instance.
                let result = agent_loop.run(input, llm.as_ref()).await;
                cog_core::ignore_lost!(result_tx.send(result));
            }
            AgentCommand::Steer { instruction } => {
                let context = agent_loop.get_context();
                // We can't modify context directly because get_context returns &ContextWindow
                // Steering is best-effort for now; future AgentRuntime revision can support this.
                let _ = instruction;
                let _ = context;
            }
            AgentCommand::Reset { result_tx } => {
                // Clear the loop in place. Rebuilding it from its own config was
                // the previous behaviour and silently dropped everything the
                // caller had attached after construction — the tools first of
                // all — so a reset loop answered with nothing to call while
                // still running its state machine normally.
                agent_loop.reset();
                cog_core::ignore_lost!(result_tx.send(Ok(())));
            }
            AgentCommand::Snapshot { task_id, result_tx } => {
                let snap = agent_loop.checkpoint(&task_id);
                if let Ok(ref checkpoint) = snap {
                    let cfg = agent_loop.config();
                    let _ = _event_tx.send(AgentEvent::CheckpointSaved {
                        agent_id: cfg.agent_id.clone(),
                        checkpoint_id: checkpoint.checkpoint_id.clone(),
                        task_id: task_id.clone(),
                        crew_id: cfg.crew_id.clone(),
                        squad_id: cfg.squad_id.clone(),
                        timestamp: chrono::Utc::now(),
                    });
                    // Persist to checkpoint store if configured
                    if let Some(ref store) = agent_loop.checkpoint_store() {
                        if let Err(e) = store.save(checkpoint).await {
                            tracing::warn!("Checkpoint save failed: {}", e);
                        }
                    }
                }
                cog_core::ignore_lost!(result_tx.send(snap));
            }
        }
    }
}

/// Publish an inbox prompt's result onto the stream its sender named.
///
/// A reply that cannot name a transport is an error rather than a silent
/// success: the consumer treats a handler error as "leave the message
/// pending", and a run whose answer was dropped must not be acked as done.
async fn publish_inbox_reply(
    backend: Option<&Arc<dyn cog_core::MessageBackend>>,
    stream: &str,
    result: &serde_json::Value,
) -> SFResult<()> {
    let backend =
        backend.ok_or_else(|| SFError::Agent("No message backend to reply with".into()))?;
    let payload = serde_json::to_vec(result).map_err(SFError::Serialization)?;
    backend.publish(stream, &payload).await
}

#[cfg(test)]
mod inbox_reply_tests {
    use super::*;
    use futures::StreamExt;

    /// The answer lands on the stream the sender named, in the shape the
    /// sender can parse back. Before the inbox handler executed commands,
    /// nothing ever published here.
    #[tokio::test]
    async fn a_prompt_reply_lands_on_the_stream_the_sender_named() {
        let backend: Arc<dyn cog_core::MessageBackend> =
            Arc::new(cog_test_support::MemoryMessageBackend::new());
        backend
            .create_consumer_group("replies", "caller")
            .await
            .unwrap();
        let answer = serde_json::json!({"ok": true, "text": "done"});

        publish_inbox_reply(Some(&backend), "replies", &answer)
            .await
            .unwrap();

        let mut stream = backend.subscribe("replies", "caller").await.unwrap();
        let (_, bytes) = stream.next().await.unwrap().unwrap();
        let read: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(read, answer);
    }

    /// No transport is an error, so the consumer leaves the command pending
    /// instead of acking a run whose answer went nowhere.
    #[tokio::test]
    async fn a_reply_without_a_transport_is_an_error() {
        let err = publish_inbox_reply(None, "replies", &serde_json::json!("x"))
            .await
            .expect_err("dropping the reply silently would ack a run that answered nobody");
        assert!(err.to_string().contains("No message backend"));
    }
}

#[cfg(test)]
mod forward_event_tests {
    use super::*;
    use std::sync::Mutex;

    /// 记录投递的事件；EventBusSink 的排空任务是异步的，测试里轮询等待。
    #[derive(Default)]
    struct SpyPublisher {
        published: Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl cog_core::EventPublisher for SpyPublisher {
        async fn publish(&self, event: &AgentEvent) -> cog_core::SFResult<()> {
            let agent_id = match event {
                AgentEvent::AgentEnd { agent_id, .. } => agent_id.clone(),
                _ => "other".into(),
            };
            self.published.lock().unwrap().push(agent_id);
            Ok(())
        }
    }

    fn agent_end(agent_id: &str) -> AgentEvent {
        AgentEvent::AgentEnd {
            agent_id: agent_id.into(),
            messages: vec![],
            crew_id: None,
            squad_id: None,
            timestamp: chrono::Utc::now(),
        }
    }

    async fn wait_published(spy: &SpyPublisher, n: usize) -> bool {
        for _ in 0..100 {
            if spy.published.lock().unwrap().len() >= n {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        false
    }

    /// 总线模式的核心不变式：装了投递口后 AgentEnd 只上总线，绝不直发
    /// broadcast——broadcast 的那一份由回灌消费者补，直发+回灌=重复。
    #[tokio::test]
    async fn agent_end_goes_to_sink_not_broadcast_when_sink_set() {
        let (broadcast_tx, mut broadcast_rx) = broadcast::channel::<AgentEvent>(8);
        let spy = Arc::new(SpyPublisher::default());
        let sink = crate::EventBusSink::spawn(spy.clone(), 8, 1, None);

        forward_event(agent_end("a-bus"), &broadcast_tx, Some(&sink));

        assert!(
            broadcast_rx.try_recv().is_err(),
            "AgentEnd must not be sent to broadcast directly when a sink is set"
        );
        assert!(
            wait_published(&spy, 1).await,
            "AgentEnd must reach the bus publisher"
        );
    }

    /// 其余事件变体不受总线开关影响：只写 broadcast，不进总线——总线契约
    /// 上只承载 AgentEnd，高频事件上总线会打爆持久层。
    #[tokio::test]
    async fn non_agent_end_stays_on_broadcast_even_with_sink() {
        let (broadcast_tx, mut broadcast_rx) = broadcast::channel::<AgentEvent>(8);
        let spy = Arc::new(SpyPublisher::default());
        let sink = crate::EventBusSink::spawn(spy.clone(), 8, 1, None);

        forward_event(
            AgentEvent::Heartbeat {
                agent_id: "a-live".into(),
                timestamp: chrono::Utc::now(),
            },
            &broadcast_tx,
            Some(&sink),
        );

        assert!(
            broadcast_rx.try_recv().is_ok(),
            "non-AgentEnd events must stay on broadcast"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(
            spy.published.lock().unwrap().is_empty(),
            "non-AgentEnd events must never reach the bus"
        );
    }

    /// 无投递口（events_on_bus 关闭）时维持旧行为：AgentEnd 直发 broadcast。
    #[tokio::test]
    async fn agent_end_goes_to_broadcast_when_no_sink() {
        let (broadcast_tx, mut broadcast_rx) = broadcast::channel::<AgentEvent>(8);
        forward_event(agent_end("a-local"), &broadcast_tx, None);
        assert!(
            matches!(broadcast_rx.try_recv(), Ok(AgentEvent::AgentEnd { .. })),
            "without a sink AgentEnd must stay on broadcast"
        );
    }
}

/// The command that reads a run's change back out of its checkout.
///
/// `git add -N` before the diff, so a file the run created is part of it rather
/// than an untracked leftover `git diff` would silently omit; `--no-pager`,
/// because the executor has no terminal and a pager would hang the read.
/// `--no-color` for the same reason the pager is named: the answer is bytes
/// another program compares, not something a human reads.
const WORKSPACE_CHANGE_COMMAND: &str =
    "git add -N . >/dev/null 2>&1; git --no-pager diff --no-color";

/// The command that reads a run's change back out of its checkout, with the
/// files the caller named left out.
///
/// Both halves carry the exclusion, so the index is not left with an
/// intent-to-add entry for a file the diff then refuses to show, and the diff
/// gets an explicit `.` because a pathspec list of excludes alone is a list
/// whose meaning depends on the command. `literal` because a name is a name,
/// not a glob: a run may not widen what it leaves out by naming a file `*`.
///
/// `None` when a name is not a plain file name. The command is handed to a
/// shell and these names come from a model's own output, so anything that could
/// be read as shell syntax ends the read rather than being quoted and hoped
/// for; the caller keeps the artifact it already had.
fn workspace_change_command(exclude: &[String]) -> Option<String> {
    if exclude.is_empty() {
        return Some(WORKSPACE_CHANGE_COMMAND.to_string());
    }
    let mut pathspecs = String::new();
    for name in exclude {
        if !is_plain_file_name(name) {
            return None;
        }
        pathspecs.push_str(&format!(" ':(exclude,literal){name}'"));
    }
    Some(format!(
        "git add -N .{pathspecs} >/dev/null 2>&1; git --no-pager diff --no-color -- .{pathspecs}"
    ))
}

/// Whether a name may be put in a command as a literal path.
///
/// A plain file name: no directory, no shell or glob metacharacter, no leading
/// dash that a command could read as an option. Everything here is a character
/// that cannot change what the shell does with the string.
fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Read a command's answer as "the change this checkout holds".
///
/// A command that failed and a command that printed nothing are both `None`:
/// neither is a change, and the caller keeps the artifact it already has. The
/// decision is kept out of the request path so the two ways this returns `None`
/// can be read without a sandbox.
fn workspace_change_from(result: &cog_core::SandboxResult) -> Option<String> {
    if result.exit_code != 0 {
        return None;
    }
    let diff = result.stdout.trim_end_matches(['\n', '\r']);
    if diff.trim().is_empty() {
        return None;
    }
    Some(format!("{diff}\n"))
}

/// How long to wait for a loop that owes an answer to say how it ended.
///
/// The channel closing already answers the caller's question ("no answer is
/// coming"); this wait is only to learn why, so it is short enough that a loop
/// still inside a tool call does not hold the caller for longer than the
/// failure it is reporting.
// cap: fixed — 等的是"为什么没答"这句话，不是答案；短到不把一个卡住的调用变成调用方的新等待
// keep: 删掉后一次卡住的调用会把等待转嫁给调用方；由「只等这句话，不等答案」兜住
const RUN_END_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// Why a run ended without answering.
///
/// The sending half of the answer channel belongs to the command loop, so a
/// closed channel says only that nothing is coming. From here an abort and a
/// panic are the same closed channel, and the difference is the whole reading:
/// an abort is something this process did on purpose (a retire, a restore, a
/// shutdown) and a panic is a defect. Reported as one word for the two, a
/// panic arrives at every caller as an environment failure and is retried
/// rather than looked at, which is how a defect stays in the tree.
///
/// The handle outlives the channel, so it answers the question: a panic keeps
/// its payload, a cancelled task says it was cancelled. A loop that is still
/// running when the channel closes is reported as exactly that instead of
/// being guessed at either way.
async fn unanswered_run(handle: &mut Option<tokio::task::JoinHandle<()>>) -> SFError {
    let waited = match handle.as_mut() {
        None => {
            return SFError::Agent(
                "Task ended without answering, and no handle was left to say why".into(),
            )
        }
        // `&mut JoinHandle` 也是一个 future：等得到结果，但把手仍归调用方。
        // 等到结果就把把手清掉（这一步已经结束了，再等它一次没有意义）；等不到
        // 就原样留着——循环还在跑，下一次失败还要靠它说出是谁没答。
        // wall: 等=一次运行结束 / 等不到=把手留着，循环继续 / 续跑=能，下一次失败再看它
        Some(running) => tokio::time::timeout(RUN_END_GRACE, &mut *running).await,
    };
    let Ok(ended) = waited else {
        return SFError::Agent("Task ended without answering and is still running".into());
    };
    *handle = None;
    match ended {
        Ok(()) => SFError::Agent("Task ended without answering".into()),
        Err(e) => match e.try_into_panic() {
            Ok(payload) => {
                SFError::Agent(format!("Task panicked: {}", panic_text(payload.as_ref())))
            }
            Err(_) => SFError::Agent("Task was aborted before it answered".into()),
        },
    }
}

/// 一次没人回答之后，这个对象还剩下一个能执行命令的循环吗。
///
/// 「循环还在」与「还留着 `cmd_tx`」是两件事，而 `start()` 只看后者：于是一个循环
/// 已经退出的对象在它眼里仍然活着，之后每一次派发都在空壳上瞬间失败、一次模型调用
/// 都不发生。判据取的是「那把把手结束了没有」，不是「通道还在不在」。
fn loop_is_gone(handle: Option<&tokio::task::JoinHandle<()>>) -> bool {
    handle.is_none_or(|h| h.is_finished())
}

/// A panic's payload as text, since the payload is what names the defect.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "the payload was not text".to_string())
}

#[cfg(test)]
mod run_end_tests {
    use super::*;
    use std::time::Duration;

    /// A panicking run is a defect and has to arrive as one, with the payload
    /// that names it: "aborted or panicked" reads as an environment failure at
    /// every caller, and an environment failure is retried instead of fixed.
    #[tokio::test]
    async fn a_panic_keeps_its_payload_instead_of_reading_as_a_cancellation() {
        let handle = tokio::spawn(async {
            panic!("the checkout was never read");
        });
        let mut handle = Some(handle);
        let err = unanswered_run(&mut handle).await;
        let text = err.to_string();
        assert!(
            text.contains("panicked") && text.contains("the checkout was never read"),
            "a panic has to be named as a panic and carry what it said: {text}"
        );
        assert!(
            !text.contains("aborted"),
            "a panic must not be reported as a cancellation either: {text}"
        );
    }

    /// A task this process cancelled is not a defect, and calling it a panic
    /// would send whoever reads it looking for a defect that is not there.
    #[tokio::test]
    async fn a_cancelled_run_reads_as_an_abort_and_not_as_a_panic() {
        let handle = tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        handle.abort();
        let mut handle = Some(handle);
        let err = unanswered_run(&mut handle).await;
        let text = err.to_string();
        assert!(
            text.contains("aborted") && !text.contains("panicked"),
            "a cancelled task has to read as a cancellation: {text}"
        );
    }

    /// A loop that finished normally but never sent an answer is neither:
    /// saying so is the only report that does not invent a cause.
    #[tokio::test]
    async fn a_run_that_ended_quietly_reads_as_neither_panic_nor_abort() {
        let mut handle = Some(tokio::spawn(async {}));
        let err = unanswered_run(&mut handle).await;
        let text = err.to_string();
        assert!(
            text.contains("ended without answering") && !text.contains("panicked"),
            "a quiet exit has no cause to name: {text}"
        );
    }

    /// 读原因是「问一句为什么」，不是「把这句为什么用掉」。
    ///
    /// 循环还在跑的时候读不出原因（它只是没答），此前那一档把把手一起消耗了：
    /// 于是同一个对象此后每一次失败都只剩「没有人留下把手说为什么」，一次 panic
    /// 的 payload 从第一次之后就再也读不到。集群库实测（2026-11-06）一条 CI 修复单
    /// 连着办完八轮、两小时四十分，八轮说的都是同一句读不出根因的话。
    #[tokio::test]
    async fn a_live_loop_keeps_its_handle_so_the_next_failure_can_name_its_cause() {
        let mut handle = Some(tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(30)).await;
        }));
        let first = unanswered_run(&mut handle).await.to_string();
        assert!(
            first.contains("still running"),
            "a loop that outlived the grace has to be reported as running: {first}"
        );
        assert!(
            handle.is_some(),
            "reading the cause must not consume a handle that could not answer"
        );

        // 循环这次真的撞了：同一个把手仍然读得出是什么把它带走的。
        handle.as_ref().unwrap().abort();
        let second = unanswered_run(&mut handle).await.to_string();
        assert!(
            second.contains("aborted"),
            "the second failure still has a cause to name: {second}"
        );
    }

    /// 循环已经退出时，这个对象不能再执行命令：留着 `cmd_tx` 会让 `start()` 直接
    /// 返回，此后每一次派发都在一个空壳上瞬间失败，一次模型调用都不会发生。
    #[tokio::test]
    async fn a_loop_that_ended_is_not_left_looking_started() {
        let live = tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        assert!(
            !loop_is_gone(Some(&live)),
            "a loop still inside its work is not gone: the object can serve again"
        );
        live.abort();

        let ended = tokio::spawn(async {});
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(
            loop_is_gone(Some(&ended)),
            "a loop that has ended must be reported as gone, so the next dispatch restarts one"
        );
        assert!(
            loop_is_gone(None),
            "an object with no handle at all has no loop to serve a command with"
        );
    }
}

#[cfg(test)]
mod workspace_change_tests {
    use super::*;

    fn result(exit_code: i32, stdout: &str) -> cog_core::SandboxResult {
        cog_core::SandboxResult {
            stdout: stdout.into(),
            stderr: String::new(),
            exit_code,
            output: None,
            duration_ms: 0,
            resource_usage: Default::default(),
            workdir: None,
        }
    }

    /// The tree's diff comes back with exactly one terminating newline: git
    /// prints one, and a reader that keeps whatever trailing blank lines the
    /// capture added would hand the gate a patch with a body the header does
    /// not count.
    #[test]
    fn a_checkout_that_holds_a_diff_answers_with_it_terminated_once() {
        let stdout = "diff --git a/a.rs b/a.rs\n@@ -1 +1 @@\n-old\n+new\n\n";
        assert_eq!(
            workspace_change_from(&result(0, stdout)),
            Some("diff --git a/a.rs b/a.rs\n@@ -1 +1 @@\n-old\n+new\n".to_string())
        );
    }

    /// A run told to take its answer from `git diff` may write that answer into
    /// the tree. Both halves of the command have to leave that file out: an
    /// `add -N` that marked it would put an intent-to-add entry in the index for
    /// a file the diff then refuses to show, and a diff without its explicit `.`
    /// is a pathspec list whose meaning depends on the git version.
    #[test]
    fn the_file_the_run_wrote_its_answer_into_is_left_out_of_both_halves() {
        let command = workspace_change_command(&["changes.diff".to_string()]).unwrap();
        let exclude = "':(exclude,literal)changes.diff'";
        assert_eq!(
            command,
            format!("git add -N . {exclude} >/dev/null 2>&1; git --no-pager diff --no-color -- . {exclude}")
        );
    }

    /// No name to leave out is the plain read: the command must not grow a
    /// pathspec that would change what "the tree's diff" means.
    #[test]
    fn a_read_with_nothing_to_leave_out_is_the_plain_diff() {
        assert_eq!(
            workspace_change_command(&[]),
            Some(WORKSPACE_CHANGE_COMMAND.to_string())
        );
    }

    /// These names come from a model's output and go into a shell command. One
    /// that could be read as syntax — a quote, a substitution, a glob, a
    /// directory, an option — ends the read instead of being passed through;
    /// the caller then keeps the diff it already had.
    #[test]
    fn a_name_that_is_not_a_plain_file_name_is_refused_rather_than_passed_on() {
        for name in [
            "changes.diff' ; rm -rf / #",
            "a b.diff",
            "$(whoami).diff",
            "*.diff",
            "/etc/passwd",
            "sub/changes.diff",
            "-n",
            "",
        ] {
            assert_eq!(
                workspace_change_command(&[name.to_string()]),
                None,
                "{name:?} must not reach the command"
            );
        }
    }

    /// A git that failed, or a tree with nothing changed, is not a change: both
    /// have to read as "no answer", or a failed command would be handed on as
    /// an empty patch and cost the round it was meant to save.
    #[test]
    fn a_failed_command_and_an_untouched_tree_both_read_as_no_answer() {
        assert_eq!(
            workspace_change_from(&result(128, "diff --git a/a.rs b/a.rs\n")),
            None
        );
        assert_eq!(workspace_change_from(&result(0, "\n  \n")), None);
    }

    struct Silent;
    #[async_trait::async_trait]
    impl cog_core::LlmClient for Silent {
        async fn chat_stream(
            &self,
            _messages: &[cog_core::Message],
            _options: &cog_core::ChatOptions,
        ) -> cog_core::SFResult<cog_core::AssistantMessageEventStream> {
            unimplemented!()
        }
        async fn complete_stream(
            &self,
            _prompt: &str,
            _options: &cog_core::CompleteOptions,
        ) -> cog_core::SFResult<cog_core::AssistantMessageEventStream> {
            unimplemented!()
        }
        async fn chat(
            &self,
            _messages: &[cog_core::Message],
            _options: &cog_core::ChatOptions,
        ) -> cog_core::SFResult<cog_core::ChatResponse> {
            unimplemented!()
        }
        async fn health_check(&self) -> bool {
            false
        }
    }

    #[tokio::test]
    async fn an_agent_without_a_checkout_says_unreadable_not_untouched() {
        let agent = Agent::new(cog_core::RuntimeConfig::default(), Arc::new(Silent));
        let error = agent
            .workspace_change("t-1", &[])
            .await
            .expect_err("no sandbox backend is not an untouched checkout");
        assert!(error.to_string().contains("checkout"), "{error}");
    }
}
