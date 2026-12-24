use async_trait::async_trait;
use cog_core::{AtomicTask, SFError, SFResult, Task, TaskResult, TaskResultMetadata, TaskType};
use std::sync::Arc;
use tracing::info;

use crate::{
    observable::{
        global_observable, ChangeYieldOutcome, BOUNDARY_NO_HARD_RULES, BOUNDARY_PASSED,
        BOUNDARY_VIOLATED,
    },
    profile::{PgeMode, RouteDecision, RouteStage},
    squad::{SquadConfig, SquadExecutor, SquadResult},
};

/// 任务行上「这支队伍怎么组」的那一格：由接活的人自己写。
///
/// 与验收判据同一层——两样都是接手的人对这件活的说法，而不是派单方替它做
/// 的决定。放在任务行上而不是 `SquadConfig` 里，是因为它必须随行过队列、
/// 过认领，被下一次运行原样读到。
pub const INPUT_TEAM: &str = "team";

/// 一个拓扑名是不是一次原子运行真能选的模式。
///
/// 认不出或选不了时把「为什么」一并说清：写错名字的负责人要在**接活那一刻**
/// 就知道，而不是等这件活跑起来才在日志里看到一次默认路由。写侧（认领）与
/// 读侧（组队）都用这一个函数，两处各判一次的话，最先漂的是「哪些名字能写」。
pub fn declared_team(name: &str) -> SFResult<PgeMode> {
    let name = name.trim();
    match PgeMode::parse(name) {
        Some(PgeMode::PlanOnly) => Err(SFError::Validation(format!(
            "{name:?} is the decomposition path's mode, not a topology an atomic run can take"
        ))),
        Some(mode) => Ok(mode),
        None => Err(SFError::Validation(format!(
            "unknown team {name:?}; the topologies are {:?}",
            PgeMode::ALL.map(|mode| mode.as_str())
        ))),
    }
}

/// 一件派给名册上任意员工的活。谁接都行——这件活由材料、做法与验收
/// 判据说了算，不由接活的人的角色说了算。
///
/// 种类名在 `cog_core::contract::work_item`：交活的一方（场景，如 cog-github）
/// 与接活的一方（这里）是两个 crate，两边各拼一次就会有一边改了另一边不认。
pub use cog_core::contract::work_item::PLATFORM_AGENT_TASK;

/// [`cog_core::TaskExecutor`] implementation that routes tasks through
/// `SquadExecutor` on the single PGE execution graph for Agent-based collaboration.
pub struct CollaborationExecutor {
    agent_manager: Option<Arc<dyn cog_core::AgentManager>>,
    llm_provider: Option<Arc<dyn cog_core::LlmClient>>,
    hook_engine: Option<Arc<dyn cog_core::HookEngine>>,
    object_backend: Option<Arc<dyn cog_core::ObjectBackend>>,
    squad_reflection: Option<Arc<dyn cog_core::SquadReflection>>,
    boundary_config: Option<crate::BoundaryConfig>,
    knowledge_backend: Option<Arc<dyn cog_core::KnowledgeBackend>>,
    change_sinks: Vec<Arc<dyn cog_core::ChangeSink>>,
    reflection_engine: Option<Arc<dyn cog_core::ReflectionEngine>>,
    self_review: Option<cog_core::SelfReviewConfig>,
    pge_schemas: Option<std::collections::HashMap<String, serde_json::Value>>,
    skill_registry: Option<Arc<dyn cog_core::ExternalSkillRegistry>>,
    state_backend: Option<Arc<dyn cog_core::StateBackend>>,
    intent_reader: Option<Arc<dyn cog_core::IntentReader>>,
    intent_events: Option<Arc<dyn cog_core::EventStore>>,
    /// Ralph Loop 预算与停滞窗口（配置面 `ralph` 段；None = 默认）。
    ralph: Option<crate::squad::ralph::RalphLoopConfig>,
    /// 局部修复预算（配置面 `pge` 段；None = [`crate::DEFAULT_LOCAL_REPAIR_MAX`]）。
    local_repair_max: Option<u32>,
    /// 阶段产物的持久化存储；每个任务现建的 SquadExecutor 都要拿到它，
    /// 否则一次运行断在两条调用之间，已经付过费的计划和 diff 就跟着进程没了。
    stage_store: Option<Arc<dyn cog_core::PgeStageStore>>,
    /// 上游池的暂停开关；每个任务现建的 SquadExecutor 都要拿到它，否则那条
    /// 循环在上游停供期间照样一轮一轮地开新轮。
    pause_gate: Option<Arc<dyn cog_core::SchedulerGate>>,
    /// 判据的修订读面；没有它时计划定下之后判据不再变。
    terminal_revisions: Option<Arc<dyn cog_core::contract::terminal_revision::TerminalRevisions>>,
    round_events: Option<Arc<dyn cog_core::RoundEvents>>,
    /// 原则账；生成端事前要看的那几条原则从这里按路径取。没有它时生成端
    /// 仍旧照跑——只是这一次没有任何一条项目原则被递进来，与「这个仓库没有
    /// 原则管着这些文件」不是一回事，所以缺它要留一条具名日志。
    principle_ledger: Option<Arc<dyn cog_core::PrincipleLedgerStore>>,
    change_ledger: Option<Arc<dyn cog_core::ChangeLedgerStore>>,
    /// Design-document writeback intake. Planner drafts enter the event stream
    /// as proposals and tasks wait until the host runner commits and projects.
    doc_sync_service: Option<Arc<dyn cog_core::contract::event_doc_sync::DocSyncService>>,
    /// 员工名册。有它，这一行日志、变更账上的署名与 git 作者才读得出「谁干的
    /// 活」；没有它，同一个 id 在这些地方只剩一个机器码，而两处各拼一次名字时，
    /// 同一个人在账上与名单上会顶着两个名字。
    roster: Option<Arc<dyn cog_core::AgentRegistry>>,
    /// 此刻每个员工手上正跑着几件活。
    ///
    /// 这是派工时挑人的第一依据：活给手头最少的那个人。只看轮转游标的问题
    /// 不在于它不公平，而在于它不知道谁在忙——轮到一个正压着三件活的人时，
    /// 第四件照样给他。
    ///
    /// 计数在**接活**那一刻加、在那一轮结束时减：走了之后才失败的那件同样占
    /// 了这个人一次。
    live_takes: std::sync::Mutex<std::collections::HashMap<String, usize>>,
    /// 手头一样少的人里，轮到谁先接。
    ///
    /// 负载只能分开「同时在跑的几件」，分不开「一件接一件」：串行派工时每个人
    /// 手上的数在两次挑选之间都回到零，只按负载挑就会次次挑中名册第一行——
    /// 一个人的队列挂着整张名册的招牌。游标只在这一层打平手时说话。
    take_cursor: std::sync::Mutex<usize>,
}

/// What the producer said about itself, at the two stages the record keeps.
///
/// `kind` is the entry point's own spelling and `intent` is the class the
/// table made of it on the day the change was written. They travel as one value
/// because they are one fact at two moments: a record that keeps only the class
/// stays frozen at whichever table answered that day, while one that keeps the
/// spelling is re-classified by the funnel against today's table. Together they
/// also keep `extract_changes` inside the seven-parameter bound without
/// silencing the lint that noticed.
struct ProducerClass<'a> {
    intent: Option<cog_core::EvolutionIntent>,
    kind: Option<&'a str>,
}

/// 这条行自己写着的那个人，如果有的话。
///
/// 两处（认领与执行）读同一格，所以读法只有这一个：先读**活的认领**
/// （[`Task::claimed_by`]，`agent_id` 在待接行上不算认领），再读
/// `input.agent_id`（提交方在材料里点名的那种）。直接读 `agent_id` 会让一条
/// 回到队里的行被它上一轮的执行者永久占住——那件活名义上待接，实际只有一个
/// 人接得到。
///
/// 空串与纯空白不算名字——那不是「某个人」，是一次没填完的字段。
fn named_employee(task: &Task) -> Option<&str> {
    task.claimed_by()
        .or_else(|| task.input.get("agent_id").and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// 一次交出去的活，在它结束之前一直记在这个人名下。
///
/// Drop 里减掉而不是在每个返回点写一遍：这条路上的提前返回有五处，漏掉任何一处
/// 都会让那个人永久多背一件活，而读数上看不出来——他只会越来越难被挑中。
struct TakeNote<'a> {
    live: &'a std::sync::Mutex<std::collections::HashMap<String, usize>>,
    agent_id: String,
}

impl<'a> TakeNote<'a> {
    fn new(
        live: &'a std::sync::Mutex<std::collections::HashMap<String, usize>>,
        agent_id: &str,
    ) -> Self {
        if let Ok(mut counts) = live.lock() {
            *counts.entry(agent_id.to_string()).or_insert(0) += 1;
        }
        Self {
            live,
            agent_id: agent_id.to_string(),
        }
    }
}

impl Drop for TakeNote<'_> {
    fn drop(&mut self) {
        if let Ok(mut counts) = self.live.lock() {
            if let Some(count) = counts.get_mut(&self.agent_id) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    counts.remove(&self.agent_id);
                }
            }
        }
    }
}

impl CollaborationExecutor {
    /// Create a new collaboration executor.
    pub fn new() -> Self {
        Self {
            agent_manager: None,
            llm_provider: None,
            hook_engine: None,
            object_backend: None,
            squad_reflection: None,
            boundary_config: None,
            knowledge_backend: None,
            change_sinks: Vec::new(),
            reflection_engine: None,
            self_review: None,
            pge_schemas: None,
            skill_registry: None,
            state_backend: None,
            intent_reader: None,
            intent_events: None,
            ralph: None,
            local_repair_max: None,
            stage_store: None,
            pause_gate: None,
            terminal_revisions: None,
            round_events: None,
            principle_ledger: None,
            change_ledger: None,
            doc_sync_service: None,
            roster: None,
            live_takes: std::sync::Mutex::new(std::collections::HashMap::new()),
            take_cursor: std::sync::Mutex::new(0),
        }
    }

    /// Inject an AgentManager for the squad actors a task runs.
    pub fn with_agent_manager(mut self, manager: Arc<dyn cog_core::AgentManager>) -> Self {
        self.agent_manager = Some(manager);
        self
    }

    /// Inject an LLM provider for squad execution.
    pub fn with_llm_provider(mut self, llm: Arc<dyn cog_core::LlmClient>) -> Self {
        self.llm_provider = Some(llm);
        self
    }

    /// Attach a hook engine for event-driven observability.
    pub fn with_hook_engine(mut self, hook: Arc<dyn cog_core::HookEngine>) -> Self {
        self.hook_engine = Some(hook);
        self
    }

    /// Inject an object backend for snapshot persistence.
    pub fn with_object_backend(mut self, backend: Arc<dyn cog_core::ObjectBackend>) -> Self {
        self.object_backend = Some(backend);
        self
    }

    pub fn with_doc_sync_service(
        mut self,
        service: Arc<dyn cog_core::contract::event_doc_sync::DocSyncService>,
    ) -> Self {
        self.doc_sync_service = Some(service);
        self
    }

    /// Attach a squad-level reflection engine.
    pub fn with_squad_reflection(mut self, reflection: Arc<dyn cog_core::SquadReflection>) -> Self {
        self.squad_reflection = Some(reflection);
        self
    }

    /// Set the boundary configuration for dynamic boundary rule evaluation.
    pub fn with_boundary_config(mut self, cfg: crate::BoundaryConfig) -> Self {
        self.boundary_config = Some(cfg);
        self
    }

    /// Attach a unified knowledge backend for historical pattern retrieval.
    pub fn with_knowledge_backend(mut self, backend: Arc<dyn cog_core::KnowledgeBackend>) -> Self {
        self.knowledge_backend = Some(backend);
        self
    }

    /// Attach a change sink for self-evolution generated changes.
    /// Additive: every attached sink receives every generated change
    /// (e.g. EvolutionEngine approval console + GitHub PR publisher).
    pub fn with_change_sink(mut self, sink: Arc<dyn cog_core::ChangeSink>) -> Self {
        self.change_sinks.push(sink);
        self
    }

    /// Attach a reflection engine to record squad/change outcomes.
    pub fn with_reflection_engine(mut self, engine: Arc<dyn cog_core::ReflectionEngine>) -> Self {
        self.reflection_engine = Some(engine);
        self
    }

    /// Enable the unified self-review gate for all PGE actors. The gate is
    /// switched by the `self_review.enabled` config key for ablation.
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

    /// Inject a skill registry so squad prompt skills
    /// (`*_skill_id` in SquadConfig) can be resolved.
    pub fn with_skill_registry(
        mut self,
        registry: Arc<dyn cog_core::ExternalSkillRegistry>,
    ) -> Self {
        self.skill_registry = Some(registry);
        self
    }

    /// Inject a state backend so squads can persist RalphLoop iteration
    /// history across restarts.
    pub fn with_state_backend(mut self, backend: Arc<dyn cog_core::StateBackend>) -> Self {
        self.state_backend = Some(backend);
        self
    }

    /// 装上未派生意图的读面：planner 的那一次调用把它带进请求。
    pub fn with_intent_reader(mut self, reader: Arc<dyn cog_core::IntentReader>) -> Self {
        self.intent_reader = Some(reader);
        self
    }
    pub fn with_intent_events(mut self, events: Arc<dyn cog_core::EventStore>) -> Self {
        self.intent_events = Some(events);
        self
    }

    /// Override Ralph Loop budget/stagnation knobs for all squads
    /// (from the `ralph` config section).
    pub fn with_ralph_config(mut self, config: crate::squad::ralph::RalphLoopConfig) -> Self {
        self.ralph = Some(config);
        self
    }

    /// Override the local-repair budget for all squads
    /// (from the `pge` config section).
    pub fn with_local_repair_max(mut self, max: u32) -> Self {
        self.local_repair_max = Some(max);
        self
    }

    /// 每个阶段产物在下一通调用之前记下来的位置。
    pub fn with_stage_store(mut self, store: Arc<dyn cog_core::PgeStageStore>) -> Self {
        self.stage_store = Some(store);
        self
    }

    /// 让每条 Ralph 循环认识上游池的暂停开关。
    /// 判据的修订读面：每一轮开始前读一次，换了就对着新的那段话说。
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

    pub fn with_pause_gate(mut self, gate: Arc<dyn cog_core::SchedulerGate>) -> Self {
        self.pause_gate = Some(gate);
        self
    }

    /// 接上原则账：生成端在动手前就能看到管着这次要动的文件的那些原则。
    pub fn with_principle_ledger(
        mut self,
        ledger: Arc<dyn cog_core::PrincipleLedgerStore>,
    ) -> Self {
        self.principle_ledger = Some(ledger);
        self
    }
    pub fn with_change_ledger(mut self, ledger: Arc<dyn cog_core::ChangeLedgerStore>) -> Self {
        self.change_ledger = Some(ledger);
        self
    }

    /// 接上员工名册：署名前的那一次「这个人叫什么」从这里读。
    pub fn with_roster(mut self, roster: Arc<dyn cog_core::AgentRegistry>) -> Self {
        self.roster = Some(roster);
        self
    }

    /// 这个 id 在名册上的那一行怎么说自己，读不到或没接名册就印「待编」。
    async fn employee_label(&self, agent_id: &str) -> String {
        match self.roster.as_ref() {
            Some(roster) => roster
                .employee(agent_id)
                .await
                .ok()
                .flatten()
                .map(|row| row.label()),
            None => None,
        }
        .unwrap_or_else(|| cog_core::unregistered_label(agent_id))
    }
}

impl Default for CollaborationExecutor {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl cog_core::TaskExecutor for CollaborationExecutor {
    fn supports(&self, task_type: &TaskType) -> bool {
        !matches!(task_type, TaskType::WasmSkill)
    }

    async fn execute(&self, task: &Task) -> SFResult<TaskResult> {
        // 这一笔任务名下的 agent 只服务这一次执行：结果交出去之后，没有任何
        // 一条路会再回来读它们。回收因此必须落在这个入口上，而不是等调用方
        // 各自的任务终态钩子——分解、原子执行、员工分派三条路都从这个入口出，
        // 但只有 DAG 那一条有终态钩子；另两条（例如分解任务，它连任务表都不进）
        // 永远等不到那一声，每跑一轮就在进程里留下几个只会阻塞在 inbox 上的
        // 消费者，而管理器对它们持有强引用。实测 2026-10-18：进化进程启动五十
        // 八分钟就攒下 3622 个阻塞在 xreadgroup 上的消费者，而 DAG 一共只见过
        // 1792 个任务；分解链与自信号链的 agent 从来没有人退过。
        //
        // 失败也回收，哪怕排队重试会在同一个任务名下再执行一次。那一次重新建
        // 对象，有续跑点就从续跑点恢复（`create_role_agent` 建完即
        // `restore_from_id`），没有就从零重跑——代价是一次重建和一条新连接；
        // 而留着不回收的代价，是每个失败过的任务在名册上永远多几个只会阻塞在
        // inbox 上的消费者。按前者错，错得可恢复。
        //
        // DAG 的终态钩子里写着「重试应该接同一个对象」，那条规则的前提是终态
        // 钩子等得到重试走完；分解链与自信号链根本没有钩子可等，它们的失败会
        // 把对象留在名册里到进程结束。两害相权，取可恢复的那一个。
        let result = self.execute_unretired(task).await;
        self.release_task_agents(&task.id).await;
        result
    }

    /// 认领时问的人，与 [`Self::execute`] 实际会用的人是同一个函数算出来的。
    async fn claimant_for(&self, task: &Task) -> Option<String> {
        let manager = self.agent_manager.as_ref()?;
        CollaborationExecutor::claimant_for(self, manager.as_ref(), task).await
    }
}

impl CollaborationExecutor {
    /// [`cog_core::TaskExecutor::execute`] 的主体，不含回收。
    ///
    /// 池级闸门在这里，不在各条执行的内部：入口之下三条路（意图判定、分解、原子
    /// 执行）都要调上游，而闸门要挡下的正是“整条链跑起来才发现第一次调用被拒”。
    /// 见 [`crate::upstream_gate`]。
    async fn execute_unretired(&self, task: &Task) -> SFResult<TaskResult> {
        if let Some(wait) = crate::upstream_gate::blocked_now() {
            return Err(crate::upstream_gate::refusal(wait));
        }
        let result = self.run_the_task(task).await;
        match &result {
            // 一次被服务的执行是池子这一面还有成员能干活的最直接的证据。
            Ok(_) => crate::upstream_gate::served(),
            Err(e) => {
                if let Some(wait) = crate::upstream_gate::trip_from(&e.to_string()) {
                    crate::upstream_gate::refused(wait);
                }
            }
        }
        result
    }

    async fn run_the_task(&self, task: &Task) -> SFResult<TaskResult> {
        // A work item goes to an employee on the roster, not through the
        // Squad→PGE→SelfReview codegen pipeline: the item says what to do with
        // its material, and routing it through a squad would spend a full
        // planner/generator/evaluator run on one answer.
        //
        // This kind, and the ones like it (`self_evolution`,
        // `baseline_port_rework`), are platform-internal entry points: they are
        // dispatched by name here, before anything consults the executor table,
        // and they are not rows of it. A row says which kind of hand runs a
        // sub-task; these say which of the platform's own flows produced a task.
        if let TaskType::Custom(kind) = &task.task_type {
            if kind == PLATFORM_AGENT_TASK {
                return self.execute_agent_task(task).await;
            }
        }
        // is_executable == false means this is an original overall task
        // (placeholder injected by ActionPlanner) that needs decomposition.
        // is_executable == true means this is an atomic/executable task that
        // should be executed directly via Squad, where the Planner produces an
        // execution plan for the Generator.
        if !task.is_executable {
            self.execute_decomposition(task).await
        } else {
            self.execute_atomic_via_squad(task).await
        }
    }

