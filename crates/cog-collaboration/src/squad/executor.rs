//! Stage 3 — SquadExecutor: 直接执行任务到 Squad。
//! - Task 直接映射到 Squad，Squad 是原子任务的执行单元。
//! - Squad 的三层循环：Ralph Loop → PGE (Pipeline/Roundtable) → SelfReview。
//! - Ralph Loop 判定"不可修复"时，触发 Squad 级自动重试（默认 3 次）。
//! - 重试耗尽后原子任务终止。

use std::sync::Arc;

use crate::actors::{EvaluatorActor, GeneratorActor, PlannerActor};
use crate::hierarchy::{HierarchicalCommunication, HierarchicalMessage};
use crate::profile::PgeMode;
use crate::squad::classify::{
    classify, PACED_CLASS, TERMINAL_ENV_FAILURE_CLASS, UPSTREAM_UNAVAILABLE_CLASS,
};
use crate::squad::pge::pipeline::{PgePipeline, PgePipelineConfig};
use crate::squad::pge::roundtable::{PgeRoundtable, PgeRoundtableConfig};
use crate::squad::ralph::ralph_loop::{RalphLoop, RalphLoopConfig, RalphVerdict};
use cog_core::{BroadcastScope, SquadStatus};
use cog_core::{HookEngine, HookEvent, HookTrigger};

/// 创建 Squad 所需的配置。
#[derive(Debug, Clone)]
pub struct SquadConfig {
    pub goal: String,
    pub context: serde_json::Value,
    /// 这次运行实际会用的拓扑。它是"跑到哪几个角色"的唯一来源：PlanOnly 表示
    /// 只跑 Planner（分解任务的交付物就是它产出的任务列表），另外两个值表示
    /// Planner → Generator → Evaluator 的两种拓扑。
    pub pge_mode: PgeMode,
    /// Squad 被 Ralph Loop 判定不可修复后的最大策略升级次数。
    /// 0 = 只做一次尝试（不升级），1 = 允许一次 Pipeline → Roundtable 升级。
    pub max_retries: u32,
    /// 可选的任务 profile，用于在没有 MetaLearningEngine 时通过静态规则选择 PGE 模式。
    pub profile: Option<crate::profile::TaskProfile>,
    /// Optional BoundaryConfig, carried into the squad run with the task.
    ///
    /// The path this is handed to does not read it. A hard boundary rule is
    /// judged where the tasks it is about first exist — the decomposition path,
    /// which is the one place that holds both the rules and their subject — so
    /// this field is a second carrier of the same configuration with no reader
    /// of its own. Removing it is a change of its own.
    pub boundary_config: Option<crate::BoundaryConfig>,
    /// true = 这是一个 self_evolution 任务；使用更激进的短路径以控制延迟。
    pub is_self_evolution: bool,
    /// 这件活自己交什么、这句话从哪儿来（`Task::deliverable_declaration`）。
    ///
    /// 只有接下「产出这份物」那一份活的座位拿到它：同一件任务上做评审的人
    /// 不该因为工作树没动被收住，而做变更的人该。所以它不是「这件任务整体是
    /// 不是变更」，是这一份活交给谁、判成什么。
    ///
    /// 带着来源走：小队建的是运行时，而运行时要在读数里指出这一轮待遇由哪一样
    /// 决定。只传结论的话，来源在小队这一层就丢了，运行只能落回「没人说」。
    pub deliverable: cog_core::DeliverableDeclaration,
    /// 有人就这件活说过的方向，原文照录（`Task::stated_directions`）。
    ///
    /// 与 `deliverable` 成对：前者说交什么，这一格说往哪儿算好。每个座位都带着它
    /// 建 agent——判据是每个座位判自己产出的那把尺子，不只产出改动的那一个。
    pub stated_directions: Vec<String>,
    /// 通过 Skill ID 指定 Planner 角色的 prompt/schema 来源（None = 内置默认）。
    pub planner_skill_id: Option<String>,
    /// 通过 Skill ID 指定 Generator 角色的 prompt/schema 来源。
    pub generator_skill_id: Option<String>,
    /// 通过 Skill ID 指定 Evaluator 角色的 prompt/schema 来源。
    pub evaluator_skill_id: Option<String>,
}

// 一次策略升级：Pipeline 跑不通之后，唯一还能换的是拓扑——Roundtable 换的是
// 评审的人，不是再跑一遍同样的生成轮次。升级第二次没有第三条拓扑可升，只是
// 同一张桌子再吵一轮。
// cap: fixed — 升级次数由拓扑数定：Pipeline 之后只有 Roundtable 这一种拓扑
// keep: 删掉后升级次数与拓扑数脱钩，同一件活在坏拓扑上反复升级；由「Pipeline 之后只有 Roundtable」兜住
const SQUAD_POLICY_UPGRADES: u32 = 1;

impl Default for SquadConfig {
    fn default() -> Self {
        Self {
            goal: String::new(),
            context: serde_json::json!({}),
            pge_mode: PgeMode::Pipeline,
            max_retries: SQUAD_POLICY_UPGRADES,
            profile: None,
            boundary_config: None,
            is_self_evolution: false,
            deliverable: cog_core::DeliverableDeclaration::Unstated,
            stated_directions: Vec::new(),
            planner_skill_id: None,
            generator_skill_id: None,
            evaluator_skill_id: None,
        }
    }
}

/// 单个 Squad 实例。
#[derive(Debug, Clone)]
pub struct Squad {
    pub id: String,
    pub task_id: String,
    pub config: SquadConfig,
    pub status: SquadStatus,
    pub result: Option<serde_json::Value>,
    /// 当前 Squad 已被替换过几次（0 = 首次运行）。
    pub retry_count: u32,
    /// 上一次失败时继承的快照 ID（用于从 ObjectBackend 检索）。
    pub snapshot_id: Option<String>,
    /// 上一次失败时继承的快照上下文（完整 Snapshot 结构）。
    pub snapshot: Option<cog_core::AgentCheckpoint>,
    /// 连续 Pipeline 失败次数。当达到
    /// [`PIPELINE_FAILURES_BEFORE_UPGRADE`] 时自动升级到 Roundtable。
    pub consecutive_pipeline_failures: u32,
}

/// 连续 Pipeline 失败多少次后自动升级到 Roundtable 模式。
// cap: fixed — 连续两次 Pipeline 都失败，第三次的结局不会再变，所以升级拓扑而不是再试一遍
// keep: 删掉后同一件活在 Pipeline 上一遍遍失败，第三次的结局不会再变；由「连续两次都失败就升级拓扑」兜住
pub const PIPELINE_FAILURES_BEFORE_UPGRADE: u32 = 2;

/// 单个 Squad 执行结果。
#[derive(Debug, Clone, serde::Serialize)]
pub struct SquadResult {
    pub squad_id: String,
    pub success: bool,
    pub result: Option<serde_json::Value>,
    pub retry_count: u32,
    pub error: Option<String>,
    /// The typed reason the environment denied this run, when it did.
    ///
    /// `error` stays the human sentence; this is what the retry decision reads.
    /// The distinction matters for the pool pause: a round that never began
    /// leaves exactly this field, and a reader that had only the sentence would
    /// have to recognize its wording to keep from charging the task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<cog_core::contract::outcome::FailureCause>,
    /// The PGE mode that was actually used for this squad's execution.
    pub pge_mode: PgeMode,
    /// Squad-level reflection output (populated when reflection is configured).
    #[serde(skip)]
    pub reflection: Option<cog_core::SquadReflectionResult>,
}

/// Squad 执行器 —— 直接执行 Task → Squad。
#[derive(Default)]
pub struct SquadExecutor {
    hook_engine: Option<Arc<dyn HookEngine>>,
    object_backend: Option<Arc<dyn cog_core::ObjectBackend>>,
    agent_manager: Option<Arc<dyn cog_core::AgentManager>>,
    llm_provider: Option<Arc<dyn cog_core::LlmClient>>,
    squad_reflection: Option<Arc<dyn cog_core::SquadReflection>>,
    meta_learning: Option<Arc<dyn cog_core::MetaLearning>>,
    hierarchy: Option<Arc<HierarchicalCommunication>>,
    knowledge_backend: Option<Arc<dyn cog_core::KnowledgeBackend>>,
    self_review: Option<cog_core::SelfReviewConfig>,
    pge_schemas: Option<std::collections::HashMap<String, serde_json::Value>>,
    /// Skill registry — 解析 SquadConfig 中 *_skill_id 指定的 prompt skill。
    skill_registry: Option<Arc<dyn cog_core::ExternalSkillRegistry>>,
    /// State backend — 持久化 RalphLoop 迭代历史（ContextBoard 载体），重启后可续跑。
    state_backend: Option<Arc<dyn cog_core::StateBackend>>,
    /// 未派生意图的读面：planner 的那一次调用把它们一起读进来判。
    intent_reader: Option<Arc<dyn cog_core::IntentReader>>,
    /// Ralph Loop 预算与停滞窗口（来自配置面 `ralph` 段，默认见 RalphLoopConfig）。
    ralph: RalphLoopConfig,
    /// 局部修复预算（来自配置面 `pge` 段）。None = 由
    /// [`crate::DEFAULT_LOCAL_REPAIR_MAX`] 兜底。
    local_repair_max: Option<u32>,
    /// 阶段产物的持久化存储。None = 只留在内存里，运行一断就没了。
    stage_store: Option<Arc<dyn cog_core::PgeStageStore>>,
    /// 上游池的暂停开关。None = 这个进程不认识那道闸，行为与从前一样。
    pub(crate) pause_gate: Option<Arc<dyn cog_core::SchedulerGate>>,
    /// 判据的修订读面。None = 计划定下之后判据不再变，与从前一样。
    pub(crate) terminal_revisions:
        Option<Arc<dyn cog_core::contract::terminal_revision::TerminalRevisions>>,
    /// 轮次事实的写口（事件流）。
    pub(crate) round_events: Option<Arc<dyn cog_core::RoundEvents>>,
    /// 任务事实所在的工作区，编辑改完验证的收口写入按它落账。
    pub(crate) workspace_id: Option<String>,
}

