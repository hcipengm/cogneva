use async_trait::async_trait;
use cog_core::{SFError, SFResult, Task, TaskResult, TaskResultMetadata, TaskType};
use std::sync::Arc;
use tracing::info;

use crate::{
    observable::ChangeYieldOutcome,
    profile::{PgeMode, RouteDecision, RouteStage},
    squad::{SquadConfig, SquadExecutor, SquadResult},
};

/// 任务行上「这支队伍怎么组」的那一格：由接活的人自己写。
///
/// 与验收判据同一层——两样都是接手的人对这件活的说法，而不是派单方替它做
/// 的决定。放在任务行上而不是 `SquadConfig` 里，是因为它必须随行过队列、
/// 过认领，被下一次运行原样读到。
pub const INPUT_TEAM: &str = "team";

/// 任务事实所在的工作区：任务行自己写明的优先，其次进程配置，最后才是默认
/// 工作区。三条执行路径共用这一处解析，避免一条带了真实工作区、另一条退回
/// `default` 而读到另一张任务图。
fn workspace_for(task: &Task) -> String {
    task.workspace_id
        .clone()
        .or_else(|| {
            std::env::var(cog_core::env::WORKSPACE_ID)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
        .unwrap_or_else(|| "default".to_string())
}

/// 一个拓扑名是不是一次原子运行真能选的模式。
///
/// 认不出或选不了时把「为什么」一并说清：写错名字的负责人要在**接活那一刻**
/// 就知道，而不是等这件活跑起来才在日志里看到一次默认路由。写侧（认领）与
/// 读侧（组队）都用这一个函数，两处各判一次的话，最先漂的是「哪些名字能写」。
pub fn declared_team(name: &str) -> SFResult<PgeMode> {
    let name = name.trim();
    match PgeMode::parse(name) {
        Some(mode) => Ok(mode),
        None => Err(SFError::Validation(format!(
            "unknown team {name:?}; the topologies are {:?}",
            PgeMode::ALL.map(|mode| mode.as_str())
        ))),
    }
}

/// [`cog_core::TaskExecutor`] implementation that routes tasks through
/// `SquadExecutor` on the single PGE execution graph for Agent-based collaboration.
pub struct CollaborationExecutor {
    agent_manager: Option<Arc<dyn cog_core::AgentManager>>,
    llm_provider: Option<Arc<dyn cog_core::LlmClient>>,
    hook_engine: Option<Arc<dyn cog_core::HookEngine>>,
    squad_reflection: Option<Arc<dyn cog_core::SquadReflection>>,
    knowledge_backend: Option<Arc<dyn cog_core::KnowledgeBackend>>,
    change_sinks: Vec<Arc<dyn cog_core::ChangeSink>>,
    reflection_engine: Option<Arc<dyn cog_core::ReflectionEngine>>,
    self_review: Option<cog_core::SelfReviewConfig>,
    pge_schemas: Option<std::collections::HashMap<String, serde_json::Value>>,
    skill_registry: Option<Arc<dyn cog_core::ExternalSkillRegistry>>,
    state_backend: Option<Arc<dyn cog_core::StateBackend>>,
    intent_reader: Option<Arc<dyn cog_core::IntentReader>>,
    intent_events: Option<Arc<dyn cog_core::EventStore>>,
    /// 正文载体：PGE harvest 的最终 diff 写这里，事件只带指针。
    body_store: Option<Arc<dyn cog_core::BodyStore>>,
    /// 外部验收事实的入口（告警集合、GitHub CI 等）。由持有事实的 crate
    /// 实现并发布；协作执行器只消费 core 契约，不依赖任何业务 crate。
    task_verification: Option<Arc<dyn cog_core::contract::verification::TaskVerificationRegistry>>,
    /// 命令型验收使用的沙箱后端。
    sandbox_backend: Option<Arc<dyn cog_core::SandboxBackend>>,
    /// Ralph Loop 预算与停滞窗口（配置面 `ralph` 段；None = 默认）。
    ralph: Option<crate::squad::ralph::RalphLoopConfig>,
    /// 局部修复预算（配置面 `pge` 段；None = [`crate::DEFAULT_LOCAL_REPAIR_MAX`]）。
    local_repair_max: Option<u32>,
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

/// 这条行自己写着的 agent id，如果有的话。
///
/// 行上点名的人优先，其次读提交方在 `input.agent_id` 里点名的人。空串与纯空白
/// 不算名字——那不是「某个 agent」，是一次没填完的字段。
fn named_agent(task: &Task) -> Option<&str> {
    task.agent_id
        .as_deref()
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
            squad_reflection: None,
            knowledge_backend: None,
            change_sinks: Vec::new(),
            reflection_engine: None,
            self_review: None,
            pge_schemas: None,
            skill_registry: None,
            state_backend: None,
            intent_reader: None,
            intent_events: None,
            body_store: None,
            task_verification: None,
            sandbox_backend: None,
            ralph: None,
            local_repair_max: None,
            pause_gate: None,
            terminal_revisions: None,
            round_events: None,
            principle_ledger: None,
            change_ledger: None,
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
    /// Attach a squad-level reflection engine.
    pub fn with_squad_reflection(mut self, reflection: Arc<dyn cog_core::SquadReflection>) -> Self {
        self.squad_reflection = Some(reflection);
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

    /// 接上正文载体：PGE 工作树 harvest 的最终 diff 写这里，事件流带着指针。
    pub fn with_body_store(mut self, bodies: Arc<dyn cog_core::BodyStore>) -> Self {
        self.body_store = Some(bodies);
        self
    }

    pub fn with_task_verification(
        mut self,
        verification: Arc<dyn cog_core::contract::verification::TaskVerificationRegistry>,
    ) -> Self {
        self.task_verification = Some(verification);
        self
    }

    pub fn with_sandbox_backend(mut self, sandbox: Arc<dyn cog_core::SandboxBackend>) -> Self {
        self.sandbox_backend = Some(sandbox);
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
impl cog_core::contract::work_item::WorkItemHandoff for CollaborationExecutor {
    async fn answer(
        &self,
        item: cog_core::contract::work_item::WorkItem,
    ) -> SFResult<cog_core::contract::work_item::WorkItemReceipt> {
        let Some(manager) = self.agent_manager.as_ref() else {
            return Err(SFError::Agent(
                "work-item handoff requires an agent manager".into(),
            ));
        };
        let (agent_id, agent) = self.employee_for_item(manager.as_ref(), &item).await?;
        crate::observable::global_observable().record_work_item_taken(&agent_id);
        let _taking = TakeNote::new(&self.live_takes, &agent_id);
        agent.reset().await?;
        let mut events = agent.subscribe();
        let started = std::time::Instant::now();
        let answer = agent.prompt_for_task(&item.id, item.input.clone()).await;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let answer = answer?;
        let mut run_events = Vec::new();
        loop {
            match events.try_recv() {
                Ok(event) => {
                    let end = matches!(event, cog_core::AgentEvent::AgentEnd { .. });
                    run_events.push(event);
                    if end {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
        let employee = self.employee_label(&agent_id).await;
        info!(
            work_item = %item.id,
            venue = item.venue.as_deref().unwrap_or("-"),
            agent_id = %agent_id,
            %employee,
            elapsed_ms,
            "work item answered"
        );
        Ok(cog_core::contract::work_item::WorkItemReceipt {
            id: item.id,
            worker: agent_id,
            answer,
            elapsed_ms,
            events: run_events,
        })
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
        match task.orchestration() {
            cog_core::TaskOrchestration::DirectEmployee => self.execute_direct_employee(task).await,
            cog_core::TaskOrchestration::Pge => self.execute_atomic_via_squad(task).await,
        }
    }

    /// 三格闭合、证据无损、验收可直接验证的任务直接交给常驻员工。
    ///
    /// 这里不按任务 kind 或场景名分流：只读 [`Task::orchestration`] 给出的事实
    /// 判据。员工仍走自己的通用运行循环，读正文载体里的完整证据、改真实 checkout；
    /// 执行器只负责取材、从工作树回收 diff 并交给已有的 `ChangeSink`。
    async fn execute_direct_employee(&self, task: &Task) -> SFResult<TaskResult> {
        use cog_core::contract::verification::{TaskVerificationState, TaskVerificationVerdict};

        let started = std::time::Instant::now();
        let backend = self.state_backend.as_ref().ok_or_else(|| {
            SFError::Agent(
                "direct employee execution requires a state backend for the single completion writer"
                    .into(),
            )
        })?;
        let bodies = self.body_store.as_ref().ok_or_else(|| {
            SFError::Agent(
                "direct employee execution requires a body store to read lossless evidence".into(),
            )
        })?;
        let workspace = workspace_for(task);

        // A submitted change remains the same work while its external acceptance
        // is still pending. Re-running the employee here would buy the same diff
        // twice and submit it again; only the verifier should run until the
        // acceptance fact changes.
        let prior = match task.completion_review() {
            Some(review) => Some(review.clone()),
            None => {
                backend
                    .latest_completion_review(&workspace, &task.id)
                    .await?
            }
        };
        let waiting_prior = prior
            .as_ref()
            .filter(|review| review.get("state").and_then(|v| v.as_str()) == Some("waiting"))
            .cloned();

        let agent_id: Option<String>;
        let answer: serde_json::Value;
        let mut change_ids: Vec<String>;
        let mut change_fingerprint: Option<String>;
        let executed_new_work: bool;

        if let Some(review) = waiting_prior {
            agent_id = review
                .get("agent_id")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            change_ids = review
                .get("change_ids")
                .and_then(|v| v.as_array())
                .map(|ids| {
                    ids.iter()
                        .filter_map(|id| id.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            change_fingerprint = review
                .get("change_fingerprint")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            answer = serde_json::json!(
                "the change was already submitted; this pass only rechecks external acceptance"
            );
            executed_new_work = false;
        } else {
            change_ids = Vec::new();
            change_fingerprint = None;
            let manager = self.agent_manager.as_ref().ok_or_else(|| {
                SFError::Agent("direct employee execution requires an agent manager".into())
            })?;
            let (selected_agent, agent) = self
                .standing_employee_for_task(manager.as_ref(), task)
                .await?;
            crate::observable::global_observable().record_work_item_taken(&selected_agent);
            let _taking = TakeNote::new(&self.live_takes, &selected_agent);

            let input = Self::direct_employee_input(task, bodies.as_ref()).await?;
            agent.reset().await?;
            answer = match agent.prompt_for_task(&task.id, input).await {
                Ok(answer) => answer,
                Err(error) => {
                    self.archive_direct_failure(task, &selected_agent, &error.to_string());
                    return Err(error);
                }
            };

            let diff = match agent.workspace_change(&task.id, &[]).await {
                Ok(diff) => diff.filter(|value| value.contains("diff --git")),
                Err(error) => {
                    let reason = format!(
                        "the direct employee's checkout could not be read after the run: {error}"
                    );
                    self.archive_direct_failure(task, &selected_agent, &reason);
                    return Err(SFError::Agent(reason));
                }
            };

            if let Some(content) = diff {
                let affected_files =
                    cog_core::parse_diff_affected_files(&content).map_err(|error| {
                        let reason =
                            format!("the direct employee left an unreadable diff: {error}");
                        self.archive_direct_failure(task, &selected_agent, &reason);
                        SFError::Agent(reason)
                    })?;
                if affected_files.is_empty() {
                    let reason = "the direct employee left a diff naming no files".to_string();
                    self.archive_direct_failure(task, &selected_agent, &reason);
                    return Err(SFError::Agent(reason));
                }
                if self.change_sinks.is_empty() {
                    let reason =
                        "the direct employee produced a change but no ChangeSink is configured"
                            .to_string();
                    self.archive_direct_failure(task, &selected_agent, &reason);
                    return Err(SFError::Agent(reason));
                }
                use sha2::{Digest, Sha256};
                change_fingerprint = Some(format!("{:x}", Sha256::digest(content.as_bytes())));
                let producer = Self::producer_from(task, Some(&selected_agent));
                let change = cog_core::GeneratedChange {
                    unit_of_work: Some(format!("task:{}", task.id)),
                    change_id: Self::change_id_for(&task.id, &content),
                    goal: task
                        .input
                        .get("goal")
                        .and_then(|value| value.as_str())
                        .unwrap_or(&task.id)
                        .to_string(),
                    content,
                    affected_files,
                    rationale: Some(answer.to_string()),
                    pge_mode: "direct_employee".into(),
                    self_review_score: None,
                    issue_number: task.input.get("issue_number").and_then(|v| v.as_u64()),
                    intent: task.evolution_intent(),
                    kind: task.evolution_kind().map(str::to_string),
                    producer: producer.map(str::to_string),
                };
                for sink in &self.change_sinks {
                    let artifact_id =
                        sink.submit_change(change.clone()).await.map_err(|error| {
                            let reason = format!(
                                "the direct employee's change could not be submitted: {error}"
                            );
                            self.archive_direct_failure(task, &selected_agent, &reason);
                            SFError::Agent(reason)
                        })?;
                    info!(task_id=%task.id, %artifact_id, "Submitted direct employee change");
                    change_ids.push(artifact_id);
                }
            }

            if task.requires_change() && change_ids.is_empty() {
                let reason =
                    "the task requires a change but the direct employee left the checkout untouched"
                        .to_string();
                self.archive_direct_failure(task, &selected_agent, &reason);
                return Err(SFError::Agent(reason));
            }
            agent_id = Some(selected_agent);
            executed_new_work = true;
        }

        let verification_spec = task
            .input
            .get(cog_core::INPUT_VERIFICATION)
            .cloned()
            .ok_or_else(|| {
                SFError::Validation("direct employee task has no verification criterion".into())
            })?;
        let actor = agent_id.as_deref().unwrap_or("direct-employee");
        let mut pending_environment_error = None;
        let verification = match self
            .verify_direct_task(task, &verification_spec, bodies.as_ref(), actor)
            .await
        {
            Ok(verification) => verification,
            Err(error) if error.is_environment_failure() => {
                pending_environment_error = Some(error);
                TaskVerificationVerdict {
                    state: TaskVerificationState::Waiting,
                    reason: pending_environment_error
                        .as_ref()
                        .map(ToString::to_string)
                        .unwrap_or_default(),
                    evidence: Vec::new(),
                    facts: serde_json::json!({"unavailable": true}),
                }
            }
            Err(error) => return Err(error),
        };
        let ok = verification.state == TaskVerificationState::Passed;
        let state_text = match verification.state {
            TaskVerificationState::Passed => "passed",
            TaskVerificationState::Waiting => "waiting",
            TaskVerificationState::Failed => "failed",
        };
        let reason = if ok {
            "the declared acceptance criterion is satisfied".to_string()
        } else if verification.reason.trim().is_empty() {
            "the declared acceptance criterion is not satisfied yet".to_string()
        } else {
            verification.reason.clone()
        };
        let gap = if ok {
            String::new()
        } else if verification.state == TaskVerificationState::Waiting {
            task.gap.clone()
        } else {
            reason.clone()
        };
        let now = if ok {
            task.terminal.clone()
        } else {
            task.now.clone()
        };
        let source = verification_spec
            .get("source")
            .and_then(|v| v.as_str())
            .filter(|source| !source.trim().is_empty())
            .or_else(|| {
                verification_spec
                    .get("mode")
                    .and_then(|v| v.as_str())
                    .filter(|mode| *mode == "command")
                    .map(|_| "command")
            })
            .unwrap_or("unknown");
        let mut verdict_json = serde_json::json!({
            "kind": "direct_employee",
            "state": state_text,
            "verdict": match verification.state {
                TaskVerificationState::Passed => "pass",
                TaskVerificationState::Waiting => "waiting",
                TaskVerificationState::Failed => "fail",
            },
            "ok": ok,
            "reason": reason,
            "task_id": task.id,
            "terminal_sha256": cog_core::contract::observable_surface::terminal_sha256(&task.terminal),
            "change_ids": change_ids,
            "agent_id": agent_id,
            "evidence": verification.evidence,
            "facts": verification.facts,
            "items": [{
                "id": source,
                "ok": ok,
                "reason": gap,
            }],
        });
        if let Some(fingerprint) = change_fingerprint.as_ref() {
            verdict_json["change_fingerprint"] = serde_json::json!(fingerprint);
        }

        backend
            .record_edit_completion(&workspace, &task.id, &now, &gap, ok, &verdict_json, actor)
            .await?;

        let result = TaskResult {
            success: true,
            output: serde_json::json!({
                "execution_result": {
                    "agent_id": agent_id,
                    "answer": answer,
                },
                "change_ids": change_ids,
                "completion_review": verdict_json,
                "verification_state": state_text,
            }),
            metadata: TaskResultMetadata::new("collaboration_direct_employee")
                .with_execution_time_ms(started.elapsed().as_millis() as u64),
        };
        if executed_new_work {
            self.archive_execution(task, &result);
        }
        if let Some(error) = pending_environment_error {
            return Err(error);
        }
        Ok(result)
    }

    async fn verify_direct_task(
        &self,
        task: &Task,
        spec: &serde_json::Value,
        bodies: &dyn cog_core::BodyStore,
        agent_id: &str,
    ) -> SFResult<cog_core::contract::verification::TaskVerificationVerdict> {
        use cog_core::contract::verification::{
            TaskVerificationEvidence, TaskVerificationRegistry, TaskVerificationVerdict,
        };

        match spec.get("mode").and_then(|v| v.as_str()) {
            Some("external") => {
                let registry: &Arc<dyn TaskVerificationRegistry> =
                    self.task_verification.as_ref().ok_or_else(|| {
                        SFError::Config(
                            "external task verification was requested but no verifier registry is published"
                                .into(),
                        )
                    })?;
                registry.verify(task).await
            }
            Some("command") => {
                let command = spec
                    .get("command")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|command| !command.is_empty())
                    .ok_or_else(|| {
                        SFError::Validation("command verification has no command".into())
                    })?;
                let sandbox = self.sandbox_backend.as_ref().ok_or_else(|| {
                    SFError::Config(
                        "command task verification was requested but no sandbox backend is published"
                            .into(),
                    )
                })?;
                let request = cog_core::SandboxRequest {
                    task_id: task.id.clone(),
                    agent_id: agent_id.to_string(),
                    payload: cog_core::SandboxPayload::Command {
                        command: command.to_string(),
                    },
                    input: serde_json::json!({
                        "task_id": task.id,
                        "workspace": workspace_for(task),
                    }),
                    limits: cog_core::ResourceLimits::default(),
                };
                let result = sandbox.execute(&request).await?;
                let exit_code = result.exit_code;
                let raw = serde_json::to_vec(&serde_json::json!({
                    "stdout": result.stdout,
                    "stderr": result.stderr,
                    "exit_code": exit_code,
                    "workdir": result.workdir,
                }))
                .map_err(SFError::Serialization)?;
                let body = cog_core::store_body(bodies, &raw).await?;
                let mut verdict = if exit_code == 0 {
                    TaskVerificationVerdict::passed("verification command exited 0")
                } else {
                    TaskVerificationVerdict::failed(format!(
                        "verification command exited with code {exit_code}"
                    ))
                };
                verdict.evidence.push(TaskVerificationEvidence {
                    source: "command".into(),
                    body,
                    subject: None,
                });
                verdict.facts = serde_json::json!({
                    "exit_code": exit_code,
                    "command": command,
                });
                Ok(verdict)
            }
            Some(other) => Err(SFError::Validation(format!(
                "unknown task verification mode {other:?}"
            ))),
            None => Err(SFError::Validation("task verification has no mode".into())),
        }
    }

    async fn standing_employee_for_task(
        &self,
        manager: &dyn cog_core::AgentManager,
        task: &Task,
    ) -> SFResult<(String, Arc<dyn cog_core::Agent>)> {
        let roster = manager.list_workers().await?;
        let agent_id = if let Some(id) = named_agent(task) {
            let standing = roster
                .iter()
                .any(|worker| worker.agent_id == id && worker.owner_task.is_none());
            if !standing {
                return Err(SFError::Agent(format!(
                    "the direct employee {id} named by the task is not a standing worker"
                )));
            }
            id.to_string()
        } else {
            self.pick_standing_worker(manager)
                .await
                .filter(|id| roster.iter().any(|worker| worker.agent_id == *id))
                .ok_or_else(|| {
                    SFError::Agent("no standing employee is on the roster to take the task".into())
                })?
        };
        let agent = manager.get_agent(&agent_id).await?.ok_or_else(|| {
            SFError::Agent(format!(
                "the standing employee {agent_id} who was picked to take the task is no longer on the roster"
            ))
        })?;
        Ok((agent_id, agent))
    }

    async fn direct_employee_input(
        task: &Task,
        bodies: &dyn cog_core::BodyStore,
    ) -> SFResult<serde_json::Value> {
        let mut input = task.input.clone();
        if !input.is_object() {
            input = serde_json::json!({});
        }
        input["task_id"] = serde_json::json!(task.id);
        input[cog_core::INPUT_TASK_KIND] =
            serde_json::to_value(&task.task_type).unwrap_or_else(|_| serde_json::json!("unknown"));
        input["terminal"] = serde_json::json!(task.terminal);
        input["now"] = serde_json::json!(task.now);
        input["gap"] = serde_json::json!(task.gap);
        input["change_delivery"] = serde_json::json!(
            "在 checkout 里改文件即可；执行器会相对任务基线回收 diff 并交给 ChangeSink 提交，不要在 checkout 内自行 commit。"
        );

        let items = input
            .get(cog_core::INPUT_EVIDENCE)
            .and_then(|value| value.as_array())
            .cloned()
            .unwrap_or_default();
        let mut resolved = Vec::with_capacity(items.len());
        for item in items {
            let body_value = item.get("body").cloned().ok_or_else(|| {
                SFError::Validation("an evidence item has no body pointer".into())
            })?;
            let reference: cog_core::BodyRef =
                serde_json::from_value(body_value.clone()).map_err(|error| {
                    SFError::Validation(format!("an evidence body pointer is malformed: {error}"))
                })?;
            let raw = bodies.read(reference.oid).await?;
            if raw.len() as u64 != reference.bytes {
                return Err(SFError::Validation(format!(
                    "evidence body {} has {} bytes, the pointer seals {}",
                    reference.oid,
                    raw.len(),
                    reference.bytes
                )));
            }
            use sha2::{Digest, Sha256};
            let actual = format!("{:x}", Sha256::digest(&raw));
            if actual != reference.sha256 {
                return Err(SFError::Validation(format!(
                    "evidence body {} has sha256 {actual}, the pointer seals {}",
                    reference.oid, reference.sha256
                )));
            }
            let content = match serde_json::from_slice(&raw) {
                Ok(value) => value,
                Err(_) => serde_json::Value::String(String::from_utf8(raw).map_err(|error| {
                    SFError::Validation(format!(
                        "evidence body {} is neither JSON nor UTF-8 text: {error}",
                        reference.oid
                    ))
                })?),
            };
            resolved.push(serde_json::json!({
                "source": item.get("source").cloned().unwrap_or(serde_json::Value::Null),
                "body": body_value,
                "content": content,
            }));
        }
        input[cog_core::INPUT_EVIDENCE] = serde_json::Value::Array(resolved);
        Ok(input)
    }

    fn archive_direct_failure(&self, task: &Task, agent_id: &str, reason: &str) {
        self.archive_execution(
            task,
            &TaskResult {
                success: false,
                output: serde_json::json!({ "agent_id": agent_id }),
                metadata: TaskResultMetadata::new("collaboration_direct_employee")
                    .with_feedback(reason),
            },
        );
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

    /// 把一件材料/判词活直接交给名册上的一位员工，拿回带署名与耗时的回执。
    ///
    /// 这里不建任务行、不进任务图：材料与判据都在 `item` 里，员工带的是循环与
    /// 工具。需要改世界的工作仍然走唯一 PGE 图。
    async fn employee_for_item(
        &self,
        manager: &dyn cog_core::AgentManager,
        item: &cog_core::contract::work_item::WorkItem,
    ) -> SFResult<(String, Arc<dyn cog_core::Agent>)> {
        if let Some(id) = item
            .input
            .get("agent_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            let agent = manager.get_agent(id).await?.ok_or_else(|| {
                SFError::Agent(format!(
                    "{}: environment_error: the work names employee {id}, who is not on the roster",
                    cog_core::contract::outcome::AGENT_UNAVAILABLE_PREFIX
                ))
            })?;
            return Ok((id.to_string(), agent));
        }
        let picked = self
            .pick_standing_worker(manager)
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

    /// 手头活最少的常驻员工；一样少时按游标轮流。
    async fn pick_standing_worker(&self, manager: &dyn cog_core::AgentManager) -> Option<String> {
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

    /// 这条活该交给谁：行上写了名字就是那个人（名册上得真有这个活对象）；
    /// 没写名字时挑手头活最少的常驻员工，一样少时按游标轮流。
    async fn claimant_for(
        &self,
        manager: &dyn cog_core::AgentManager,
        task: &Task,
    ) -> Option<String> {
        if let Some(id) = named_agent(task) {
            return match manager.get_agent(id).await {
                Ok(Some(_)) => Some(id.to_string()),
                Ok(None) => None,
                Err(_) => None,
            };
        }
        self.pick_standing_worker(manager).await
    }

    /// 这一次运行的产出要不要走抽取与落地那条路。
    ///
    /// 由实际产物决定：每次成功运行都去看它交回的变更件，有 diff 就交给
    /// ChangeSink；没有 diff 的运行在那一步自然落到「没有变更件」。
    fn yields_changes(_task: &Task) -> bool {
        true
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
        // 预算由调度器按失败原因花：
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

        let mut squad_executor = SquadExecutor::new().with_workspace_id(workspace_for(task));
        if let Some(ref llm) = self.llm_provider {
            squad_executor = squad_executor.with_llm_provider(llm.clone());
        }
        if let Some(ref manager) = self.agent_manager {
            squad_executor = squad_executor.with_agent_manager(manager.clone());
        }
        if let Some(ref hook) = self.hook_engine {
            squad_executor = squad_executor.with_hook_engine(hook.clone());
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
        if let Some(ref bodies) = self.body_store {
            squad_executor = squad_executor.with_body_store(bodies.clone());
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
                    is_self_evolution,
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

        // Extract any change the run produced and hand it to every ChangeSink
        // (fan-out). Whether a change exists is decided by the generated content,
        // not a declaration.
        let mut change_ids = Vec::new();
        if Self::yields_changes(task) {
            let outcome = if self.change_sinks.is_empty() {
                tracing::warn!(
                    task_id=%task.id,
                    "A successful run produced a change but no ChangeSink is configured, so any change it produces is dropped"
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
                        if task.is_self_evolution() {
                            tracing::warn!(
                                task_id=%task.id,
                                outcome=cause.as_str(),
                                "A run yielded no change artifact; nothing to land"
                            );
                        } else {
                            tracing::debug!(
                                task_id=%task.id,
                                outcome=cause.as_str(),
                                "a non-evolution run yielded no change artifact"
                            );
                        }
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
            if task.is_self_evolution() {
                crate::observable::global_observable()
                    .record_change_yield(outcome)
                    .await;
            }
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
        self.archive_execution(task, &task_result);
        Ok(task_result)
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

    /// The task input, plus the fields downstream actors read on a re-hosted task.
    fn goal_context(task: &Task) -> serde_json::Value {
        let mut context = task.input.clone();
        if !context.is_object() {
            context = serde_json::json!({});
        }
        // Design references live on Task and reach actors through request_half.
        // They are not copied back into the request context.
        if let Some(fields) = context.as_object_mut() {
            fields.remove("design_docs");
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
        let carried = task_carried_principles(task, audience);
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
                    if carried.is_empty() {
                        tracing::info!(
                            task_id = %task.id,
                            "no applicable principles: the task names no touch/scope paths"
                        );
                        return None;
                    }
                    (Vec::new(), Vec::new(), false)
                } else {
                    (paths, themes, false)
                }
            }
        };
        let mut rows: Vec<serde_json::Value> = Vec::new();
        if let Some(ledger) = self.principle_ledger.as_ref() {
            // No fixed per-task cap: the ledger returns every principle whose
            // declared fields match. A cap was a chosen number, not a measured
            // capacity; when the set is too large for the window the batch must be
            // split, never silently truncated.
            let unbounded = i64::MAX as usize;
            match ledger
                .select_principles(&paths, &themes, include_cross_cutting, unbounded)
                .await
            {
                Ok(ledger_rows) => {
                    for row in ledger_rows {
                        match serde_json::to_value(&row) {
                            Ok(value) => rows.push(value),
                            Err(e) => tracing::warn!(
                                task_id = %task.id,
                                error = %e,
                                "principle row did not serialize"
                            ),
                        }
                    }
                    tracing::info!(
                        task_id = %task.id,
                        principles = rows.len(),
                        paths = ?paths,
                        themes = ?themes,
                        audience = audience.label(),
                        "matched every principle whose declared fields match; no truncation cap"
                    );
                }
                Err(e) => {
                    tracing::warn!(
                        task_id = %task.id,
                        error = %e,
                        "the principle account could not be read; falling back to the                          task-carried principles"
                    );
                }
            }
        } else if carried.is_empty() {
            tracing::info!(
                task_id = %task.id,
                "no applicable principles: the principle ledger is not wired in this process"
            );
            return None;
        }
        // A task may carry must-read principles explicitly. The ledger match
        // is the domain selection, not permission to discard what the submitter
        // marked binding; merge by slug so those rules always reach the actors.
        let rows = merge_carried_principles(rows, carried);
        if rows.is_empty() {
            tracing::info!(
                task_id = %task.id,
                paths = ?paths,
                themes = ?themes,
                audience = audience.label(),
                "no applicable principles: no declared field matches this task"
            );
            return None;
        }
        Some(serde_json::Value::Array(rows))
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
    /// The task id keeps the id traceable; the content digest keeps distinct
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
        executed_by
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .or_else(|| named_agent(task))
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

        let pipeline = if let Ok(pipeline) =
            serde_json::from_value::<crate::PgePipelineResult>(result_val.clone())
        {
            pipeline
        } else {
            // A payload this build cannot read is not a run that produced
            // nothing: the envelope it arrived in is what moved.
            return Err(ChangeYieldOutcome::PayloadUnreadable);
        };

        let Some(content) = pipeline
            .final_generation
            .content
            .as_str()
            .filter(|text| !text.trim().is_empty())
        else {
            return Err(ChangeYieldOutcome::NoArtifacts);
        };

        let affected_files = match cog_core::parse_diff_affected_files(content) {
            Ok(files) if !files.is_empty() => files,
            Ok(_) => return Err(ChangeYieldOutcome::NonChangeArtifacts),
            Err(e) => {
                tracing::warn!(
                    error=%e,
                    "Generated change content does not look like a valid unified diff"
                );
                return Err(ChangeYieldOutcome::NonChangeArtifacts);
            }
        };

        let change_id = Self::change_id_for(task_id, content);
        changes.push(cog_core::GeneratedChange {
            unit_of_work: Some(format!("task:{task_id}")),
            change_id,
            goal: goal.into(),
            content: content.to_string(),
            affected_files,
            rationale: None,
            pge_mode: pge_mode.into(),
            self_review_score: Self::extract_score(squad_result).map(|s| s as f32),
            issue_number,
            intent: class.intent,
            kind: class.kind.map(str::to_string),
            producer: producer.map(str::to_string),
        });

        Ok(changes)
    }

    fn extract_score(squad_result: &crate::squad::SquadResult) -> Option<f64> {
        if let Some(result_val) = Self::pge_payload(squad_result) {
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
fn task_carried_principles(task: &Task, audience: PrincipleAudience) -> Vec<serde_json::Value> {
    let key = match audience {
        PrincipleAudience::Planner => {
            let planner = task.input.get(cog_core::INPUT_PLANNER_PRINCIPLES);
            if planner.is_some_and(serde_json::Value::is_array) {
                cog_core::INPUT_PLANNER_PRINCIPLES
            } else {
                cog_core::INPUT_PRINCIPLES
            }
        }
        PrincipleAudience::Generator => cog_core::INPUT_PRINCIPLES,
    };
    task.input
        .get(key)
        .and_then(serde_json::Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter(|row| {
                    row.get("slug")
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|slug| !slug.trim().is_empty())
                        && row
                            .get("statement")
                            .or_else(|| row.get("lead"))
                            .and_then(serde_json::Value::as_str)
                            .is_some_and(|text| !text.trim().is_empty())
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn merge_carried_principles(
    mut rows: Vec<serde_json::Value>,
    carried: Vec<serde_json::Value>,
) -> Vec<serde_json::Value> {
    for row in carried {
        let slug = row.get("slug").and_then(serde_json::Value::as_str);
        if slug.is_some_and(|s| {
            rows.iter()
                .any(|existing| existing.get("slug").and_then(serde_json::Value::as_str) == Some(s))
        }) {
            continue;
        }
        rows.push(row);
    }
    rows.sort_by_key(|row| {
        row.get("slug")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string()
    });
    rows
}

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
    for key in ["scope", "named_files", "touches"] {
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
    use super::{named_agent, CollaborationExecutor, ProducerClass};
    use cog_core::{Task, TaskType};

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

    /// 任务行自己的 agent id 就是唯一执行者身份：活认领先，输入点名兜底；
    /// 待接行上的旧 `agent_id` 不是活认领，不能拿来署名。
    #[test]
    fn the_named_agent_comes_from_the_claim_then_the_input() {
        let mut task = Task::new(
            "t-seat",
            TaskType::Generator,
            serde_json::json!({ "agent_id": cog_core::agent_id_for("t-seat", "planner") }),
        );
        let seat = cog_core::agent_id_for("t-seat", "planner");
        assert_eq!(named_agent(&task), Some(seat.as_str()));

        task.input = serde_json::json!({});
        assert_eq!(named_agent(&task), None);

        task.status = cog_core::TaskStatus::Running;
        task.agent_id = Some("E0455".into());
        assert_eq!(named_agent(&task), Some("E0455"));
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
    }

    fn squad_failure(reason: Option<&str>) -> crate::squad::SquadResult {
        crate::squad::SquadResult {
            squad_id: "squad-1".into(),
            success: false,
            result: None,
            cause: None,
            error: reason.map(str::to_string),
            pge_mode: crate::profile::PgeMode::Pipeline,
            reflection: None,
        }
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

    /// `goal_context` 是请求上下文，不是第二条任务定义；设计文档副本到这里为止。
    #[test]
    fn goal_context_does_not_carry_a_design_docs_copy() {
        let mut task = Task::new(
            "gw-docs",
            TaskType::DagNode,
            serde_json::json!({
                "goal": "read the canonical docs",
                "design_docs": [{
                    "doc_path": "internal-docs/stale.md",
                    "source_rev": "rev-1",
                    "sha256": "a".repeat(64),
                }],
            }),
        );
        task.design_docs.push(cog_core::DesignDocRef {
            doc_path: "internal-docs/canonical.md".into(),
            source_rev: "rev-1".into(),
            sha256: "b".repeat(64),
        });

        let context = CollaborationExecutor::goal_context(&task);
        assert!(context.get("design_docs").is_none());
        assert_eq!(
            context["goal"],
            serde_json::json!("read the canonical docs")
        );
    }

    fn roundtable_squad_result(diff: &str) -> crate::squad::SquadResult {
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
                item_touches: Default::default(),
            },
            final_generation: GeneratorOutput {
                content: serde_json::Value::String(diff.to_string()),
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
        let diff = "--- a/crates/cog-core/src/lib.rs\n\
                    +++ b/crates/cog-core/src/lib.rs\n\
                    @@ -1 +1 @@\n\
                    -old\n\
                    +new\n";
        let squad_result = roundtable_squad_result(diff);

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
        let diff = "--- a/crates/cog-core/src/lib.rs\n\
                    +++ b/crates/cog-core/src/lib.rs\n\
                    @@ -1 +1 @@\n\
                    -old\n\
                    +new\n";
        let squad_result = roundtable_squad_result(diff);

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
        let diff = "--- a/crates/cog-core/src/lib.rs\n\
                    +++ b/crates/cog-core/src/lib.rs\n\
                    @@ -1 +1 @@\n\
                    -old\n\
                    +new\n";
        let squad_result = roundtable_squad_result(diff);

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
        let squad_result = roundtable_squad_result("");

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
        assert!(
            planner_paths.contains(&"crates/cog-collaboration/src/actors/planner.rs".to_string())
        );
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
    use cog_core::contract::work_item::WorkItemHandoff as _;
    use cog_core::TaskExecutor as _;

    /// 只答 `prompt` 的员工：`prompt_for_task` 的默认实现会转到这里，
    /// 所以「活有没有到这个人手上」与「他读到的是什么」都能在这里读到。
    pub(super) struct RecordingEmployee {
        answer: String,
        change: Option<String>,
        seen: std::sync::Mutex<Vec<serde_json::Value>>,
        /// 每次接活前被要求清空对话的次数，按发生顺序与前缀记。
        resets: std::sync::Mutex<usize>,
    }

    impl RecordingEmployee {
        pub(super) fn new(answer: &str) -> Self {
            Self {
                answer: answer.to_string(),
                change: None,
                seen: std::sync::Mutex::new(Vec::new()),
                resets: std::sync::Mutex::new(0),
            }
        }

        pub(super) fn with_change(mut self, change: &str) -> Self {
            self.change = Some(change.to_string());
            self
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

        async fn workspace_change(
            &self,
            _task_id: &str,
            _exclude: &[String],
        ) -> cog_core::SFResult<Option<String>> {
            Ok(self.change.clone())
        }

        async fn state(&self) -> cog_core::SFResult<cog_core::AgentState> {
            Ok(cog_core::AgentState::Idle)
        }

        async fn wait_for_idle(&self) -> cog_core::SFResult<()> {
            Ok(())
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
        cog_core::Task::new(id, cog_core::TaskType::Custom("work".into()), input)
    }

    fn handoff_item(id: &str, input: serde_json::Value) -> cog_core::contract::work_item::WorkItem {
        cog_core::contract::work_item::WorkItem::new(id, input)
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
            .answer(handoff_item(
                "work-1",
                serde_json::json!({"agent_id": "squad:max", "material": "a conversation"}),
            ))
            .await
            .expect("指名的人在名册上，这件活就要有人接");

        assert_eq!(result.worker, "squad:max");
        assert_eq!(result.answer["answer"], "grader");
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
                .answer(handoff_item(
                    &format!("work-{n}"),
                    serde_json::json!({"material": n}),
                ))
                .await
                .expect("名册上有人，这件活就该有人接");
        }

        assert_eq!(luna.seen().len(), 2, "两轮下来 luna 该接两件");
        assert_eq!(max.seen().len(), 2, "两轮下来 max 该接两件");
    }

    /// 一行派给了谁，它产出的变更就署谁的名。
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
        task.agent_id = Some("E0455".into());
        assert_eq!(
            CollaborationExecutor::producer_from(&task, None),
            Some("E0455"),
            "派工写下的员工就是责任人，变更账要署他"
        );
        assert_eq!(
            CollaborationExecutor::producer_from(&task, Some("E0456")),
            Some("E0456"),
            "真正跑完它的那一位优先于行上写着的员工"
        );

        let seat = cog_core::agent_id_for("work-seat", "generator");
        let mut seat_only = Task::new(
            "work-seat",
            TaskType::Custom("probe".into()),
            serde_json::json!({"agent_id": seat}),
        );
        seat_only.status = cog_core::TaskStatus::Running;
        seat_only.agent_id = Some(seat.clone());
        assert_eq!(
            CollaborationExecutor::producer_from(&seat_only, None),
            Some(seat.as_str()),
            "each task-scoped agent id is its own employee identity and signs its own work"
        );
        assert_eq!(
            CollaborationExecutor::producer_from(&seat_only, Some(&seat)),
            Some(seat.as_str()),
            "the executor's agent id signs when it is the named agent"
        );
    }

    /// 任何成功运行都去尝试抽取实际产物，由产物里有 diff 决定是否落地。
    #[test]
    fn a_successful_run_is_always_checked_for_a_change_artifact() {
        let chat = Task::new(
            "chat-1",
            TaskType::Custom("conversation".into()),
            serde_json::json!({}),
        );
        assert!(CollaborationExecutor::yields_changes(&chat));

        let evolution = Task::new(
            "evo-1",
            TaskType::Custom("self_evolution".into()),
            serde_json::json!({}),
        );
        assert!(CollaborationExecutor::yields_changes(&evolution));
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
            .answer(handoff_item("work-1", serde_json::json!({})))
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
            .answer(handoff_item("work-1", serde_json::json!({})))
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
            .answer(handoff_item("work-2", serde_json::json!({})))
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
            .answer(handoff_item("work-1", serde_json::json!({"material": "a"})))
            .await
            .expect("这件活该有人接");
        executor
            .answer(handoff_item("work-2", serde_json::json!({"material": "b"})))
            .await
            .expect("这件活该有人接");

        assert_eq!(luna.resets(), 2, "每件活开跑前都要清一次对话");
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
            .answer(handoff_item(
                "work-1",
                serde_json::json!({"agent_id": "squad:nobody"}),
            ))
            .await
            .expect_err("点名的人不在名册上");
        assert!(err.to_string().contains("squad:nobody"), "{err}");
        assert!(luna.seen().is_empty(), "点名的是别人，luna 不该接到");
    }
    #[test]
    fn carried_must_read_principles_survive_ledger_selection() {
        let ledger = vec![serde_json::json!({"slug": "domain_a", "statement": "rule a"})];
        let carried = vec![
            serde_json::json!({"slug": "domain_a", "statement": "duplicate"}),
            serde_json::json!({"slug": "must_read", "statement": "binding"}),
        ];
        let merged = merge_carried_principles(ledger, carried);
        let slugs: Vec<_> = merged
            .iter()
            .map(|row| row["slug"].as_str().unwrap())
            .collect();
        assert_eq!(slugs, vec!["domain_a", "must_read"]);
        assert_eq!(merged[0]["statement"], "rule a");
    }

    #[derive(Clone, Default)]
    struct DirectBodies {
        next: std::sync::Arc<std::sync::atomic::AtomicU32>,
        rows: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<u32, Vec<u8>>>>,
    }

    struct DirectBodyWriter {
        oid: u32,
        rows: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<u32, Vec<u8>>>>,
        buf: std::sync::Mutex<Vec<u8>>,
    }

    #[async_trait::async_trait]
    impl cog_core::BodyWriter for DirectBodyWriter {
        async fn write(&self, chunk: &[u8]) -> cog_core::SFResult<()> {
            self.buf.lock().unwrap().extend_from_slice(chunk);
            Ok(())
        }

        fn oid(&self) -> u32 {
            self.oid
        }

        async fn seal(&self) -> cog_core::SFResult<(String, u64)> {
            use sha2::{Digest, Sha256};
            let bytes = self.buf.lock().unwrap().clone();
            let len = bytes.len() as u64;
            let sha = format!("{:x}", Sha256::digest(&bytes));
            self.rows.lock().unwrap().insert(self.oid, bytes);
            Ok((sha, len))
        }

        async fn discard(&self) -> cog_core::SFResult<()> {
            Ok(())
        }
    }

    #[async_trait::async_trait]
    impl cog_core::BodyStore for DirectBodies {
        async fn open(&self) -> cog_core::SFResult<Box<dyn cog_core::BodyWriter>> {
            let oid = self.next.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            Ok(Box::new(DirectBodyWriter {
                oid,
                rows: self.rows.clone(),
                buf: std::sync::Mutex::new(Vec::new()),
            }))
        }

        async fn read(&self, oid: u32) -> cog_core::SFResult<Vec<u8>> {
            self.rows
                .lock()
                .unwrap()
                .get(&oid)
                .cloned()
                .ok_or_else(|| cog_core::SFError::Validation(format!("no memory body {oid}")))
        }
    }

    #[derive(Clone, Copy)]
    enum VerifierReply {
        Passed,
        Waiting,
        Unavailable,
    }

    struct StubVerifier {
        reply: VerifierReply,
        calls: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl cog_core::contract::verification::TaskVerificationRegistry for StubVerifier {
        async fn verify(
            &self,
            _task: &cog_core::Task,
        ) -> cog_core::SFResult<cog_core::contract::verification::TaskVerificationVerdict> {
            use cog_core::contract::verification::TaskVerificationVerdict;
            use std::sync::atomic::Ordering;

            self.calls.fetch_add(1, Ordering::SeqCst);
            match self.reply {
                VerifierReply::Passed => Ok(TaskVerificationVerdict::passed("green")),
                VerifierReply::Waiting => Ok(TaskVerificationVerdict::waiting("still red")),
                VerifierReply::Unavailable => Err(cog_core::SFError::Environment {
                    cause: cog_core::contract::outcome::FailureCause::ExternalFactUnavailable,
                    reason: "the CI source could not be read".into(),
                }),
            }
        }
    }

    #[derive(Debug, Default)]
    struct RecordingSink {
        submitted: std::sync::Mutex<Vec<cog_core::GeneratedChange>>,
    }

    #[async_trait::async_trait]
    impl cog_core::ChangeSink for RecordingSink {
        async fn submit_change(
            &self,
            change: cog_core::GeneratedChange,
        ) -> cog_core::SFResult<String> {
            let mut submitted = self.submitted.lock().unwrap();
            submitted.push(change);
            Ok(format!("change-{}", submitted.len()))
        }
    }

    async fn direct_employee_task(
        id: &str,
        bodies: &DirectBodies,
        requires_change: bool,
    ) -> cog_core::Task {
        let raw = serde_json::to_vec(&serde_json::json!({
            "log": "error: could not compile"
        }))
        .unwrap();
        let body = cog_core::store_body(bodies, &raw).await.unwrap();
        let mut task = cog_core::Task::new(
            id,
            cog_core::TaskType::Custom("ci_red".into()),
            serde_json::json!({
                "goal": "make CI green",
                (cog_core::INPUT_EVIDENCE): [{
                    "source": "github:ci",
                    "body": body,
                }],
                (cog_core::INPUT_VERIFICATION): {
                    "mode": "external",
                    "source": "github:ci",
                },
                (cog_core::INPUT_REQUIRES_CHANGE): requires_change,
            }),
        );
        task = task.with_cells("CI is green", "CI is red", "fix the failing check");
        task.workspace_id = Some("ws-test".into());
        task
    }

    #[tokio::test]
    async fn a_waiting_direct_employee_only_rechecks_its_external_acceptance() {
        use cog_core::StateBackend as _;

        let bodies = std::sync::Arc::new(DirectBodies::default());
        let task = direct_employee_task("direct-wait", bodies.as_ref(), false).await;
        let mut stored = task.clone();
        stored.result = Some(serde_json::json!({
            "completion_review": {
                "state": "waiting",
                "agent_id": "emp-1",
                "change_ids": ["change-42"],
                "change_fingerprint": "abc",
            }
        }));
        let state = std::sync::Arc::new(cog_test_support::MemoryStateBackend::new());
        state
            .dag_set_task("ws-test", &task.id, &stored)
            .await
            .unwrap();

        let employee = std::sync::Arc::new(RecordingEmployee::new("must not run"));
        let manager =
            std::sync::Arc::new(RosterManager::new(vec![("emp-1".into(), employee.clone())]));
        let verifier = std::sync::Arc::new(StubVerifier {
            reply: VerifierReply::Waiting,
            calls: std::sync::atomic::AtomicUsize::new(0),
        });
        let executor = CollaborationExecutor::new()
            .with_agent_manager(manager)
            .with_state_backend(state.clone())
            .with_body_store(bodies.clone() as std::sync::Arc<dyn cog_core::BodyStore>)
            .with_task_verification(verifier.clone());

        let result = executor
            .execute(&task)
            .await
            .expect("waiting is a valid direct-employee outcome");

        assert!(
            employee.seen().is_empty(),
            "rechecking acceptance must not rerun the employee"
        );
        assert_eq!(employee.resets(), 0, "no reset without new work");
        assert_eq!(verifier.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            result.output["change_ids"],
            serde_json::json!(["change-42"])
        );
        let stored = state
            .dag_get_task("ws-test", &task.id)
            .await
            .unwrap()
            .expect("the task stays in the graph");
        assert_eq!(stored.gap, task.gap, "waiting keeps the work owned");
        let review = stored.completion_review().expect("completion review");
        assert_eq!(review["state"], "waiting");
        assert_eq!(review["change_ids"], serde_json::json!(["change-42"]));
    }

    #[tokio::test]
    async fn a_verification_outage_keeps_the_direct_task_owned() {
        use cog_core::StateBackend as _;

        let bodies = std::sync::Arc::new(DirectBodies::default());
        let task = direct_employee_task("direct-outage", bodies.as_ref(), false).await;
        let state = std::sync::Arc::new(cog_test_support::MemoryStateBackend::new());
        state
            .dag_set_task("ws-test", &task.id, &task)
            .await
            .unwrap();

        let employee = std::sync::Arc::new(RecordingEmployee::new("tried"));
        let manager =
            std::sync::Arc::new(RosterManager::new(vec![("emp-1".into(), employee.clone())]));
        let verifier = std::sync::Arc::new(StubVerifier {
            reply: VerifierReply::Unavailable,
            calls: std::sync::atomic::AtomicUsize::new(0),
        });
        let executor = CollaborationExecutor::new()
            .with_agent_manager(manager)
            .with_state_backend(state.clone())
            .with_body_store(bodies.clone() as std::sync::Arc<dyn cog_core::BodyStore>)
            .with_task_verification(verifier.clone());

        let error = executor
            .execute(&task)
            .await
            .expect_err("a source outage is not an acceptance verdict");
        assert!(error.is_environment_failure(), "{error}");
        assert_eq!(employee.seen().len(), 1);
        let seen = employee.seen();
        assert_eq!(
            seen[0]["evidence"][0]["content"]["log"], "error: could not compile",
            "the employee reads the decoded evidence, not only the body pointer"
        );
        assert!(
            seen[0]["change_delivery"]
                .as_str()
                .is_some_and(|text| text.contains("ChangeSink")),
            "the direct employee is told not to commit because the executor delivers its diff"
        );
        let stored = state
            .dag_get_task("ws-test", &task.id)
            .await
            .unwrap()
            .expect("the task stays in the graph");
        assert_eq!(stored.gap, task.gap, "an outage must not close the task");
        assert_eq!(
            stored.completion_review().unwrap()["state"],
            "waiting",
            "the single writer leaves the work owned"
        );
    }

    #[tokio::test]
    async fn a_change_requiring_direct_task_without_a_diff_fails() {
        use cog_core::StateBackend as _;

        let bodies = std::sync::Arc::new(DirectBodies::default());
        let task = direct_employee_task("direct-no-diff", bodies.as_ref(), true).await;
        let state = std::sync::Arc::new(cog_test_support::MemoryStateBackend::new());
        state
            .dag_set_task("ws-test", &task.id, &task)
            .await
            .unwrap();

        let employee = std::sync::Arc::new(RecordingEmployee::new("nothing changed"));
        let manager =
            std::sync::Arc::new(RosterManager::new(vec![("emp-1".into(), employee.clone())]));
        let verifier = std::sync::Arc::new(StubVerifier {
            reply: VerifierReply::Passed,
            calls: std::sync::atomic::AtomicUsize::new(0),
        });
        let sink = std::sync::Arc::new(RecordingSink::default());
        let executor = CollaborationExecutor::new()
            .with_agent_manager(manager)
            .with_state_backend(state)
            .with_body_store(bodies as std::sync::Arc<dyn cog_core::BodyStore>)
            .with_task_verification(verifier.clone())
            .with_change_sink(sink.clone() as std::sync::Arc<dyn cog_core::ChangeSink>);

        let error = executor
            .execute(&task)
            .await
            .expect_err("requires_change cannot pass on an untouched checkout");
        assert!(error.to_string().contains("requires a change"), "{error}");
        assert_eq!(
            verifier.calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "acceptance must not be read before a required change exists"
        );
        assert!(sink.submitted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_direct_employee_diff_is_submitted_and_closes_on_passed_acceptance() {
        use cog_core::StateBackend as _;

        let diff = "diff --git a/src/lib.rs b/src/lib.rs\n\
                    --- a/src/lib.rs\n\
                    +++ b/src/lib.rs\n\
                    @@ -1 +1 @@\n\
                    -old\n\
                    +new\n";
        let bodies = std::sync::Arc::new(DirectBodies::default());
        let task = direct_employee_task("direct-change", bodies.as_ref(), true).await;
        let state = std::sync::Arc::new(cog_test_support::MemoryStateBackend::new());
        state
            .dag_set_task("ws-test", &task.id, &task)
            .await
            .unwrap();

        let employee = std::sync::Arc::new(RecordingEmployee::new("fixed").with_change(diff));
        let manager =
            std::sync::Arc::new(RosterManager::new(vec![("emp-1".into(), employee.clone())]));
        let verifier = std::sync::Arc::new(StubVerifier {
            reply: VerifierReply::Passed,
            calls: std::sync::atomic::AtomicUsize::new(0),
        });
        let sink = std::sync::Arc::new(RecordingSink::default());
        let executor = CollaborationExecutor::new()
            .with_agent_manager(manager)
            .with_state_backend(state.clone())
            .with_body_store(bodies as std::sync::Arc<dyn cog_core::BodyStore>)
            .with_task_verification(verifier.clone())
            .with_change_sink(sink.clone() as std::sync::Arc<dyn cog_core::ChangeSink>);

        let result = executor.execute(&task).await.expect("the change passes");

        assert_eq!(result.output["change_ids"], serde_json::json!(["change-1"]));
        let submitted = sink.submitted.lock().unwrap().clone();
        assert_eq!(submitted.len(), 1);
        assert_eq!(submitted[0].pge_mode, "direct_employee");
        assert_eq!(submitted[0].affected_files, vec!["src/lib.rs"]);
        assert_eq!(submitted[0].producer.as_deref(), Some("emp-1"));

        let stored = state
            .dag_get_task("ws-test", &task.id)
            .await
            .unwrap()
            .expect("the task stays in the graph");
        assert!(
            stored.gap.is_empty(),
            "passed acceptance clears the gap through the single writer"
        );
        let review = stored.completion_review().expect("completion review");
        assert_eq!(review["state"], "passed");
        assert!(review["change_fingerprint"].as_str().is_some());
        assert_eq!(verifier.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