    /// 放掉一个任务名下的 agent。
    ///
    /// 没接上管理器就什么都不做：`with_agent_manager` 与其它装配走同一条路，
    /// 缺了这一格回收就不存在——但那与「这个任务没有 agent」在行为上是同一
    /// 件事，只有名册会一直涨，而名册的年龄读数正是为这条缺口准备的。
    async fn release_task_agents(&self, task_id: &str) {
        let Some(manager) = self.agent_manager.as_ref() else {
            return;
        };
        match manager.retire_task_agents(task_id).await {
            Ok(retired) if retired > 0 => tracing::info!(
                task_id,
                retired,
                "released the agents of a task that finished executing"
            ),
            Ok(_) => {}
            Err(e) => tracing::warn!(
                task_id,
                "could not release the agents of a task that finished executing: {e}"
            ),
        }
    }

    /// Hand a work item to an employee on the roster and return its answer.
    ///
    /// Nothing about the work is decided here. The input document carries the
    /// material, what to do with it and how the answer will be judged — a
    /// `contract` on it renders as the run's instructions — while the
    /// employee brings the loop and the tools. A branch that knows how to judge
    /// one kind of material is an executor with a name; a branch that forwards
    /// a work item is dispatch, and dispatch belongs to whoever is on the
    /// roster rather than to a role this crate would have to spell out.
    async fn execute_agent_task(&self, task: &Task) -> SFResult<TaskResult> {
        let Some(manager) = self.agent_manager.as_ref() else {
            return Err(SFError::Agent(
                "platform_agent_task requires an agent manager".into(),
            ));
        };

        let (agent_id, agent) = self.employee_for(manager.as_ref(), task).await?;
        // 记在接活的那一刻，不记在完成时：走了之后才失败的那一件同样占了这个
        // 人的一次轮转，按结局记会把「他接了很多都没做完」读成「他没接活」。
        crate::observable::global_observable().record_work_item_taken(&agent_id);
        // 这一次交出去之后到这一轮结束之前，这个人手上都多一件：下一次挑人时
        // 读的就是这个数。它随作用域结束而减掉，失败与提前返回都不漏。
        let _taking = TakeNote::new(&self.live_takes, &agent_id);
        // 这件活与这个人手上上一件活无关。对话里留着上一件活的材料与步骤，
        // 这一轮模型就会拿它们当上下文：钱多付一遍，判词也可能被上一件带偏。
        // 重置只清对话，不动它装配时带上的工具、钩子与账。
        agent.reset().await?;
        let answer = agent.prompt_for_task(&task.id, task.input.clone()).await?;
        let employee = self.employee_label(&agent_id).await;
        info!(
            task_id = %task.id,
            agent_id = %agent_id,
            %employee,
            "platform_agent_task answered"
        );
        Ok(TaskResult {
            success: true,
            output: answer,
            // The executor of this task is a person on the roster, not the
            // branch that routed it: a result that says `platform_agent_task`
            // names the desk and loses who was sitting at it.
            metadata: TaskResultMetadata::new(format!("agent:{agent_id}")),
        })
    }

    /// The employee that takes this work item.
    ///
    /// The task's own `agent_id` names one — 认领就是写在这一格上的，所以这条行
    /// 只要被认领过，接活的人就是干活的人。没有名字的行问 [`Self::claimant_for`]
    /// 同一个答案：认领与执行不能是两个不同的判断，否则行上写着一个人、活却由
    /// 另一个人跑。
    async fn employee_for(
        &self,
        manager: &dyn cog_core::AgentManager,
        task: &Task,
    ) -> SFResult<(String, Arc<dyn cog_core::Agent>)> {
        if let Some(id) = named_employee(task) {
            let agent = manager.get_agent(id).await?.ok_or_else(|| {
                SFError::Agent(format!(
                    "the work names employee {id}, who is not on the roster"
                ))
            })?;
            return Ok((id.to_string(), agent));
        }
        let picked = self
            .claimant_for(manager, task)
            .await
            .filter(|id| !id.trim().is_empty());
        let Some(agent_id) = picked else {
            return Err(SFError::Agent(
                "no standing employee is on the roster to take the work item".into(),
            ));
        };
        let agent = manager.get_agent(&agent_id).await?.ok_or_else(|| {
            SFError::Agent(format!(
                "the employee {agent_id} who was picked to take the work retired first"
            ))
        })?;
        Ok((agent_id, agent))
    }

    /// 这条活该交给谁——与派工侧认领时问的是同一个函数。
    ///
    /// 行上写了负责人（`owner_unit`，派工写下的工号）就是那个人：这是一次路由
    /// 决定，重试的回程也得走它。不问他的话，第二次派工会挑另一个人，而认领
    /// 判据会以「不归你」把这次派发挡回去——那条行就此停在待接，谁也不再试。
    /// 那个人不在名册上（走了、或那是一把旧行上的座位名）时往下走，按旧口径挑。
    ///
    /// 行上写了名字就是那个人（认得他的名册行才算：写着一个已经走了的人的名字
    /// 是「这条活没人」，不是「这个人」）。没写名字时挑**手头活最少**的常驻员工；
    /// 手头一样少时按游标轮流，谁都不会因为排在名册第一行而永远先接。
    ///
    /// 只从常驻员工里挑。名册上还挂着为某件 DAG 任务现起的对象：它们正在那件
    /// 任务的对话里，接过一件无关的活要么排在它后面，要么让两边读到彼此的步骤。
    /// `owner_task` 为空的那些才是「活着的时间比任何一件活都长」的员工。
    async fn claimant_for(
        &self,
        manager: &dyn cog_core::AgentManager,
        task: &Task,
    ) -> Option<String> {
        if let Some(owner) = task.owner_unit.as_deref().map(str::trim) {
            if !owner.is_empty() && matches!(manager.get_agent(owner).await, Ok(Some(_))) {
                return Some(owner.to_string());
            }
        }
        if let Some(id) = named_employee(task) {
            // 名册上的一行不等于一个能接活的活对象：退役随时发生，名字还在纸上
            // 的那个人可能刚好在这之前走了。那时他不是「这个人」，是「没人」。
            return match manager.get_agent(id).await {
                Ok(Some(_)) => Some(id.to_string()),
                Ok(None) => None,
                Err(_) => None,
            };
        }
        let roster: Vec<_> = manager
            .list_workers()
            .await
            .ok()?
            .into_iter()
            .filter(|worker| worker.owner_task.is_none())
            .filter(|worker| !worker.agent_id.trim().is_empty())
            .collect();
        if roster.is_empty() {
            return None;
        }
        let live = self.live_takes.lock().ok()?;
        let load = |worker: &cog_core::WorkerInfo| live.get(&worker.agent_id).copied().unwrap_or(0);
        let least = roster.iter().map(load).min()?;
        let candidates: Vec<&cog_core::WorkerInfo> = roster
            .iter()
            .filter(|worker| load(worker) == least)
            .collect();
        let mut cursor = self.take_cursor.lock().ok()?;
        let picked = candidates[*cursor % candidates.len()].agent_id.clone();
        *cursor = cursor.wrapping_add(1);
        Some(picked)
    }

    /// Decomposition path: run the Planner and take its atomic task list as the
    /// deliverable. No mode selection, no generator, no evaluator — the
    /// deliverable's contract is structural, so the gate on it is structural too
    /// and there is nothing for the other two roles to do.
    async fn execute_decomposition(&self, task: &Task) -> SFResult<TaskResult> {
        // 这里曾经有一道「Global retry budget exhausted」的自查：`retry_count >=
        // max_retries` 就直接回错。它读的是任务行上的一个**平铺配额**，而那个配额
        // 的真实判据在调度器里，按失败原因算（环境付账的失败根本不进这份账）。于是
        // 两件事错了：一是执行器拿一个自己不曾参与计算的数替调度器判死，二是这件事
        // 发生在活还没跑之前——被拦下的活一次都没有跑起来，账面上却记成「重试预算
        // 耗尽」。2026-11-04 实测就是这样：一件活连着三次在 300 秒时限处被截断，
        // 第四次还没开始就被这句话判死，而它真正的缺口是「从没拿到过比第一次更多的
        // 时间」。
        //
        // 预算由决定它的那一层花：调度器按失败原因给出 max_retries，并把每一次尝试
        // 的结局写进任务行。执行器只负责把这次活跑好——能跑就让它跑。

        let goal = task
            .input
            .get("goal")
            .and_then(|v| v.as_str())
            .unwrap_or(&task.id)
            .to_string();

        // 这里不问模式选择器：它选的是"哪种 PGE 拓扑更适合这个目标"，而分解
        // 根本不跑拓扑。问一次只会拿到一个不会被执行的选择，再把它记进台账，
        // 于是日志与学习数据里出现一条从没发生过的试验。
        info!(task_id=%task.id, "Decomposition run: planner only, no PGE topology");

        let mut squad_executor = SquadExecutor::new();
        if let Some(workspace) = task.workspace_id.clone() {
            squad_executor = squad_executor.with_workspace_id(workspace);
        }
        if let Some(ref llm) = self.llm_provider {
            squad_executor = squad_executor.with_llm_provider(llm.clone());
        }
        if let Some(ref manager) = self.agent_manager {
            squad_executor = squad_executor.with_agent_manager(manager.clone());
        }
        if let Some(ref hook) = self.hook_engine {
            squad_executor = squad_executor.with_hook_engine(hook.clone());
        }
        if let Some(ref backend) = self.object_backend {
            squad_executor = squad_executor.with_object_backend(backend.clone());
        }
        if let Some(ref reflection) = self.squad_reflection {
            squad_executor = squad_executor.with_squad_reflection(reflection.clone());
        }
        if let Some(ref kb) = self.knowledge_backend {
            squad_executor = squad_executor.with_knowledge_backend(kb.clone());
        }
        if let Some(ref reader) = self.intent_reader {
            squad_executor = squad_executor.with_intent_reader(reader.clone());
        }
        if let Some(ref events) = self.intent_events {
            squad_executor = squad_executor.with_intent_events(events.clone());
        }
        if let Some(ref ledger) = self.change_ledger {
            squad_executor = squad_executor.with_change_ledger(ledger.clone());
        }
        if let Some(ref cfg) = self.self_review {
            squad_executor = squad_executor.with_self_review(cfg.clone());
        }
        if let Some(ref schemas) = self.pge_schemas {
            squad_executor = squad_executor.with_pge_schemas(schemas.clone());
        }
        if let Some(ref registry) = self.skill_registry {
            squad_executor = squad_executor.with_skill_registry(registry.clone());
        }
        if let Some(ref backend) = self.state_backend {
            squad_executor = squad_executor.with_state_backend(backend.clone());
        }
        if let Some(ralph) = self.ralph {
            squad_executor = squad_executor.with_ralph_config(ralph);
        }
        if let Some(max) = self.local_repair_max {
            squad_executor = squad_executor.with_local_repair_max(max);
        }
        if let Some(ref store) = self.stage_store {
            squad_executor = squad_executor.with_stage_store(store.clone());
        }
        if let Some(ref gate) = self.pause_gate {
            squad_executor = squad_executor.with_pause_gate(gate.clone());
        }
        if let Some(ref revisions) = self.terminal_revisions {
            squad_executor = squad_executor.with_terminal_revisions(revisions.clone());
        }
        if let Some(ref events) = self.round_events {
            squad_executor = squad_executor.with_round_events(events.clone());
        }
        // 这一段座位是谁的：行上写了工号就是那个人。座位建出来之后写进名册行，
        // 判「认领与交活的是不是行上那位」时才有一处问得出来。

        let result = squad_executor
            .execute_squad(
                task.id.clone(),
                SquadConfig {
                    // 定义式计划的「整段做」那一件要把同一道目标带进输入，
                    // 所以这一份留在这里，不随配置一起被移走。
                    goal: goal.clone(),
                    context: Self::goal_context(task),
                    pge_mode: crate::profile::PgeMode::PlanOnly,
                    boundary_config: self.boundary_config.clone(),
                    is_self_evolution: false,
                    deliverable: task.deliverable_declaration(),
                    stated_directions: task.stated_directions(),
                    planner_skill_id: None,
                    generator_skill_id: None,
                    evaluator_skill_id: None,
                },
            )
            .await;

        if !result.success {
            return Err(self.fail_run(task, "collaboration", &result, "Squad execution failed"));
        }

        info!(task_id=%task.id, "Collaboration decomposition succeeded");
        let mut atomic_tasks =
            Self::extract_atomic_tasks(&result, self.intent_reader.as_ref()).await;
        // 计划只交了定义与待办（契约允许 `sub_tasks` 缺省）：把它变成一件可执行
        // 的「整段做」任务，而不是让下游读到一张空图。
        if atomic_tasks.is_empty() {
            if let Some(whole) = Self::whole_task_from_plan(&result, &goal) {
                atomic_tasks.push(whole);
            }
        }
        self.submit_plan_design_doc_draft(task, &mut atomic_tasks, &result)
            .await?;
        self.enforce_boundaries(task, &result, &atomic_tasks)?;
        let score = Self::extract_score(&result);
        let sub_task_types = Self::sub_task_types(&atomic_tasks);

        let output = serde_json::json!({
            "atomic_tasks": atomic_tasks,
            "squad_result": &result,
        });

        let mut metadata = TaskResultMetadata::new("collaboration");
        if let Some(s) = score {
            metadata = metadata.with_score(s);
        }
        let task_result = TaskResult {
            success: true,
            output,
            metadata,
        };
        self.archive_execution(task, &task_result);
        self.archive_decomposition(task, sub_task_types);
        Ok(task_result)
    }

    /// 这一次运行的产出要不要走抽取与落地那条路。
    ///
    /// 判据是任务声明（[`Task::deliverable`]），不是任务类型：同一个员工
    /// 接一件只交结论的活与接一件要交改动的活，收尾走的是两条不同的路；而
    /// 「哪一类活能改树」若写死在类型上，对话里发起的改动在结构上就永远落
    /// 不了地——不是被拒绝，是根本没有一条路能走到。
    fn yields_changes(task: &Task) -> bool {
        task.declares_change()
    }

    /// 所有原子任务走同一条 PGE 执行图，旧的拓扑提示不再改变路由。
    pub async fn team_of(&self, task: &Task, _goal: &str) -> SFResult<RouteDecision> {
        let decision = RouteDecision {
            mode: PgeMode::Pipeline,
            stage: RouteStage::SingleGraph,
            reason: format!(
                "task {} runs on the single PGE execution graph; there is no topology choice",
                task.id
            ),
        };
        Ok(decision)
    }

    /// Atomic execution path: run the full Squad → PGE → SelfReview pipeline,
    /// but with the Planner producing an execution plan
    /// (steps, approach, boundaries) rather than decomposing into sub-tasks.
    /// Generator executes the plan, Evaluator assesses quality.
    async fn execute_atomic_via_squad(&self, task: &Task) -> SFResult<TaskResult> {
        // 预算由调度器按失败原因花（见 [`Self::execute_decomposition`] 上那段说明）：
        // 执行器不再拿任务行上的平铺配额替它判死。预算耗尽时调度器本来就不会再投递
        // 这件活——真正到达这里的任务，就是该跑的那一次。

        let goal = task
            .input
            .get("goal")
            .and_then(|v| v.as_str())
            .unwrap_or(&task.id)
            .to_string();

        let is_self_evolution = task.is_self_evolution();

        // The decision is counted by the selector itself; the stage is logged
        // here as well so a reader of this line can see which rule decided
        // without going to the metric plane.
        let decision = self.team_of(task, &goal).await?;
        let pge_mode = decision.mode;
        let reason = &decision.reason;

        info!(
            task_id=%task.id,
            ?pge_mode,
            stage=%decision.stage.as_str(),
            %reason,
            self_evolution=%is_self_evolution,
            "single PGE execution graph (atomic execution)"
        );

        let mut squad_executor = SquadExecutor::new();
        if let Some(workspace) = task.workspace_id.clone() {
            squad_executor = squad_executor.with_workspace_id(workspace);
        }
        if let Some(ref llm) = self.llm_provider {
            squad_executor = squad_executor.with_llm_provider(llm.clone());
        }
        if let Some(ref manager) = self.agent_manager {
            squad_executor = squad_executor.with_agent_manager(manager.clone());
        }
        if let Some(ref hook) = self.hook_engine {
            squad_executor = squad_executor.with_hook_engine(hook.clone());
        }
        if let Some(ref backend) = self.object_backend {
            squad_executor = squad_executor.with_object_backend(backend.clone());
        }
        if let Some(ref reflection) = self.squad_reflection {
            squad_executor = squad_executor.with_squad_reflection(reflection.clone());
        }
        if let Some(ref kb) = self.knowledge_backend {
            squad_executor = squad_executor.with_knowledge_backend(kb.clone());
        }
        if let Some(ref reader) = self.intent_reader {
            squad_executor = squad_executor.with_intent_reader(reader.clone());
        }
        if let Some(ref events) = self.intent_events {
            squad_executor = squad_executor.with_intent_events(events.clone());
        }
        if let Some(ref ledger) = self.change_ledger {
            squad_executor = squad_executor.with_change_ledger(ledger.clone());
        }
        if let Some(ref cfg) = self.self_review {
            squad_executor = squad_executor.with_self_review(cfg.clone());
        }
        if let Some(ref schemas) = self.pge_schemas {
            squad_executor = squad_executor.with_pge_schemas(schemas.clone());
        }
        if let Some(ref registry) = self.skill_registry {
            squad_executor = squad_executor.with_skill_registry(registry.clone());
        }
        if let Some(ref backend) = self.state_backend {
            squad_executor = squad_executor.with_state_backend(backend.clone());
        }
        if let Some(ralph) = self.ralph {
            squad_executor = squad_executor.with_ralph_config(ralph);
        }
        if let Some(max) = self.local_repair_max {
            squad_executor = squad_executor.with_local_repair_max(max);
        }
        if let Some(ref store) = self.stage_store {
            squad_executor = squad_executor.with_stage_store(store.clone());
        }
        if let Some(ref gate) = self.pause_gate {
            squad_executor = squad_executor.with_pause_gate(gate.clone());
        }
        if let Some(ref revisions) = self.terminal_revisions {
            squad_executor = squad_executor.with_terminal_revisions(revisions.clone());
        }
        if let Some(ref events) = self.round_events {
            squad_executor = squad_executor.with_round_events(events.clone());
        }
        // 同分解路径：行上写的工号是这一段座位的主人。

        let mut context = Self::goal_context(task);
        if is_self_evolution {
            context = Self::build_self_evolution_context(context, &goal);
        }
        // 原则随上下文进流水线：planner 与 generator 按各自的结构化声明分别取材，
        // 分别放进自己的稳定上下文键；终态校验/改完验证不把原则当额外判据。
        // 没有命中时由 principles_governing 留日志（明确记无适用原则），不编提醒。
        if let Some(fields) = context.as_object_mut() {
            fields.remove(cog_core::INPUT_PRINCIPLES);
            fields.remove(cog_core::INPUT_PLANNER_PRINCIPLES);
        }
        if let Some(principles) = self
            .principles_governing(task, PrincipleAudience::Planner)
            .await
        {
            context[cog_core::INPUT_PLANNER_PRINCIPLES] = principles;
        }
        if let Some(principles) = self
            .principles_governing(task, PrincipleAudience::Generator)
            .await
        {
            context[cog_core::INPUT_PRINCIPLES] = principles;
        }

        let squad_start = std::time::Instant::now();
        let result = squad_executor
            .execute_squad(
                task.id.clone(),
                SquadConfig {
                    goal: goal.clone(),
                    context,
                    pge_mode,
                    boundary_config: self.boundary_config.clone(),
                    is_self_evolution,
                    deliverable: task.deliverable_declaration(),
                    stated_directions: task.stated_directions(),
                    planner_skill_id: None,
                    generator_skill_id: None,
                    evaluator_skill_id: None,
                },
            )
            .await;
        let squad_latency_ms = squad_start.elapsed().as_millis() as u64;

        if is_self_evolution {
            let execution_output = Self::extract_execution_result(&result);
            info!(
                task_id=%task.id,
                success=%result.success,
                error=?result.error,
                execution_output=%serde_json::to_string_pretty(&execution_output).unwrap_or_default(),
                "Self-evolution Squad execution completed"
            );
        }

        // Record the Squad outcome for reflection learning regardless of success.
        if let Some(ref engine) = self.reflection_engine {
            let pge_mode_str = result.pge_mode.as_str();
            let score = Self::extract_score(&result).map(|s| s as f32);
            if let Err(e) = engine
                .record_squad_result(
                    &task.id,
                    &goal,
                    result.success,
                    pge_mode_str,
                    score,
                    squad_latency_ms,
                )
                .await
            {
                tracing::warn!(task_id=%task.id, error=%e, "Failed to record squad result");
            }
        }

        if !result.success {
            return Err(self.fail_run(
                task,
                "collaboration_atomic",
                &result,
                "Squad atomic execution failed",
            ));
        }

        info!(task_id=%task.id, "Atomic task execution via Squad succeeded");
        let execution_output = Self::extract_execution_result(&result);
        let score = Self::extract_score(&result);

        // If the task declared that it produces a change, extract it and hand it
        // to every ChangeSink (fan-out).
        let mut change_ids = Vec::new();
        if Self::yields_changes(task) {
            let outcome = if self.change_sinks.is_empty() {
                tracing::warn!(
                    task_id=%task.id,
                    "A run that declared a change succeeded but no ChangeSink is configured, so any change it produces is dropped"
                );
                ChangeYieldOutcome::NoSink
            } else {
                let producer = Self::producer_from(task, None);
                match Self::extract_changes(
                    &result,
                    &goal,
                    &Self::pge_mode_str(&result.pge_mode),
                    task.input.get("issue_number").and_then(|v| v.as_u64()),
                    &task.id,
                    producer,
                    ProducerClass {
                        intent: task.evolution_intent(),
                        kind: task.evolution_kind(),
                    },
                ) {
                    // The cause is what came back with the emptiness, and it is
                    // read here rather than discarded: a run that spends a whole
                    // PGE budget and yields nothing to land is a failed
                    // evolution step, but a reader that could not read the
                    // payload and a pipeline that produced nothing are not the
                    // same failure. Counted so neither hides behind a
                    // successful-looking task result.
                    Err(cause) => {
                        tracing::warn!(
                            task_id=%task.id,
                            outcome=cause.as_str(),
                            "A run that declared a change yielded no artifact; nothing to land"
                        );
                        cause
                    }
                    Ok(changes) => {
                        for change in changes {
                            for sink in &self.change_sinks {
                                match sink.submit_change(change.clone()).await {
                                    Ok(artifact_id) => {
                                        info!(task_id=%task.id, %artifact_id, "Submitted generated change");
                                        change_ids.push(artifact_id);
                                    }
                                    Err(e) => {
                                        tracing::warn!(task_id=%task.id, error=%e, "Failed to submit generated change");
                                    }
                                }
                            }
                        }
                        if change_ids.is_empty() {
                            ChangeYieldOutcome::SubmitFailed
                        } else {
                            ChangeYieldOutcome::Submitted
                        }
                    }
                }
            };
            crate::observable::global_observable()
                .record_change_yield(outcome)
                .await;
        }

        // The list is published even when it is empty. A successful run whose
        // generated change never reached a sink is otherwise indistinguishable
        // from one that had nothing to submit — the key is simply absent — and
        // that omission is where a produced diff goes missing without a reading.
        let mut output = serde_json::json!({
            "execution_result": execution_output,
            "squad_result": &result,
            "change_ids": change_ids,
        });
        if let Some(evidence) = Self::design_doc_evidence(task, &execution_output) {
            output["design_doc_evidence"] = evidence;
        }

        let mut metadata = TaskResultMetadata::new("collaboration_atomic");
        if let Some(s) = score {
            metadata = metadata.with_score(s);
        }
        let task_result = TaskResult {
            success: true,
            output,
            metadata,
        };
        // The pipeline's plan is a decomposition too when it carries sub-tasks:
        // which topology ran says nothing about whether the goal was split. A
        // plan without them — the shape self-evolution runs have — passes an
        // empty list, which the archive does not record.
        self.archive_execution(task, &task_result);
        let atomic_tasks = Self::extract_atomic_tasks(&result, self.intent_reader.as_ref()).await;
        self.archive_decomposition(task, Self::sub_task_types(&atomic_tasks));
        Ok(task_result)
    }