/// Optional service dependencies shared by squad execution stages.
#[derive(Clone, Default)]
pub(crate) struct SquadDeps {
    pub hook_engine: Option<Arc<dyn HookEngine>>,
    pub object_backend: Option<Arc<dyn cog_core::ObjectBackend>>,
    pub agent_manager: Option<Arc<dyn cog_core::AgentManager>>,
    pub llm_provider: Option<Arc<dyn cog_core::LlmClient>>,
    pub squad_reflection: Option<Arc<dyn cog_core::SquadReflection>>,
    pub knowledge_backend: Option<Arc<dyn cog_core::KnowledgeBackend>>,
    pub self_review: Option<cog_core::SelfReviewConfig>,
    pub pge_schemas: Option<std::collections::HashMap<String, serde_json::Value>>,
    pub skill_registry: Option<Arc<dyn cog_core::ExternalSkillRegistry>>,
    pub state_backend: Option<Arc<dyn cog_core::StateBackend>>,
    /// 未派生意图的读面（planner 的一次调用读它）。
    pub intent_reader: Option<Arc<dyn cog_core::IntentReader>>,
    pub ralph: RalphLoopConfig,
    /// 局部修复预算（配置面 `pge` 段）。None = [`crate::DEFAULT_LOCAL_REPAIR_MAX`]。
    pub local_repair_max: Option<u32>,
    /// 阶段产物的持久化存储。None = 只留在内存里。
    pub stage_store: Option<Arc<dyn cog_core::PgeStageStore>>,
    /// 上游池的暂停开关，原样交给每一条 Ralph 循环。
    pub pause_gate: Option<Arc<dyn cog_core::SchedulerGate>>,
    /// 判据的修订读面，原样交给每一条 Ralph 循环。
    pub terminal_revisions:
        Option<Arc<dyn cog_core::contract::terminal_revision::TerminalRevisions>>,
    /// 轮次事实的写口（事件流）。
    pub round_events: Option<Arc<dyn cog_core::RoundEvents>>,
    /// 任务事实所在的工作区。
    pub workspace_id: Option<String>,
}

/// 给流水线挂上阶段产物的记录位置。
///
/// 挂的是任务自己的 id，不是每一趟 PGE 请求的 id：记录回答的是「这件活产出了
/// 什么」，而每趟请求的 id 只是那一路调用的编号。
fn archive_generations(pipeline: PgePipeline, squad: &Squad, deps: &SquadDeps) -> PgePipeline {
    match deps.stage_store.as_ref() {
        Some(store) => pipeline.with_stage_store(store.clone(), squad.task_id.clone()),
        None => pipeline,
    }
}

impl SquadExecutor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_hook_engine(mut self, engine: Arc<dyn HookEngine>) -> Self {
        self.hook_engine = Some(engine);
        self
    }

    /// Inject an object backend for snapshot persistence.
    pub fn with_object_backend(mut self, backend: Arc<dyn cog_core::ObjectBackend>) -> Self {
        self.object_backend = Some(backend);
        self
    }

    /// Inject an LLM provider so that actors can use real inference instead of stubs.
    pub fn with_agent_manager(mut self, manager: Arc<dyn cog_core::AgentManager>) -> Self {
        self.agent_manager = Some(manager);
        self
    }

    /// Inject an LLM provider used when creating agent workers via the agent manager.
    pub fn with_llm_provider(mut self, provider: Arc<dyn cog_core::LlmClient>) -> Self {
        self.llm_provider = Some(provider);
        self
    }

    /// Attach a squad-level reflection engine for intra-squad disagreement detection.
    pub fn with_squad_reflection(mut self, reflection: Arc<dyn cog_core::SquadReflection>) -> Self {
        self.squad_reflection = Some(reflection);
        self
    }

    /// Attach a meta-learning engine for predictive PGE mode selection.
    pub fn with_meta_learning(mut self, engine: Arc<dyn cog_core::MetaLearning>) -> Self {
        self.meta_learning = Some(engine);
        self
    }

    /// Attach a hierarchical communication layer for Squad/Agent broadcasts.
    pub fn with_hierarchy(mut self, comm: Arc<HierarchicalCommunication>) -> Self {
        self.hierarchy = Some(comm);
        self
    }

    /// Attach a unified knowledge backend for historical pattern retrieval.
    pub fn with_knowledge_backend(mut self, backend: Arc<dyn cog_core::KnowledgeBackend>) -> Self {
        self.knowledge_backend = Some(backend);
        self
    }

    /// Enable the self-review quality gate for all PGE actors in this squad.
    pub fn with_self_review(mut self, config: cog_core::SelfReviewConfig) -> Self {
        self.self_review = Some(config);
        self
    }

    /// Attach operator-configured JSON Schemas for PGE actor outputs,
    /// keyed by actor name ("planner", "generator", "evaluator",
    /// "moderator", "merger").
    pub fn with_pge_schemas(
        mut self,
        schemas: std::collections::HashMap<String, serde_json::Value>,
    ) -> Self {
        self.pge_schemas = Some(schemas);
        self
    }

    /// Inject a skill registry for resolving prompt skills
    /// (`SquadConfig.{planner,generator,evaluator}_skill_id`)。
    pub fn with_skill_registry(
        mut self,
        registry: Arc<dyn cog_core::ExternalSkillRegistry>,
    ) -> Self {
        self.skill_registry = Some(registry);
        self
    }

    /// Inject a state backend so RalphLoop can persist iteration history
    /// across restarts (stored on the task's ContextBoard).
    /// 装上未派生意图的读面：planner 的那一次调用用它读「还没派生的意图」。
    pub fn with_intent_reader(mut self, reader: Arc<dyn cog_core::IntentReader>) -> Self {
        self.intent_reader = Some(reader);
        self
    }

    pub fn with_state_backend(mut self, backend: Arc<dyn cog_core::StateBackend>) -> Self {
        self.state_backend = Some(backend);
        self
    }

    /// Override Ralph Loop budget/stagnation knobs (from the `ralph` config
    /// section). Unset = `RalphLoopConfig::default()`.
    pub fn with_ralph_config(mut self, config: RalphLoopConfig) -> Self {
        self.ralph = config;
        self
    }

    /// Override the local-repair budget (from the `pge` config section).
    /// Unset = [`crate::DEFAULT_LOCAL_REPAIR_MAX`].
    pub fn with_local_repair_max(mut self, max: u32) -> Self {
        self.local_repair_max = Some(max);
        self
    }

    /// 让每个阶段产物在下一通调用之前就记下来。
    /// Unset = 只在内存里，运行一断这份 diff 就没了。
    pub fn with_stage_store(mut self, store: Arc<dyn cog_core::PgeStageStore>) -> Self {
        self.stage_store = Some(store);
        self
    }

    /// 让这个执行器认识上游池的暂停开关：池停供时循环不再开新轮。
    pub fn with_pause_gate(mut self, gate: Arc<dyn cog_core::SchedulerGate>) -> Self {
        self.pause_gate = Some(gate);
        self
    }

    /// 让这个执行器每一轮开始前读一次判据的修订。
    pub fn with_terminal_revisions(
        mut self,
        revisions: Arc<dyn cog_core::contract::terminal_revision::TerminalRevisions>,
    ) -> Self {
        self.terminal_revisions = Some(revisions);
        self
    }

    pub fn with_round_events(mut self, events: Arc<dyn cog_core::RoundEvents>) -> Self {
        self.round_events = Some(events);
        self
    }

    pub fn with_workspace_id(mut self, workspace_id: impl Into<String>) -> Self {
        self.workspace_id = Some(workspace_id.into());
        self
    }

    /// 直接执行一个 Squad，返回执行结果。
    pub async fn execute_squad(&self, task_id: String, config: SquadConfig) -> SquadResult {
        let squad_id = cog_core::squad_id_for(&task_id);
        let squad = Squad {
            id: squad_id.clone(),
            task_id: task_id.clone(),
            config,
            status: SquadStatus::Pending,
            result: None,
            retry_count: 0,
            snapshot_id: None,
            snapshot: None,
            consecutive_pipeline_failures: 0,
        };

        let hook_engine = self.hook_engine.clone();
        let hierarchy = self.hierarchy.clone();

        // Broadcast squad start via hierarchical communication layer.
        if let Some(ref comm) = hierarchy {
            let msg = HierarchicalMessage::new(
                uuid::Uuid::new_v4().to_string(),
                BroadcastScope::Squad {
                    squad_id: squad_id.clone(),
                },
                "squad_started",
                &squad_id,
                serde_json::json!({"task_id": &task_id}),
            );
            cog_core::ignore_lost!(comm.broadcast(&msg).await);
        }

        // Mode selection is done upstream by ModeSelectorAgent (LLM semantic
        // judgment + keyword heuristic). SquadExecutor respects that decision
        // and does not override it with meta-learning or static rules.
        // Meta-learning data is still recorded at the end for future improvement.
        tracing::info!(
            squad_id = %squad.id,
            mode = ?squad.config.pge_mode,
            "Respecting upstream mode selection from ModeSelectorAgent"
        );

        let squad_start = std::time::Instant::now();
        let deps = SquadDeps {
            hook_engine: hook_engine.clone(),
            object_backend: self.object_backend.clone(),
            agent_manager: self.agent_manager.clone(),
            llm_provider: self.llm_provider.clone(),
            squad_reflection: self.squad_reflection.clone(),
            knowledge_backend: self.knowledge_backend.clone(),
            self_review: self.self_review.clone(),
            pge_schemas: self.pge_schemas.clone(),
            skill_registry: self.skill_registry.clone(),
            state_backend: self.state_backend.clone(),
            intent_reader: self.intent_reader.clone(),
            ralph: self.ralph,
            local_repair_max: self.local_repair_max,
            stage_store: self.stage_store.clone(),
            pause_gate: self.pause_gate.clone(),
            terminal_revisions: self.terminal_revisions.clone(),
            round_events: self.round_events.clone(),
            workspace_id: self.workspace_id.clone(),
        };
        let result = Self::run_squad_with_retries(squad, deps).await;
        let squad_latency_ms = squad_start.elapsed().as_millis() as u64;
        crate::observable::global_observable()
            .record_turnaround(&result.squad_id, squad_latency_ms)
            .await;
        crate::observable::global_observable().record_message();

        // Meta-learning: record the actual outcome so the model improves.
        //
        // 只记真的跑过 PGE 拓扑的那些运行。分解路径没有拓扑可言，把它记成一次
        // 模式试验就是往学习数据里写一条"这个模式跑过、结果如此"的假记录——
        // 模式选择的样本会被一批从未发生过的试验污染，而污染的表现是模型对
        // 真实模式越来越有把握。
        if let Some(ref engine) = self.meta_learning {
            let decision = crate::meta_features::squad_decision();
            if let Some(mode_str) = result.pge_mode.as_learnt_mode() {
                if result.success || reason_speaks_of_the_mode(result.error.as_deref()) {
                    let _ = engine
                        .record_outcome(
                            &decision.group,
                            &decision.features,
                            mode_str,
                            result.success,
                            if result.success { 1.0 } else { 0.0 },
                            0,
                        )
                        .await;
                } else {
                    tracing::info!(
                        squad_id = %result.squad_id,
                        mode = mode_str,
                        reason = result.error.as_deref().unwrap_or(""),
                        "Not recorded as a trial of the mode: the call was refused before \
                         the topology could run, so this tells the selector nothing about it"
                    );
                }
            }
        }

        // Broadcast squad completion via hierarchical communication layer.
        if let Some(ref comm) = hierarchy {
            let msg = HierarchicalMessage::new(
                uuid::Uuid::new_v4().to_string(),
                BroadcastScope::Squad {
                    squad_id: squad_id.clone(),
                },
                "squad_completed",
                &squad_id,
                serde_json::json!({
                    "task_id": &task_id,
                    "success": result.success,
                }),
            );
            cog_core::ignore_lost!(comm.broadcast(&msg).await);
        }

        result
    }

    /// 执行一次 Ralph Loop（Pipeline 或 Roundtable），通过 AgentManager 创建 Agent。
    async fn run_squad_once(
        squad: &Squad,
        ralph: &mut RalphLoop,
        deps: &SquadDeps,
    ) -> RalphVerdict {
        let agent_manager = &deps.agent_manager;
        let llm_provider = &deps.llm_provider;
        let knowledge_backend = &deps.knowledge_backend;
        let self_review = &deps.self_review;
        let pge_schemas = &deps.pge_schemas;
        let skill_registry = &deps.skill_registry;
        // 键是**席位**不是人名：调用点传的全是 `roles::*` 常量，同一个座位换个人坐
        // 拿到同一份 schema。参数叫 `actor` 时它与「接手的人叫什么」同形，读代码的
        // 人分不出这里是在寻址还是在按名字分待遇。
        let schema_for =
            |seat: &str| -> Option<serde_json::Value> { pge_schemas.as_ref()?.get(seat).cloned() };
        // 解析 SquadConfig 指定的 prompt skills（解析失败回退内置 prompt）。
        let planner_skill = crate::actors::resolve_prompt_skill(
            skill_registry.as_ref(),
            squad.config.planner_skill_id.as_deref(),
            cog_core::roles::PLANNER,
        )
        .await;
        let generator_skill = crate::actors::resolve_prompt_skill(
            skill_registry.as_ref(),
            squad.config.generator_skill_id.as_deref(),
            cog_core::roles::GENERATOR,
        )
        .await;
        let evaluator_skill = crate::actors::resolve_prompt_skill(
            skill_registry.as_ref(),
            squad.config.evaluator_skill_id.as_deref(),
            cog_core::roles::EVALUATOR,
        )
        .await;
        // 分解路径只跑 Planner：这条路上没有生成器也没有评估器，凭空创建两个
        // 不会被调用的 agent 是白花，还会让"谁参与了这次运行"变得不可读。
        if matches!(squad.config.pge_mode, PgeMode::PlanOnly) {
            let (Some(manager), Some(llm)) = (agent_manager.as_ref(), llm_provider.as_ref()) else {
                return RalphVerdict::Unrecoverable {
                    reason: "AgentManager not available to create the Planner agent".into(),
                    iterations: 0,
                    history: Vec::new(),
                };
            };
            let planner = match crate::resume::create_role_agent(
                manager,
                llm,
                deps.state_backend.as_ref(),
                &squad.task_id,
                cog_core::roles::PLANNER,
                cog_core::DeliverableDeclaration::protocol(cog_core::Deliverable::Plan),
                squad.config.stated_directions.clone(),
            )
            .await
            {
                Ok(agent) => agent,
                Err(e) => {
                    tracing::warn!("Failed to create the decomposition planner agent: {}", e);
                    return RalphVerdict::Unrecoverable {
                        reason: format!("Failed to create the Planner agent: {e}"),
                        iterations: 0,
                        history: Vec::new(),
                    };
                }
            };
            let mut planner_actor = PlannerActor::new(planner);
            if let Some(reader) = deps.intent_reader.as_ref() {
                planner_actor = planner_actor.with_intent_reader(Arc::clone(reader));
            }
            if let Some(ref kb) = knowledge_backend {
                planner_actor = planner_actor.with_knowledge(kb.clone());
            }
            if let Some(ref cfg) = self_review {
                planner_actor = planner_actor.with_self_review(cfg.clone());
            }
            if let Some(s) = schema_for(cog_core::roles::PLANNER) {
                planner_actor = planner_actor.with_output_schema(s);
            }
            if let Some(ref sk) = planner_skill {
                planner_actor = planner_actor.with_prompt_skill(sk.clone());
            }
            return ralph
                .run_plan(
                    &squad.config.goal,
                    squad.config.context.clone(),
                    &planner_actor,
                )
                .await;
        }

        // 声明式范围路径：请求自己说清了要改哪些文件，于是没有 planner 阶段，
        // 计划由请求的声明充当。生成器与评估器都在，逐条装配与别的路径相同——
        // 省的是一个阶段，不是 PGE 的判据面。
        if matches!(squad.config.pge_mode, PgeMode::Direct) {
            let (Some(manager), Some(llm)) = (agent_manager.as_ref(), llm_provider.as_ref()) else {
                return RalphVerdict::Unrecoverable {
                    reason: "AgentManager not available to create the Generator agent".into(),
                    iterations: 0,
                    history: Vec::new(),
                };
            };
            let generator = match crate::resume::create_role_agent(
                manager,
                llm,
                deps.state_backend.as_ref(),
                &squad.task_id,
                cog_core::roles::GENERATOR,
                squad.config.deliverable.clone(),
                squad.config.stated_directions.clone(),
            )
            .await
            {
                Ok(agent) => agent,
                Err(e) => {
                    tracing::warn!("Failed to create the declared-scope generator agent: {}", e);
                    return RalphVerdict::Unrecoverable {
                        reason: format!("Failed to create the Generator agent: {e}"),
                        iterations: 0,
                        history: Vec::new(),
                    };
                }
            };
            let evaluator = match crate::resume::create_role_agent(
                manager,
                llm,
                deps.state_backend.as_ref(),
                &squad.task_id,
                cog_core::roles::EVALUATOR,
                cog_core::DeliverableDeclaration::protocol(cog_core::Deliverable::Judgement),
                squad.config.stated_directions.clone(),
            )
            .await
            {
                Ok(agent) => agent,
                Err(e) => {
                    tracing::warn!("Failed to create the declared-scope evaluator agent: {}", e);
                    return RalphVerdict::Unrecoverable {
                        reason: format!("Failed to create the Evaluator agent: {e}"),
                        iterations: 0,
                        history: Vec::new(),
                    };
                }
            };
            let mut generator_actor = GeneratorActor::new(generator);
            let mut evaluator_actor = EvaluatorActor::new(evaluator);
            if let Some(ref kb) = knowledge_backend {
                generator_actor = generator_actor.with_knowledge(kb.clone());
                evaluator_actor = evaluator_actor.with_knowledge(kb.clone());
            }
            if let Some(ref cfg) = self_review {
                generator_actor = generator_actor.with_self_review(cfg.clone());
                evaluator_actor = evaluator_actor.with_self_review(cfg.clone());
            }
            if let Some(s) = schema_for(cog_core::roles::GENERATOR) {
                generator_actor = generator_actor.with_output_schema(s);
            }
            if let Some(s) = schema_for(cog_core::roles::EVALUATOR) {
                evaluator_actor = evaluator_actor.with_output_schema(s);
            }
            if let Some(ref sk) = generator_skill {
                generator_actor = generator_actor.with_prompt_skill(sk.clone());
            }
            if let Some(ref sk) = evaluator_skill {
                evaluator_actor = evaluator_actor.with_prompt_skill(sk.clone());
            }
            // 范围取自已算好的 profile：路由是按它判的，计划就必须按同一个读数
            // 写，否则"为什么走这条路径"与"计划说了什么"会各自成立却对不上。
            let scale = squad
                .config
                .profile
                .map(|p| p.declared_scale)
                .unwrap_or_default();
            let declared = crate::squad::pge::pipeline::declared_plan(&squad.config.goal, scale);
            // 没有尝试上限：出口只有终态、确定性环境失败与停滞检测。自进化任务
            // 也不再单独钉「一次尝试」——那是一个到点就停的界，不是完成判。
            let pipeline_config = PgePipelineConfig {
                local_repair_max: deps
                    .local_repair_max
                    .unwrap_or(crate::DEFAULT_LOCAL_REPAIR_MAX),
                ..Default::default()
            };
            let pipeline = archive_generations(PgePipeline::new(pipeline_config), squad, deps);
            return ralph
                .run_declared_scope(
                    &squad.config.goal,
                    squad.config.context.clone(),
                    &pipeline,
                    &declared,
                    &generator_actor,
                    &evaluator_actor,
                )
                .await;
        }

        let (planner, generator, evaluator, moderator) = match (agent_manager, llm_provider) {
            (Some(manager), Some(llm)) => {
                let state = deps.state_backend.as_ref();
                let planner = crate::resume::create_role_agent(
                    manager,
                    llm,
                    state,
                    &squad.task_id,
                    cog_core::roles::PLANNER,
                    cog_core::DeliverableDeclaration::protocol(cog_core::Deliverable::Plan),
                    squad.config.stated_directions.clone(),
                )
                .await;
                let generator = crate::resume::create_role_agent(
                    manager,
                    llm,
                    state,
                    &squad.task_id,
                    cog_core::roles::GENERATOR,
                    squad.config.deliverable.clone(),
                    squad.config.stated_directions.clone(),
                )
                .await;
                let evaluator = crate::resume::create_role_agent(
                    manager,
                    llm,
                    state,
                    &squad.task_id,
                    cog_core::roles::EVALUATOR,
                    cog_core::DeliverableDeclaration::protocol(cog_core::Deliverable::Judgement),
                    squad.config.stated_directions.clone(),
                )
                .await;
                // Moderator is optional — failure to create it is non-fatal.
                let moderator = cog_core::logged_ok!(
                    crate::resume::create_role_agent(
                        manager,
                        llm,
                        state,
                        &squad.task_id,
                        cog_core::roles::MODERATOR,
                        cog_core::DeliverableDeclaration::protocol(cog_core::Deliverable::Answer),
                        squad.config.stated_directions.clone(),
                    )
                    .await
                );

                match (planner, generator, evaluator) {
                    (Ok(p), Ok(g), Ok(e)) => (Some(p), Some(g), Some(e), moderator),
                    (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
                        tracing::warn!("Failed to create squad agents via AgentManager: {}", e);
                        (None, None, None, None)
                    }
                }
            }
            _ => (None, None, None, None),
        };

        match squad.config.pge_mode {
            // 分解在上面的早返回里处理掉了：走到这里必然是有拓扑的模式。
            PgeMode::PlanOnly => RalphVerdict::Unrecoverable {
                reason: "PlanOnly squads run before the PGE dispatch".into(),
                iterations: 0,
                history: Vec::new(),
            },
            // 同上：声明式范围也在早返回里跑完了，它不需要下面这套
            // planner/generator/evaluator 的装配。
            PgeMode::Direct => RalphVerdict::Unrecoverable {
                reason: "Declared-scope squads run before the PGE dispatch".into(),
                iterations: 0,
                history: Vec::new(),
            },
            PgeMode::Pipeline => {
                // No attempt cap: the pipeline leaves on the terminal holding, a
                // deterministic environment failure, or the stall detector.
                // The repair loop is what lets the evaluator's feedback reach the
                // generator without paying for a new plan, so it is set for every
                // mode rather than only the non-self-evolution ones: the run that
                // matters most here is the one whose artifact failed a structural
                // gate that already named what to change.
                let pipeline_config = PgePipelineConfig {
                    local_repair_max: deps
                        .local_repair_max
                        .unwrap_or(crate::DEFAULT_LOCAL_REPAIR_MAX),
                    ..Default::default()
                };
                let pipeline = archive_generations(PgePipeline::new(pipeline_config), squad, deps);
                match (planner.as_ref(), generator.as_ref(), evaluator.as_ref()) {
                    (Some(p), Some(g), Some(e)) => {
                        let mut planner_actor = PlannerActor::new(Arc::clone(p));
                        if let Some(reader) = deps.intent_reader.as_ref() {
                            planner_actor = planner_actor.with_intent_reader(Arc::clone(reader));
                        }
                        let mut generator_actor = GeneratorActor::new(Arc::clone(g));
                        let mut evaluator_actor = EvaluatorActor::new(Arc::clone(e));
                        if let Some(ref kb) = knowledge_backend {
                            planner_actor = planner_actor.with_knowledge(kb.clone());
                            generator_actor = generator_actor.with_knowledge(kb.clone());
                            evaluator_actor = evaluator_actor.with_knowledge(kb.clone());
                        }
                        if let Some(ref cfg) = self_review {
                            planner_actor = planner_actor.with_self_review(cfg.clone());
                            generator_actor = generator_actor.with_self_review(cfg.clone());
                            evaluator_actor = evaluator_actor.with_self_review(cfg.clone());
                        }
                        if let Some(s) = schema_for(cog_core::roles::PLANNER) {
                            planner_actor = planner_actor.with_output_schema(s);
                        }
                        if let Some(s) = schema_for(cog_core::roles::GENERATOR) {
                            generator_actor = generator_actor.with_output_schema(s);
                        }
                        if let Some(s) = schema_for(cog_core::roles::EVALUATOR) {
                            evaluator_actor = evaluator_actor.with_output_schema(s);
                        }
                        if let Some(ref sk) = planner_skill {
                            planner_actor = planner_actor.with_prompt_skill(sk.clone());
                        }
                        if let Some(ref sk) = generator_skill {
                            generator_actor = generator_actor.with_prompt_skill(sk.clone());
                        }
                        if let Some(ref sk) = evaluator_skill {
                            evaluator_actor = evaluator_actor.with_prompt_skill(sk.clone());
                        }
                        ralph
                            .run_pipeline(
                                &squad.config.goal,
                                squad.config.context.clone(),
                                &pipeline,
                                &planner_actor,
                                &generator_actor,
                                &evaluator_actor,
                            )
                            .await
                    }
                    _ => RalphVerdict::Unrecoverable {
                        reason: "AgentManager not available to create Pipeline agents".into(),
                        iterations: 0,
                        history: Vec::new(),
                    },
                }
            }
            PgeMode::Roundtable => match (planner, generator, evaluator) {
                (Some(p), Some(g), Some(e)) => {
                    let mut rt_config = PgeRoundtableConfig {
                        agent_manager: agent_manager.clone(),
                        llm_provider: llm_provider.clone(),
                        ..Default::default()
                    };
                    if let Some(m) = moderator {
                        let mut moderator_actor = crate::actors::ModeratorActor::new(m);
                        if let Some(ref kb) = knowledge_backend {
                            moderator_actor = moderator_actor.with_knowledge(kb.clone());
                        }
                        if let Some(ref cfg) = self_review {
                            moderator_actor = moderator_actor.with_self_review(cfg.clone());
                        }
                        if let Some(s) = schema_for(cog_core::roles::MODERATOR) {
                            moderator_actor = moderator_actor.with_output_schema(s);
                        }
                        rt_config.moderator = Some(moderator_actor);
                    }
                    if matches!(
                        rt_config.branch_merge_strategy,
                        crate::squad::pge::types::BranchMergeStrategy::Custom
                    ) {
                        if let (Some(manager), Some(llm)) =
                            (agent_manager.as_ref(), llm_provider.as_ref())
                        {
                            match crate::resume::create_role_agent(
                                manager,
                                llm,
                                deps.state_backend.as_ref(),
                                &squad.task_id,
                                cog_core::roles::MERGER,
                                cog_core::DeliverableDeclaration::protocol(
                                    cog_core::Deliverable::Answer,
                                ),
                                squad.config.stated_directions.clone(),
                            )
                            .await
                            {
                                Ok(agent) => {
                                    let mut merger_actor = crate::actors::MergerActor::new(agent);
                                    if let Some(ref cfg) = self_review {
                                        merger_actor = merger_actor.with_self_review(cfg.clone());
                                    }
                                    if let Some(s) = schema_for(cog_core::roles::MERGER) {
                                        merger_actor = merger_actor.with_output_schema(s);
                                    }
                                    rt_config.merger = Some(merger_actor);
                                }
                                Err(e) => {
                                    tracing::warn!("Failed to create merger agent: {}", e);
                                }
                            }
                        }
                    }
                    let mut planner_actor = PlannerActor::new(p);
                    if let Some(reader) = deps.intent_reader.as_ref() {
                        planner_actor = planner_actor.with_intent_reader(Arc::clone(reader));
                    }
                    let mut generator_actor = GeneratorActor::new(g);
                    let mut evaluator_actor = EvaluatorActor::new(e);
                    if let Some(ref kb) = knowledge_backend {
                        planner_actor = planner_actor.with_knowledge(kb.clone());
                        generator_actor = generator_actor.with_knowledge(kb.clone());
                        evaluator_actor = evaluator_actor.with_knowledge(kb.clone());
                    }
                    if let Some(ref cfg) = self_review {
                        planner_actor = planner_actor.with_self_review(cfg.clone());
                        generator_actor = generator_actor.with_self_review(cfg.clone());
                        evaluator_actor = evaluator_actor.with_self_review(cfg.clone());
                    }
                    if let Some(s) = schema_for(cog_core::roles::PLANNER) {
                        planner_actor = planner_actor.with_output_schema(s);
                    }
                    if let Some(s) = schema_for(cog_core::roles::GENERATOR) {
                        generator_actor = generator_actor.with_output_schema(s);
                    }
                    if let Some(s) = schema_for(cog_core::roles::EVALUATOR) {
                        evaluator_actor = evaluator_actor.with_output_schema(s);
                    }
                    if let Some(ref sk) = planner_skill {
                        planner_actor = planner_actor.with_prompt_skill(sk.clone());
                    }
                    if let Some(ref sk) = generator_skill {
                        generator_actor = generator_actor.with_prompt_skill(sk.clone());
                    }
                    if let Some(ref sk) = evaluator_skill {
                        evaluator_actor = evaluator_actor.with_prompt_skill(sk.clone());
                    }
                    let roundtable = PgeRoundtable::new(
                        rt_config,
                        planner_actor,
                        generator_actor,
                        evaluator_actor,
                    );
                    ralph
                        .run_roundtable(
                            &squad.config.goal,
                            squad.config.context.clone(),
                            &roundtable,
                        )
                        .await
                }
                _ => RalphVerdict::Unrecoverable {
                    reason: "AgentManager not available to create Roundtable agents".into(),
                    iterations: 0,
                    history: Vec::new(),
                },
            },
        }
    }

    /// 从后端取回这一队点名的那份快照，取不回来就答 `None`。
    ///
    /// 三种失败都要留痕，因为它们与「这次本来就没有续跑点」在日志之外同形：
    /// 指针指着一条不存在的路标、快照取不出来、取到了但反序列化不出来。
    /// [`crate::resume::resume_if_checkpointed`] 的同族路径把同一件事写进
    /// `collab_task_resume_total{outcome="failed"}`，这一队不能例外——尤其是
    /// 反序列化那一支：滚动升级之后旧快照读不出来，重跑整队而 `snapshot_id`
    /// 还会原样进 OnSquadRetry 的 hook payload，读的人会以为这一趟是从那份
    /// 快照续上的。
    async fn restore_snapshot(
        backend: &Arc<dyn cog_core::ObjectBackend>,
        snapshot_id: &str,
    ) -> Option<cog_core::AgentCheckpoint> {
        let bytes = match backend.get(snapshot_id).await {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                tracing::warn!(
                    snapshot = snapshot_id,
                    "the squad snapshot is named but not in the backend; this run starts from the beginning"
                );
                crate::observable::global_observable().record_resume("failed");
                return None;
            }
            Err(e) => {
                tracing::warn!(
                    snapshot = snapshot_id,
                    error = %e,
                    "the squad snapshot could not be read; this run starts from the beginning"
                );
                crate::observable::global_observable().record_resume("failed");
                return None;
            }
        };
        match serde_json::from_slice::<cog_core::AgentCheckpoint>(&bytes) {
            Ok(snapshot) => {
                crate::observable::global_observable().record_resume("restored");
                Some(snapshot)
            }
            Err(e) => {
                tracing::warn!(
                    snapshot = snapshot_id,
                    error = %e,
                    "the squad snapshot could not be decoded; this run starts from the beginning"
                );
                crate::observable::global_observable().record_resume("failed");
                None
            }
        }
    }

    /// 运行单个 Squad。
    /// Ralph Loop 由配置面的迭代预算与停滞窗口止损（默认 50 轮/5 轮停滞窗），
    /// Squad 层不再做无意义重试。
    /// 只做一次策略升级：Pipeline 失败后自动切换到 Roundtable，再试一次。
    async fn run_squad_with_retries(mut squad: Squad, deps: SquadDeps) -> SquadResult {
        let hook_engine = &deps.hook_engine;
        let object_backend = &deps.object_backend;
        let squad_reflection = &deps.squad_reflection;
        let mut ralph = RalphLoop::with_config(RalphLoopConfig {
            stagnation_window: deps.ralph.stagnation_window,
        });
        if let Some(ref llm) = deps.llm_provider {
            ralph = ralph.with_llm_provider(llm.clone());
        }
        if let Some(ref backend) = deps.state_backend {
            ralph = ralph.with_history_store(squad.task_id.clone(), backend.clone());
        }
        if let Some(ref gate) = deps.pause_gate {
            ralph = ralph.with_pause_gate(gate.clone());
        }
        if let Some(ref revisions) = deps.terminal_revisions {
            ralph = ralph.with_terminal_revisions(revisions.clone());
        }
        if let Some(ref events) = deps.round_events {
            ralph = ralph.with_round_events(events.clone());
        }
        if let Some(ref workspace) = deps.workspace_id {
            ralph = ralph.with_workspace_id(workspace.clone());
        }

        // 若 Squad 已携带快照，先从后端恢复
        if let (Some(ref backend), Some(ref snap_id)) = (&object_backend, &squad.snapshot_id) {
            if let Some(snapshot) = Self::restore_snapshot(backend, snap_id).await {
                squad.snapshot = Some(snapshot);
            }
        }

        // === 尝试 1：初始 PGE 模式 ===
        squad.status = SquadStatus::Running;
        let verdict = Self::run_squad_once(&squad, &mut ralph, &deps).await;

        // 闸落在这一层，不落到升级策略上：池停供时升到 Roundtable 只是换一个
        // 同样要调模型的拓扑，再撞一次同一堵墙。暂停不是失败，所以这里不发
        // `OnRalphUnrecoverable`、不写失败条目——那是给"这份活做不成"用的。
        if let RalphVerdict::Paused {
            ref reason, cause, ..
        } = verdict
        {
            squad.status = SquadStatus::Failed;
            let reflection = run_squad_reflection(squad_reflection, &verdict, &squad).await;
            return SquadResult {
                squad_id: squad.id,
                success: false,
                result: None,
                retry_count: 0,
                cause: Some(cause),
                error: Some(reason.clone()),
                pge_mode: squad.config.pge_mode,
                reflection,
            };
        }

        if let RalphVerdict::Passed { ref result, .. } = verdict {
            squad.status = SquadStatus::Complete;
            squad.result = Some(result.clone());
            if let Some(ref engine) = hook_engine {
                let event = HookEvent::new(HookTrigger::OnRalphPass)
                    .with_task_id(&squad.task_id)
                    .with_squad_id(&squad.id)
                    .with_payload(serde_json::json!({
                        "squad_id": squad.id,
                        "retry_count": 0,
                        "result": result,
                    }));
                let engine = engine.clone();
                tokio::spawn(async move {
                    let _ = engine.emit(event).await;
                });
            }
            let reflection = run_squad_reflection(squad_reflection, &verdict, &squad).await;
            return SquadResult {
                squad_id: squad.id,
                success: true,
                result: squad.result,
                retry_count: 0,
                cause: None,
                error: None,
                pge_mode: squad.config.pge_mode,
                reflection,
            };
        }

        // === 尝试 1 失败：运行 Reflection，决定是否升级策略 ===
        let reflection = run_squad_reflection(squad_reflection, &verdict, &squad).await;

        // 只有 Pipeline 有升级目标，所以这条判据同时排除两件事：Roundtable
        // 失败后没有下一个拓扑，分解（PlanOnly）更没有——它跑的不是拓扑，
        // 升级只会把生成器重新请回一条不需要它的路径上。
        let is_pipeline = matches!(squad.config.pge_mode, PgeMode::Pipeline);
        // Deterministic environment/protocol failures and stall-detected
        // degenerate loops cannot be fixed by a strategy upgrade — Roundtable
        // would burn the same tokens to the same empty/flat result.
        let is_terminal = declared_unfixable(&verdict);
        let can_upgrade = squad.config.max_retries > 0 && !is_terminal;
        let should_upgrade = can_upgrade
            && if let Some(ref r) = reflection {
                if r.upgrade_recommended && is_pipeline {
                    tracing::info!(
                        squad_id = %squad.id,
                        "Squad reflection recommends upgrade → forcing Pipeline → Roundtable"
                    );
                    true
                } else {
                    is_pipeline
                }
            } else {
                is_pipeline
            };

        if !should_upgrade {
            // Roundtable 也失败，直接返回
            squad.status = SquadStatus::Failed;
            if let Some(ref engine) = hook_engine {
                let event = HookEvent::new(HookTrigger::OnRalphUnrecoverable)
                    .with_task_id(&squad.task_id)
                    .with_squad_id(&squad.id)
                    .with_payload(serde_json::json!({
                        "squad_id": squad.id,
                        "retry_count": 0,
                        "reason": match &verdict {
                            RalphVerdict::Unrecoverable { reason, .. } => reason,
                            _ => "unknown",
                        },
                    }));
                let engine2 = engine.clone();
                tokio::spawn(async move {
                    let _ = engine2.emit(event).await;
                });
            }
            return SquadResult {
                squad_id: squad.id,
                success: false,
                result: None,
                retry_count: 0,
                cause: None,
                error: match verdict {
                    RalphVerdict::Unrecoverable { reason, .. } => Some(reason),
                    _ => None,
                },
                pge_mode: squad.config.pge_mode,
                reflection,
            };
        }

        // === 升级策略 ===
        squad.config.pge_mode = PgeMode::Roundtable;
        squad.retry_count = 1;
        squad.status = SquadStatus::Retrying;

        if let Some(ref engine) = hook_engine {
            let event = HookEvent::new(HookTrigger::OnSquadRetry)
                .with_task_id(&squad.task_id)
                .with_squad_id(&squad.id)
                .with_payload(serde_json::json!({
                    "squad_id": squad.id,
                    "retry_count": 1,
                    "reason": match &verdict {
                        RalphVerdict::Unrecoverable { reason, .. } => reason,
                        _ => "unknown",
                    },
                    "snapshot_id": squad.snapshot_id,
                    "escalated": true,
                    "strategy": "Pipeline → Roundtable",
                }));
            let engine = engine.clone();
            tokio::spawn(async move {
                let _ = engine.emit(event).await;
            });
        }

        // === 尝试 2：升级后的 Roundtable 模式 ===
        squad.status = SquadStatus::Running;
        let verdict2 = Self::run_squad_once(&squad, &mut ralph, &deps).await;

        match verdict2 {
            RalphVerdict::Passed { ref result, .. } => {
                squad.status = SquadStatus::Complete;
                squad.result = Some(result.clone());
                if let Some(ref engine) = hook_engine {
                    let event = HookEvent::new(HookTrigger::OnRalphPass)
                        .with_task_id(&squad.task_id)
                        .with_squad_id(&squad.id)
                        .with_payload(serde_json::json!({
                            "squad_id": squad.id,
                            "retry_count": 1,
                            "result": result,
                        }));
                    let engine = engine.clone();
                    tokio::spawn(async move {
                        let _ = engine.emit(event).await;
                    });
                }
                let reflection2 = run_squad_reflection(squad_reflection, &verdict2, &squad).await;
                SquadResult {
                    squad_id: squad.id,
                    success: true,
                    result: squad.result,
                    retry_count: 1,
                    cause: None,
                    error: None,
                    pge_mode: squad.config.pge_mode,
                    reflection: reflection2,
                }
            }
            RalphVerdict::Unrecoverable { ref reason, .. } => {
                squad.status = SquadStatus::Failed;
                if let Some(ref engine) = hook_engine {
                    let event = HookEvent::new(HookTrigger::OnRalphUnrecoverable)
                        .with_task_id(&squad.task_id)
                        .with_squad_id(&squad.id)
                        .with_payload(serde_json::json!({
                            "squad_id": squad.id,
                            "retry_count": 1,
                            "reason": reason,
                        }));
                    let engine2 = engine.clone();
                    tokio::spawn(async move {
                        let _ = engine2.emit(event).await;
                    });

                    let handoff = HookEvent::new(HookTrigger::OnSquadRetry)
                        .with_task_id(&squad.task_id)
                        .with_squad_id(&squad.id)
                        .with_payload(serde_json::json!({
                            "squad_id": squad.id,
                            "retry_count": 1,
                            "handoff": true,
                            "reason": "Roundtable also failed",
                        }));
                    let engine2 = engine.clone();
                    tokio::spawn(async move {
                        let _ = engine2.emit(handoff).await;
                    });
                }
                let reflection2 = run_squad_reflection(squad_reflection, &verdict2, &squad).await;
                SquadResult {
                    squad_id: squad.id,
                    success: false,
                    result: None,
                    retry_count: 1,
                    cause: None,
                    error: Some(reason.clone()),
                    pge_mode: squad.config.pge_mode,
                    reflection: reflection2,
                }
            }
            // 升级后的这一趟也可能在开轮之前撞上闸（池在这一次执行中间停供）。
            // 与上面那一处同义：不写不可修复、不发 hook，原因是环境的事。
            RalphVerdict::Paused {
                ref reason, cause, ..
            } => {
                squad.status = SquadStatus::Failed;
                let reflection2 = run_squad_reflection(squad_reflection, &verdict2, &squad).await;
                SquadResult {
                    squad_id: squad.id,
                    success: false,
                    result: None,
                    retry_count: 1,
                    cause: Some(cause),
                    error: Some(reason.clone()),
                    pge_mode: squad.config.pge_mode,
                    reflection: reflection2,
                }
            }
        }
    }
}