    /// Archive a run that ended without delivering, and produce the error it
    /// returns.
    ///
    /// A failed run is the only production source of the knowledge layer's
    /// failure-pattern namespace: the archive is what writes it, and every
    /// archive call site up to now built a delivered envelope, so the failure
    /// arm of that write was unreachable however many writers the namespace
    /// has. The archive is dispatched here, before the error is returned, and
    /// in the background like every other knowledge write so it cannot decide
    /// whether the task is done.
    ///
    /// Read the configured boundary rules against the decomposition that was
    /// just produced, at the one point where the declaration and the tasks it
    /// is about are both in hand.
    ///
    /// The rules arrive from the `/boundary` configuration section and are the
    /// only place a task-size budget is declared. They are read here rather
    /// than handed to an agent because a rule typed `hard` is the one kind with
    /// a concrete check in code — passing an oversized plan to a model and
    /// asking whether it is oversized makes the answer a second opinion rather
    /// than a verdict, and a budget that only a sampled judgement enforces is
    /// not a budget.
    ///
    /// A violation refuses the decomposition: the plan is not delivered, the
    /// refused run is archived with the violation as its feedback, and the
    /// error carries the same text. That is what makes the rule actionable —
    /// the planner is the one that chose the sub-tasks and their inputs, so the
    /// refusal has to name the dimension, the task and the number for the retry
    /// to have anything to work from. A refusal that only logged would leave
    /// the same oversized plan to be produced again.
    ///
    /// Skill definitions are not part of the shape this path decomposes — the
    /// plan carries task specs, not the skill graph `SkillBoundary` compares
    /// against — so that dimension finds nothing to look up and reports no
    /// verdict. It is an absent reading, not a passing one, and no other
    /// dimension is affected by the empty registry.
    fn enforce_boundaries(
        &self,
        task: &Task,
        result: &SquadResult,
        atomic_tasks: &[AtomicTask],
    ) -> SFResult<()> {
        let observability = global_observable();
        let rules = match self.boundary_config.as_ref() {
            Some(config) => config.rules.as_slice(),
            None => &[],
        };
        // Only a rule that is enabled *and* hard has a check to run; a soft one
        // is the evaluator's, and a disabled one is a declaration the operator
        // has switched off. Neither is a reason to refuse, and neither is a
        // reason to say the plan was checked.
        if !rules
            .iter()
            .any(|rule| rule.enabled && rule.rule_type == cog_core::RuleType::Hard)
        {
            observability.record_boundary_evaluation(BOUNDARY_NO_HARD_RULES);
            return Ok(());
        }

        let skills = cog_core::SkillRegistry::new();
        let report = cog_core::detect_boundaries(atomic_tasks, &skills, rules);
        if report.passed {
            observability.record_boundary_evaluation(BOUNDARY_PASSED);
            return Ok(());
        }

        observability.record_boundary_evaluation(BOUNDARY_VIOLATED);
        for violation in &report.violations {
            observability.record_boundary_violation(&violation.dimension);
        }
        let reason = Self::boundary_refusal(&report);
        tracing::warn!(task_id=%task.id, rules=rules.len(), violations=report.violations.len(),
            "Boundary rules refused the decomposition");
        let mut metadata = TaskResultMetadata::new("collaboration");
        metadata = metadata.with_feedback(&reason);
        self.archive_execution(
            task,
            &TaskResult {
                success: false,
                output: serde_json::json!({
                    "atomic_tasks": atomic_tasks,
                    "squad_result": result,
                    "boundary_report": &report,
                }),
                metadata,
            },
        );
        Err(SFError::Agent(reason))
    }