/// 从 RalphVerdict 构造 AgentSquadContribution 列表，供 SquadReflection 使用。
///
/// 评估结论必须回流为结构化 learnings/errors：只带 result 快照时，
/// 反思层第一步（收集个体学习）恒为空，squad 永远产出 0 learnings。
/// 判定非 Pass 时把评估反馈与评分细则转成 generator 的 Correction 学习；
/// 整个 loop 被判不可修复时记一条 ErrorEntry，供复发匹配与模式检测消费。
fn build_contributions_from_verdict(
    verdict: &RalphVerdict,
    squad_id: &str,
) -> Vec<cog_core::AgentSquadContribution> {
    // 暂停的循环没有任何贡献可交：这一轮没有开始，历史里那份快照是上一轮的。
    // 照它写学习就是拿旧结论冒充新观察——断供期间每一轮都会这么冒充一次。
    if matches!(verdict, RalphVerdict::Paused { .. }) {
        return Vec::new();
    }
    let (snapshot, unrecoverable_reason) = match verdict {
        RalphVerdict::Passed { result, .. } => (result.clone(), None),
        RalphVerdict::Unrecoverable {
            reason, history, ..
        } => (
            history
                .last()
                .map(|h| h.snapshot.clone())
                .unwrap_or(serde_json::Value::Null),
            Some(reason.clone()),
        ),
        // 暂停不带判词：这一轮根本没跑过，历史里那一份是**上一轮**的产物，
        // 拿它当"这一轮的结果"会把断供期间的停滞记成这份活的退步。学习层因此
        // 什么都不收——断供不是对工作的判决。
        RalphVerdict::Paused { history, .. } => (
            history
                .last()
                .map(|h| h.snapshot.clone())
                .unwrap_or(serde_json::Value::Null),
            None,
        ),
    };

    let evaluation = extract_evaluation(&snapshot);
    let learnings = match unrecoverable_reason.as_deref() {
        // 环境拒绝不是对这份工作的判决：上游断供、被限速、确定性环境失败说的
        // 都是"这次调用没到达上游"，同一个断言已经在模式选择器上成立（那一轮
        // 不算这个模式的试验）。学习层若照写一条 Correction，断供期间就变成
        // 每一轮落一条一模一样的条目，内容还是整段上游错误正文——而每一次复发
        // 匹配都要把整个命名空间读进内存、逐条嵌入一遍。实测 2026-11-03 的
        // 读数：reflection 命名空间 9860 条里 4735 条是这类，
        // 实测占掉该命名空间 202 MB 中的 190 MB。
        // 真正的记录是下面的 ErrorEntry：它说明这次没跑成，不该冒充一条关于
        // 工作的经验。
        Some(reason) if !reason_speaks_of_the_mode(Some(reason)) => Vec::new(),
        // 终止原因是这一轮真正的结论，最后一条迭代的反馈只是过程。用过程
        // 当摘要会把死因写错：预算耗尽被记成"生成器没有产出"，于是整条
        // 自省链路照着错误的方向找病根。
        Some(reason) => vec![learning_from_termination(reason, evaluation.as_ref())],
        None => evaluation
            .as_ref()
            .map(learnings_from_evaluation)
            .unwrap_or_default(),
    };
    let errors = unrecoverable_reason
        .map(|reason| {
            vec![cog_core::ErrorEntry::new(
                cog_core::Priority::High,
                "ralph loop judged the goal unrecoverable",
                reason,
                format!("squad:{squad_id}"),
                "escalate to a human or reframe the goal",
            )]
        })
        .unwrap_or_default();

    // Pipeline 快照在顶层包含 plan / generation / evaluation
    let has_pipeline_shape = snapshot.get("plan").is_some() || snapshot.get("final_plan").is_some();

    if has_pipeline_shape {
        let plan = snapshot.get("final_plan").or(snapshot.get("plan")).cloned();
        let generation = snapshot
            .get("final_generation")
            .or(snapshot.get("generation"))
            .cloned();
        let evaluation_value = snapshot
            .get("final_evaluation")
            .or(snapshot.get("evaluation"))
            .cloned();

        vec![
            cog_core::AgentSquadContribution {
                agent_id: format!("{}:planner", squad_id),
                role: cog_core::roles::PLANNER.into(),
                learnings: Vec::new(),
                errors: Vec::new(),
                result: plan,
            },
            cog_core::AgentSquadContribution {
                agent_id: format!("{}:generator", squad_id),
                role: cog_core::roles::GENERATOR.into(),
                learnings,
                errors,
                result: generation,
            },
            cog_core::AgentSquadContribution {
                agent_id: format!("{}:evaluator", squad_id),
                role: cog_core::roles::EVALUATOR.into(),
                learnings: Vec::new(),
                errors: Vec::new(),
                result: evaluation_value,
            },
        ]
    } else {
        // Roundtable 模式：所有角色共享同一个 roundtable 结果
        let rt = snapshot.get("roundtable").cloned().or(Some(snapshot));
        vec![
            cog_core::AgentSquadContribution {
                agent_id: format!("{}:planner", squad_id),
                role: cog_core::roles::PLANNER.into(),
                learnings: Vec::new(),
                errors: Vec::new(),
                result: rt.clone(),
            },
            cog_core::AgentSquadContribution {
                agent_id: format!("{}:generator", squad_id),
                role: cog_core::roles::GENERATOR.into(),
                learnings,
                errors,
                result: rt.clone(),
            },
            cog_core::AgentSquadContribution {
                agent_id: format!("{}:evaluator", squad_id),
                role: cog_core::roles::EVALUATOR.into(),
                learnings: Vec::new(),
                errors: Vec::new(),
                result: rt,
            },
        ]
    }
}

/// 迭代快照与通过结果对评估结果的落点不同（`evaluation` / `final_evaluation`），
/// 两个键都试。解析失败按无评估处理，不让反思因快照形状变化而 panic。
fn extract_evaluation(
    snapshot: &serde_json::Value,
) -> Option<crate::squad::pge::types::EvaluationResult> {
    let raw = snapshot
        .get("final_evaluation")
        .or_else(|| snapshot.get("evaluation"))?;
    serde_json::from_value(raw.clone()).ok()
}

/// 一条学习的 details 最多保留这么多字符。
///
/// 终止原因走的是上游的错误正文：实测一条 `upstream_unavailable` 原因带 84 KB
/// 的 HTTP 响应体，同一条记忆的 details 就照抄这个长度。细节是给复发匹配和读的
/// 人看的，超出这个长度的部分既读不动，又让每次全量读取按行数乘上去。
// cap: fixed — 细节是给人读的，超出这个长度的部分既读不动，又让每次全量读取按行数乘上去
// keep: 删掉后每次全量读取按行数乘上去，细节既读不动又拖慢读取；由「细节是给人读的」兜住
pub const LEARNING_DETAILS_CHARS: usize = 4096;

/// 把细节截到 [`LEARNING_DETAILS_CHARS`]，并在截断处写明留了多少、原本多少。
///
/// 静默截断会让"正文就到这里"和"正文被切掉"读起来一样，而这两件事对读的人是
/// 不同的信息。
fn bounded_details(details: String) -> String {
    let total = details.chars().count();
    if total <= LEARNING_DETAILS_CHARS {
        return details;
    }
    let mut out: String = details.chars().take(LEARNING_DETAILS_CHARS).collect();
    out.push_str(&format!(
        "\n…[kept {LEARNING_DETAILS_CHARS} of {total} characters]"
    ));
    out
}