    /// The text a boundary refusal hands back as failure feedback: every
    /// violation named by dimension, task and measured value, followed by the
    /// evaluator's own suggestion for each. A refusal a retry cannot act on is
    /// only a stall.
    fn boundary_refusal(report: &cog_core::BoundaryReport) -> String {
        let violations = report
            .violations
            .iter()
            .map(|violation| {
                format!(
                    "{}: task '{}': {}",
                    violation.dimension, violation.task_id, violation.message
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        let mut reason = format!(
            "Boundary rules refused the decomposition, {} violation(s): {}",
            report.violations.len(),
            violations
        );
        if !report.suggestions.is_empty() {
            reason.push_str(". Fix: ");
            reason.push_str(&report.suggestions.join("; "));
        }
        reason
    }

    /// The reason archived is the run's own, never `fallback`: `fallback` is a
    /// sentence for the error this returns, and a sentence invented here would
    /// become the root cause the Evaluator reads back for this class of task.
    /// A run that states no reason leaves the field empty — "no cause recorded"
    /// is a reading, "something failed" is not.
    fn fail_run(
        &self,
        task: &Task,
        executor_id: &str,
        result: &SquadResult,
        fallback: &str,
    ) -> SFError {
        let reason = result.error.clone().unwrap_or_default();
        let mut metadata = TaskResultMetadata::new(executor_id);
        if !reason.is_empty() {
            metadata = metadata.with_feedback(&reason);
        }
        self.archive_execution(
            task,
            &TaskResult {
                success: false,
                output: serde_json::json!({ "squad_result": result }),
                metadata,
            },
        );
        let reason = if reason.is_empty() {
            fallback.to_string()
        } else {
            reason
        };
        // 环境拒绝了这一轮时，类型跟着交回去：上层据此决定这笔账记在谁头上。
        // 只交文本的话，认不认得这句措辞就成了回不扣预算的唯一条件——而
        // `llm_pool_paused` 恰好是一句名单外的措辞。
        match result.cause {
            Some(cause) => SFError::environment_denied(cause, reason),
            None => SFError::Agent(reason),
        }
    }

    /// Archive one run's outcome into the KnowledgeBackend in the background,
    /// whichever way it ended. Failures are logged but never block the task
    /// result.
    fn archive_execution(&self, task: &Task, result: &TaskResult) {
        let Some(ref kb) = self.knowledge_backend else {
            return;
        };
        let kb = kb.clone();
        let task = task.clone();
        let result = result.clone();
        tokio::spawn(async move {
            if let Err(e) = kb.archive_execution(&task, &result).await {
                tracing::warn!(task_id = %task.id, error = %e, "Failed to archive execution");
            }
        });
    }

    /// Archive a delivered decomposition into the KnowledgeBackend in the
    /// background, like [`Self::archive_execution`] and for the same reason:
    /// what the run produced is already in hand, and a knowledge write must
    /// never decide whether the task is done.
    fn archive_decomposition(&self, task: &Task, sub_task_types: Vec<String>) {
        let Some(ref kb) = self.knowledge_backend else {
            return;
        };
        if sub_task_types.is_empty() {
            // Nothing to say about how this class of goal is split. Recording it
            // would put a row in the namespace for a run that decomposed nothing.
            return;
        }
        let kb = kb.clone();
        let task = task.clone();
        tokio::spawn(async move {
            if let Err(e) = kb.archive_decomposition(&task, &sub_task_types).await {
                tracing::warn!(task_id = %task.id, error = %e, "Failed to archive decomposition");
            }
        });
    }

    /// The task input, plus the class of the goal it carries.
    ///
    /// The class has to travel with the goal because the pipeline re-hosts the
    /// goal on tasks of its own making: the decomposition loop plans a synthetic
    /// task whose only job is to hold the goal text, and that task's type names
    /// the loop, not the work. A reader that falls back to the host's type still
    /// gets an answer — under a class that says nothing — so the field is
    /// written here, where the goal is read off its original carrier.
    fn goal_context(task: &Task) -> serde_json::Value {
        let mut context = task.input.clone();
        if !context.is_object() {
            context = serde_json::json!({});
        }
        context[cog_core::GoalClass::INPUT_FIELD] =
            serde_json::json!(cog_core::GoalClass::of(task).value);
        // The planner reads the task's cited documents and existing cells from
        // the task layer. The decomposition loop re-hosts the goal on a task
        // of its own making; carrying them here is what keeps that synthetic
        // task from dropping them before the prompt is assembled.
        if !task.design_docs.is_empty() {
            let mut docs = task.design_docs.clone();
            docs.sort_by(|a, b| a.doc_path.cmp(&b.doc_path));
            context["design_docs"] = serde_json::json!(docs);
        }
        for (key, value) in [
            ("terminal", &task.terminal),
            ("now", &task.now),
            ("gap", &task.gap),
        ] {
            if !value.is_empty() && context.get(key).is_none() {
                context[key] = serde_json::json!(value);
            }
        }
        context
    }

    fn pge_mode_str(mode: &crate::profile::PgeMode) -> String {
        mode.as_str().to_string()
    }

    /// 按角色的结构化声明取材：planner 看任务范围/设计文档路径/声明主题与跨面
    /// 流程原则；generator 看触点与变更路径命中 `applies_to_paths`、主题或门路径。
    /// 没有匹配时明确留「无适用原则」日志，不编泛泛提醒。
    async fn principles_governing(
        &self,
        task: &Task,
        audience: PrincipleAudience,
    ) -> Option<serde_json::Value> {
        let (paths, themes, include_cross_cutting) = match audience {
            PrincipleAudience::Planner => {
                let (paths, themes) = planner_principle_queries(task);
                if paths.is_empty() && themes.is_empty() {
                    tracing::info!(
                        task_id = %task.id,
                        "scope/theme missing; only cross_cutting principles are considered"
                    );
                }
                (paths, themes, true)
            }
            PrincipleAudience::Generator => {
                let (paths, themes) = generator_principle_queries(task);
                if paths.is_empty() && themes.is_empty() {
                    tracing::info!(
                        task_id = %task.id,
                        "no applicable principles: the task names no touch/scope paths"
                    );
                    return None;
                }
                (paths, themes, false)
            }
        };
        let Some(ledger) = self.principle_ledger.as_ref() else {
            tracing::info!(
                task_id = %task.id,
                "no applicable principles: the principle ledger is not wired in this process"
            );
            return None;
        };
        // No fixed per-task cap: the ledger returns every principle whose
        // declared fields match. A cap was a chosen number, not a measured
        // capacity; when the set is too large for the window the batch must be
        // split, never silently truncated.
        let unbounded = i64::MAX as usize;
        match ledger
            .select_principles(&paths, &themes, include_cross_cutting, unbounded)
            .await
        {
            Ok(rows) if rows.is_empty() => {
                tracing::info!(
                    task_id = %task.id,
                    paths = ?paths,
                    themes = ?themes,
                    audience = audience.label(),
                    "no applicable principles: no declared field matches this task"
                );
                None
            }
            Ok(mut rows) => {
                rows.sort_by(|a, b| a.slug.cmp(&b.slug));
                tracing::info!(
                    task_id = %task.id,
                    principles = rows.len(),
                    paths = ?paths,
                    themes = ?themes,
                    audience = audience.label(),
                    "matched every principle whose declared fields match; no truncation cap"
                );
                match serde_json::to_value(&rows) {
                    Ok(value) => Some(value),
                    Err(e) => {
                        tracing::warn!(
                            task_id = %task.id,
                            error = %e,
                            "principle rows did not serialize"
                        );
                        None
                    }
                }
            }
            Err(e) => {
                tracing::warn!(
                    task_id = %task.id,
                    error = %e,
                    "the principle account could not be read; this round writes without \
                     the principles that govern its paths"
                );
                None
            }
        }
    }

    fn build_self_evolution_context(mut base: serde_json::Value, goal: &str) -> serde_json::Value {
        // Only mark the mode; generator/evaluator add their own role-specific
        // schemas. Putting detailed change instructions here leaks into the
        // planner and makes it emit XML/artifact markup instead of a plan.
        base[cog_core::INPUT_EVOLUTION_MODE] =
            serde_json::json!(cog_core::EVOLUTION_MODE_GENERATE_CHANGE);
        if base.get("goal").is_none() {
            base["goal"] = serde_json::json!(goal);
        }
        base
    }

    /// Derive a change's identity from the task that produced it plus a digest
    /// of its content.
    ///
    /// The artifact is always named `changes.diff`, so using that name as the
    /// change id made every generated change share one identity: they wrote
    /// the same file on disk, overwrote each other's engine record, and — once
    /// the first one landed — every later change looked "already landed" to
    /// the landing idempotency check and was silently skipped forever. The
    /// task id keeps the id traceable; the content digest keeps distinct
    /// changes distinct while still collapsing an identical re-submission.
    fn change_id_for(task_id: &str, content: &str) -> String {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(content.as_bytes());
        let short = digest
            .iter()
            .take(6)
            .map(|b| format!("{:02x}", b))
            .collect::<String>();
        format!("{}-{}", task_id, short)
    }

    /// The PGE payload a squad result carries, with the roundtable's storage
    /// envelope removed.
    ///
    /// A debate records each iteration under a `roundtable` key, and a
    /// successful debate hands back that same envelope as its result — unlike
    /// the pipeline, which hands back the pipeline result itself and keeps the
    /// envelope for the history entry only. Every probe below reads the payload
    /// through here: one that probes the bare shapes sees a debate that
    /// produced a diff as a run that produced nothing, and drops the diff while
    /// the task still reports success.
    fn pge_payload(squad_result: &crate::squad::SquadResult) -> Option<serde_json::Value> {
        squad_result.result.clone()
    }

    /// 这件活是谁干的：变更账的 `producer` 与 git 作者都写这一个 id。
    ///
    /// 三个候选按「离这件活多远」排：执行侧把真正跑完它的那一位传进来，它在就
    /// 先署他；没有才读派单时写下的名字；再没有才读提交方在 input 里声明的名字
    /// （小队派活走的就是这一格）。三样都没有就**不署名**——`cog-github` 那一步
    /// 改用实例身份，那时确实没有执行者可署，那是兜底而不是断言。
    ///
    /// 从前这一格直接抄 `task.agent_id`：那是「派给了谁」，不是「谁做的」。小队
    /// 现起的成员不在任务行上，于是变更账一路写着 `None`，提交作者退回机器人——
    /// 干了活的人在自己的产出上找不到名字。
    fn producer_from<'a>(
        task: &'a cog_core::Task,
        executed_by: Option<&'a str>,
    ) -> Option<&'a str> {
        let named = |id: Option<&'a str>| id.map(str::trim).filter(|id| !id.is_empty());
        named(executed_by)
            .or_else(|| named(task.agent_id.as_deref()))
            .or_else(|| named(task.input.get("agent_id").and_then(|v| v.as_str())))
    }

    /// The changes a run produced, or the cause of its producing none.
    ///
    /// The empty returns are not one fact. A run that handed back no payload,
    /// a payload that arrived in neither envelope this build knows, a pipeline
    /// that really produced no artifact, and a run that answered the question
    /// with analysis instead of a diff are four causes with four different
    /// readers, and a bare `Vec::new()` throws the difference away at the one
    /// point where it was still known.
    fn extract_changes(
        squad_result: &crate::squad::SquadResult,
        goal: &str,
        pge_mode: &str,
        issue_number: Option<u64>,
        task_id: &str,
        producer: Option<&str>,
        class: ProducerClass<'_>,
    ) -> Result<Vec<cog_core::GeneratedChange>, ChangeYieldOutcome> {
        let mut changes = Vec::new();
        // `pge_payload` reads the result, so it is only `None` when the run
        // handed back no result at all.
        let Some(result_val) = Self::pge_payload(squad_result) else {
            return Err(ChangeYieldOutcome::PayloadMissing);
        };

        let artifacts: Vec<crate::squad::pge::types::Artifact> = if let Ok(pipeline) =
            serde_json::from_value::<crate::PgePipelineResult>(result_val.clone())
        {
            pipeline.final_generation.artifacts
        } else {
            // A payload this build cannot read is not a run that produced
            // nothing: the envelope it arrived in is what moved.
            return Err(ChangeYieldOutcome::PayloadUnreadable);
        };

        if artifacts.is_empty() {
            return Err(ChangeYieldOutcome::NoArtifacts);
        }

        for artifact in artifacts {
            if !artifact.is_change() {
                continue;
            }

            let affected_files = match cog_core::parse_diff_affected_files(&artifact.content) {
                Ok(files) => files,
                Err(e) => {
                    tracing::warn!(
                        artifact=%artifact.name,
                        error=%e,
                        "Generated change artifact does not look like a valid unified diff"
                    );
                    Vec::new()
                }
            };

            let change_id = Self::change_id_for(task_id, &artifact.content);
            changes.push(cog_core::GeneratedChange {
                // 这件变更来自这一件活：任务 id 是平台内的稳定身份，落地率按它读。
                unit_of_work: Some(format!("task:{task_id}")),
                change_id,
                goal: goal.into(),
                content: artifact.content,
                affected_files,
                rationale: None,
                pge_mode: pge_mode.into(),
                self_review_score: Self::extract_score(squad_result).map(|s| s as f32),
                issue_number,
                intent: class.intent,
                // The spelling survives alongside the class it produced: the
                // funnel asks the table again whenever the spelling is there,
                // so a record written under a wrong arm is corrected by the
                // fix rather than outliving it.
                kind: class.kind.map(str::to_string),
                producer: producer.map(str::to_string),
            });
        }

        if changes.is_empty() {
            // Artifacts came back and not one of them was a diff, so the run
            // answered a different question than the one it was asked.
            return Err(ChangeYieldOutcome::NonChangeArtifacts);
        }

        Ok(changes)
    }

    fn extract_score(squad_result: &crate::squad::SquadResult) -> Option<f64> {
        if let Some(result_val) = Self::pge_payload(squad_result) {
            // 分解路径的判定是结构性的二值（拿到任务列表 / 没拿到），这里是
            // 把它翻成下游门槛吃的 0..1 分数，不是给产出质量打分。
            if let Ok(plan_run) =
                serde_json::from_value::<crate::squad::PlanRunResult>(result_val.clone())
            {
                return plan_run.evaluation.score.map(|s| s as f64 / 100.0);
            }
            if let Ok(pipeline) =
                serde_json::from_value::<crate::PgePipelineResult>(result_val.clone())
            {
                return pipeline.final_evaluation.score.map(|s| s as f64 / 100.0);
            }
        }
        None
    }

    /// Map the completion verdict's design-document citations into the
    /// top-level evidence shape. Missing or mismatched citations leave the
    /// field absent so stale evidence is never attached.
    fn design_doc_evidence(
        task: &Task,
        execution_output: &serde_json::Value,
    ) -> Option<serde_json::Value> {
        if task.design_docs.is_empty() {
            return None;
        }
        let details = &execution_output["evaluation"]["details"];
        let refs_in = |items: &[serde_json::Value]| -> Vec<cog_core::DesignDocRef> {
            let mut refs = Vec::new();
            for item in items {
                if let Some(arr) = item["design_docs_read"].as_array() {
                    for value in arr {
                        if let Ok(r) =
                            serde_json::from_value::<cog_core::DesignDocRef>(value.clone())
                        {
                            if !refs.contains(&r) {
                                refs.push(r);
                            }
                        }
                    }
                }
            }
            refs
        };
        let verdict = if let Some(items) = details.as_array() {
            refs_in(items)
        } else if let Some(items) = details["verdicts"].as_array() {
            refs_in(items)
        } else {
            Vec::new()
        };
        let covers = |cited: &[cog_core::DesignDocRef]| {
            task.design_docs.iter().all(|wanted| {
                cited.iter().any(|c| {
                    c.doc_path == wanted.doc_path
                        && c.source_rev == wanted.source_rev
                        && c.sha256 == wanted.sha256
                })
            })
        };
        if !covers(&verdict) {
            return None;
        }
        Some(serde_json::json!({ "verdict": verdict }))
    }

    fn extract_execution_result(squad_result: &crate::squad::SquadResult) -> serde_json::Value {
        if let Some(result_val) = Self::pge_payload(squad_result) {
            // 分解路径：计划是交付物，没有生成物可言。
            if let Ok(plan_run) =
                serde_json::from_value::<crate::squad::PlanRunResult>(result_val.clone())
            {
                return serde_json::json!({
                    "plan": plan_run.plan,
                    "evaluation": plan_run.evaluation,
                });
            }
            // Try PgePipelineResult first.
            if let Ok(pipeline) =
                serde_json::from_value::<crate::PgePipelineResult>(result_val.clone())
            {
                return serde_json::json!({
                    "plan": pipeline.final_plan,
                    "generation": pipeline.final_generation,
                    "evaluation": pipeline.final_evaluation,
                });
            }
        }
        serde_json::Value::Null
    }

    fn plan_from_squad_result(
        squad_result: &crate::squad::SquadResult,
    ) -> Option<crate::squad::pge::types::PlannerOutput> {
        let payload = Self::pge_payload(squad_result)?;
        if let Ok(run) = serde_json::from_value::<crate::squad::PlanRunResult>(payload.clone()) {
            return Some(run.plan);
        }
        serde_json::from_value::<crate::PgePipelineResult>(payload)
            .ok()
            .map(|pipeline| pipeline.final_plan)
    }

    /// Submit a planner-written terminal design document draft as a controlled
    /// writeback proposal and hold the resulting tasks until the projection
    /// lands. A draft without the writeback service or object store is an
    /// explicit configuration failure, not a silently skipped wait.
    async fn submit_plan_design_doc_draft(
        &self,
        task: &Task,
        tasks: &mut [AtomicTask],
        squad_result: &crate::squad::SquadResult,
    ) -> SFResult<()> {
        let Some(plan) = Self::plan_from_squad_result(squad_result) else {
            return Ok(());
        };
        let Some(draft) = plan.design_doc_draft else {
            return Ok(());
        };
        let doc_path = draft.doc_path.trim();
        if doc_path.starts_with("principles/") {
            return Err(SFError::Validation(format!(
                "planner design doc draft {doc_path:?} must use the sealed-bundle principle path"
            )));
        }
        if !(doc_path.starts_with("internal-docs/") || doc_path.starts_with("specs/")) {
            return Err(SFError::Validation(format!(
                "planner design doc draft {doc_path:?} is outside internal-docs/ and specs/"
            )));
        }
        let content = draft.content.trim();
        if content.is_empty() {
            return Err(SFError::Validation(format!(
                "planner design doc draft {doc_path:?} has no content"
            )));
        }
        let objects = self.object_backend.as_ref().ok_or_else(|| {
            SFError::Config(
                "planner wrote a design doc draft but object storage is not configured".into(),
            )
        })?;
        let service = self.doc_sync_service.as_ref().ok_or_else(|| {
            SFError::Config(
                "planner wrote a design doc draft but the design-doc writeback intake is not configured"
                    .into(),
            )
        })?;
        let digest = cog_core::contract::dataset::sha256_of(content.as_bytes());
        let object_ref = format!("doc-sync/{digest}");
        objects.put(&object_ref, content.as_bytes()).await?;
        let base_rev = if draft.base_rev.trim().is_empty() {
            "absent"
        } else {
            draft.base_rev.trim()
        };
        let empty_sha = cog_core::contract::dataset::sha256_of(b"");
        let base_sha = if draft.base_sha256.trim().is_empty() {
            empty_sha.as_str()
        } else {
            draft.base_sha256.trim()
        };
        let agent = task
            .claimed_by()
            .or_else(|| task.input.get("agent_id").and_then(|v| v.as_str()))
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .unwrap_or(cog_core::roles::PLANNER);
        let facts = service
            .submit_design_writeback(
                doc_path,
                content,
                base_rev,
                base_sha,
                &object_ref,
                Some(agent),
                Some(&task.id),
            )
            .await?;
        let Some(fact) = facts
            .iter()
            .find(|fact| fact.action == "writeback_proposed")
        else {
            return Err(SFError::Validation(format!(
                "writeback proposal for {doc_path} returned no writeback_proposed fact"
            )));
        };
        for atomic in tasks.iter_mut() {
            if !atomic.input.is_object() {
                atomic.input = serde_json::json!({});
            }
            if let Some(object) = atomic.input.as_object_mut() {
                object.insert(
                    "wait_reason".into(),
                    serde_json::json!("awaiting_design_doc_projection"),
                );
                object.insert(
                    "wait_proposal".into(),
                    serde_json::json!({
                        "doc_path": fact.doc_path,
                        "proposed_sha256": fact.proposed_sha256,
                    }),
                );
                object.insert(
                    "wait_started_at".into(),
                    serde_json::json!(chrono::Utc::now().to_rfc3339()),
                );
            }
        }
        Ok(())
    }

    async fn extract_atomic_tasks(
        squad_result: &crate::squad::SquadResult,
        reader: Option<&Arc<dyn cog_core::IntentReader>>,
    ) -> Vec<AtomicTask> {
        let mut tasks = Vec::new();
        if let Some(result_val) = Self::pge_payload(squad_result) {
            // 分解路径的产物形状：计划本身就是交付物。
            if let Ok(plan_run) =
                serde_json::from_value::<crate::squad::PlanRunResult>(result_val.clone())
            {
                for spec in &plan_run.plan.sub_tasks {
                    tasks.push(Self::task_spec_to_atomic(spec));
                }
                Self::attach_items(&mut tasks, &plan_run.plan, reader).await;
                return tasks;
            }
            // Try to parse as PgePipelineResult first.
            if let Ok(pipeline) =
                serde_json::from_value::<crate::PgePipelineResult>(result_val.clone())
            {
                for spec in &pipeline.final_plan.sub_tasks {
                    tasks.push(Self::task_spec_to_atomic(spec));
                }
                Self::attach_items(&mut tasks, &pipeline.final_plan, reader).await;
                return tasks;
            }
        }
        tasks
    }

    /// 只交了定义与待办的计划 → 一件「整段做」的原子任务。
    ///
    /// 计划的形状由 planner 的契约决定（`sub_tasks` 可缺省），判计划那一侧也
    /// 放行这种答案。这里把它变成执行面接得住的东西：一件可执行的任务，声明整段
    /// 做，验收标准逐条抄自待办终态。没有这一步，一次成功的定义式计划在下游读成
    /// 「没有任务可入图」——不是失败，却和失败同形。
    fn whole_task_from_plan(
        squad_result: &crate::squad::SquadResult,
        goal: &str,
    ) -> Option<AtomicTask> {
        let payload = Self::pge_payload(squad_result)?;
        let plan = serde_json::from_value::<crate::squad::PlanRunResult>(payload.clone())
            .ok()
            .map(|run| run.plan)
            .or_else(|| {
                serde_json::from_value::<crate::PgePipelineResult>(payload.clone())
                    .ok()
                    .map(|pipeline| pipeline.final_plan)
            })?;
        Self::whole_atomic_task(&plan, goal)
    }

    /// 一件「整段做」的原子任务：定义进输入，待办的终态进验收标准。
    ///
    /// 座位写生成者：执行面拿到这一类任务按 PGE 整段跑（planner 排、generator
    /// 做、evaluator 判），不是把定义再拆一次。`estimated_tokens` 留 0——没估
    /// 过就不落基线行，写成 0 会让挣值把它读成免费。
    fn whole_atomic_task(
        plan: &crate::squad::pge::types::PlannerOutput,
        goal: &str,
    ) -> Option<AtomicTask> {
        let definition = plan.definition.as_deref()?.trim();
        if definition.is_empty() {
            return None;
        }
        let items = plan.judged_items();
        let acceptance: Vec<String> = items
            .iter()
            .map(|item| item.terminal.trim().to_string())
            .filter(|terminal| !terminal.is_empty())
            .collect();
        if acceptance.is_empty() {
            return None;
        }
        let join_cells = |pick: fn(&cog_core::contract::task_cells::TaskCells) -> &str| {
            items
                .iter()
                .map(|item| pick(item).trim())
                .filter(|cell| !cell.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        };
        let terminal = acceptance.join("\n");
        let now = join_cells(|item| &item.now);
        let gap = join_cells(|item| &item.gap);
        Some(AtomicTask {
            id: "whole".into(),
            name: goal.to_string(),
            skill_id: Some(cog_core::roles::GENERATOR.into()),
            description: Some(definition.to_string()),
            estimated_tokens: 0,
            skill_gap: false,
            blocked_by: Vec::new(),
            blocks: Vec::new(),
            input: serde_json::json!({
                "goal": goal,
                "definition": definition,
                "items": items,
            }),
            terminal,
            now,
            gap,
            output_entities: Vec::new(),
            // not-a-bound: 0 是「还没估过」的哨兵，不是时长界
            estimated_seconds: 0,
            parent_id: None,
            acceptance,
            delivers: None,
        })
    }

    /// 把 planner 给每条待办写下的三格挂到它拆出来的那条原子任务上。
    ///
    /// 三格**不是入口交上来的**：意图是模糊的，语义分析之后才知道「做完是什么样、
    /// 现在什么样、还差什么」。所以它们由 `PlannerOutput.items` 给出，在这里按 id 落到
    /// 原子任务行的一等字段上——下游（判据审、判定、结果回带）读的就是那三格，
    /// 而不是再回头去猜。
    ///
    /// **五格只随任务这一族进流，不再写第二条事实。** 任务定义（`task_defined`）的
    /// 载荷带整条 `Task`，这一格就在里面：定义写下去，五格同时有了流上的落点；
    /// 判完/读树的人更新它时写下一版定义（rev+1），最后一条折出现在与差距。
    /// 早先这里还额外写一条 `item_defined`，等于把同一件事记了两处——两处一漂开，
    /// 读的人分不清哪一份是正本。
    async fn attach_items(
        tasks: &mut [AtomicTask],
        plan: &crate::squad::pge::types::PlannerOutput,
        reader: Option<&Arc<dyn cog_core::IntentReader>>,
    ) {
        for item in plan.judged_items() {
            // 「谁提的」从意图那一行原样搬过来：同一个键、同一个拼法，读面不必按
            // 入口分叉。取不到那一行（没有读者、或这条待办不是从意图派生的）就
            // 不写——写一个空壳 `origin` 会让「没人说过是谁提的」与「有人说了、
            // 但那句话里没有身份」在读数上同形。
            let origin = match reader {
                Some(reader) => match reader.by_event_id(&item.id).await {
                    Ok(Some(row)) => Some(Self::origin_of(&row)),
                    Ok(None) => None,
                    Err(e) => {
                        tracing::warn!(
                            intent = %item.id,
                            error = %e,
                            "意图那一行读不到；这条待办不写 origin，而不是编一个说话的人"
                        );
                        None
                    }
                },
                None => None,
            };
            // 五格随任务定义进流（`task_defined` 的载荷带整条 `Task`），这里不再
            // 另写一条 `item_defined`：同一件事两个落点，一漂开就没有正本。
            for task in tasks.iter_mut() {
                if task.id != item.id {
                    continue;
                }
                // 三格是任务的一等字段：计划这一层就按名放，不再塞进 `input`。
                task.terminal = item.terminal.clone();
                task.now = item.now.clone();
                task.gap = item.gap.clone();
                // 意图身份与 origin 仍是输入上的旁注，不是待办的第二份。
                if !task.input.is_object() {
                    task.input = serde_json::json!({});
                }
                if let Some(obj) = task.input.as_object_mut() {
                    // 这条任务是谁提的。它与意图的因果关系由接手事实
                    // （`intent_triaged.causation`）回答，不在输入里再抄一个 id。
                    if let Some(origin) = origin.clone() {
                        obj.insert("origin".to_string(), origin);
                    }
                }
            }
        }
    }

    /// 意图那一行里的「谁提的」，按平台唯一的那个键写：`origin {source, said_by,
    /// addressed_to}`。三个值原样搬，不改写、不补缺——`said_by` 是空串时就写空串，
    /// 那是「这条连接没有身份」这件事本身。
    fn origin_of(row: &cog_core::IntentRow) -> serde_json::Value {
        serde_json::json!({
            "source": row.source,
            "said_by": row.said_by,
            "addressed_to": row.addressed_to,
        })
    }

    /// The sub-task types a decomposition produced, as the namespace records
    /// them. The atomic list is the platform's own reading of "what this goal
    /// was split into", so the pattern is derived from it rather than from the
    /// plan JSON a second time.
    fn sub_task_types(atomic_tasks: &[AtomicTask]) -> Vec<String> {
        atomic_tasks
            .iter()
            .filter_map(|task| task.skill_id.clone())
            .filter(|task_type| !task_type.is_empty())
            .collect()
    }

    fn task_spec_to_atomic(spec: &crate::TaskSpec) -> AtomicTask {
        AtomicTask {
            id: spec.id.clone(),
            name: spec.name.clone(),
            skill_id: Some(spec.task_type.clone()),
            description: None,
            estimated_tokens: Self::estimate_tokens(&spec.input),
            skill_gap: false,
            blocked_by: spec.blocked_by.clone(),
            blocks: vec![],
            input: spec.input.clone(),
            terminal: String::new(),
            now: String::new(),
            gap: String::new(),
            output_entities: vec![],
            estimated_seconds: Self::estimate_seconds(&spec.name, &spec.input),
            // 验收标准随计划一起来：计划说得出每一片怎样算做完，这里就照抄；
            // 说不出就是空的，分解门按它的判据整份打回——空着从来不是可以蒙过去
            // 的形状，只是此前计划这一侧根本没有字段能装它。
            parent_id: None,
            acceptance: spec.acceptance.clone(),
            // 分解自己说的那一句随工作包一起走；分解没说的就是 None，
            // 不在这一步替它猜一个形状。
            delivers: spec.delivers.clone(),
        }
    }

    /// Ceiling on [`Self::estimate_tokens`], so a pathological input cannot
    /// produce an absurd estimate.
    ///
    /// It has to sit above every threshold a boundary rule may declare. The
    /// estimate is the only reading the `TokenBudget` rule compares against, so
    /// a cap below a declared threshold makes that threshold unreachable by
    /// construction: the rule is declared, enabled, evaluated — and can never
    /// fire, which is indistinguishable from a plan that never exceeded it.
    /// Twice the largest threshold the shipped configurations declare.
    // cap: fixed — 取的是出货配置里声明过的最大阈值的两倍：一个实打实等于阈值的估计是看不见的失败，与一个从没超过的计划无法区分
    // keep: 删掉后一次估计可以超出配置阈值而无人知道，实打实等于阈值的失败与从没超过的计划分不开；由「出厂配置最大阈值的两倍」兜住
    const TOKEN_ESTIMATE_CAP: u64 = 200_000;

    /// Rough token estimate: ~4 chars per token plus 2 000 token overhead for
    /// prompt wrapping / reasoning, capped at [`Self::TOKEN_ESTIMATE_CAP`].
    ///
    /// The cap is the outer bound, not the expected size: it binds only above
    /// 792 000 characters of serialized input, and it used to sit at 50 000,
    /// below the declared budget — which is a cap that saturates exactly in the
    /// regime the budget is about.
    fn estimate_tokens(input: &serde_json::Value) -> u64 {
        let chars = input.to_string().len() as u64;
        (chars / 4)
            .saturating_add(2_000)
            .min(Self::TOKEN_ESTIMATE_CAP)
    }

    /// Rough time estimate based on task name heuristics and input size.
    fn estimate_seconds(name: &str, input: &serde_json::Value) -> u64 {
        let base: u64 = 120;
        let chars = input.to_string().len() as u64;
        let size_factor = chars / 100;
        let type_factor = if name.contains("test") || name.contains("review") {
            180
        } else if name.contains("implement") || name.contains("code") {
            300
        } else {
            240
        };
        base + size_factor + type_factor
    }
}

/// 任务点名的那些路径，从哪里点就从哪里读。
///
/// 先读 `named_files`——那是显式声明，一个词就是一个路径。再扫任务输入里其余
/// 的字符串，把看起来像仓库内路径的片段取出来：拒单回炉的任务把编译器指的
/// 位置写在摘要里（`clippy::x at crates/a/src/b.rs:411`），信号链的任务把路径
/// 写在目标描述里，两种都没有 `named_files`，而它们说的是同一件事。
///
/// 只认带扩展名、带一个以上目录分隔符的片段：`main` 这样的词是散文中到处都
/// 有的，认成路径会让每一次任务都匹配到同一批原则。去重并按字典序排，两轮同一
/// 件任务问出同一个顺序——提示词的缓存前缀就靠这一点才留得住。
/// 原则取材的两个角色：选择范围不同，却读同一本原则正本与原则账。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrincipleAudience {
    Planner,
    Generator,
}

impl PrincipleAudience {
    fn label(self) -> &'static str {
        match self {
            PrincipleAudience::Planner => cog_core::roles::PLANNER,
            PrincipleAudience::Generator => cog_core::roles::GENERATOR,
        }
    }
}

fn declared_strings(input: &serde_json::Value, key: &str) -> Vec<String> {
    let Some(value) = input.get(key) else {
        return Vec::new();
    };
    match value {
        serde_json::Value::String(text) => text
            .split([',', '，'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        serde_json::Value::Array(items) => items
            .iter()
            .filter_map(|item| item.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// planner 问法：任务 `scope`、设计文档路径，以及声明的 `themes`。
/// 范围/主题都没有时只问跨面流程原则，并明确记录。
fn planner_principle_queries(task: &Task) -> (Vec<String>, Vec<String>) {
    let mut paths: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for key in ["scope", "named_files"] {
        for raw in declared_strings(&task.input, key) {
            if let Some(path) = path_token(&raw).or_else(|| scope_path(&raw)) {
                paths.insert(path.to_string());
            } else {
                paths.insert(raw);
            }
        }
    }
    for doc in &task.design_docs {
        paths.insert(doc.doc_path.clone());
    }
    for crate_root in paths
        .iter()
        .filter_map(|path| path.strip_prefix("crates/")?.split('/').next())
        .map(|name| format!("crates/{name}"))
        .collect::<Vec<_>>()
    {
        paths.insert(crate_root);
    }
    let themes: std::collections::BTreeSet<String> = declared_strings(&task.input, "themes")
        .into_iter()
        .collect();
    (paths.into_iter().collect(), themes.into_iter().collect())
}

/// generator 问法：触点、变更路径与声明的可观察面 selector。
fn generator_principle_queries(task: &Task) -> (Vec<String>, Vec<String>) {
    let mut paths: std::collections::BTreeSet<String> =
        named_paths(&task.input).into_iter().collect();
    for surface in task.observable_surfaces() {
        let selector = surface.selector.trim();
        if !selector.is_empty() {
            paths.insert(selector.to_string());
        }
    }
    let themes: std::collections::BTreeSet<String> = declared_strings(&task.input, "themes")
        .into_iter()
        .collect();
    (paths.into_iter().collect(), themes.into_iter().collect())
}

fn named_paths(input: &serde_json::Value) -> Vec<String> {
    let mut found: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

    if let Some(declared) = input.get("named_files").and_then(|v| v.as_array()) {
        for one in declared.iter().filter_map(|v| v.as_str()) {
            if let Some(path) = path_token(one) {
                found.insert(path.to_string());
            }
        }
    }
    for key in ["scope", "themes", "applies_to_paths", "touches"] {
        let Some(value) = input.get(key) else {
            continue;
        };
        let rows: Vec<&str> = match value {
            serde_json::Value::String(text) => vec![text.as_str()],
            serde_json::Value::Array(items) => {
                items.iter().filter_map(|item| item.as_str()).collect()
            }
            _ => Vec::new(),
        };
        for raw in rows {
            if let Some(path) = path_token(raw).or_else(|| scope_path(raw)) {
                found.insert(path.to_string());
            }
        }
    }

    let mut scratch = String::new();
    collect_strings(input, &mut scratch);
    for token in scratch.split(|c: char| c.is_whitespace() || "\"'`,;()[]{}<>".contains(c)) {
        if let Some(path) = path_token(token) {
            found.insert(path.to_string());
        }
    }

    // 再把每一个 crate 根也当作一层问法。一条原则记下的门几乎总是 `crates/X/tests/`
    // 里的一个契约测试，而任务点名的是 `crates/X/src/` 里要改的那个文件——两级路径
    // 逐字不同，只按整条路径问，改任何源码都问不出管着这个 crate 的那几条。crate
    // 根是这两级唯一对得上的那一层。
    for crate_root in found
        .iter()
        .filter_map(|path| path.strip_prefix("crates/")?.split('/').next())
        .map(|name| format!("crates/{name}"))
        .collect::<Vec<_>>()
    {
        found.insert(crate_root);
    }

    found.into_iter().collect()
}

/// 一个声明过的范围或主题如果已经是仓库内路径或目录，原样接受。
fn scope_path(token: &str) -> Option<&str> {
    let token = token
        .trim()
        .trim_matches(|c: char| matches!(c, '.' | ',' | ')' | ';'));
    if token.contains('/')
        && !token.starts_with('/')
        && !token.contains("..")
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.' | '*'))
    {
        Some(token)
    } else {
        None
    }
}

/// 一个片段如果是仓库内的路径，返回它的路径本身。
///
/// 编译器与告警把行号缀在路径后面（`crates/a/src/b.rs:411`），那是路径之外的
/// 东西：不剥掉它，扩展名就成了 `rs:411`，一条真实得不能再真实的路径反而不算
/// 路径。只剥纯数字的尾巴，`crates/a/src/window:size` 这种名字一个字符都不动。
fn path_token(token: &str) -> Option<&str> {
    let token = token.trim_matches(|c: char| matches!(c, '.' | ',' | ')' | ';'));
    let token = match token.rsplit_once(':') {
        Some((head, line)) if !line.is_empty() && line.chars().all(|c| c.is_ascii_digit()) => head,
        _ => token,
    };
    let (_, ext) = token.rsplit_once('.')?;
    let known = matches!(
        ext,
        "rs" | "toml" | "yaml" | "yml" | "json" | "md" | "ts" | "tsx" | "js" | "sh" | "sql"
    );
    let looks_right = known
        && token.contains('/')
        && !token.starts_with('/')
        && !token.contains("..")
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.' | '*'));
    looks_right.then_some(token)
}

/// 把一个 JSON 里所有的字符串接起来，用空白隔开——扫描只需要字节。
fn collect_strings(value: &serde_json::Value, out: &mut String) {
    match value {
        serde_json::Value::String(s) => {
            out.push_str(s);
            out.push(' ');
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_strings(item, out);
            }
        }
        serde_json::Value::Object(map) => {
            for item in map.values() {
                collect_strings(item, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{CollaborationExecutor, ProducerClass, PLATFORM_AGENT_TASK};
    use crate::checkout::{rendered_root, repo_root};
    use async_trait::async_trait;
    use cog_core::{AtomicTask, Observable, SFResult, Task, TaskType};
    use std::sync::Arc;

    /// Keeps the envelopes the archive is handed, so a test can read back how a
    /// run ended without a store behind it.
    #[derive(Default)]
    struct RecordingArchive {
        archived: std::sync::Mutex<Vec<cog_core::TaskResult>>,
    }

    impl RecordingArchive {
        /// The envelope handed to the archive, once it has arrived. The write is
        /// spawned, so this waits for it rather than assuming it has run.
        async fn archived(&self) -> cog_core::TaskResult {
            for _ in 0..500 {
                if let Some(result) = self.archived.lock().unwrap().first().cloned() {
                    return result;
                }
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
            panic!("nothing reached the archive");
        }
    }

    /// 只交定义与待办的计划要变成一任务，而不是一张空图。
    ///
    /// 这条测试钉的是「按定义整段做、判据按 items 判」那一半：计划的
    /// `sub_tasks` 可缺省，契约允许这个答案；执行面不能把它读成「没有任务」。
    /// 没有待办终态的空答案仍不合成——那是真的没有可判的东西。
    #[test]
    fn a_definition_only_plan_becomes_one_whole_task() {
        use cog_core::contract::task_cells::{LedgerState, TaskCells};

        let item = TaskCells {
            id: "i1".into(),
            terminal: "只剩一处".into(),
            now: "三处".into(),
            gap: "两处".into(),
            state: LedgerState::Open,
        };
        let definition = "这一类：把三处收进一处；做完＝只剩一处。";
        let plan = crate::squad::pge::types::PlannerOutput {
            summary: "s".into(),
            plan: serde_json::json!({}),
            sub_tasks: Vec::new(),
            acceptance_criteria: Vec::new(),
            targets: Vec::new(),
            items: vec![item.clone()],
            definition: Some(definition.into()),
            design_doc_draft: None,
        };

        let whole = CollaborationExecutor::whole_atomic_task(&plan, "把三处收进一处")
            .expect("a definition with one judged item must yield a whole task");
        assert_eq!(whole.acceptance, vec!["只剩一处".to_string()]);
        assert_eq!(whole.terminal, "只剩一处");
        assert_eq!(whole.now, "三处");
        assert_eq!(whole.gap, "两处");
        assert_eq!(whole.input["definition"], definition);
        assert_eq!(whole.input["items"].as_array().map(Vec::len), Some(1));
        assert_eq!(whole.skill_id.as_deref(), Some(cog_core::roles::GENERATOR));
        assert_eq!(
            whole.estimated_tokens, 0,
            "no estimate means no baseline row"
        );

        let mut bare = plan.clone();
        bare.items.clear();
        assert!(
            CollaborationExecutor::whole_atomic_task(&bare, "把三处收进一处").is_none(),
            "an answer with no judged item is still an empty deliverable"
        );
    }

    /// 计划说得出每一片怎样算做完，这里就照着搬到那一行上。
    ///
    /// 这一格此前是写死的空列表，而计划那一侧根本没有字段能装它：每一片入图
    /// 前都是空验收，分解门按自己的判据整份打回。集群库实测（2026-11-04）六小时
    /// 里 11 条分解全部死在这一条上，没有一条走到入图——而失败原因读起来像
    /// 「planner 质量差」，正是因为它被写成了「这一条路不归门管」的谎。
    #[test]
    fn a_sub_tasks_own_criteria_travel_onto_the_atomic_task() {
        let spec = crate::TaskSpec {
            id: "t1".into(),
            name: "implement the thing".into(),
            task_type: "generator".into(),
            input: serde_json::json!({ "query": "do it" }),
            blocked_by: Vec::new(),
            acceptance: vec!["the test covers both branches".into()],
            delivers: None,
        };
        let atomic = CollaborationExecutor::task_spec_to_atomic(&spec);
        assert_eq!(
            atomic.acceptance, spec.acceptance,
            "计划说的验收标准必须原样落到任务行上：丢掉它，分解门就永远说不出来这片怎样算做完"
        );
    }

    /// 分解说的交付物也随工作包走，原样、不按座位名补。
    ///
    /// 这一格丢掉的后果与验收标准不同：任务照样跑，只是「这份活交什么」退回
    /// 「没人说」，判据与输出形状只能按座位猜——正是这套改动要清掉的那种待遇。
    #[test]
    fn a_sub_tasks_deliverable_travels_onto_the_atomic_task() {
        let spec = crate::TaskSpec {
            id: "t1".into(),
            name: "judge the change".into(),
            task_type: "evaluator".into(),
            input: serde_json::json!({ "query": "judge it" }),
            blocked_by: Vec::new(),
            acceptance: vec!["the verdict names a defect or says none".into()],
            delivers: Some("judgement".into()),
        };
        let atomic = CollaborationExecutor::task_spec_to_atomic(&spec);
        assert_eq!(atomic.delivers.as_deref(), Some("judgement"));

        let silent = crate::TaskSpec {
            delivers: None,
            ..spec
        };
        let atomic = CollaborationExecutor::task_spec_to_atomic(&silent);
        assert_eq!(
            atomic.delivers, None,
            "分解没说的交付物不许在这一步按 task_type 补出来"
        );
    }

    #[async_trait::async_trait]
    impl cog_core::KnowledgeBackend for RecordingArchive {
        async fn retrieve_relevant(
            &self,
            _task: &cog_core::Task,
            _query: &str,
            _top_k: usize,
        ) -> cog_core::SFResult<Vec<cog_core::KnowledgeEntry>> {
            Ok(Vec::new())
        }

        async fn retrieve_similar_decompositions(
            &self,
            _goal_class: &str,
            _goal: &str,
            _top_k: usize,
        ) -> cog_core::SFResult<Vec<cog_core::TaskDecompositionPattern>> {
            Ok(Vec::new())
        }

        async fn retrieve_similar_implementations(
            &self,
            _task_type: &str,
            _input_summary: &str,
            _top_k: usize,
        ) -> cog_core::SFResult<Vec<cog_core::ImplementationExample>> {
            Ok(Vec::new())
        }

        async fn retrieve_failure_patterns(
            &self,
            _task_type: &str,
            _top_k: usize,
        ) -> cog_core::SFResult<Vec<cog_core::FailurePattern>> {
            Ok(Vec::new())
        }

        async fn retrieve_task_history(
            &self,
            _task_id: &str,
        ) -> cog_core::SFResult<Vec<cog_core::TaskExecutionRecord>> {
            Ok(Vec::new())
        }

        async fn archive_execution(
            &self,
            _task: &cog_core::Task,
            result: &cog_core::TaskResult,
        ) -> cog_core::SFResult<()> {
            self.archived.lock().unwrap().push(result.clone());
            Ok(())
        }

        async fn archive_decomposition(
            &self,
            _task: &cog_core::Task,
            _sub_task_types: &[String],
        ) -> cog_core::SFResult<()> {
            Ok(())
        }
    }

    fn squad_failure(reason: Option<&str>) -> crate::squad::SquadResult {
        crate::squad::SquadResult {
            squad_id: "squad-1".into(),
            success: false,
            result: None,
            retry_count: 1,
            cause: None,
            error: reason.map(str::to_string),
            pge_mode: crate::profile::PgeMode::Pipeline,
            reflection: None,
        }
    }

    /// 收件台上的一句话派生成待办时，「谁提的」跟着过去：同一个键、同一个拼法，
    /// 与 A2A、内部工具写下的那一条同形，读面不必按入口分叉。
    ///
    /// 这一格以前是空的：待办只带 `intent_id`，不带说话的人——按人读「谁提的」
    /// 在那条路上永远读不到，而它与「没人提过」在读数上同形。
    #[tokio::test]
    async fn a_task_derived_from_an_intent_carries_who_said_it() {
        use crate::squad::pge::types::PlannerOutput;
        use cog_core::contract::task_cells::{LedgerState, TaskCells};

        struct OneRow(cog_core::IntentRow);
        #[async_trait]
        impl cog_core::IntentReader for OneRow {
            async fn undispatched(&self, _limit: i64) -> SFResult<Vec<cog_core::IntentRow>> {
                Ok(vec![self.0.clone()])
            }
            async fn by_event_id(&self, event_id: &str) -> SFResult<Option<cog_core::IntentRow>> {
                Ok((self.0.event_id == event_id).then(|| self.0.clone()))
            }
        }

        let mut row =
            cog_core::IntentRow::new("chat", "owner-1", "employee-3", "把界改成实测的", None);
        row.event_id = "t1".into();
        let reader: Arc<dyn cog_core::IntentReader> = Arc::new(OneRow(row));
        let spec = |id: &str| crate::squad::pge::types::TaskSpec {
            id: id.into(),
            name: id.into(),
            task_type: "generate".into(),
            input: serde_json::json!({}),
            blocked_by: Vec::new(),
            acceptance: vec!["x".into()],
            delivers: None,
        };
        let plan = PlannerOutput {
            definition: None,
            summary: "s".into(),
            plan: serde_json::json!({}),
            sub_tasks: vec![spec("t1")],
            acceptance_criteria: Vec::new(),
            targets: Vec::new(),
            items: vec![TaskCells {
                id: "t1".into(),
                terminal: "界跟着实测走".into(),
                now: "写死的".into(),
                gap: "缺的是：换输入不跟着变".into(),
                state: LedgerState::Open,
            }],
            design_doc_draft: None,
        };
        let mut tasks: Vec<AtomicTask> = plan
            .sub_tasks
            .iter()
            .map(CollaborationExecutor::task_spec_to_atomic)
            .collect();
        CollaborationExecutor::attach_items(&mut tasks, &plan, Some(&reader)).await;

        let task = cog_core::Task::new("t1", cog_core::TaskType::Generator, tasks[0].input.clone());
        assert_eq!(
            task.said_by(),
            Some("owner-1"),
            "从意图派生的待办读不出是谁提的：那条路上按人读账永远是空的"
        );
        assert_eq!(
            tasks[0].input["origin"]["addressed_to"],
            serde_json::json!("employee-3")
        );
    }

    /// planner 拆完才有的三格，落在它拆出来的那条原子任务上（按 id）。
    #[tokio::test]
    async fn the_planner_items_land_on_the_atomic_tasks_it_decomposed_into() {
        use crate::squad::pge::types::PlannerOutput;
        use cog_core::contract::task_cells::{LedgerState, TaskCells};
        let item = TaskCells {
            id: "t1".into(),
            terminal: "那一处的界跟着实测走".into(),
            now: "界还是写死的".into(),
            gap: "缺的是：换输入不会跟着变".into(),
            state: LedgerState::Open,
        };
        let spec = |id: &str| crate::squad::pge::types::TaskSpec {
            id: id.into(),
            name: id.into(),
            task_type: "generate".into(),
            input: serde_json::json!({}),
            blocked_by: Vec::new(),
            acceptance: vec!["x".into()],
            delivers: None,
        };
        let plan = PlannerOutput {
            definition: None,
            summary: "s".into(),
            plan: serde_json::json!({}),
            sub_tasks: vec![spec("t1"), spec("t2")],
            acceptance_criteria: Vec::new(),
            targets: Vec::new(),
            items: vec![item.clone()],
            design_doc_draft: None,
        };
        let mut tasks: Vec<cog_core::AtomicTask> = plan
            .sub_tasks
            .iter()
            .map(CollaborationExecutor::task_spec_to_atomic)
            .collect();
        CollaborationExecutor::attach_items(&mut tasks, &plan, None).await;

        // 三格是任务的一等字段，不是 `input` 里的第二份：`item_defined` 与
        // 输入里的副本已退场，这条任务自己就是那条待办。
        assert_eq!(tasks[0].terminal, item.terminal, "t1 没挂上终态");
        assert_eq!(tasks[0].now, item.now, "t1 没挂上现在");
        assert_eq!(tasks[0].gap, item.gap, "t1 没挂上差距");
        assert!(
            tasks[1].terminal.is_empty() && tasks[1].now.is_empty() && tasks[1].gap.is_empty(),
            "没有对应待办的那条不该带着别人的三格"
        );
        assert!(
            tasks[0].input.get("cells").is_none(),
            "三格不该再塞回 input：那正是这次改掉的双写"
        );
    }

    /// A run that failed reaches the archive as a failure, with the reason the
    /// run itself gave. This is the production source of the failure-pattern
    /// namespace: without it the archive's failure arm is unreachable and the
    /// Evaluator's common failures are empty for every task type, in the same
    /// way an empty namespace is.
    #[tokio::test]
    async fn a_failed_run_is_archived_as_a_failure_with_its_own_reason() {
        let archive = std::sync::Arc::new(RecordingArchive::default());
        let executor = CollaborationExecutor::new().with_knowledge_backend(archive.clone());
        let task = cog_core::Task::new(
            "task-1",
            cog_core::TaskType::Generator,
            serde_json::json!({}),
        );

        let error = executor.fail_run(
            &task,
            "collaboration",
            &squad_failure(Some("the planner never produced a task list")),
            "Squad execution failed",
        );

        assert!(
            error
                .to_string()
                .ends_with("the planner never produced a task list"),
            "返回的错误要是这一次运行的原因: {error}"
        );
        let archived = archive.archived().await;
        assert!(!archived.success, "失败要按失败归档");
        assert_eq!(
            archived.metadata.feedback.as_deref(),
            Some("the planner never produced a task list"),
            "失败模式里的因由来自这一次运行，不能换成调用点编的句子"
        );
    }

    /// 走到执行器手里的活，就该被执行器跑——哪怕它行上的 `retry_count` 已经
    /// 等于 `max_retries`。
    ///
    /// 那个数不是执行器算的，它按失败原因在调度器里得出（环境付账的失败根本
    /// 不进这份账）。预算真的耗尽时，调度器不会再投递这条活；还会到这里来的，
    /// 就是该跑的那一次。执行器拿这个数替调度器判死，等于让一件从没跑起来过的
    /// 活被记成「重试预算耗尽」——2026-11-04 实测：连着三次在时限处被截断，第四
    /// 次还没开始就被这一句判死。
    #[tokio::test]
    async fn a_task_at_its_last_retry_is_still_run() {
        let executor = CollaborationExecutor::new();
        let mut task = cog_core::Task::new(
            "task-1",
            cog_core::TaskType::Generator,
            serde_json::json!({ "goal": "do the thing" }),
        );
        task.retry_count = task.max_retries;

        let err = executor
            .execute_decomposition(&task)
            .await
            .expect_err("this executor has no planner wired, so the run has to fail");
        assert!(
            !err.to_string().contains("Global retry budget"),
            "执行器不该拿调度器的预算替它判死: {err}"
        );
    }

    /// A run that states no reason has no reason. The sentence the call site
    /// returns as the task's error is not a cause, and archiving it would put a
    /// fabricated root cause in front of the Evaluator for that whole class.
    #[tokio::test]
    async fn a_run_that_states_no_reason_does_not_get_one_invented_for_it() {
        let archive = std::sync::Arc::new(RecordingArchive::default());
        let executor = CollaborationExecutor::new().with_knowledge_backend(archive.clone());
        let task = cog_core::Task::new(
            "task-2",
            cog_core::TaskType::Generator,
            serde_json::json!({}),
        );

        let error = executor.fail_run(
            &task,
            "collaboration_atomic",
            &squad_failure(None),
            "Squad atomic execution failed",
        );

        assert!(
            error.to_string().ends_with("Squad atomic execution failed"),
            "运行没给原因时返回调用点的兜底句子: {error}"
        );
        let archived = archive.archived().await;
        assert!(!archived.success);
        assert_eq!(
            archived.metadata.feedback, None,
            "运行没给因由，归档里就该是空的"
        );
    }

    #[test]
    fn distinct_content_from_distinct_tasks_gets_distinct_ids() {
        let a = CollaborationExecutor::change_id_for("github-pr-58", "diff A");
        let b = CollaborationExecutor::change_id_for("github-pr-59", "diff B");
        assert_ne!(a, b);
        assert!(a.starts_with("github-pr-58-"), "{a}");
    }

    #[test]
    fn the_same_content_from_the_same_task_collapses() {
        // Landing idempotency is keyed on the change id, so a re-submission of
        // an unchanged diff must resolve to the same id.
        assert_eq!(
            CollaborationExecutor::change_id_for("github-pr-58", "diff A"),
            CollaborationExecutor::change_id_for("github-pr-58", "diff A")
        );
    }

    #[test]
    fn changed_content_from_the_same_task_is_a_new_change() {
        // A repair produces different content and must not look "already
        // landed" just because it came from the same task.
        assert_ne!(
            CollaborationExecutor::change_id_for("github-pr-58", "diff A"),
            CollaborationExecutor::change_id_for("github-pr-58", "diff A fixed")
        );
    }

    /// The self-evolution fact has to survive the pipeline re-hosting the goal
    /// on a task of its own making: the actors read `Task::is_self_evolution()`
    /// off that synthetic task, whose type names the loop rather than the work.
    ///
    /// A task can name the fact in its *type* alone — the gateway's create-task
    /// entry point takes `task_type: "self_evolution"` and leaves the input
    /// untouched — so once the rehost has replaced the type, the type no longer
    /// carries it. It has to have been written into the context, where every
    /// later reader looks. Drop that write and the evaluator's self-evolution
    /// path turns back into a paid model call with no line of code changing.
    ///
    /// The rehost below mirrors the loop's: same type substitution, same context
    /// carried as the input.
    #[test]
    fn a_self_evolution_task_that_names_only_its_type_survives_the_rehost() {
        let submitted = Task::new(
            "gw-1",
            TaskType::Custom("self_evolution".into()),
            serde_json::json!({ "goal": "raise the read timeout" }),
        );
        assert!(submitted.is_self_evolution());

        let context = CollaborationExecutor::build_self_evolution_context(
            CollaborationExecutor::goal_context(&submitted),
            "raise the read timeout",
        );
        let rehosted = Task::new(
            "ralph-pipeline-00000000-0000-0000-0000-000000000000",
            TaskType::Custom("ralph_pipeline_goal".into()),
            context,
        );

        assert!(
            rehosted.is_self_evolution(),
            "the marker must reach the rehosted task, or the actors' \
             self-evolution path silently stops firing"
        );
    }

    /// 名册上有一个常驻员工，外加一本按任务回收的账。
    ///
    /// 这两条测的是**入口**上的回收：从 `TaskExecutor::execute` 出去的任何一条
    /// 路，结束时都要按任务名放掉名下对象。员工分派这条路自己不起新对象，所以
    /// 名册写死，账本只记回收。
    struct RetirementRecorder {
        inner: super::employee_dispatch_tests::RosterManager,
        retired: std::sync::Mutex<Vec<String>>,
    }

    impl RetirementRecorder {
        fn new(inner: super::employee_dispatch_tests::RosterManager) -> Self {
            Self {
                inner,
                retired: std::sync::Mutex::new(Vec::new()),
            }
        }

        fn retired(&self) -> Vec<String> {
            self.retired
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        }
    }

    #[async_trait::async_trait]
    impl cog_core::AgentManager for RetirementRecorder {
        async fn create_agent(
            &self,
            agent_id: &str,
            role: &str,
            llm: std::sync::Arc<dyn cog_core::LlmClient>,
            task_id: Option<&str>,
        ) -> cog_core::SFResult<std::sync::Arc<dyn cog_core::Agent>> {
            self.inner.create_agent(agent_id, role, llm, task_id).await
        }

        async fn retire_task_agents(&self, task_id: &str) -> cog_core::SFResult<usize> {
            self.retired
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(task_id.to_string());
            Ok(1)
        }

        async fn dispatch(&self, msg: cog_core::InboxMessage) -> cog_core::SFResult<()> {
            self.inner.dispatch(msg).await
        }

        async fn list_workers(&self) -> cog_core::SFResult<Vec<cog_core::WorkerInfo>> {
            self.inner.list_workers().await
        }

        async fn shutdown(&self) -> cog_core::SFResult<()> {
            self.inner.shutdown().await
        }

        async fn get_agent(
            &self,
            agent_id: &str,
        ) -> cog_core::SFResult<Option<std::sync::Arc<dyn cog_core::Agent>>> {
            self.inner.get_agent(agent_id).await
        }
    }

    fn work_item() -> cog_core::Task {
        cog_core::Task::new(
            "github-issue-56",
            cog_core::TaskType::Custom(PLATFORM_AGENT_TASK.into()),
            serde_json::json!({ "task": { "kind": "issue", "number": 56 } }),
        )
    }

    /// 一次执行结束（无论成败）就把这次执行名下的对象放掉。
    ///
    /// 判的是**入口**，不是某一条路：分解、原子执行、员工分派都从
    /// `TaskExecutor::execute` 出，而此前只有 DAG 的任务终态钩子会回收，
    /// 分解链与自信号链根本不进任务表，它们的 agent 于是永远留在名册里。
    /// 这条测试走的是最便宜的一条路（员工分派），红了说明回收不在入口上；
    /// 它不区分「回收写在哪条路内部」——那正是要避免的形状。
    #[tokio::test]
    async fn a_run_that_finished_releases_the_task_agents_that_served_it() {
        let employee = std::sync::Arc::new(super::employee_dispatch_tests::RecordingEmployee::new(
            "fix",
        ));
        let manager = std::sync::Arc::new(RetirementRecorder::new(
            super::employee_dispatch_tests::RosterManager::new(vec![("worker-0".into(), employee)]),
        ));
        let executor = CollaborationExecutor::new().with_agent_manager(manager.clone());

        cog_core::TaskExecutor::execute(&executor, &work_item())
            .await
            .expect("名册上有人，一件活要有答复");

        assert_eq!(
            manager.retired(),
            vec!["github-issue-56".to_string()],
            "执行结束了，这次执行名下的对象必须按这个任务的名字被放掉"
        );
    }

    /// 失败的那一次同样要放掉：出错的任务不会再回来用这些对象，留着它们只会
    /// 让重跑接到一个停在半截的旧对象上，而重跑本该从续跑点恢复。
    #[tokio::test]
    async fn a_run_that_failed_releases_the_task_agents_that_served_it() {
        let manager = std::sync::Arc::new(RetirementRecorder::new(
            super::employee_dispatch_tests::RosterManager::new(Vec::new()),
        ));
        let executor = CollaborationExecutor::new().with_agent_manager(manager.clone());

        cog_core::TaskExecutor::execute(&executor, &work_item())
            .await
            .expect_err("名册是空的，没有员工能接这件活");

        assert_eq!(
            manager.retired(),
            vec!["github-issue-56".to_string()],
            "失败也要按任务名放掉；回收挂在成功分支上就等于只有一半"
        );
    }

    // ---- the boundary declaration and the producer it governs -------------

    /// One task spec whose input serializes large enough that the estimator
    /// reports more tokens than `threshold`.
    fn oversized_spec(id: &str, threshold: u64) -> crate::TaskSpec {
        // estimate_tokens is chars/4 + 2000, so this needs more than
        // 4 * (threshold - 2000) characters.
        let chars = (threshold as usize).saturating_mul(4).saturating_add(4_000);
        crate::TaskSpec {
            id: id.to_string(),
            name: "implement the thing".to_string(),
            task_type: "generator".to_string(),
            input: serde_json::json!({ "body": "x".repeat(chars) }),
            blocked_by: Vec::new(),
            acceptance: Vec::new(),
            delivers: None,
        }
    }

    fn hard_token_budget(threshold: u64, enabled: bool) -> cog_core::BoundaryRule {
        cog_core::BoundaryRule {
            name: "TokenBudget".into(),
            rule_type: cog_core::RuleType::Hard,
            threshold: Some(threshold),
            enabled,
        }
    }

    fn successful_squad() -> crate::squad::SquadResult {
        crate::squad::SquadResult {
            squad_id: "squad-1".into(),
            success: true,
            result: None,
            retry_count: 0,
            cause: None,
            error: None,
            pge_mode: crate::profile::PgeMode::PlanOnly,
            reflection: None,
        }
    }

    fn boundary_task() -> cog_core::Task {
        cog_core::Task::new(
            "task-boundary",
            cog_core::TaskType::Generator,
            serde_json::json!({}),
        )
    }

    /// Reads one boundary cell off the process-wide observable. Counters are
    /// monotonic and shared by every test in this binary, so callers compare a
    /// value read before an action against one read after it rather than
    /// asserting a total.
    ///
    /// The comparison has to be `after >= before + 1.0`, not an exact
    /// difference: the outcome is not an argument the caller chooses — it comes
    /// from the closed set the recorder takes by type — so unlike the review
    /// counters, where a test can pass a stage name of its own, there is no way
    /// to give one test a cell no other test writes. Any test that walks a
    /// collaboration records one of these cells too, so an exact delta would be
    /// an assertion about what every other test happened to be doing. The
    /// weaker form still fails a path that records nothing at all, which is the
    /// defect these guard.
    async fn boundary_cell(name: &str, label: &str, value: &str) -> f64 {
        let metrics = crate::observable::global_observable()
            .collect_metrics("D8")
            .await
            .unwrap();
        metrics
            .iter()
            .find(|m| m.name == name && m.labels.get(label).map(String::as_str) == Some(value))
            .map(|m| m.value)
            .unwrap_or(0.0)
    }

    /// The declaration reaches the producer: a hard rule declared in `/boundary`
    /// is read against the decomposition, and a plan that breaks it is refused
    /// with the dimension, the task and the measured value in the text.
    ///
    /// This is the join the earlier defect was missing — the config was loaded,
    /// threaded and stored, and nothing read it, so the two ends could drift
    /// apart with every test still green.
    #[tokio::test]
    async fn a_declared_hard_rule_that_the_decomposition_breaks_is_refused() {
        let threshold = 3_000;
        let archive = std::sync::Arc::new(RecordingArchive::default());
        let executor = CollaborationExecutor::new()
            .with_knowledge_backend(archive.clone())
            .with_boundary_config(crate::BoundaryConfig {
                rules: vec![hard_token_budget(threshold, true)],
            });
        let spec = oversized_spec("t1", threshold);
        let tasks = vec![CollaborationExecutor::task_spec_to_atomic(&spec)];
        assert!(
            tasks[0].estimated_tokens > threshold,
            "the fixture has to actually break the rule: {} vs {threshold}",
            tasks[0].estimated_tokens
        );
        let before: f64 = boundary_cell(
            "collab_boundary_evaluation_total",
            "outcome",
            crate::observable::BOUNDARY_VIOLATED,
        )
        .await;

        let error = executor
            .enforce_boundaries(&boundary_task(), &successful_squad(), &tasks)
            .expect_err("a plan over a declared hard budget must not be delivered");

        let reason = error.to_string();
        assert!(
            reason.contains("TokenBudget"),
            "the dimension is missing: {reason}"
        );
        assert!(
            reason.contains("t1"),
            "the offending task is missing: {reason}"
        );
        assert!(
            reason.contains(&tasks[0].estimated_tokens.to_string())
                && reason.contains(&threshold.to_string()),
            "the refusal has to carry the number it refused over: {reason}"
        );
        assert!(
            reason.contains("Fix:"),
            "the retry needs the evaluator's own suggestion, not just the refusal: {reason}"
        );

        let envelope = archive.archived().await;
        assert!(!envelope.success);
        let feedback = envelope
            .metadata
            .feedback
            .clone()
            .expect("a refused run has to be archived with its reason");
        // The archived text is the refusal itself; the error the caller reads
        // wraps that same text in the variant's own wording.
        assert!(
            reason.ends_with(&feedback),
            "the archive and the caller have to read the same refusal: {feedback:?} vs {reason:?}"
        );
        assert!(feedback.contains("TokenBudget") && feedback.contains("t1"));

        let after: f64 = boundary_cell(
            "collab_boundary_evaluation_total",
            "outcome",
            crate::observable::BOUNDARY_VIOLATED,
        )
        .await;
        assert!(
            after >= before + 1.0,
            "the refusal has to leave its own reading"
        );
        assert!(
            boundary_cell(
                "collab_boundary_violation_total",
                "dimension",
                "TokenBudget"
            )
            .await
                > 0.0,
            "the dimension that refused has to be countable"
        );
    }

    /// The same rule, a plan that fits. Without this the check above would pass
    /// on a gate that refuses everything.
    #[tokio::test]
    async fn a_plan_inside_the_declared_budget_passes() {
        let executor = CollaborationExecutor::new().with_boundary_config(crate::BoundaryConfig {
            rules: vec![hard_token_budget(1_000_000, true)],
        });
        let spec = oversized_spec("t1", 3_000);
        let tasks = vec![CollaborationExecutor::task_spec_to_atomic(&spec)];
        let before = boundary_cell(
            "collab_boundary_evaluation_total",
            "outcome",
            crate::observable::BOUNDARY_PASSED,
        )
        .await;

        executor
            .enforce_boundaries(&boundary_task(), &successful_squad(), &tasks)
            .expect("a plan under the declared budget is delivered");

        let after = boundary_cell(
            "collab_boundary_evaluation_total",
            "outcome",
            crate::observable::BOUNDARY_PASSED,
        )
        .await;
        assert!(after >= before + 1.0);
    }

    /// A rule the operator switched off is not read — and the reading says so,
    /// rather than reporting a plan that was checked. The plan here breaks the
    /// threshold on purpose, so a disabled rule that still fired would fail.
    #[tokio::test]
    async fn a_disabled_hard_rule_is_not_read() {
        let threshold = 3_000;
        let executor = CollaborationExecutor::new().with_boundary_config(crate::BoundaryConfig {
            rules: vec![hard_token_budget(threshold, false)],
        });
        let spec = oversized_spec("t1", threshold);
        let tasks = vec![CollaborationExecutor::task_spec_to_atomic(&spec)];
        let before = boundary_cell(
            "collab_boundary_evaluation_total",
            "outcome",
            crate::observable::BOUNDARY_NO_HARD_RULES,
        )
        .await;

        executor
            .enforce_boundaries(&boundary_task(), &successful_squad(), &tasks)
            .expect("a disabled rule is a declaration, not a check");

        let after = boundary_cell(
            "collab_boundary_evaluation_total",
            "outcome",
            crate::observable::BOUNDARY_NO_HARD_RULES,
        )
        .await;
        assert!(after >= before + 1.0);
    }

    /// A soft rule is the evaluator's, not the code's. Trusting a `soft` name to
    /// mean "check this in Rust" would turn a dimension meant for the model's
    /// judgement into a refusal the operator never asked for.
    #[tokio::test]
    async fn a_soft_rule_is_not_the_code_verdict() {
        let threshold = 3_000;
        let mut rule = hard_token_budget(threshold, true);
        rule.rule_type = cog_core::RuleType::Soft;
        let executor = CollaborationExecutor::new()
            .with_boundary_config(crate::BoundaryConfig { rules: vec![rule] });
        let spec = oversized_spec("t1", threshold);
        let tasks = vec![CollaborationExecutor::task_spec_to_atomic(&spec)];

        executor
            .enforce_boundaries(&boundary_task(), &successful_squad(), &tasks)
            .expect("only a hard rule has a check in code");
    }

    /// No `/boundary` section at all: nothing to read, and the reading says
    /// exactly that instead of "the plan passed".
    #[tokio::test]
    async fn a_plan_is_not_reported_as_checked_when_no_rule_was_read() {
        let executor = CollaborationExecutor::new();
        let tasks = vec![CollaborationExecutor::task_spec_to_atomic(&oversized_spec(
            "t1", 3_000,
        ))];
        let before = boundary_cell(
            "collab_boundary_evaluation_total",
            "outcome",
            crate::observable::BOUNDARY_NO_HARD_RULES,
        )
        .await;

        executor
            .enforce_boundaries(&boundary_task(), &successful_squad(), &tasks)
            .expect("an unconfigured boundary section cannot refuse anything");

        let after = boundary_cell(
            "collab_boundary_evaluation_total",
            "outcome",
            crate::observable::BOUNDARY_NO_HARD_RULES,
        )
        .await;
        assert!(after >= before + 1.0);
    }

    /// The declaration and the producer are joined: every `TokenBudget` the
    /// shipped configurations declare has to be a threshold the estimator can
    /// exceed, otherwise the rule is evaluated on every decomposition and can
    /// never fire — which reads exactly like a plan that never broke it.
    ///
    /// Both carriers of the same declaration are walked, because a threshold
    /// lowered in one and left unreachable in another is the drift this is here
    /// to catch. The k3s carrier is YAML, so its embedded document is extracted
    /// the way the delivery check extracts it.
    #[test]
    fn the_estimator_reaches_every_token_budget_the_shipped_configs_declare() {
        let root = repo_root();
        let rendered_configmap = rendered_root()
            .join("k3s-single")
            .join("10-configmap-cogneva-json.yaml");
        let carriers = [
            (
                "config/cogneva.json".to_string(),
                root.join("config/cogneva.json"),
            ),
            (
                "deploy/rendered/k3s-single/10-configmap-cogneva-json.yaml".to_string(),
                rendered_configmap,
            ),
        ];
        let mut declared = Vec::new();
        for (carrier, path) in &carriers {
            let text = std::fs::read_to_string(path)
                .unwrap_or_else(|e| panic!("{} unreadable: {e}", path.display()));
            let document = if carrier.ends_with(".yaml") {
                embedded_json(&text)
            } else {
                text
            };
            let parsed: serde_json::Value = serde_json::from_str(&document)
                .unwrap_or_else(|e| panic!("{carrier} is not readable JSON: {e}"));
            let rules = parsed
                .get("boundary")
                .and_then(|section| section.get("rules"))
                .and_then(|rules| rules.as_array())
                .unwrap_or_else(|| panic!("{carrier} declares no /boundary rules"));
            for rule in rules {
                if rule.get("name").and_then(|n| n.as_str()) != Some("TokenBudget") {
                    continue;
                }
                if rule.get("enabled").and_then(|e| e.as_bool()) != Some(true) {
                    continue;
                }
                if rule.get("rule_type").and_then(|t| t.as_str()) != Some("hard") {
                    continue;
                }
                let threshold = rule
                    .get("threshold")
                    .and_then(|t| t.as_u64())
                    .unwrap_or_else(|| {
                        panic!("{carrier} declares a TokenBudget with no threshold")
                    });
                declared.push((carrier, threshold));
            }
        }
        assert!(
            !declared.is_empty(),
            "the shipped configurations declare no hard TokenBudget rule, so the check \
             in code has no input and this gate would pass over an empty set"
        );
        for (carrier, threshold) in &declared {
            assert!(
                *threshold < CollaborationExecutor::TOKEN_ESTIMATE_CAP,
                "{carrier} declares a TokenBudget of {threshold}, which the estimator cannot \
                 reach: it saturates at {} and the rule compares with a strict greater-than",
                CollaborationExecutor::TOKEN_ESTIMATE_CAP
            );
        }
    }

    /// The check runs on the path that produces the tasks it judges.
    ///
    /// Everything above this calls `enforce_boundaries` directly, so none of it
    /// can tell whether the decomposition path still calls it — a deleted call
    /// site leaves every one of those tests green while the rules go unread
    /// again. The read is of the call, which is the link no unit test can see.
    #[test]
    fn the_decomposition_path_hands_its_tasks_to_the_boundary_gate() {
        let source = include_str!("collaboration_executor.rs");
        // Everything above this module is the production surface; the rest of
        // the file is this test, where the same call appears as a literal.
        let production = source
            .split("\n#[cfg(test)]")
            .next()
            .expect("the file has no production half");
        // 判的是「产出的那一段把任务交给门」这条链，而不是某个字符串出现的次数：
        // 找唯一那次调用，再看它前面最近的一行（跳过空行与注释）是不是提取任务
        // 那一次调用。锚在调用本身，函数之间搬了家也读得出来。
        let lines: Vec<&str> = production.lines().collect();
        let at = lines
            .iter()
            .position(|line| {
                line.trim() == "self.enforce_boundaries(task, &result, &atomic_tasks)?;"
            })
            .expect("the decomposition path no longer hands its tasks to the boundary gate");
        // 紧邻的几行是「整段做」那条兜底分支；往回看一小段，链上必须有那次提取。
        // 窗口而不是上一行：中间合法地长出一条 if 分支时，判据不该跟着红。
        let from = at.saturating_sub(16);
        let before = lines[from..at].join("\n");
        assert!(
            before.contains("extract_atomic_tasks"),
            "the gate is called, but not on the tasks this path just produced:\n{before}"
        );
        assert_eq!(
            production.matches("self.enforce_boundaries(").count(),
            1,
            "more than one call site means the gate below reads a call and the run uses another"
        );
    }

    /// The document embedded in the k3s ConfigMap: the block scalar under
    /// `cogneva.json:`, dedented by its own indentation.
    fn embedded_json(manifest: &str) -> String {
        let (_, body) = manifest
            .split_once("cogneva.json: |")
            .expect("the k3s carrier holds no cogneva.json block scalar");
        let lines: Vec<&str> = body.lines().skip(1).collect();
        let indent = lines
            .iter()
            .find(|line| !line.trim().is_empty())
            .map(|line| line.len() - line.trim_start().len())
            .expect("the block scalar is empty");
        lines
            .iter()
            .take_while(|line| {
                line.trim().is_empty() || line.len() - line.trim_start().len() >= indent
            })
            .map(|line| line.get(indent..).unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn roundtable_squad_result(
        artifacts: Vec<crate::squad::pge::types::Artifact>,
    ) -> crate::squad::SquadResult {
        use crate::squad::pge::types::{EvaluationResult, GeneratorOutput, PlannerOutput, Verdict};

        let pipeline = crate::PgePipelineResult {
            attempts: 1,
            passed: true,
            final_plan: PlannerOutput {
                definition: None,
                summary: String::new(),
                plan: serde_json::json!({}),
                sub_tasks: Vec::new(),
                acceptance_criteria: Vec::new(),
                targets: Vec::new(),
                items: Vec::new(),
                design_doc_draft: None,
            },
            final_generation: GeneratorOutput {
                content: serde_json::json!({}),
                artifacts,
            },
            final_evaluation: EvaluationResult {
                verdict: Verdict::Pass,
                feedback: "looks good".into(),
                score: Some(85),
                criteria: Vec::new(),
                details: None,
            },
            history: Vec::new(),
            terminal_reason: None,
        };

        crate::squad::SquadResult {
            squad_id: "squad-1".into(),
            success: true,
            result: Some(serde_json::to_value(&pipeline).expect("pipeline result serializes")),
            retry_count: 0,
            cause: None,
            error: None,
            pge_mode: crate::profile::PgeMode::Pipeline,
            reflection: None,
        }
    }

    /// The diff a debate produced has to reach the sink. The envelope above is
    /// the debate's own result, so a probe that only tries the bare shapes
    /// reads the run as having produced nothing: the change is dropped, no
    /// landing record is written, and the task still reports success.
    #[test]
    fn a_roundtable_change_survives_the_envelope_it_arrives_in() {
        use crate::squad::pge::types::Artifact;

        let diff = "--- a/crates/cog-core/src/lib.rs\n\
                    +++ b/crates/cog-core/src/lib.rs\n\
                    @@ -1 +1 @@\n\
                    -old\n\
                    +new\n";
        let squad_result = roundtable_squad_result(vec![Artifact {
            name: "change.diff".into(),
            content: diff.into(),
            artifact_type: "change".into(),
        }]);

        let changes = CollaborationExecutor::extract_changes(
            &squad_result,
            "goal",
            "roundtable",
            None,
            "task-1",
            None,
            ProducerClass {
                intent: None,
                kind: None,
            },
        )
        .expect("the diff the debate produced must reach the sink");

        assert_eq!(changes.len(), 1);
        assert_eq!(
            changes[0].affected_files,
            vec!["crates/cog-core/src/lib.rs".to_string()]
        );
    }

    /// 产出这条变更的员工要跟着变更走。落地发生在任务行消失之后，那一步
    /// 没有别的地方能查到是谁做的；漏记这一位，提交就只剩平台署名。
    #[test]
    fn a_change_carries_the_agent_that_produced_it() {
        use crate::squad::pge::types::Artifact;

        let diff = "--- a/crates/cog-core/src/lib.rs\n\
                    +++ b/crates/cog-core/src/lib.rs\n\
                    @@ -1 +1 @@\n\
                    -old\n\
                    +new\n";
        let squad_result = roundtable_squad_result(vec![Artifact {
            name: "change.diff".into(),
            content: diff.into(),
            artifact_type: "change".into(),
        }]);

        let changes = CollaborationExecutor::extract_changes(
            &squad_result,
            "goal",
            "roundtable",
            None,
            "task-1",
            Some("luna-1822ab0e"),
            ProducerClass {
                intent: None,
                kind: None,
            },
        )
        .expect("the diff the debate produced must reach the sink");

        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].producer.as_deref(), Some("luna-1822ab0e"));
    }

    /// 分类表的输入要跟着变更一起走，而不是只留下它当天给出的答案。
    /// 漏斗在读的时候会拿这个拼写重问一次表：少了它，修好一条错的分支
    /// 只对新记录生效，盘上那批旧标签就得靠人工回填。
    #[test]
    fn a_change_carries_the_kind_the_table_was_asked_about() {
        use crate::squad::pge::types::Artifact;

        let diff = "--- a/crates/cog-core/src/lib.rs\n\
                    +++ b/crates/cog-core/src/lib.rs\n\
                    @@ -1 +1 @@\n\
                    -old\n\
                    +new\n";
        let squad_result = roundtable_squad_result(vec![Artifact {
            name: "change.diff".into(),
            content: diff.into(),
            artifact_type: "change".into(),
        }]);

        let changes = CollaborationExecutor::extract_changes(
            &squad_result,
            "goal",
            "roundtable",
            None,
            "task-1",
            None,
            ProducerClass {
                intent: Some(cog_core::EvolutionIntent::SelfEvolution),
                kind: Some("change_ledger"),
            },
        )
        .expect("the diff the debate produced must reach the sink");

        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind.as_deref(), Some("change_ledger"));
        assert_eq!(
            changes[0].intent,
            Some(cog_core::EvolutionIntent::SelfEvolution)
        );
    }

    /// The reading that the dropped diff was missing: the score and the
    /// execution envelope have to survive the same probe, or a run that
    /// produced a change is indistinguishable from one that produced nothing
    /// even after the change itself is recovered.
    #[test]
    fn a_roundtable_run_reports_its_score_and_plan() {
        let squad_result = roundtable_squad_result(Vec::new());

        assert_eq!(
            CollaborationExecutor::extract_score(&squad_result),
            Some(0.85)
        );
        assert_ne!(
            CollaborationExecutor::extract_execution_result(&squad_result),
            serde_json::Value::Null
        );
    }
}

#[cfg(test)]
mod named_paths_tests {
    use super::{generator_principle_queries, named_paths, planner_principle_queries};

    /// 显式声明过的路径一个不少地读出来——这条是整件事的主路：任务说了要动
    /// 哪些文件，原则就按那些文件去问。
    #[test]
    fn declared_files_are_read_as_they_are_written() {
        let paths = named_paths(&serde_json::json!({
            "goal": "修一处 lint",
            "named_files": ["crates/bootstrap/src/main.rs", "crates/cog-core/src/types/task.rs"],
        }));
        assert_eq!(
            paths,
            vec![
                "crates/bootstrap".to_string(),
                "crates/bootstrap/src/main.rs".to_string(),
                "crates/cog-core".to_string(),
                "crates/cog-core/src/types/task.rs".to_string(),
            ],
            "点名的文件与它所在的 crate 都该被问一遍：门几乎总记在 crate 的 tests/ 里"
        );
    }

    /// 没声明 `named_files` 的那几种任务，路径写在散文里：拒单回炉把编译器的
    /// 报点抄进摘要，信号链把目标路径写进描述。读不到这两处，绝大多数自进化
    /// 任务就永远问不出任何一条原则。
    #[test]
    fn a_path_written_inside_a_sentence_is_still_a_path() {
        let paths = named_paths(&serde_json::json!({
            "failure_digest": "clippy::unnecessary_map_or at crates/bootstrap/src/main.rs:411",
            "reason": "the check named `deploy/helm/cogneva/values.yaml` twice",
        }));
        assert_eq!(
            paths,
            vec![
                "crates/bootstrap".to_string(),
                "crates/bootstrap/src/main.rs".to_string(),
                "deploy/helm/cogneva/values.yaml".to_string(),
            ]
        );
    }

    /// 散文里的词不是路径。`main`、`src`、`list.rs` 这些一旦被当成路径，每一次
    /// 任务都会匹配到同一批原则，注入就退化成一段与这次改动无关的噪声。
    #[test]
    fn a_word_that_looks_like_a_name_is_not_a_path() {
        let paths = named_paths(&serde_json::json!({
            "goal": "make the main loop stop早退 and keep list.rs correct",
            "notes": ["see 1.2.3 and /etc/passwd and ../outside/lib.rs"],
        }));
        assert!(paths.is_empty(), "散文里的词被读成了路径：{paths:?}");
    }

    /// 同一个文件被点两次只问一次；两轮之间顺序一样，提示词的缓存前缀才留得住。
    #[test]
    fn the_same_path_is_asked_about_once_and_always_in_the_same_order() {
        let a = named_paths(&serde_json::json!({
            "named_files": ["crates/b/src/x.rs", "crates/a/src/y.rs"],
            "goal": "also crates/b/src/x.rs and crates/a/src/y.rs",
        }));
        let b = named_paths(&serde_json::json!({
            "goal": "crates/a/src/y.rs then crates/b/src/x.rs",
            "named_files": ["crates/a/src/y.rs"],
        }));
        assert_eq!(
            a,
            vec![
                "crates/a".to_string(),
                "crates/a/src/y.rs".to_string(),
                "crates/b".to_string(),
                "crates/b/src/x.rs".to_string(),
            ]
        );
        assert_eq!(a, b, "两次问出的顺序不一样，缓存前缀每一轮都会被丢掉");
    }

    #[test]
    fn declared_scope_and_theme_paths_are_asked_even_without_extensions() {
        let paths = named_paths(&serde_json::json!({
            "scope": ["crates/cog-core", "deploy/helm"],
            "themes": "scripts/principles",
        }));
        assert_eq!(
            paths,
            vec![
                "crates/cog-core".to_string(),
                "deploy/helm".to_string(),
                "scripts/principles".to_string(),
            ]
        );
    }

    #[test]
    fn planner_and_generator_select_by_different_structured_declarations() {
        let mut task = cog_core::Task::new(
            "t-1".to_string(),
            cog_core::TaskType::Custom("change".into()),
            serde_json::json!({
                "scope": "crates/cog-collaboration/src/actors",
                "themes": "context",
                "touches": ["crates/cog-collaboration/src/actors/planner.rs"],
            }),
        );
        task.design_docs.push(cog_core::DesignDocRef {
            doc_path: "internal-docs/design.md".into(),
            source_rev: "rev".into(),
            sha256: "a".repeat(64),
        });
        let (planner_paths, planner_themes) = planner_principle_queries(&task);
        assert!(planner_paths.contains(&"internal-docs/design.md".to_string()));
        assert!(planner_paths.contains(&"crates/cog-collaboration/src/actors".to_string()));
        assert_eq!(planner_themes, vec!["context".to_string()]);

        let (generator_paths, _) = generator_principle_queries(&task);
        assert!(
            generator_paths.contains(&"crates/cog-collaboration/src/actors/planner.rs".to_string())
        );
        assert!(!generator_paths.contains(&"internal-docs/design.md".to_string()));
        assert!(generator_paths.contains(&"crates/cog-collaboration".to_string()));
    }

    #[test]
    fn an_empty_task_lets_planner_ask_cross_cutting_and_generator_ask_nothing() {
        let task = cog_core::Task::new(
            "t-empty".to_string(),
            cog_core::TaskType::Custom("change".into()),
            serde_json::json!({"goal": "只问一句话"}),
        );
        let (paths, themes) = planner_principle_queries(&task);
        assert!(paths.is_empty() && themes.is_empty());
        let (paths, themes) = generator_principle_queries(&task);
        assert!(paths.is_empty() && themes.is_empty());
    }
}

#[cfg(test)]
mod employee_dispatch_tests {
    use super::*;

    /// 只答 `prompt` 的员工：`prompt_for_task` 的默认实现会转到这里，
    /// 所以「活有没有到这个人手上」与「他读到的是什么」都能在这里读到。
    pub(super) struct RecordingEmployee {
        answer: String,
        seen: std::sync::Mutex<Vec<serde_json::Value>>,
        /// 每次接活前被要求清空对话的次数，按发生顺序与前缀记。
        resets: std::sync::Mutex<usize>,
    }

    impl RecordingEmployee {
        pub(super) fn new(answer: &str) -> Self {
            Self {
                answer: answer.to_string(),
                seen: std::sync::Mutex::new(Vec::new()),
                resets: std::sync::Mutex::new(0),
            }
        }

        fn seen(&self) -> Vec<serde_json::Value> {
            self.seen.lock().unwrap_or_else(|e| e.into_inner()).clone()
        }

        fn resets(&self) -> usize {
            *self.resets.lock().unwrap_or_else(|e| e.into_inner())
        }
    }

    #[async_trait::async_trait]
    impl cog_core::Agent for RecordingEmployee {
        async fn prompt(&self, input: serde_json::Value) -> cog_core::SFResult<serde_json::Value> {
            self.seen
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(input);
            Ok(serde_json::json!({ "answer": self.answer }))
        }

        async fn start(&self) {}

        async fn snapshot(
            &self,
            _task_id: String,
        ) -> cog_core::SFResult<cog_core::AgentCheckpoint> {
            unimplemented!("这段测试不读检查点")
        }

        async fn restore(&self, _snapshot: &cog_core::AgentCheckpoint) -> cog_core::SFResult<()> {
            unimplemented!("这段测试不恢复检查点")
        }

        async fn continue_(
            &self,
            _input: serde_json::Value,
        ) -> cog_core::SFResult<serde_json::Value> {
            unimplemented!("这段测试只走一次性接活")
        }

        async fn steer(&self, _instruction: String) -> cog_core::SFResult<()> {
            unimplemented!()
        }

        async fn abort(&self) -> cog_core::SFResult<()> {
            unreachable!()
        }

        async fn reset(&self) -> cog_core::SFResult<()> {
            let mut resets = self.resets.lock().unwrap_or_else(|e| e.into_inner());
            *resets += 1;
            Ok(())
        }

        async fn state(&self) -> cog_core::SFResult<cog_core::AgentState> {
            Ok(cog_core::AgentState::Idle)
        }

        async fn wait_for_idle(&self) -> cog_core::SFResult<()> {
            Ok(())
        }

        async fn restore_from_id(&self, _checkpoint_id: &str) -> cog_core::SFResult<()> {
            unimplemented!()
        }

        fn subscribe(&self) -> tokio::sync::broadcast::Receiver<cog_core::AgentEvent> {
            let (_tx, rx) = tokio::sync::broadcast::channel(1);
            rx
        }

        async fn chat_stream(
            &self,
            _messages: &[cog_core::Message],
            _options: &cog_core::ChatOptions,
        ) -> cog_core::SFResult<cog_core::AssistantMessageEventStream> {
            unimplemented!("接活的员工走自己的运行循环，不在这里回话")
        }

        async fn complete_stream(
            &self,
            _prompt: &str,
            _options: &cog_core::CompleteOptions,
        ) -> cog_core::SFResult<cog_core::AssistantMessageEventStream> {
            unimplemented!()
        }

        async fn read_board(
            &self,
            _task_id: &str,
            _field: &str,
        ) -> cog_core::SFResult<Option<String>> {
            Ok(None)
        }

        async fn write_board(
            &self,
            _task_id: &str,
            _field: &str,
            _value: &str,
        ) -> cog_core::SFResult<()> {
            Ok(())
        }

        async fn receive_message(&self, _msg: cog_core::InboxMessage) -> cog_core::SFResult<()> {
            Ok(())
        }
    }

    /// 一张写死的名册。`create_agent` 交给第一个员工——这两条测试要的是
    /// 「派给谁」与「派活本身」，不是建员工。
    pub(super) struct RosterManager {
        roster: Vec<(String, std::sync::Arc<dyn cog_core::Agent>)>,
        /// 名册上为正某件任务现起的对象：id → 它正在做的那件任务。
        owned: Vec<(String, String)>,
    }

    impl RosterManager {
        pub(super) fn new(roster: Vec<(String, std::sync::Arc<dyn cog_core::Agent>)>) -> Self {
            Self {
                roster,
                owned: Vec::new(),
            }
        }

        /// 把名册上的某个人标成为一件任务现起的，而不是常驻员工。
        fn with_task_owner(mut self, agent_id: &str, task_id: &str) -> Self {
            self.owned.push((agent_id.to_string(), task_id.to_string()));
            self
        }

        fn owner_of(&self, agent_id: &str) -> Option<String> {
            self.owned
                .iter()
                .find(|(id, _)| id == agent_id)
                .map(|(_, task)| task.clone())
        }
    }

    #[async_trait::async_trait]
    impl cog_core::AgentManager for RosterManager {
        async fn create_agent(
            &self,
            _agent_id: &str,
            _role: &str,
            _llm: std::sync::Arc<dyn cog_core::LlmClient>,
            _task_id: Option<&str>,
        ) -> cog_core::SFResult<std::sync::Arc<dyn cog_core::Agent>> {
            self.roster
                .first()
                .map(|(_, agent)| agent.clone())
                .ok_or_else(|| cog_core::SFError::Agent("empty roster".into()))
        }

        async fn retire_task_agents(&self, _task_id: &str) -> cog_core::SFResult<usize> {
            Ok(0)
        }

        async fn dispatch(&self, _msg: cog_core::InboxMessage) -> cog_core::SFResult<()> {
            Ok(())
        }

        async fn list_workers(&self) -> cog_core::SFResult<Vec<cog_core::WorkerInfo>> {
            Ok(self
                .roster
                .iter()
                .map(|(id, _)| cog_core::WorkerInfo {
                    agent_id: id.clone(),
                    role: "employee".into(),
                    owner_task: self.owner_of(id),
                })
                .collect())
        }

        async fn shutdown(&self) -> cog_core::SFResult<()> {
            Ok(())
        }

        async fn get_agent(
            &self,
            agent_id: &str,
        ) -> cog_core::SFResult<Option<std::sync::Arc<dyn cog_core::Agent>>> {
            Ok(self
                .roster
                .iter()
                .find(|(id, _)| id == agent_id)
                .map(|(_, agent)| agent.clone()))
        }
    }

    fn work_item(id: &str, input: serde_json::Value) -> cog_core::Task {
        cog_core::Task::new(
            id,
            cog_core::TaskType::Custom(PLATFORM_AGENT_TASK.into()),
            input,
        )
    }

    /// 指名交给某个员工：活到的是他，别人手上没有，结果里记的也是他。
    ///
    /// 结果是**这个人**而不是分支名：写回任务行时「谁干的」就靠这一个字段，
    /// 写成 `platform_agent_task` 就只剩桌子、没了坐在桌前的人。
    #[tokio::test]
    async fn a_work_item_reaches_the_employee_it_names() {
        let luna = std::sync::Arc::new(RecordingEmployee::new("read it"));
        let max = std::sync::Arc::new(RecordingEmployee::new("grader"));
        let manager = std::sync::Arc::new(RosterManager::new(vec![
            ("squad:luna".to_string(), luna.clone()),
            ("squad:max".to_string(), max.clone()),
        ]));
        let executor = CollaborationExecutor::new().with_agent_manager(manager);

        let result = executor
            .execute_agent_task(&work_item(
                "work-1",
                serde_json::json!({"agent_id": "squad:max", "material": "a conversation"}),
            ))
            .await
            .expect("指名的人在名册上，这件活就要有人接");

        assert_eq!(result.metadata.executor_id, "agent:squad:max");
        assert_eq!(result.output["answer"], "grader");
        assert!(result.success);
        let seen = max.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(
            seen[0]["material"], "a conversation",
            "员工要读到这件活的材料，不是一件空活"
        );
        assert!(luna.seen().is_empty(), "点名的是 max，luna 不该接到");
    }

    /// 不指名时轮流派，而不是全给名册第一名。
    ///
    /// 只断言「有人接了」的话，把活永远派给第一个人的实现同样绿——而那是
    /// 一个人的队列挂了整张名册的招牌。
    #[tokio::test]
    async fn work_without_a_name_rotates_across_the_roster() {
        let luna = std::sync::Arc::new(RecordingEmployee::new("luna"));
        let max = std::sync::Arc::new(RecordingEmployee::new("max"));
        let manager = std::sync::Arc::new(RosterManager::new(vec![
            ("squad:luna".to_string(), luna.clone()),
            ("squad:max".to_string(), max.clone()),
        ]));
        let executor = CollaborationExecutor::new().with_agent_manager(manager);

        for n in 0..4 {
            executor
                .execute_agent_task(&work_item(
                    &format!("work-{n}"),
                    serde_json::json!({"material": n}),
                ))
                .await
                .expect("名册上有人，这件活就该有人接");
        }

        assert_eq!(luna.seen().len(), 2, "两轮下来 luna 该接两件");
        assert_eq!(max.seen().len(), 2, "两轮下来 max 该接两件");
    }

    /// 一行被谁认领，它产出的变更就署谁的名。
    ///
    /// 中间这个候选从前读的是 `task.agent_id`，那时它记的是「派给了谁」；接活
    /// 改成认领之后同一格记的是接过这条行的人，于是署名链不必再加候选，但要
    /// 有一条读数证明它读到的确实是认领写进去的那个名字——否则「认领者就是
    /// 责任人」在变更账和提交作者那两处仍然可以悄悄退回机器人。
    #[test]
    fn a_change_signs_as_the_employee_that_took_the_row() {
        let mut task = Task::new(
            "work-1",
            TaskType::Custom("probe".into()),
            serde_json::json!({}),
        );
        assert_eq!(
            CollaborationExecutor::producer_from(&task, None),
            None,
            "哪儿都没有名字时不署名，而不是编一个"
        );
        task.take_claim("E0455", chrono::Duration::seconds(300), chrono::Utc::now());
        assert_eq!(
            CollaborationExecutor::producer_from(&task, None),
            Some("E0455"),
            "认领写下的名字就是责任人，变更账要署他"
        );
        assert_eq!(
            CollaborationExecutor::producer_from(&task, Some("E0456")),
            Some("E0456"),
            "真正跑完它的那一位优先于行上写着的认领者"
        );
    }

    /// 能不能交改动由任务声明，不由任务类型。
    ///
    /// 这条用对话类任务做夹具：类型不是自进化，声明一打开就必须走到落地的
    /// 那条路。判据若还是 `is_self_evolution`，这段活能跑完、能说成功，而它
    /// 产出的改动一个字节也到不了 ChangeSink。
    #[test]
    fn a_task_that_declares_a_change_yields_one_whatever_its_type() {
        let mut chat = Task::new(
            "chat-1",
            TaskType::Custom("conversation".into()),
            serde_json::json!({}),
        );
        assert!(
            !CollaborationExecutor::yields_changes(&chat),
            "没说改树的活不该走抽取与落地"
        );
        chat.input[cog_core::types::task::INPUT_DECLARES_CHANGE] = serde_json::json!(true);
        assert!(
            CollaborationExecutor::yields_changes(&chat),
            "对话类任务声明了改树，结构上就该能走到抽取与落地"
        );

        let evolution = Task::new(
            "evo-1",
            TaskType::Custom("self_evolution".into()),
            serde_json::json!({}),
        );
        assert!(
            CollaborationExecutor::yields_changes(&evolution),
            "自进化的标记本身就是「产出一份变更」那句话"
        );
    }

    /// 接了活的人选定的拓扑压过按任务量出来的路由。
    ///
    /// 夹具故意用一句点名散文文件的话：量出来的路是捷径（Direct），所以这条
    /// 断言只在「负责人写的**先于**选择器」时成立——顺序倒过来，这段活仍然
    /// 能跑完，只是按了一个没让他做的决定组队。
    #[tokio::test]
    async fn the_claimants_choice_of_team_outranks_what_the_task_measures() {
        use crate::profile::{PgeMode, RouteStage};

        let executor = CollaborationExecutor::new();
        let goal = "fix the wording in `docs/quickstart.md`";
        let mut task = work_item("work-1", serde_json::json!({ "goal": goal }));
        task.input[INPUT_TEAM] = serde_json::json!("roundtable");
        let decision = executor
            .team_of(&task, goal)
            .await
            .expect("single graph has no topology choice to reject");
        assert_eq!(decision.mode, PgeMode::Pipeline);
        assert_eq!(decision.stage, RouteStage::SingleGraph);
    }

    /// 行上写没写拓扑都走同一条图。
    #[tokio::test]
    async fn a_row_that_declares_no_team_runs_on_the_single_graph() {
        use crate::profile::{PgeMode, RouteStage};

        let executor = CollaborationExecutor::new();
        let goal = "fix the wording in `docs/quickstart.md`";
        let task = work_item("work-1", serde_json::json!({ "goal": goal }));
        let decision = executor
            .team_of(&task, goal)
            .await
            .expect("没有声明不是错误");
        assert_eq!(decision.mode, PgeMode::Pipeline);
        assert_eq!(decision.stage, RouteStage::SingleGraph);
    }

    /// 旧任务行上的拓扑名不再改变执行图。
    #[tokio::test]
    async fn a_legacy_team_name_does_not_switch_the_graph() {
        use crate::profile::{PgeMode, RouteStage};

        let executor = CollaborationExecutor::new();
        let goal = "fix the wording in `docs/quickstart.md`";
        let mut task = work_item("work-1", serde_json::json!({ "goal": goal }));
        task.input[INPUT_TEAM] = serde_json::json!("debate");
        let decision = executor
            .team_of(&task, goal)
            .await
            .expect("single graph ignores the old team hint");
        assert_eq!(decision.mode, PgeMode::Pipeline);
        assert_eq!(decision.stage, RouteStage::SingleGraph);
    }

    /// 名册空的时候不假装干完了。
    ///
    /// 这条是给「工作台上一张空名册」准备的读数：活没被接走就要报错，
    /// 返回一个成功而空的答复会让场景侧以为写回已经发生。
    #[tokio::test]
    async fn an_empty_roster_is_an_error_rather_than_a_silent_empty_answer() {
        let executor = CollaborationExecutor::new()
            .with_agent_manager(std::sync::Arc::new(RosterManager::new(Vec::new())));

        let err = executor
            .execute_agent_task(&work_item("work-1", serde_json::json!({})))
            .await
            .expect_err("名册上一个人都没有，这件活接不了");
        assert!(err.to_string().contains("roster"), "{err}");
    }

    /// 为某件任务现起的对象不是员工，不能把无关的活交给它。
    ///
    /// 名册上两类东西混在一起：常驻员工，与正在做那件 DAG 任务时现起的
    /// 作战小队。后者手里有一段与这件活无关的对话，接过去要么排在它后面，
    /// 要么两边读到彼此的步骤。所以不指名的派活只从常驻的那几个里挑；如果
    /// 名册上全是临时的，宁可报错也不占用别人的小队。
    #[tokio::test]
    async fn a_worker_that_belongs_to_a_task_is_not_an_employee() {
        let borrowed = std::sync::Arc::new(RecordingEmployee::new("borrowed"));
        let luna = std::sync::Arc::new(RecordingEmployee::new("luna"));
        let manager = std::sync::Arc::new(
            RosterManager::new(vec![
                ("generator-for-task-9".to_string(), borrowed.clone()),
                ("squad:luna".to_string(), luna.clone()),
            ])
            .with_task_owner("generator-for-task-9", "task-9"),
        );
        let executor = CollaborationExecutor::new().with_agent_manager(manager);

        executor
            .execute_agent_task(&work_item("work-1", serde_json::json!({})))
            .await
            .expect("名册上有常驻员工，这件活就该有人接");
        assert!(borrowed.seen().is_empty(), "临时小队的对象不该接到这件活");
        assert_eq!(luna.seen().len(), 1, "接活的只能是常驻员工");

        // 只有临时对象时不算有员工：报错，而不是借一个人过来。
        let only_borrowed = std::sync::Arc::new(
            RosterManager::new(vec![(
                "generator-for-task-9".to_string(),
                std::sync::Arc::new(RecordingEmployee::new("borrowed"))
                    as std::sync::Arc<dyn cog_core::Agent>,
            )])
            .with_task_owner("generator-for-task-9", "task-9"),
        );
        let err = CollaborationExecutor::new()
            .with_agent_manager(only_borrowed)
            .execute_agent_task(&work_item("work-2", serde_json::json!({})))
            .await
            .expect_err("名册上只有为任务现起的对象，没有员工");
        assert!(err.to_string().contains("standing employee"), "{err}");
    }

    /// 每件活都从一段干净的对话开始。
    ///
    /// 员工是长的，活是短的：上一件活的材料与步骤留在对话里，这一轮模型就会
    /// 拿它们当上下文——多付一遍钱，判词还可能被上一件带偏。
    #[tokio::test]
    async fn a_work_item_starts_on_a_clean_conversation() {
        let luna = std::sync::Arc::new(RecordingEmployee::new("luna"));
        let executor = CollaborationExecutor::new().with_agent_manager(std::sync::Arc::new(
            RosterManager::new(vec![("squad:luna".to_string(), luna.clone())]),
        ));

        executor
            .execute_agent_task(&work_item("work-1", serde_json::json!({"material": "a"})))
            .await
            .expect("这件活该有人接");
        executor
            .execute_agent_task(&work_item("work-2", serde_json::json!({"material": "b"})))
            .await
            .expect("这件活该有人接");

        assert_eq!(luna.resets(), 2, "每件活开跑前都要清一次对话");
    }

    /// A planner draft becomes a writeback proposal and holds the planned
    /// tasks until the projection lands; without the writeback intake it is a
    /// named configuration failure rather than a silently skipped wait.
    #[tokio::test]
    async fn a_planner_design_doc_draft_submits_a_proposal_and_holds_the_tasks() {
        use cog_core::contract::event_doc_sync::{DocSyncFact, DocSyncService};
        use cog_core::contract::task_cells::{LedgerState, TaskCells};
        use std::sync::Mutex;

        #[derive(Default)]
        struct Objects(Mutex<std::collections::HashMap<String, Vec<u8>>>);
        #[async_trait]
        impl cog_core::ObjectBackend for Objects {
            async fn put(&self, key: &str, data: &[u8]) -> SFResult<String> {
                self.0
                    .lock()
                    .unwrap()
                    .insert(key.to_string(), data.to_vec());
                Ok(format!("memory://{key}"))
            }
            async fn get(&self, key: &str) -> SFResult<Option<Vec<u8>>> {
                Ok(self.0.lock().unwrap().get(key).cloned())
            }
            async fn delete(&self, key: &str) -> SFResult<()> {
                self.0.lock().unwrap().remove(key);
                Ok(())
            }
            async fn presign_url(&self, _key: &str, _expiry: u64) -> SFResult<String> {
                Ok(String::new())
            }
            async fn exists(&self, key: &str) -> SFResult<bool> {
                Ok(self.0.lock().unwrap().contains_key(key))
            }
            async fn list(&self, _prefix: Option<&str>) -> SFResult<Vec<String>> {
                Ok(self.0.lock().unwrap().keys().cloned().collect())
            }
        }

        #[derive(Clone)]
        struct Proposal {
            doc_path: String,
            content: String,
            base_rev: String,
            base_sha256: String,
            object_ref: String,
        }

        #[derive(Default)]
        struct Proposals(Mutex<Vec<Proposal>>);
        #[async_trait]
        impl DocSyncService for Proposals {
            async fn project_snapshot(
                &self,
                _agent_id: Option<&str>,
                _task_id: Option<&str>,
            ) -> SFResult<Vec<DocSyncFact>> {
                Ok(Vec::new())
            }
            async fn submit_design_writeback(
                &self,
                doc_path: &str,
                content: &str,
                base_rev: &str,
                base_sha256: &str,
                object_ref: &str,
                _agent_id: Option<&str>,
                task_id: Option<&str>,
            ) -> SFResult<Vec<DocSyncFact>> {
                self.0.lock().unwrap().push(Proposal {
                    doc_path: doc_path.to_string(),
                    content: content.to_string(),
                    base_rev: base_rev.to_string(),
                    base_sha256: base_sha256.to_string(),
                    object_ref: object_ref.to_string(),
                });
                Ok(vec![DocSyncFact {
                    action: "writeback_proposed".into(),
                    doc_path: doc_path.to_string(),
                    source_rev: None,
                    sha256: None,
                    base_rev: Some(base_rev.to_string()),
                    base_sha256: Some(base_sha256.to_string()),
                    proposed_sha256: Some(cog_core::contract::dataset::sha256_of(
                        content.as_bytes(),
                    )),
                    object_ref: Some(object_ref.to_string()),
                    commit: None,
                    wiki_path: None,
                    reason: None,
                    task_id: task_id.map(str::to_string),
                    agent_id: Some("planner".into()),
                }])
            }
            async fn submit_principle_writeback(
                &self,
                _doc_path: &str,
                _sealed_envelope: &[u8],
                _base_rev: &str,
                _base_sha256: &str,
                _object_ref: &str,
                _agent_id: Option<&str>,
                _task_id: Option<&str>,
            ) -> SFResult<Vec<DocSyncFact>> {
                Ok(Vec::new())
            }
        }

        let plan = crate::squad::pge::types::PlannerOutput {
            summary: "s".into(),
            plan: serde_json::json!({}),
            sub_tasks: Vec::new(),
            acceptance_criteria: Vec::new(),
            targets: Vec::new(),
            items: vec![TaskCells {
                id: "t1".into(),
                terminal: "done".into(),
                now: "todo".into(),
                gap: "missing".into(),
                state: LedgerState::Open,
            }],
            definition: Some("what done means".into()),
            design_doc_draft: Some(crate::squad::pge::types::DesignDocDraft {
                doc_path: "internal-docs/2026-12-23_draft.md".into(),
                content: "# Terminal\n\nthe finished world".into(),
                base_rev: String::new(),
                base_sha256: String::new(),
            }),
        };
        let run = crate::squad::PlanRunResult {
            plan,
            evaluation: crate::squad::pge::types::EvaluationResult {
                verdict: crate::squad::pge::types::Verdict::Pass,
                feedback: String::new(),
                score: Some(100),
                criteria: Vec::new(),
                details: None,
            },
        };
        let squad = crate::squad::SquadResult {
            squad_id: "s1".into(),
            success: true,
            result: Some(serde_json::to_value(&run).unwrap()),
            retry_count: 0,
            cause: None,
            error: None,
            pge_mode: crate::profile::PgeMode::PlanOnly,
            reflection: None,
        };
        let task = Task::new(
            "root-1",
            TaskType::Custom("decomposition".into()),
            serde_json::json!({}),
        );
        let mut tasks = vec![
            crate::collaboration_executor::CollaborationExecutor::task_spec_to_atomic(
                &crate::TaskSpec {
                    id: "t1".into(),
                    name: "t1".into(),
                    task_type: "generator".into(),
                    input: serde_json::json!({"goal": "g"}),
                    blocked_by: Vec::new(),
                    acceptance: vec!["done".into()],
                    delivers: None,
                },
            ),
        ];
        let objects = Arc::new(Objects::default());
        let proposals = Arc::new(Proposals::default());
        let executor = CollaborationExecutor::new()
            .with_object_backend(objects.clone())
            .with_doc_sync_service(proposals.clone());
        executor
            .submit_plan_design_doc_draft(&task, &mut tasks, &squad)
            .await
            .unwrap();
        let recorded = proposals.0.lock().unwrap().clone();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].doc_path, "internal-docs/2026-12-23_draft.md");
        assert_eq!(recorded[0].content, "# Terminal\n\nthe finished world");
        assert_eq!(recorded[0].base_rev, "absent");
        assert_eq!(
            recorded[0].base_sha256,
            cog_core::contract::dataset::sha256_of(b"")
        );
        assert_eq!(
            tasks[0].input["wait_reason"],
            "awaiting_design_doc_projection"
        );
        assert_eq!(
            tasks[0].input["wait_proposal"]["doc_path"],
            "internal-docs/2026-12-23_draft.md"
        );
        assert!(objects
            .0
            .lock()
            .unwrap()
            .contains_key(&recorded[0].object_ref));

        let no_service = CollaborationExecutor::new().with_object_backend(objects);
        let err = no_service
            .submit_plan_design_doc_draft(&task, &mut tasks, &squad)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("writeback intake"), "{err}");
    }

    #[test]
    fn design_doc_evidence_reads_the_completion_verdict_array() {
        let reference = cog_core::DesignDocRef {
            doc_path: "internal-docs/design.md".into(),
            source_rev: "rev1".into(),
            sha256: "a".repeat(64),
        };
        let mut task = Task::new(
            "task-doc",
            TaskType::Custom("change".into()),
            serde_json::json!({}),
        );
        task.design_docs.push(reference.clone());
        let output = serde_json::json!({
            "evaluation": {
                "details": [{
                    "id": "t1",
                    "ok": true,
                    "reason": "read it",
                    "design_docs_read": [reference.clone()]
                }]
            }
        });
        let evidence = CollaborationExecutor::design_doc_evidence(&task, &output)
            .expect("a matching cited reference must produce evidence");
        assert_eq!(
            evidence["verdict"][0]["doc_path"],
            "internal-docs/design.md"
        );

        let mut stale = reference;
        stale.source_rev = "old".into();
        let output = serde_json::json!({
            "evaluation": {
                "details": [{
                    "id": "t1",
                    "ok": true,
                    "reason": "read it",
                    "design_docs_read": [stale]
                }]
            }
        });
        assert!(CollaborationExecutor::design_doc_evidence(&task, &output).is_none());
    }

    /// 点名的人不在名册上时不要悄悄换人。
    ///
    /// 换人会把一件本该落到某人手上的活交给别人，而调用方从结果里看不出来：
    /// 任务栏上写着成功，某个人却没读到这件活。
    #[tokio::test]
    async fn work_naming_an_absent_employee_is_refused_not_handed_to_someone_else() {
        let luna = std::sync::Arc::new(RecordingEmployee::new("luna"));
        let executor = CollaborationExecutor::new().with_agent_manager(std::sync::Arc::new(
            RosterManager::new(vec![("squad:luna".to_string(), luna.clone())]),
        ));

        let err = executor
            .execute_agent_task(&work_item(
                "work-1",
                serde_json::json!({"agent_id": "squad:nobody"}),
            ))
            .await
            .expect_err("点名的人不在名册上");
        assert!(err.to_string().contains("squad:nobody"), "{err}");
        assert!(luna.seen().is_empty(), "点名的是别人，luna 不该接到");
    }
}