/// 非 Pass 判定 → 一条 Correction 学习：摘要取反馈，细节带全部评分细则，
/// 让复发匹配能按内容聚合同类失败。Pass 没有需要纠正的东西，不产出学习。
fn learnings_from_evaluation(
    evaluation: &crate::squad::pge::types::EvaluationResult,
) -> Vec<cog_core::Learning> {
    use crate::squad::pge::types::Verdict;

    if matches!(evaluation.verdict, Verdict::Pass) {
        return Vec::new();
    }
    let priority = match evaluation.verdict {
        Verdict::Fail => cog_core::Priority::High,
        _ => cog_core::Priority::Medium,
    };
    let criteria_detail = if evaluation.criteria.is_empty() {
        String::new()
    } else {
        let lines = evaluation
            .criteria
            .iter()
            .map(|c| format!("- {}: {}/100 — {}", c.name, c.score, c.comment))
            .collect::<Vec<_>>()
            .join("\n");
        format!("\ncriteria:\n{lines}")
    };
    let mut learning = cog_core::Learning::new(
        cog_core::LearningCategory::Correction,
        priority,
        cog_core::Area::Backend,
        evaluation.feedback.chars().take(200).collect::<String>(),
        bounded_details(format!(
            "{:?}:{}{}",
            evaluation.verdict, evaluation.feedback, criteria_detail
        )),
        &evaluation.feedback,
        cog_core::LearningSource::SelfReview,
    );
    learning.tags.push("squad-reflection".into());
    vec![learning]
}

/// 终止型判定（不可修复 / 预算耗尽 / 停滞 / 确定性环境失败）对应的学习：
/// 摘要与建议动作取**终止原因**，最后一条迭代的评分细则作为过程证据附在
/// 细节里。复发匹配按摘要聚合，摘要写错就等于把同类失败归错了类。
fn learning_from_termination(
    reason: &str,
    last_evaluation: Option<&crate::squad::pge::types::EvaluationResult>,
) -> cog_core::Learning {
    let context_detail = last_evaluation
        .filter(|e| !e.criteria.is_empty())
        .map(|e| {
            let lines = e
                .criteria
                .iter()
                .map(|c| format!("- {}: {}/100 — {}", c.name, c.score, c.comment))
                .collect::<Vec<_>>()
                .join("\n");
            format!("\nlast iteration criteria:\n{lines}")
        })
        .unwrap_or_default();
    let mut learning = cog_core::Learning::new(
        cog_core::LearningCategory::Correction,
        cog_core::Priority::High,
        cog_core::Area::Backend,
        reason.chars().take(200).collect::<String>(),
        bounded_details(format!("{reason}{context_detail}")),
        bounded_details(reason.to_string()),
        cog_core::LearningSource::SelfReview,
    );
    learning.tags.push("squad-reflection".into());
    learning
}

/// 运行 Squad 级反思（若配置了 reflection 引擎）。
async fn run_squad_reflection(
    squad_reflection: &Option<Arc<dyn cog_core::SquadReflection>>,
    verdict: &RalphVerdict,
    squad: &Squad,
) -> Option<cog_core::SquadReflectionResult> {
    let reflection = squad_reflection.as_ref()?;
    // 暂停的循环没有可反思的东西：这一轮没有开始，贡献表是空的，而反思本身
    // 多半又是一次模型调用——断供期间发出去只会再撞一次同一堵墙。
    if matches!(verdict, RalphVerdict::Paused { .. }) {
        return None;
    }
    let contributions = build_contributions_from_verdict(verdict, &squad.id);
    match reflection
        .reflect(&squad.id, &squad.task_id, &contributions, squad.retry_count)
        .await
    {
        Ok(r) => Some(r),
        Err(e) => {
            tracing::warn!("Squad reflection failed for {}: {}", squad.id, e);
            None
        }
    }
}

/// Whether a verdict carries a cause a strategy upgrade cannot clear.
///
/// Both declared classes say retrying is not the answer — one because the
/// transport or the protocol failed before the work could start, the other
/// because the work already spent its budget without producing anything — so
/// escalating Pipeline to Roundtable only buys the same failure from a more
/// expensive topology. The reasons travel wrapped by the layer that added
/// context, which is why the decision is asked of the shared predicate rather
/// than of the reason's first bytes.
/// 换一套策略也修不好的失败。
///
/// 除了"同一份输入再试多少次都一样"的那一类，还要算上额度成墙：升到 Roundtable
/// 只是换一种花钱的方式，而这一格买不起任何一次花钱。把它漏在可升级一侧，每次
/// 被配速拒绝都会再买一次同样被拒的尝试，把一次墙变成两次开销、零产出。
fn declared_unfixable(verdict: &RalphVerdict) -> bool {
    matches!(
        verdict,
        RalphVerdict::Unrecoverable { reason, .. }
            if cog_core::contract::outcome::is_deterministic_failure(reason)
                || classify(reason) == PACED_CLASS
    )
}

/// Whether a run that did not succeed says anything about the topology that ran
/// it.
///
/// The three environment classes are the same answer for every mode: the call
/// was never served, or the transport died before the work could start, so
/// neither topology was given a chance. Recorded as a failed trial, a week-long
/// outage becomes a week of evidence that the mode under it is the thing that
/// fails, and the longer it lasts the more sure the selector is -- the sample
/// it learns from is a batch of trials that never happened. That is the same
/// pollution the decomposition path above is kept out of, and it is decided by
/// the classifier the retry ladder already reads rather than a second list of
/// prefixes that would drift from it.
///
/// A degenerate loop stays a trial: spending the budget without producing
/// anything is exactly what the topology did, and the selector should learn it.
fn reason_speaks_of_the_mode(reason: Option<&str>) -> bool {
    match reason {
        None => true,
        Some(reason) => !matches!(
            classify(reason),
            UPSTREAM_UNAVAILABLE_CLASS | PACED_CLASS | TERMINAL_ENV_FAILURE_CLASS
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::squad::pge::types::{Criterion, EvaluationResult};
    use crate::squad::ralph::ralph_loop::{RalphIteration, ResetStrategy};

    /// 策略升级次数只有一处声明：默认值读常量，常量上面写着它由什么钉住。
    ///
    /// 两面一起钉：运行时默认值等于常量（改常量就改默认值），源码面
    /// `impl Default` 的字段里不再有数字（下一笔写回裸字面量就红）。
    #[test]
    fn the_squad_default_reads_its_policy_upgrade_count() {
        assert_eq!(SquadConfig::default().max_retries, SQUAD_POLICY_UPGRADES);

        let source = include_str!("executor.rs");
        let body = source
            .split("impl Default for SquadConfig")
            .nth(1)
            .expect("the impl is in this file")
            .split("\n}\n")
            .next()
            .unwrap();
        let bare: Vec<&str> = body
            .lines()
            .map(str::trim)
            .filter(|line| {
                line.split_once(':').is_some_and(|(field, value)| {
                    !field.is_empty()
                        && field.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                        && value.trim().starts_with(|c: char| c.is_ascii_digit())
                })
            })
            .collect();
        assert!(bare.is_empty(), "默认值要读具名常量：{bare:?}");
    }

    fn evaluation_json(verdict: &str, feedback: &str) -> serde_json::Value {
        serde_json::to_value(EvaluationResult {
            verdict: serde_json::from_value(serde_json::json!(verdict)).unwrap(),
            feedback: feedback.into(),
            score: Some(40),
            criteria: vec![Criterion {
                name: "tests pass".into(),
                score: 0,
                comment: "no test artifacts produced".into(),
            }],
            details: None,
        })
        .unwrap()
    }

    fn pipeline_snapshot(verdict: &str, feedback: &str) -> serde_json::Value {
        serde_json::json!({
            "plan": {"steps": []},
            "generation": {"content": "diff"},
            "evaluation": evaluation_json(verdict, feedback),
        })
    }

    /// The upgrade guard reads a wrapped declaration, not the reason's first
    /// bytes. A miss here is not a log line: it hands the failure to a whole
    /// Roundtable run, the most expensive topology there is, for a cause that
    /// was already known to be beyond retrying.
    #[test]
    fn the_upgrade_guard_reads_a_wrapped_declaration() {
        use cog_core::contract::outcome::{DEGENERATE_LOOP_PREFIX, TERMINAL_ENV_FAILURE_PREFIX};

        let verdict = |reason: String| RalphVerdict::Unrecoverable {
            reason,
            iterations: 1,
            history: vec![],
        };

        for declared in [
            format!("{TERMINAL_ENV_FAILURE_PREFIX}: upstream 503"),
            // The two shapes the wire produces when a wrapper gets there first.
            format!("Agent execution error: {TERMINAL_ENV_FAILURE_PREFIX}: upstream 503"),
            format!("{DEGENERATE_LOOP_PREFIX}: 3 iterations bought no progress"),
            format!("missing deliverable; original feedback: {DEGENERATE_LOOP_PREFIX}: flat"),
        ] {
            assert!(
                declared_unfixable(&verdict(declared.clone())),
                "an upgrade must not be bought for a declared cause: {declared:?}"
            );
        }

        // 额度成墙：`is_deterministic_failure` 故意不把它算进来（任务层还要等
        // 窗口重试），但"升级策略能不能修好"的答案是明确的不能——升级是再花
        // 一次钱，而这一格买不起任何一次。
        let paced = format!(
            "{}: environment_error: LLM upstream refused (rate_limited): HTTP 429",
            cog_core::contract::outcome::UPSTREAM_UNAVAILABLE_PREFIX
        );
        assert!(
            declared_unfixable(&verdict(paced.clone())),
            "a quota wall must not buy a strategy upgrade: {paced:?}"
        );
        // 同前缀下的上游故障仍保留升级：换一条路可能真的能走通。
        assert!(
            !declared_unfixable(&verdict(format!(
                "{}: environment_error: LLM upstream refused (server_error): HTTP 503",
                cog_core::contract::outcome::UPSTREAM_UNAVAILABLE_PREFIX
            ))),
            "an upstream outage keeps its upgrade"
        );

        // A failure that declares nothing is the one an upgrade can still help:
        // the guard must not become "every failure is terminal".
        for undeclared in [
            "evaluator: criteria unmet",
            "the plan contradicts the deliverable",
        ] {
            assert!(
                !declared_unfixable(&verdict(undeclared.to_string())),
                "an undeclared failure must keep its upgrade: {undeclared:?}"
            );
        }
    }

    /// 上游拒绝不是对模式的判决。
    ///
    /// 实测的形状：两个 LLM 面同时熔断的那段时间里，进化循环每一轮都以
    /// `upstream_unavailable: environment_error: ...` 结束，于是一轮一条
    /// `mode: roundtable, success: false` 写进 meta_learning。停得越久，
    /// 选择器越确信失败的是 roundtable，而真正被拒绝的是每一次调用。
    #[test]
    fn an_environment_refusal_is_not_a_trial_of_the_mode() {
        use cog_core::contract::outcome::{
            DEGENERATE_LOOP_PREFIX, TERMINAL_ENV_FAILURE_PREFIX, UPSTREAM_UNAVAILABLE_PREFIX,
        };

        for refused in [
            format!(
                "{UPSTREAM_UNAVAILABLE_PREFIX}: environment_error: \
                 LLM upstream refused (server_error): HTTP 503"
            ),
            format!(
                "{UPSTREAM_UNAVAILABLE_PREFIX}: environment_error: \
                 LLM upstream refused (rate_limited): HTTP 429"
            ),
            format!("Agent execution error: {TERMINAL_ENV_FAILURE_PREFIX}: upstream 503"),
        ] {
            assert!(
                !reason_speaks_of_the_mode(Some(&refused)),
                "an environment refusal says nothing about the mode: {refused:?}"
            );
        }

        // 花了预算没买到进展，是拓扑自己的结果，选择器该学到它。
        for about_the_mode in [
            format!("{DEGENERATE_LOOP_PREFIX}: 3 iterations bought no progress"),
            "evaluator: criteria unmet".to_string(),
        ] {
            assert!(
                reason_speaks_of_the_mode(Some(&about_the_mode)),
                "this failure is the mode's own: {about_the_mode:?}"
            );
        }

        // 没失败的一轮当然是一次试验。
        assert!(reason_speaks_of_the_mode(None));
    }

    #[test]
    fn failed_evaluation_becomes_generator_correction_learning() {
        let verdict = RalphVerdict::Unrecoverable {
            reason: "stagnation".into(),
            iterations: 3,
            history: vec![RalphIteration {
                iteration: 3,
                reset_strategy: ResetStrategy::Identical,
                pge_passed: false,
                feedback: "evaluator: criteria unmet".into(),
                snapshot: pipeline_snapshot("fail", "evaluator: criteria unmet"),
                progress: None,
                run_id: None,
                finished_at: None,
            }],
        };
        let contributions = build_contributions_from_verdict(&verdict, "squad-x");
        let generator = contributions
            .iter()
            .find(|c| c.role == "generator")
            .expect("generator contribution");
        assert_eq!(
            generator.learnings.len(),
            1,
            "failed verdict must yield a learning"
        );
        let learning = &generator.learnings[0];
        assert!(matches!(
            learning.category,
            cog_core::LearningCategory::Correction
        ));
        assert!(matches!(learning.priority, cog_core::Priority::High));
        assert!(learning.details.contains("tests pass"));
        assert_eq!(
            generator.errors.len(),
            1,
            "unrecoverable verdict must yield an error entry"
        );
        assert_eq!(generator.errors[0].error_message, "stagnation");
    }

    /// 上游断供那一轮不产出学习，只留下说明"这次没跑成"的 ErrorEntry。
    ///
    /// 这条断言与模式选择器上那条是同一条：环境拒绝不是对模式的判决。它落在
    /// 学习层之前是漏的——断供期间每一轮都写一条内容相同、正文是整段上游错误的
    /// Correction，记忆层因此变成一份断供日志，而每次复发匹配都要把它整个读进
    /// 内存并嵌入一遍。
    #[test]
    fn an_environment_refusal_writes_no_learning() {
        use cog_core::contract::outcome::UPSTREAM_UNAVAILABLE_PREFIX;

        let verdict = RalphVerdict::Unrecoverable {
            reason: format!(
                "{UPSTREAM_UNAVAILABLE_PREFIX}: environment_error: LLM upstream refused \
                 (server_error): API error (HTTP 429)"
            ),
            iterations: 1,
            history: vec![],
        };
        let contributions = build_contributions_from_verdict(&verdict, "squad-r");
        let generator = contributions
            .iter()
            .find(|c| c.role == "generator")
            .expect("generator contribution");
        assert!(
            generator.learnings.is_empty(),
            "an upstream refusal says nothing about the work: {:?}",
            generator
                .learnings
                .iter()
                .map(|l| l.summary.clone())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            generator.errors.len(),
            1,
            "the round still failed, and the error entry is what says so"
        );

        // 这一条不该靠"环境失败一律不写"通过：这个模式自己的失败照旧要落一条。
        let about_the_mode = RalphVerdict::Unrecoverable {
            reason: "evaluator: criteria unmet".into(),
            iterations: 2,
            history: vec![],
        };
        let contributions = build_contributions_from_verdict(&about_the_mode, "squad-r");
        let generator = contributions
            .iter()
            .find(|c| c.role == "generator")
            .expect("generator contribution");
        assert_eq!(
            generator.learnings.len(),
            1,
            "a failure that is the mode's own still becomes a learning"
        );
    }

    /// 终止原因再长，写进记忆的那条也有界，并且截断处说明被切掉了。
    #[test]
    fn a_huge_reason_is_bounded_before_it_reaches_memory() {
        let body = "x".repeat(200_000);
        let verdict = RalphVerdict::Unrecoverable {
            reason: format!("evaluator: criteria unmet: {body}"),
            iterations: 1,
            history: vec![],
        };
        let contributions = build_contributions_from_verdict(&verdict, "squad-b");
        let generator = contributions
            .iter()
            .find(|c| c.role == "generator")
            .expect("generator contribution");
        let learning = &generator.learnings[0];
        assert!(
            learning.details.chars().count() <= LEARNING_DETAILS_CHARS + 100,
            "details must stay bounded, got {} characters",
            learning.details.chars().count()
        );
        assert!(
            learning.details.contains("characters]"),
            "a cut must say it was cut"
        );
        assert!(
            learning.details.starts_with("evaluator: criteria unmet"),
            "the head is the part worth keeping"
        );
    }

    #[test]
    fn passed_verdict_yields_no_learnings_or_errors() {
        let verdict = RalphVerdict::Passed {
            result: serde_json::json!({
                "final_plan": {"steps": []},
                "final_generation": {"content": "ok"},
                "final_evaluation": evaluation_json("pass", "looks good"),
            }),
            iterations: 1,
            history: vec![],
        };
        let contributions = build_contributions_from_verdict(&verdict, "squad-y");
        for c in &contributions {
            assert!(c.learnings.is_empty(), "pass must not invent learnings");
            assert!(c.errors.is_empty(), "pass must not invent errors");
        }
    }

    #[test]
    fn roundtable_snapshot_also_feeds_learnings() {
        let verdict = RalphVerdict::Unrecoverable {
            reason: "max iterations".into(),
            iterations: 50,
            history: vec![RalphIteration {
                iteration: 50,
                reset_strategy: ResetStrategy::Identical,
                pge_passed: false,
                feedback: "roundtable rejected".into(),
                snapshot: serde_json::json!({
                    "roundtable": {"transcript": []},
                    "evaluation": evaluation_json("partial", "roundtable rejected"),
                }),
                progress: None,
                run_id: None,
                finished_at: None,
            }],
        };
        let contributions = build_contributions_from_verdict(&verdict, "squad-z");
        let generator = contributions
            .iter()
            .find(|c| c.role == "generator")
            .expect("generator contribution");
        // 摘要取自终止原因，不是最后一轮的反馈；第二轮桌的快照形状（无 plan、
        // 只有 roundtable + evaluation）仍然要能贡献评分细则。
        assert_eq!(generator.learnings.len(), 1);
        assert_eq!(generator.learnings[0].summary, "max iterations");
        assert!(matches!(
            generator.learnings[0].priority,
            cog_core::Priority::High
        ));
        assert!(generator.learnings[0].details.contains("tests pass"));
    }

    #[test]
    fn malformed_evaluation_snapshot_still_yields_termination_learning() {
        let verdict = RalphVerdict::Unrecoverable {
            reason: "broken".into(),
            iterations: 1,
            history: vec![RalphIteration {
                iteration: 1,
                reset_strategy: ResetStrategy::Identical,
                pge_passed: false,
                feedback: String::new(),
                snapshot: serde_json::json!({"plan": {}, "evaluation": "not-an-object"}),
                progress: None,
                run_id: None,
                finished_at: None,
            }],
        };
        let contributions = build_contributions_from_verdict(&verdict, "squad-w");
        let generator = contributions
            .iter()
            .find(|c| c.role == "generator")
            .expect("generator contribution");
        // 终止原因是这一轮真正的结论，与快照能否解析无关：解析失败只让细则
        // 为空，摘要仍如实写"broken"。若摘要转而依赖快照，这类记录就会退回
        // 到用过程冒充死因的老毛病。
        assert_eq!(generator.learnings.len(), 1);
        assert_eq!(generator.learnings[0].summary, "broken");
        assert_eq!(generator.learnings[0].details, "broken");
        assert_eq!(generator.errors.len(), 1);
    }

    /// 一个只存一份字节的后端：够 `restore_snapshot` 走三条路。
    struct OneObject(Option<Vec<u8>>);

    #[async_trait::async_trait]
    impl cog_core::ObjectBackend for OneObject {
        async fn put(&self, key: &str, _data: &[u8]) -> cog_core::SFResult<String> {
            Ok(key.to_string())
        }
        async fn get(&self, _key: &str) -> cog_core::SFResult<Option<Vec<u8>>> {
            Ok(self.0.clone())
        }
        async fn delete(&self, _key: &str) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn presign_url(&self, key: &str, _expiry_secs: u64) -> cog_core::SFResult<String> {
            Ok(key.to_string())
        }
        async fn exists(&self, _key: &str) -> cog_core::SFResult<bool> {
            Ok(self.0.is_some())
        }
        async fn list(&self, _prefix: Option<&str>) -> cog_core::SFResult<Vec<String>> {
            Ok(Vec::new())
        }
    }

    /// 这一格当前的值；断言用增量，进程里别的测试同时记数也不会让判定漂。
    async fn resume_failed_cell() -> f64 {
        use cog_core::observability::Observable;
        crate::observable::global_observable()
            .collect_metrics("D8")
            .await
            .unwrap()
            .iter()
            .filter(|m| {
                m.name == "collab_task_resume_total"
                    && m.labels.get(crate::LABEL_OUTCOME).map(String::as_str) == Some("failed")
            })
            .map(|m| m.value)
            .sum()
    }

    /// 有指针、快照也取到了，但读不出来：这一队从零重跑，而这件事要留痕。
    ///
    /// 判据：把反序列化那一支改回 `if let Ok(...)` 静默丢弃，
    /// `collab_task_resume_total{outcome="failed"}` 不会涨，这条红。
    #[tokio::test]
    async fn an_undecodable_snapshot_is_not_a_resume_that_never_happened() {
        let backend: Arc<dyn cog_core::ObjectBackend> =
            Arc::new(OneObject(Some(b"{\"checkpoint_id\": \"snap-1\"}".to_vec())));
        let before = resume_failed_cell().await;
        let restored = SquadExecutor::restore_snapshot(&backend, "squad-snap-1").await;
        let after = resume_failed_cell().await;
        assert!(
            restored.is_none(),
            "读不出来的快照没有可续的状态，这一队只能从零重跑"
        );
        assert!(
            after > before,
            "有指针却恢复失败要在 failed 格里留痕：{before} -> {after}"
        );
    }

    /// 正向那一格：能读出来的快照要真的接上，并在 restored 格里留痕。
    #[tokio::test]
    async fn a_readable_snapshot_is_handed_back_and_counted_as_restored() {
        use cog_core::observability::Observable;
        let checkpoint = cog_core::AgentCheckpoint {
            checkpoint_id: "snap-1".into(),
            task_id: "task-1".into(),
            agent_state: serde_json::json!({}),
            context_window: Vec::new(),
            event_offset: 0,
            timestamp: chrono::Utc::now(),
        };
        let backend: Arc<dyn cog_core::ObjectBackend> = Arc::new(OneObject(Some(
            serde_json::to_vec(&checkpoint).expect("checkpoint serialises"),
        )));
        let restored_cell = |metrics: Vec<cog_core::RawMetric>| {
            metrics
                .iter()
                .filter(|m| {
                    m.name == "collab_task_resume_total"
                        && m.labels.get(crate::LABEL_OUTCOME).map(String::as_str)
                            == Some("restored")
                })
                .map(|m| m.value)
                .sum::<f64>()
        };
        let before = restored_cell(
            crate::observable::global_observable()
                .collect_metrics("D8")
                .await
                .unwrap(),
        );
        let restored = SquadExecutor::restore_snapshot(&backend, "squad-snap-1").await;
        let after = restored_cell(
            crate::observable::global_observable()
                .collect_metrics("D8")
                .await
                .unwrap(),
        );
        assert_eq!(restored.map(|c| c.checkpoint_id), Some("snap-1".into()));
        assert!(after > before, "接上的续跑要在 restored 格里留痕");
    }
}
