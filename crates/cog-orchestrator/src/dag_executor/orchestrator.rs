//! DAG 执行器编排核心：任务状态、依赖推进与自修复都在这里汇合。
use cog_core::contract::outcome::FailureCause;
use cog_core::{SFError, SFResult, Task, TaskCancellation, TaskStatus, UpstreamFailure};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::sync::{broadcast, RwLock};

/// Loop name reported through the background-loop liveness family.
pub const ARCHIVE_LOOP: &str = "orchestrator_task_archive";

/// Mutable state protected by a RwLock so that [`DagExecutor`] methods
/// can all take `&self` and be called concurrently.
struct Inner {
    tasks: HashMap<String, Task>,
    dependencies: HashMap<String, HashSet<String>>,
    dependents: HashMap<String, HashSet<String>>,
}

/// One snapshot of the graph, answering every question admission asks.
///
/// `columns` is per project and counts only tasks that have not finished: a
/// column's occupancy is the work standing in it now, and a completed row is
/// history, not a resident. `tasks` that belong to no goal land under
/// [`cog_core::UNGROUPED_PROJECT`], the same bucket the board reading names.
#[derive(Debug, Clone, Default)]
pub struct ReadyWork {
    pub ready: Vec<Task>,
    /// How many tasks each ready queue already owes, by ready stream.
    pub in_flight: HashMap<String, usize>,
    /// How many tasks each stream is actually running right now.
    pub running: HashMap<String, usize>,
    /// Per project, how many unfinished tasks stand in each board column.
    pub columns: HashMap<String, std::collections::BTreeMap<&'static str, u64>>,
}

/// 任务图一拍的两半：每个状态有几条，与还能动的那些行。
///
/// 两半必须来自**同一次**读——分开读会让条数与行数描述两个不同的时刻，而读数面
/// 把它们并在一格里印出来，读者没法知道它们不是一起取的。
pub type GraphReading = (Vec<(String, u64)>, Vec<Task>);

pub struct DagExecutor {
    workspace_id: String,
    inner: RwLock<Inner>,
    event_tx: Option<broadcast::Sender<cog_core::TaskEvent>>,
    raw_logger: Option<Arc<dyn cog_core::RawLogger>>,
    state_backend: Option<Arc<dyn cog_core::StateBackend>>,
    archive_enabled: bool,
    archive_after_secs: u64,
    archive_poll_interval_secs: u64,
    /// Where the DAG's own repairs report themselves. Attached after
    /// construction because the storage layer that carries it is initialised
    /// after this crate; absent, a repair is only a log line, which is the one
    /// place a recurring fault can go on happening unread.
    metrics: std::sync::RwLock<Option<Arc<dyn cog_core::MetricsBackend>>>,
    /// Where the agents a task created are let go once it reaches a terminal
    /// state.
    ///
    /// Attached after construction, like the metrics backend: the pool is built
    /// after this executor, so a constructor argument would mean building them
    /// in the other order for the sake of one field. Absent, a terminal task
    /// retires nothing and the roster keeps growing — which is the state this
    /// field exists to end, so it is wired in the same place the pool is.
    agent_manager: std::sync::RwLock<Option<Arc<dyn cog_core::AgentManager>>>,
    /// 测试用：读到这些 id 的那一问答不上来。它交出的正是存储坏掉时的形状，
    /// 让「读不到」与「没有这一行」在测试里分得开；生产构建里没有这一格。
    #[cfg(test)]
    unreadable_tasks: std::sync::Mutex<std::collections::HashSet<String>>,
    /// 看板每一列的在制品上限。
    ///
    /// 这里拿它拦「进 `running`」，读的是同一个环境变量、同一个解析器
    /// （[`cog_core::BoardWipLimits::from_env`]）。
    ///
    /// 构造时就从环境读，而不是等谁记得来注入：一个要靠调用方接上才生效的上限，
    /// 接漏的那天与「这台不限流」在读数上同形，而那正是这个字段要结束的状态。
    ///
    /// 一格而不是一个值，是为了让运行时能把它自己那一份推进来：发布侧拦「进
    /// `scheduled`」，这里拦「进 `running`」，两处必须是**同一个对象**，否则看板
    /// 上印的上限与真正拦住的那个数会在有人只改了一边的那天分家。
    board_wip_limits: std::sync::RwLock<cog_core::BoardWipLimits>,
}

impl DagExecutor {
    pub fn new(workspace_id: String) -> Self {
        Self {
            workspace_id,
            inner: RwLock::new(Inner {
                tasks: HashMap::new(),
                dependencies: HashMap::new(),
                dependents: HashMap::new(),
            }),
            event_tx: None,
            raw_logger: None,
            state_backend: None,
            archive_enabled: false,
            // not-a-bound: 归档年龄：到期归档是搬走，不是删除工作
            archive_after_secs: 3600,
            // not-a-bound: 归档巡检的节拍
            archive_poll_interval_secs: 300,
            metrics: std::sync::RwLock::new(None),
            agent_manager: std::sync::RwLock::new(None),
            #[cfg(test)]
            unreadable_tasks: Default::default(),
            board_wip_limits: std::sync::RwLock::new(cog_core::BoardWipLimits::from_env().0),
        }
    }

    /// 换一套列上限。生产路径只从环境读（[`Self::new`]），这个入口是运行时把
    /// 自己那一份推进来的地方——它同时喂着发布侧的拦截，两边必须是同一个数。
    pub fn set_board_wip_limits(&self, limits: cog_core::BoardWipLimits) {
        *self.board_wip_limits.write().unwrap() = limits;
    }

    /// Attach the pool whose agents this executor retires at a task's terminal
    /// state. Called once at start-up; a second call replaces the first.
    pub fn attach_agent_manager(&self, manager: Arc<dyn cog_core::AgentManager>) {
        *self
            .agent_manager
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(manager);
    }

    /// Attach the metrics backend the DAG's own repairs report to. Called once
    /// at start-up; a second call replaces the first, so a plugin that
    /// re-runs start-up does not leave two surfaces behind.
    pub fn attach_metrics(&self, metrics: Arc<dyn cog_core::MetricsBackend>) {
        *self.metrics.write().unwrap_or_else(|e| e.into_inner()) = Some(metrics);
    }

    /// The metrics backend this executor reports through, if one was attached.
    ///
    /// One way to reach the handle: a reader that takes the lock itself gets a
    /// snapshot of a different moment than its neighbours, and the three
    /// readings below all have to be answers about the same attachment.
    pub(crate) fn metrics_backend(&self) -> Option<Arc<dyn cog_core::MetricsBackend>> {
        self.metrics
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn workspace_id(&self) -> &str {
        &self.workspace_id
    }

    pub fn with_state_backend(mut self, backend: Arc<dyn cog_core::StateBackend>) -> Self {
        self.state_backend = Some(backend);
        self
    }

    /// 这个执行器据以持久化的后端，没有配置时为 `None`。
    ///
    /// 给需要跟着任务图一起写同一后端的调用点用（计划基线写在任务行旁边，
    /// 两者必须落在同一个部署上，否则甘特面会把一个库的任务配上另一个库的
    /// 基线）。返回克隆的 `Arc` 而不是引用，调用方要在 `&self` 的读方法里跨
    /// `await` 持着它。
    pub fn state_backend(&self) -> Option<Arc<dyn cog_core::StateBackend>> {
        self.state_backend.clone()
    }

    pub fn with_archive_config(
        mut self,
        enabled: bool,
        after_secs: u64,
        poll_interval_secs: u64,
    ) -> Self {
        self.archive_enabled = enabled;
        self.archive_after_secs = after_secs;
        self.archive_poll_interval_secs = poll_interval_secs;
        self
    }

    /// Best-effort fine-grained persistence of a single task.
    /// Errors are logged but never block the hot path.
    async fn persist_task_fine_grained(&self, task: &Task) {
        // 存储权威模式下所有写入已直接落库，跳过快照/细粒度双写
        if self.fg().is_some() {
            return;
        }
        if let Some(ref backend) = self.state_backend {
            let workspace_id = self.workspace_id.clone();
            let task_id = task.id.clone();
            let backend = backend.clone();
            let task = task.clone();
            tokio::spawn(async move {
                if let Err(e) = backend.dag_set_task(&workspace_id, &task_id, &task).await {
                    tracing::warn!("dag_set_task failed for {}: {}", task_id, e);
                }
            });
        }
    }

    /// 任务只在本进程内存里时（没有存储权威后端），任务不在内存就不在。
    async fn ensure_task_present(&self, task_id: &str) -> SFResult<()> {
        if self.inner.read().await.tasks.contains_key(task_id) {
            Ok(())
        } else {
            Err(cog_core::SFError::TaskFailed {
                task_id: task_id.into(),
                reason: "Task not found".into(),
            })
        }
    }

    /// Archive terminal-state tasks that have been inactive longer than
    /// `archive_after_secs`.  Tasks are persisted via the fine-grained
    /// backend before removal from memory.
    pub async fn archive_terminated_tasks(&self) {
        if !self.archive_enabled || self.state_backend.is_none() {
            return;
        }
        if self.fg().is_some() {
            return self.archive_terminated_tasks_store().await;
        }
        let threshold =
            chrono::Utc::now() - chrono::Duration::seconds(self.archive_after_secs as i64);
        let to_archive: Vec<String> = {
            let inner = self.inner.read().await;
            inner
                .tasks
                .values()
                .filter(|t| {
                    matches!(
                        t.status,
                        TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled
                    ) && t.updated_at < threshold
                })
                .map(|t| t.id.clone())
                .collect()
        };
        if to_archive.is_empty() {
            return;
        }
        let mut archived = 0;
        for task_id in &to_archive {
            let task = {
                let inner = self.inner.read().await;
                inner.tasks.get(task_id).cloned()
            };
            if let Some(task) = task {
                if let Some(ref backend) = self.state_backend {
                    if let Err(e) = backend
                        .dag_set_task(&self.workspace_id, task_id, &task)
                        .await
                    {
                        tracing::warn!("archive: dag_set_task failed for {}: {}. Skipping removal from memory.", task_id, e);
                        continue;
                    }
                }
            }
            // Remove from memory structures.
            let mut inner = self.inner.write().await;
            if let Some(deps) = inner.dependencies.get(task_id) {
                for dep_id in deps.clone() {
                    if let Some(dependents) = inner.dependents.get_mut(&dep_id) {
                        dependents.remove(task_id);
                    }
                }
            }
            if let Some(dependents) = inner.dependents.get(task_id) {
                for dep_id in dependents.clone() {
                    if let Some(deps) = inner.dependencies.get_mut(&dep_id) {
                        deps.remove(task_id);
                    }
                }
            }
            inner.tasks.remove(task_id);
            inner.dependencies.remove(task_id);
            inner.dependents.remove(task_id);
            archived += 1;
        }
        if archived > 0 {
            tracing::info!(
                "Archived {} terminated task(s) from memory (workspace {})",
                archived,
                self.workspace_id
            );
        }
    }

    /// Spawn a background task that periodically archives old terminal tasks.
    pub fn start_archive_loop(self: &Arc<Self>) {
        let this = self.clone();
        let interval_secs = self.archive_poll_interval_secs;
        // Nothing hands this loop a stop signal: it is started for the life of
        // the process, so every way it can end — including a clean return —
        // leaves the archiving undone.
        drop(cog_core::loop_health::spawn_unstoppable(
            ARCHIVE_LOOP,
            cog_core::loop_health::Cadence::Periodic(std::time::Duration::from_secs(interval_secs)),
            // Rebuilt per attempt, so everything the body consumes is cloned here.
            move |beat| {
                let this = this.clone();
                async move {
                    let mut interval =
                        tokio::time::interval(std::time::Duration::from_secs(interval_secs));
                    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    loop {
                        beat.beat();
                        interval.tick().await;
                        this.archive_terminated_tasks().await;
                    }
                }
            },
        ));
        tracing::info!(
            "DagExecutor archive loop started (interval={}s)",
            interval_secs
        );
    }

    pub fn with_raw_logger(mut self, logger: Arc<dyn cog_core::RawLogger>) -> Self {
        self.raw_logger = Some(logger);
        self
    }

    pub fn with_event_tx(mut self, tx: broadcast::Sender<cog_core::TaskEvent>) -> Self {
        self.event_tx = Some(tx);
        self
    }

    pub fn subscribe_events(&self) -> Option<broadcast::Receiver<cog_core::TaskEvent>> {
        self.event_tx.as_ref().map(|tx| tx.subscribe())
    }

    /// The `kind` label value one event is counted under.
    ///
    /// One arm per variant, spelled out rather than caught by a wildcard arm, so
    /// that adding a variant to `TaskEvent` stops this from compiling instead of
    /// landing the new one under whatever the catch-all happened to say. The
    /// string is the `event` tag the same type serializes with, so a reader
    /// holding a raw log line finds the same word on the counter.
    /// Every label [`Self::event_kind`] can produce, in one place so the seed
    /// below and the match beside it cannot drift apart unnoticed.
    ///
    /// The store keys one series per kind, and the pairing rule reads this
    /// counter through `increase()`, which returns nothing over a window
    /// holding no samples — so a kind that has never been emitted is
    /// indistinguishable from one whose series was never wired.
    pub const TASK_EVENT_KINDS: [&str; 5] = [
        "task_created",
        "task_started",
        "task_completed",
        "task_failed",
        "task_cancelled",
    ];

    fn event_kind(event: &cog_core::TaskEvent) -> &'static str {
        use cog_core::TaskEvent as E;
        match event {
            E::TaskCreated { .. } => "task_created",
            E::TaskStarted { .. } => "task_started",
            E::TaskCompleted { .. } => "task_completed",
            E::TaskFailed { .. } => "task_failed",
            E::TaskCancelled { .. } => "task_cancelled",
        }
    }

    /// Record a zero for every kind this executor can offer, once at startup.
    ///
    /// The rule that pairs this counter with the consumer's reads both sides
    /// through `increase()`, and that returns nothing over a window holding no
    /// samples. A kind that has never been offered therefore leaves no series,
    /// which reads the same as a series that was never wired — the question a
    /// person asks when a reading looks flat, and one the traffic cannot
    /// answer. Seeded once, the series is present at 0 and that question is
    /// settled without waiting for a task event to arrive.
    ///
    /// The seed adds zero rather than assigning, so a process that restarts
    /// into a store that already holds counts does not erase them.
    pub async fn seed_event_bus_kinds(&self) {
        let Some(backend) = self.metrics_backend() else {
            return;
        };
        for kind in Self::TASK_EVENT_KINDS {
            let labels = HashMap::from([(crate::LABEL_KIND.to_string(), kind.to_string())]);
            if let Err(e) = backend
                .record_counter(cog_core::metric_names::EVENT_BUS_EMITTED_TOTAL, 0.0, labels)
                .await
            {
                tracing::warn!(error = %e, kind, "cannot seed the task event counter");
            }
        }
    }

    /// Publish a task event and count the offer.
    ///
    /// The count is the producing half of a pair the consumer-side counters
    /// cannot complete alone. `..._consumed_total` going flat means one of two
    /// things -- nothing was put on the channel, or the reader stopped taking --
    /// and the loop's own age gauge cannot separate them for an event-driven
    /// loop, whose age is the process's age. This is the series that says the
    /// channel was handed something, and the rule that fires on the pair is what
    /// makes a stalled consumer a reading instead of a quiet hour.
    ///
    /// Counted before the send, so the total is what the executor offered rather
    /// than what the channel delivered. `send` reports failure only when no
    /// receiver is subscribed, and an offer nobody is subscribed to is the case
    /// the consumer side can never show: counting only the delivered ones would
    /// hide exactly it.
    async fn emit_event(&self, event: cog_core::TaskEvent) {
        if let Some(ref tx) = self.event_tx {
            if let Some(backend) = self.metrics_backend() {
                let labels = HashMap::from([(
                    crate::LABEL_KIND.to_string(),
                    Self::event_kind(&event).to_string(),
                )]);
                if let Err(e) = backend
                    .record_counter(cog_core::metric_names::EVENT_BUS_EMITTED_TOTAL, 1.0, labels)
                    .await
                {
                    tracing::warn!(
                        error = %e,
                        kind = Self::event_kind(&event),
                        "cannot record the task events this executor offered"
                    );
                }
            }
            cog_core::ignore_lost!(tx.send(event.clone()));
        }
        if let Some(ref logger) = self.raw_logger {
            let record = cog_core::RawRecord {
                meta: cog_core::RawMeta {
                    version: "1.0".into(),
                    stream: "task_raw".into(),
                    recorded_at: chrono::Utc::now(),
                    recorded_by: "cog-orchestrator".into(),
                    sequence: 0,
                    trace_id: uuid::Uuid::new_v4().to_string(),
                    span_id: None,
                },
                context: cog_core::RawContext::default(),
                payload: cog_core::RawPayload {
                    direction: "internal".into(),
                    transport: "orchestrator".into(),
                    format: Some("json".into()),
                    raw: match serde_json::to_value(&event) {
                        Ok(v) => v,
                        Err(_) => serde_json::json!({"event": format!("{:?}", event)}),
                    },
                },
            };
            let logger = logger.clone();
            tokio::spawn(async move {
                if let Err(e) = logger.write(record).await {
                    tracing::warn!("RawLogger write failed (task_raw): {}", e);
                }
            });
        }
    }

    /// Submit a goal by dynamically injecting tasks into the existing DAG.
    /// Does **not** clear existing state — tasks are added incrementally.
    /// Returns `Ok(())` for backward compatibility; callers that need the
    /// list of added task IDs should use [`Self::add_tasks_batch`] directly.
    pub async fn submit_goal(&self, goal: &str, tasks: Vec<Task>) -> SFResult<()> {
        let added = self.add_tasks_batch(tasks).await?;
        tracing::info!(%goal, added_tasks = %added.len(), "DagExecutor dynamically extended");
        Ok(())
    }

    /// Batch add multiple tasks to the existing DAG.
    /// Two-phase commit: validate all first, then commit, to avoid partial
    /// state on cycle detection.
    ///
    /// Inside a plan — a batch where something declares a predecessor — a
    /// held id is skipped only when the row underneath it is the same piece of
    /// work being redelivered; an id reused for different work is refused.
    /// Skipping it instead would queue the rest of the plan while its
    /// dependencies still name the held row, so `blocked_by: [t3]` would wait
    /// on another plan's `t3` — a predecessor that settles for reasons that
    /// have nothing to do with this plan, or never settles at all.
    ///
    /// Batches with no dependency edges keep the old skip: a face's task or a
    /// single intent resubmission reuses its stable id and carries no edges to
    /// attach to the held row, so there is nothing to corrupt, and refusing
    /// them would stop work that is meant to be skipped.
    pub async fn add_tasks_batch(&self, tasks: Vec<Task>) -> SFResult<Vec<String>> {
        if self.fg().is_some() {
            return self.add_tasks_batch_store(tasks).await;
        }
        let mut inner = self.inner.write().await;
        // Rows already in the graph that state their acceptance in their own
        // input get it before this batch is looked at -- see
        // [`acceptance_left_in_input`] for why nobody re-submits them.
        for (id, kind, rows) in inner.tasks.values_mut().filter_map(carry_stated_acceptance) {
            tracing::info!(
                task_id = %id,
                kind = %kind,
                criteria = rows,
                "carried the acceptance the row's own input states"
            );
        }
        // Phase 1: collect new tasks and their dependencies, skipping duplicates
        let mut validated: Vec<(String, HashSet<String>, Task)> = Vec::new();
        let mut reused: Vec<String> = Vec::new();
        let mut promotions: Vec<Task> = Vec::new();
        let plan_shaped = tasks.iter().any(|t| !t.blocked_by.is_empty());
        for mut task in tasks {
            // The graph is the one place every row passes through, whichever
            // door it came in by; a row whose own input states its acceptance
            // leaves here carrying it, so no dispatcher ever holds it for want
            // of a copy step.
            if let Some((id, kind, criteria)) = carry_stated_acceptance(&mut task) {
                tracing::info!(
                    task_id = %id,
                    kind = %kind,
                    criteria = criteria,
                    "carried the acceptance the row's own input states"
                );
            }
            let task_id = task.id.clone();
            if let Some(held) = inner.tasks.get(&task_id) {
                if plan_shaped && !may_be_skipped(held, &task) {
                    reused.push(reused_id_note(held, &task));
                    continue;
                }
                if !missing_enrichment(held, &task).is_empty() {
                    promotions.push(task);
                }
                continue; // Idempotent skip of a redelivery
            }
            let deps: HashSet<String> = task.blocked_by.iter().cloned().collect();
            validated.push((task_id, deps, task));
        }
        if !reused.is_empty() {
            return Err(reused_ids_refusal(&reused));
        }
        for incoming in promotions {
            if let Some(held) = inner.tasks.get_mut(&incoming.id) {
                carry_enrichment(held, &incoming);
            }
        }

        // Insert dependency edges into the combined graph (existing + new)
        for (task_id, deps, _) in &validated {
            inner.dependencies.insert(task_id.clone(), deps.clone());
            inner.dependents.insert(task_id.clone(), HashSet::new());
        }

        // Phase 2: validate no circular dependencies in the combined graph
        if let Some(cycle) = Self::detect_cycle(&inner) {
            // Rollback: remove only the newly added dependency entries
            for (task_id, _, _) in &validated {
                inner.dependencies.remove(task_id);
                inner.dependents.remove(task_id);
            }
            return Err(cog_core::SFError::Validation(format!(
                "Circular dependency detected: {}",
                cycle.join(" -> ")
            )));
        }

        // Phase 3: commit — insert tasks, build reverse links, emit events
        let mut added = Vec::new();
        for (task_id, _, task) in validated {
            inner.tasks.insert(task_id.clone(), task);
            let deps: Vec<String> = inner
                .dependencies
                .get(&task_id)
                .unwrap()
                .iter()
                .cloned()
                .collect();
            for dep_id in deps {
                if let Some(dependents) = inner.dependents.get_mut(&dep_id) {
                    dependents.insert(task_id.clone());
                }
            }
            drop(inner);
            self.emit_event(cog_core::TaskEvent::TaskCreated {
                task_id: task_id.clone(),
                timestamp: chrono::Utc::now(),
            })
            .await;
            // Fine-grained persist for each newly added task
            let task_snapshot = {
                let inner = self.inner.read().await;
                inner.tasks.get(&task_id).cloned()
            };
            if let Some(ref t) = task_snapshot {
                self.persist_task_fine_grained(t).await;
            }
            inner = self.inner.write().await;
            added.push(task_id);
        }

        drop(inner);
        Ok(added)
    }

    /// Add a single task to the existing DAG without clearing existing tasks.
    /// Validates that the new task does not introduce a circular dependency.
    /// If a cycle is detected, the insertion is rolled back.
    /// If the task already exists, returns a Validation error (use
    /// [`Self::add_tasks_batch`] for idempotent batch insertion).
    /// 用改过的同一行替换图里已有的那一条，并把改动落到持久层。
    ///
    /// 只换行本身，不动依赖边：调用方改的是父节点、验收标准、归属这类字段，
    /// 而边由 `blocked_by` 单独维护——重挂父节点不该悄悄改掉「等谁跑完」。
    /// 行不存在时拒绝，不顺手插入一条新的：改一条查不到的行的请求，多半是
    /// id 写错了，把它变成新建会把一个笔误写成一次真实的写入。
    pub async fn replace_task(&self, task: Task) -> SFResult<()> {
        if self.fg().is_some() {
            let be = self.fg().expect("store mode");
            if be
                .dag_get_task(&self.workspace_id, &task.id)
                .await?
                .is_none()
            {
                return Err(cog_core::SFError::TaskFailed {
                    task_id: task.id.clone(),
                    reason: "Task not found".into(),
                });
            }
            be.dag_set_task(&self.workspace_id, &task.id, &task).await?;
            return Ok(());
        }
        self.ensure_task_present(&task.id).await?;
        {
            let mut inner = self.inner.write().await;
            let slot =
                inner
                    .tasks
                    .get_mut(&task.id)
                    .ok_or_else(|| cog_core::SFError::TaskFailed {
                        task_id: task.id.clone(),
                        reason: "Task not found".into(),
                    })?;
            *slot = task.clone();
        }
        self.persist_task_fine_grained(&task).await;
        Ok(())
    }

    pub async fn add_task(&self, mut task: Task) -> SFResult<()> {
        if self.fg().is_some() {
            return self.add_task_store(task).await;
        }
        // Same normalisation the batch path applies: a row that states its
        // acceptance in its own input is inserted carrying it, so the
        // dispatcher never holds a row for want of a copy step.
        if let Some((id, kind, criteria)) = carry_stated_acceptance(&mut task) {
            tracing::info!(
                task_id = %id,
                kind = %kind,
                criteria = criteria,
                "carried the acceptance the row's own input states"
            );
        }
        let mut inner = self.inner.write().await;
        let task_id = task.id.clone();
        if inner.tasks.contains_key(&task_id) {
            return Err(cog_core::SFError::Validation(format!(
                "Task {} already exists",
                task_id
            )));
        }
        let deps: HashSet<String> = task.blocked_by.iter().cloned().collect();
        inner.dependencies.insert(task_id.clone(), deps);
        inner.dependents.insert(task_id.clone(), HashSet::new());
        inner.tasks.insert(task_id.clone(), task);

        // Build reverse dependency links
        let deps: Vec<String> = inner
            .dependencies
            .get(&task_id)
            .unwrap()
            .iter()
            .cloned()
            .collect();
        for dep_id in deps {
            if let Some(dependents) = inner.dependents.get_mut(&dep_id) {
                dependents.insert(task_id.clone());
            }
        }

        // Validate no circular dependencies
        if let Some(cycle) = Self::detect_cycle(&inner) {
            // Rollback on cycle
            inner.tasks.remove(&task_id);
            inner.dependencies.remove(&task_id);
            inner.dependents.remove(&task_id);
            for deps in inner.dependents.values_mut() {
                deps.remove(&task_id);
            }
            return Err(cog_core::SFError::Validation(format!(
                "Circular dependency detected: {}",
                cycle.join(" -> ")
            )));
        }

        drop(inner);
        self.emit_event(cog_core::TaskEvent::TaskCreated {
            task_id: task_id.clone(),
            timestamp: chrono::Utc::now(),
        })
        .await;
        let task_snapshot = {
            let inner = self.inner.read().await;
            inner.tasks.get(&task_id).cloned()
        };
        if let Some(ref t) = task_snapshot {
            self.persist_task_fine_grained(t).await;
        }
        Ok(())
    }

    fn detect_cycle(inner: &Inner) -> Option<Vec<String>> {
        detect_cycle_graph(&inner.dependencies)
    }

    // ─── 存储权威模式（终态）─────────────────────────────────────
    // 后端 dag_supports_fine_grained()=true 时，任务/依赖/重试历史的权威
    // 副本在共享存储（postgres 事务保证跨 pod 原子），本结构只做编排
    // （事件、熔断、DLQ、observable），Inner 的 tasks/dependencies/
    // dependents 不再使用。无后端或后端只支持快照时走原有内存路径。

    /// 返回支持细粒度 DAG 的后端（存储权威模式开关）。
    fn fg(&self) -> Option<&Arc<dyn cog_core::StateBackend>> {
        self.state_backend
            .as_ref()
            .filter(|b| b.dag_supports_fine_grained())
    }

    /// 两种模式统一的任务集读取。
    async fn all_tasks_unified(&self) -> Vec<Task> {
        cog_core::logged_default!(self.all_tasks_checked().await)
    }

    /// 派发这一轮真正要读的那些行。
    ///
    /// 派发只问三件事：谁能开工、谁已经在跑、谁的依赖已经满足。`failed` 与
    /// `cancelled` 三件都答不了（`blocked_by` 只认 `completed`），所以不读它们；
    /// 见 [`cog_core::TaskStatus::affects_dispatch`]。这不是省点内存：一个跑了一周
    /// 的工作区九成是历史，2026-11-05 实测一次派发读回 9,916 行、其中 5,843 行
    /// 改不了它的答案，一次 1.9 秒，而它每几秒就要问一次。
    ///
    /// 读失败照旧保留：派发那一趟问的是「现在还有什么能开工」，而空图给出的
    /// 答案正是「一条都没有」——那是队列安静时的常态。折成它，库坏掉的那一趟
    /// 看起来与一次正常的空扫描一模一样。
    async fn live_tasks_checked(&self) -> SFResult<Vec<Task>> {
        if let Some(be) = self.fg() {
            be.dag_get_live_tasks(&self.workspace_id).await
        } else {
            Ok(self
                .inner
                .read()
                .await
                .tasks
                .values()
                .filter(|task| task.status.affects_dispatch())
                .cloned()
                .collect())
        }
    }

    /// 只有某一状态的那些行。
    ///
    /// 看板列上限那一问只取决于同状态的行（「这个项目的 running 列满了吗」），
    /// 而它在每一次开工尝试上都会被问一次——积压时一条就绪消息每被重投一次就是
    /// 一次。用整表读回答它，是读回近万行、几十 MB 的一整张图，只为数其中几行
    /// （本机实测 2026-11-06，见 [`Self::live_tasks_checked`] 旁边那条）：两者
    /// 差的是三个数量级，而答案一字不差。
    ///
    /// 读失败照旧保留：这一问唯一的调用方是看板列准入守卫，那里零行正是
    /// **放行**的答案——把「数不出来」折成零，坏掉的库就成了最宽的那道门。
    async fn tasks_in_status_checked(&self, status: TaskStatus) -> SFResult<Vec<Task>> {
        if let Some(be) = self.fg() {
            be.dag_get_tasks_in_status(&self.workspace_id, status).await
        } else {
            Ok(self
                .inner
                .read()
                .await
                .tasks
                .values()
                .filter(|task| task.status == status)
                .cloned()
                .collect())
        }
    }

    /// 只有带场地标签的那些行。
    ///
    /// 场地看板按这一列折叠，没有标签的行读进来只为扔掉；任务图跑上几天之后
    /// 九成以上都是这种行，见 [`Self::live_tasks_checked`] 旁边那条实测。
    /// 读的结果与「取全图再筛」逐行相同，筛的位置不同——一条是 SQL 替它筛，
    /// 一条是内存里筛。
    pub async fn get_venue_tasks(&self) -> Vec<Task> {
        self.venue_tasks_unified().await
    }

    /// 同上，但保留读失败。
    ///
    /// 场地看板把「读不出来」与「一块空板」分开画，而空板是一个真实状态：
    /// 一行标签都没有时，板子上就是三栏零。把前一个折成后一个，看板会安静地
    /// 显示「哪儿都没有活」，而图根本没读到。
    pub async fn venue_tasks_checked(&self) -> SFResult<Vec<Task>> {
        if let Some(be) = self.fg() {
            be.dag_get_venue_tasks(&self.workspace_id).await
        } else {
            Ok(self
                .inner
                .read()
                .await
                .tasks
                .values()
                .filter(|task| task.venue_label().is_some())
                .cloned()
                .collect())
        }
    }

    async fn venue_tasks_unified(&self) -> Vec<Task> {
        cog_core::logged_default!(self.venue_tasks_checked().await)
    }

    /// 同上，但保留读失败。
    ///
    /// 内部的调用方把失败当成空图就够了——它们各自还有一层判据。读数不行：一次
    /// 读不出来的抓取若报成零行，读起来正好是「图里没有任务」，也就是最干净的那
    /// 个形状。调用方必须能分清这两种。
    pub async fn all_tasks_checked(&self) -> SFResult<Vec<Task>> {
        if let Some(be) = self.fg() {
            be.dag_get_all_tasks(&self.workspace_id).await
        } else {
            Ok(self.inner.read().await.tasks.values().cloned().collect())
        }
    }

    /// 任务图读数要的两样东西：每状态的条数，与还能动的那几个状态的行。
    ///
    /// 与 [`Self::all_tasks_checked`] 读的是同一张图，但读的范围跟着判据走。读数对
    /// 终态行只要一个数——它们的年龄是历史而不是停滞，`oldest_by_agent`、`unowned`
    /// 与 `held` 三格都只对 Pending / Scheduled / Running 问问题。整表读把这些历史行
    /// 也搬回来，而这张图只增不减：实测 2026-11-09 一个工作区 3,598 行、一次读
    /// 1.0–1.8 秒、每小时 1,628 次。
    ///
    /// 失败照旧保留：读不出来与读到一个干净的图，在读数面上是两个方向相反的结论。
    pub async fn graph_reading_checked(&self) -> SFResult<GraphReading> {
        let movable = [
            cog_core::TaskStatus::Pending,
            cog_core::TaskStatus::Scheduled,
            cog_core::TaskStatus::Running,
        ];
        if let Some(be) = self.fg() {
            let counts = be.dag_task_status_counts(&self.workspace_id).await?;
            let tasks = be
                .dag_get_tasks_in_states(&self.workspace_id, &movable)
                .await?;
            Ok((counts, tasks))
        } else {
            let inner = self.inner.read().await;
            let mut counts: Vec<(String, u64)> = Vec::new();
            let mut rows = Vec::new();
            for task in inner.tasks.values() {
                let key = task.status.as_str().to_string();
                match counts.iter_mut().find(|(state, _)| *state == key) {
                    Some(cell) => cell.1 += 1,
                    None => counts.push((key, 1)),
                }
                if movable.contains(&task.status) {
                    rows.push(task.clone());
                }
            }
            Ok((counts, rows))
        }
    }

    /// 存储模式单任务读。
    async fn store_task(&self, task_id: &str) -> SFResult<Task> {
        let be = self.fg().expect("store mode");
        be.dag_get_task(&self.workspace_id, task_id)
            .await?
            .ok_or_else(|| cog_core::SFError::TaskFailed {
                task_id: task_id.into(),
                reason: "Task not found".into(),
            })
    }

    /// 存储模式单任务状态迁移：读出 → 校验/改写 → CAS 写回 → 发事件。
    async fn store_transition<F>(
        &self,
        task_id: &str,
        expected: &[TaskStatus],
        reject_reason: &str,
        mutate: F,
        event: Option<cog_core::TaskEvent>,
    ) -> SFResult<()>
    where
        F: FnOnce(&mut Task),
    {
        let be = self.fg().expect("store mode");
        let mut task = self.store_task(task_id).await?;
        if !expected.contains(&task.status) {
            return Err(cog_core::SFError::TaskFailed {
                task_id: task_id.into(),
                reason: reject_reason.replace("{}", &format!("{:?}", task.status)),
            });
        }
        mutate(&mut task);
        task.updated_at = chrono::Utc::now();
        be.dag_transition_task(&self.workspace_id, task_id, expected, &task)
            .await?;
        if let Some(ev) = event {
            self.emit_event(ev).await;
        }
        Ok(())
    }

    async fn add_tasks_batch_store(&self, tasks: Vec<Task>) -> SFResult<Vec<String>> {
        let be = self.fg().expect("store mode");
        let mut existing = be.dag_get_all_tasks(&self.workspace_id).await?;
        // Same repair as the in-memory path: a row that states its acceptance in
        // its own input is given it, so the row does not sit pending for the
        // rest of the platform's life for want of a copy step that used to be
        // missing. A failed write here must not fail the submission that
        // happened to touch the graph.
        for held in existing.iter_mut() {
            let Some((id, kind, criteria)) = carry_stated_acceptance(held) else {
                continue;
            };
            if let Err(e) = be.dag_set_task(&self.workspace_id, &id, held).await {
                tracing::warn!(
                    task_id = %id,
                    error = %e,
                    "could not persist the acceptance the row's own input states"
                );
                continue;
            }
            tracing::info!(
                task_id = %id,
                kind = %kind,
                criteria,
                "carried the acceptance the row's own input states"
            );
        }
        let mut graph: HashMap<String, HashSet<String>> = existing
            .iter()
            .map(|t| (t.id.clone(), t.blocked_by.iter().cloned().collect()))
            .collect();
        let held_by_id: HashMap<&str, &Task> =
            existing.iter().map(|t| (t.id.as_str(), t)).collect();

        let mut validated = Vec::new();
        let mut reused: Vec<String> = Vec::new();
        let mut promotions: Vec<Task> = Vec::new();
        let plan_shaped = tasks.iter().any(|t| !t.blocked_by.is_empty());
        for mut task in tasks {
            // Same normalisation as the in-memory path: every row passes
            // through the graph, so this is the one place a row can be given
            // the acceptance its own input states without asking each door to
            // remember to copy it.
            if let Some((id, kind, criteria)) = carry_stated_acceptance(&mut task) {
                tracing::info!(
                    task_id = %id,
                    kind = %kind,
                    criteria = criteria,
                    "carried the acceptance the row's own input states"
                );
            }
            if let Some(held) = held_by_id.get(task.id.as_str()) {
                if plan_shaped && !may_be_skipped(held, &task) {
                    reused.push(reused_id_note(held, &task));
                    continue;
                }
                if !missing_enrichment(held, &task).is_empty() {
                    promotions.push(task);
                }
                continue; // 幂等跳过：同一份工作的重投
            }
            graph.insert(task.id.clone(), task.blocked_by.iter().cloned().collect());
            validated.push(task);
        }
        if !reused.is_empty() {
            return Err(reused_ids_refusal(&reused));
        }
        for incoming in promotions {
            if let Some(mut held) = existing.iter().find(|t| t.id == incoming.id).cloned() {
                carry_enrichment(&mut held, &incoming);
                be.dag_set_task(&self.workspace_id, &held.id, &held).await?;
            }
        }
        if let Some(cycle) = detect_cycle_graph(&graph) {
            return Err(cog_core::SFError::Validation(format!(
                "Circular dependency detected: {}",
                cycle.join(" -> ")
            )));
        }
        // 注意：跨 pod 并发 add 各自基于稍早的图做环检测，极端情况下可能
        // 漏检环——任务提交通常来自单一 planner，接受该窗口（注释存档）。
        let mut added = Vec::new();
        for task in validated {
            let task_id = task.id.clone();
            be.dag_set_task(&self.workspace_id, &task_id, &task).await?;
            self.emit_event(cog_core::TaskEvent::TaskCreated {
                task_id: task_id.clone(),
                timestamp: chrono::Utc::now(),
            })
            .await;
            added.push(task_id);
        }
        Ok(added)
    }

    async fn add_task_store(&self, task: Task) -> SFResult<()> {
        let be = self.fg().expect("store mode");
        if be
            .dag_get_task(&self.workspace_id, &task.id)
            .await?
            .is_some()
        {
            return Err(cog_core::SFError::Validation(format!(
                "Task {} already exists",
                task.id
            )));
        }
        let added = self.add_tasks_batch_store(vec![task]).await?;
        debug_assert_eq!(added.len(), 1);
        Ok(())
    }

    async fn complete_task_store(
        &self,
        task_id: &str,
        result: serde_json::Value,
    ) -> SFResult<Vec<String>> {
        let be = self.fg().expect("store mode");
        let task = self.store_task(task_id).await?;
        if task.status != TaskStatus::Running {
            return Err(cog_core::SFError::TaskFailed {
                task_id: task_id.into(),
                reason: format!(
                    "Cannot complete task in {:?} state — it may have been handled by timeout or retry",
                    task.status
                ),
            });
        }
        let scheduled = be
            .dag_complete_task(&self.workspace_id, task_id, result.clone())
            .await?;
        // 就绪下游保持 Pending，由直接执行循环进入 Running。
        self.emit_event(cog_core::TaskEvent::TaskCompleted {
            task_id: task_id.into(),
            result: Some(result),
            scheduled_dependents: scheduled.clone(),
            timestamp: chrono::Utc::now(),
        })
        .await;
        crate::observable::global_observable().record_task(true);
        Ok(scheduled)
    }

    async fn fail_task_store(
        &self,
        task_id: &str,
        error: String,
        cause: Option<UpstreamFailure>,
        payer: Option<FailureCause>,
    ) -> SFResult<Vec<String>> {
        let be = self.fg().expect("store mode");
        let cancelled = be
            .dag_fail_task(&self.workspace_id, task_id, error.clone(), cause, payer)
            .await?;
        for dep_id in &cancelled {
            self.emit_event(cog_core::TaskEvent::TaskCancelled {
                task_id: dep_id.clone(),
                reason: format!(
                    "Cascade cancelled: upstream task '{}' permanently failed",
                    task_id
                ),
                timestamp: chrono::Utc::now(),
            })
            .await;
        }
        self.emit_event(cog_core::TaskEvent::TaskFailed {
            task_id: task_id.into(),
            error,
            cancelled: cancelled.clone(),
            timestamp: chrono::Utc::now(),
        })
        .await;
        crate::observable::global_observable().record_task(false);
        Ok(cancelled)
    }

    /// The store-mode half of [`Self::cancel_task`]: one conditional write on
    /// the backend, then the events for the task and everything it cascaded to.
    async fn cancel_task_store_with(
        &self,
        task_id: &str,
        cancellation: TaskCancellation,
    ) -> SFResult<Vec<String>> {
        let be = self.fg().expect("store mode");
        let cancelled = be
            .dag_cancel_task(&self.workspace_id, task_id, cancellation.clone())
            .await?;
        self.emit_event(cog_core::TaskEvent::TaskCancelled {
            task_id: task_id.into(),
            reason: cancellation.reason.clone(),
            timestamp: chrono::Utc::now(),
        })
        .await;
        for dep_id in &cancelled {
            self.emit_event(cog_core::TaskEvent::TaskCancelled {
                task_id: dep_id.clone(),
                reason: format!(
                    "Cascade cancelled: upstream task '{}' was cancelled: {}",
                    task_id, cancellation.reason
                ),
                timestamp: chrono::Utc::now(),
            })
            .await;
        }
        Ok(cancelled)
    }

    async fn archive_terminated_tasks_store(&self) {
        // 存储权威模式下终态任务本身就是持久记录，不做"内存→细粒度存储"
        // 的搬迁（那是内存模式的归档语义）。保留行即保留审计轨迹。
        // Task 投影正改为事件流上的只读视图；这里不能删除终态任务的定义、
        // 转移或当前行，否则投影会与事件流不一致（见 N127 终态设计）。
        let _ = self.fg().expect("store mode");
    }

    pub async fn find_ready_tasks(&self) -> Vec<Task> {
        self.ready_tasks_and_in_flight().await.0
    }

    /// The ready tasks, plus how many tasks are already owed on each ready
    /// queue, from one read of the graph.
    ///
    /// The second half exists because admission asks "how many may run" and
    /// that question is only answerable against what is already owed: a bound
    /// compared with zero every pass admits the whole allowance again while the
    /// previous batch is still queued. `Running` counts as owed -- someone is
    /// spending the window on it right now. `Scheduled` is only published work:
    /// nothing has picked it up yet, so it is waiting rather than spending.
    ///
    /// Per queue, not per process: the process-local queue can hold a backlog
    /// of its own for weeks while the shared queue is empty, and one combined
    /// count would let that backlog stop work that is not behind it.
    pub async fn ready_tasks_and_in_flight(
        &self,
    ) -> (Vec<Task>, std::collections::HashMap<String, usize>) {
        let work = self.ready_work().await;
        (work.ready, work.in_flight)
    }

    /// One read of the graph, answering every question admission asks: what is
    /// ready, what each queue already owes, and how each project's board
    /// columns are occupied.
    ///
    /// The column counts are per project because a WIP limit is a board's
    /// limit, and a board is one project: two projects filling the same column
    /// are not each other's backpressure. They are counted here rather than in
    /// a second scan so the occupancy a decision is made on and the ready set
    /// it is made about come from the same snapshot -- a second read could see
    /// work finish in between and refuse against a column that has already
    /// drained.
    pub async fn ready_work(&self) -> ReadyWork {
        cog_core::logged_default!(self.ready_work_checked().await)
    }

    /// 同上，但保留读失败。
    ///
    /// 派发那一趟拿这份答案去决定放谁出去；读不出来时折成一块白板，那一趟
    /// 看上去就是一次「队列里什么都没有」的正常扫描，谁也不会去重读。保留失败
    /// 之后，那一趟带着库的原话收口，调用方能在自己的警告里看见它。
    pub async fn ready_work_checked(&self) -> SFResult<ReadyWork> {
        let tasks = self.live_tasks_checked().await?;
        Ok(self.ready_work_from(tasks))
    }

    fn ready_work_from(&self, tasks: Vec<Task>) -> ReadyWork {
        let mut columns: std::collections::HashMap<
            String,
            std::collections::BTreeMap<&'static str, u64>,
        > = std::collections::HashMap::new();
        for t in &tasks {
            if t.status.is_terminal() {
                continue;
            }
            *columns
                .entry(t.project_key().to_string())
                .or_default()
                .entry(t.status.as_str())
                .or_insert(0) += 1;
        }
        let mut in_flight: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        let mut running: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        for t in tasks.iter().filter(|t| t.status == TaskStatus::Running) {
            let stream = crate::ready_queue::ready_stream_for(t, &self.workspace_id);
            *in_flight.entry(stream.clone()).or_default() += 1;
            if t.status == TaskStatus::Running {
                *running.entry(stream).or_default() += 1;
            }
        }
        let by_id: std::collections::HashMap<&str, &Task> =
            tasks.iter().map(|t| (t.id.as_str(), t)).collect();
        // Work the dispatcher would have started had it said what done means.
        // Grouped by kind and named once per process: holding the row is the
        // safe half of this rule, and a kind that files one has to be findable
        // rather than merely stuck.
        name_unclosable_kinds(&unclosable_kinds(&tasks));
        let mut ready: Vec<Task> = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Pending)
            .filter(|t| crate::ready_queue::is_dispatchable_work(t))
            .filter(|t| {
                t.blocked_by.iter().all(|dep_id| {
                    by_id
                        .get(dep_id.as_str())
                        .map(|dep| dep.status == TaskStatus::Completed)
                        .unwrap_or(false)
                })
            })
            .cloned()
            .collect();
        ready.sort_by_key(|t| -t.priority);
        ReadyWork {
            ready,
            in_flight,
            running,
            columns,
        }
    }

    /// Return all tasks that are ready for execution (Pending or Scheduled).
    /// Unlike [`Self::find_ready_tasks`], this includes tasks that have already
    /// been transitioned to `Scheduled` — useful for query endpoints.
    pub async fn get_ready_tasks(&self) -> Vec<Task> {
        cog_core::logged_default!(self.ready_tasks_checked().await)
    }

    /// 同一份队列，但保留读失败。
    ///
    /// `ready` 这一个筛法交回的是一份 id 集合，读的人手上没有行可以拿它对：空
    /// 集合正是队列安静时的答案。把读失败折进去，库坏掉的部署与一个没有活等的
    /// 部署在标签页和计数上是同一个形状。库读不出来时这一读要带着错误收口。
    pub async fn ready_tasks_checked(&self) -> SFResult<Vec<Task>> {
        let tasks = self.all_tasks_checked().await?;
        Ok(Self::ready_from_tasks(&tasks))
    }

    /// 就绪判据本身：Pending / Scheduled，且每个 blocker 都已 Completed。
    ///
    /// 抽出来是为了让两类调用方读的是同一段判据——计数端点按它算数、任务表按它
    /// 选行，第二份写法会让「上面那个数」与「下面那些行」在有人改动一边时分开。
    fn ready_from_tasks(tasks: &[Task]) -> Vec<Task> {
        let by_id: std::collections::HashMap<&str, &Task> =
            tasks.iter().map(|t| (t.id.as_str(), t)).collect();
        let mut ready: Vec<Task> = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Pending || t.status == TaskStatus::Scheduled)
            .filter(|t| {
                t.blocked_by.iter().all(|dep_id| {
                    by_id
                        .get(dep_id.as_str())
                        .map(|dep| dep.status == TaskStatus::Completed)
                        .unwrap_or(false)
                })
            })
            .cloned()
            .collect();
        ready.sort_by_key(|t| -t.priority);
        ready
    }

    /// Pure classifier for Pending tasks that nothing can ever unblock.
    ///
    /// Readiness asks every predecessor to be `Completed`. A predecessor that
    /// ended `Failed` or `Cancelled` will never become that, and one that is not
    /// in the graph at all never will either — so the task behind it is Pending
    /// for the rest of the deployment's life. Nothing is wrong with the
    /// executor in that state: the publisher scans the row on every tick, the
    /// readiness filter rejects it on every tick, and the row's age keeps
    /// growing in `cogneva_task_oldest_untouched_seconds` while it reads like a
    /// stalled queue.
    ///
    /// The failure and cancel paths already cancel the dependents that existed
    /// when they ran. This covers the ones that were added afterwards — a plan
    /// whose ids collide with rows of an earlier goal, or a dependency written
    /// against a task that was never persisted. Returns each such task with the
    /// predecessor that settled it and what that predecessor's state is.
    pub fn unblockable_dependents<'a>(
        tasks: impl IntoIterator<Item = &'a Task>,
    ) -> Vec<(String, String, String)> {
        let tasks: Vec<&Task> = tasks.into_iter().collect();
        let by_id: HashMap<&str, &Task> = tasks.iter().map(|t| (t.id.as_str(), *t)).collect();
        tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Pending)
            .filter_map(|t| {
                let blocker =
                    t.blocked_by
                        .iter()
                        .find(|dep_id| match by_id.get(dep_id.as_str()) {
                            Some(dep) => {
                                matches!(dep.status, TaskStatus::Failed | TaskStatus::Cancelled)
                            }
                            None => true,
                        })?;
                let state = by_id
                    .get(blocker.as_str())
                    .map(|dep| dep.status.as_str())
                    .unwrap_or("missing");
                Some((t.id.clone(), blocker.clone(), state.to_string()))
            })
            .collect()
    }

    /// Cancel every Pending task no earlier task can ever release.
    ///
    /// Cancelling is what the failure path does to the dependents that exist at
    /// the moment it fails; this is the same outcome for the ones that appear
    /// after it. The task never ran, so nothing is charged against a retry
    /// budget, and the cancel cascades to its own dependents through the
    /// ordinary cancel path, which is also what derives the goal row's terminal
    /// state from its declared sink.
    ///
    /// A predecessor that is absent is not the same evidence as one that has
    /// settled. A batch is written one row at a time, so a row whose predecessor
    /// is later in the same batch is briefly referencing an id that is not in
    /// the graph yet, and this sweep runs between ticks. Only a row older than
    /// `missing_grace` may be read as "that id never existed"; a settled
    /// predecessor needs no grace, because it cannot come back.
    pub async fn reclaim_unblockable_dependents(
        &self,
        missing_grace: chrono::Duration,
    ) -> Vec<String> {
        let tasks = self.all_tasks_unified().await;
        let missing_before = chrono::Utc::now() - missing_grace;
        let by_id: HashMap<&str, &Task> = tasks.iter().map(|t| (t.id.as_str(), t)).collect();
        let mut cancelled = Vec::new();
        for (task_id, blocker, blocker_state) in Self::unblockable_dependents(tasks.iter()) {
            if blocker_state == "missing" {
                let old_enough = by_id
                    .get(task_id.as_str())
                    .is_some_and(|t| t.updated_at < missing_before);
                if !old_enough {
                    continue;
                }
            }
            let reason = format!(
                "Cancelled without being run: predecessor '{blocker}' is {blocker_state}, \
                 so this task can never become ready"
            );
            match self
                .cancel_task(
                    &task_id,
                    TaskCancellation::new(
                        "orchestrator",
                        "orchestrator.dependency_reclaim",
                        reason,
                    ),
                )
                .await
            {
                Ok(downstream) => {
                    tracing::warn!(
                        task_id = %task_id,
                        blocker = %blocker,
                        blocker_state = %blocker_state,
                        downstream = downstream.len(),
                        "cancelled a task whose predecessor had already settled: it could never become ready"
                    );
                    cancelled.push(task_id);
                }
                Err(e) => tracing::warn!(
                    task_id = %task_id,
                    blocker = %blocker,
                    "cannot cancel a task that can never become ready: {e}"
                ),
            }
        }
        cancelled
    }

    /// `running` 那一列满了就不再放一条进去。
    ///
    /// 发布侧已经按项目判过一次（`ready_queue::column_at_limit`），但那一次判的是
    /// **发布**那一刻的在制品数：一条活要经过「进 scheduled」与「进 running」两步，
    /// 两步之间别的活可以继续把 `running` 填满。只在发布侧判，上限就只在那一刻成立
    /// ——`scheduled` 里攒着的几条一起启动，就能把它顶过上限，而看板那一格照样印着
    /// 「未超」。上限是准入控制，不是某一刻的快照，所以判在真正跨进去的那一步上。
    ///
    /// 没配 `running` 上限的进程在这里不读图：这条判据不给所有部署加一次全图读。
    ///
    /// 两次读都保留失败：任务那一读失败不是「没有这条任务」，列那一读失败不是
    /// 「一条都没在跑」。前一个会把守卫整个跳过，后一个正好给出放行的答案——
    /// 而放行恰恰是这道守卫存在要拦的方向。读不出来就按拒绝收口，理由带着原始
    /// 错误，让调用方看得出这是库的问题、值得重试。
    async fn refuse_when_the_running_column_is_full(&self, task_id: &str) -> SFResult<()> {
        // 读一格只为拿一个数：守卫在这里就放掉，别让它跨过下面的 await。
        let limit = self
            .board_wip_limits
            .read()
            .unwrap()
            .limit_for(TaskStatus::Running.as_str());
        let Some(limit) = limit else {
            return Ok(());
        };
        // 任务不存在时不在这里抢先判：接下来的转换会给出它自己那条更具体的理由，
        // 而被这里说成「列满了」只会把人引到错误的方向。真不存在与读不出来必须
        // 分开——只有前者该交给下一步。
        let task = match self.fg() {
            Some(_) => match self.store_task(task_id).await {
                Ok(task) => task,
                Err(SFError::TaskFailed { .. }) => return Ok(()),
                Err(e) => return Err(e),
            },
            // 非存储权威模式下这一读只是内存查找，读不出来那一步由 `start_task`
            // 紧接着的 `ensure_task_present` 报出来。
            None => match self.get_task(task_id).await {
                Some(task) => task,
                None => return Ok(()),
            },
        };
        let project = task.project_key();
        let running = self
            .tasks_in_status_checked(TaskStatus::Running)
            .await?
            .iter()
            .filter(|t| t.project_key() == project)
            .count();
        if running < limit {
            return Ok(());
        }
        Err(cog_core::SFError::Conflict(format!(
            "任务 {task_id} 进不了 running：项目 {project} 的 running 列已满（{running}/{limit}），\
             上限是准入控制，不放行第 {} 条",
            limit + 1
        )))
    }

    pub async fn start_task(&self, task_id: &str) -> SFResult<()> {
        self.refuse_when_the_running_column_is_full(task_id).await?;
        let now = chrono::Utc::now();
        if self.fg().is_some() {
            cog_core::progress::forget(task_id);
            return self
                .store_transition(
                    task_id,
                    &[TaskStatus::Pending, TaskStatus::Scheduled],
                    "Cannot start task in {} state",
                    |t| {
                        t.status = TaskStatus::Running;
                        t.started_at = Some(now);
                        t.result = t
                            .result
                            .take()
                            .filter(|result| result.get("completion_review").is_some());
                        t.error = None;
                        t.error_cause = None;
                        t.failure_payer = None;
                    },
                    Some(cog_core::TaskEvent::TaskStarted {
                        task_id: task_id.into(),
                        timestamp: now,
                    }),
                )
                .await;
        }
        self.ensure_task_present(task_id).await?;
        let mut inner = self.inner.write().await;
        let task = inner
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| cog_core::SFError::TaskFailed {
                task_id: task_id.into(),
                reason: "Task not found".into(),
            })?;

        if !matches!(task.status, TaskStatus::Pending | TaskStatus::Scheduled) {
            return Err(cog_core::SFError::TaskFailed {
                task_id: task_id.into(),
                reason: format!("Cannot start task in {:?} state", task.status),
            });
        }

        cog_core::progress::forget(task_id);
        task.status = TaskStatus::Running;
        task.started_at = Some(now);
        task.result = task
            .result
            .take()
            .filter(|result| result.get("completion_review").is_some());
        task.error = None;
        task.error_cause = None;
        task.failure_payer = None;
        task.updated_at = now;
        let task_snapshot = task.clone();
        drop(inner);
        self.emit_event(cog_core::TaskEvent::TaskStarted {
            task_id: task_id.into(),
            timestamp: now,
        })
        .await;
        self.persist_task_fine_grained(&task_snapshot).await;
        Ok(())
    }

    /// 任务走到终态时，把它名下的 agent 放掉。
    async fn on_task_terminal(&self, task_id: &str) {
        match self.get_task_checked(task_id).await {
            Ok(Some(sink))
                if matches!(
                    sink.status,
                    TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled
                ) =>
            {
                self.retire_task_agents(task_id).await;
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(
                task_id = %task_id,
                "cannot read the task that reached a terminal state: {e}; \
                 its agents were not retired"
            ),
        }
    }

    /// 放掉一个终态任务名下的 agent。
    ///
    /// 拿不到池子就什么都不做、也不报错：`attach_agent_manager` 与其它启动期装配
    /// 走同一条路，缺了它这一格，回收就不存在——但这与「任务没有 agent」在行为上
    /// 是同一件事，只有名册会一直涨。这条缺口由名册的年龄读数现形，不由这里报错。
    async fn retire_task_agents(&self, task_id: &str) {
        let manager = self
            .agent_manager
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(manager) = manager else {
            return;
        };
        match manager.retire_task_agents(task_id).await {
            Ok(retired) if retired > 0 => tracing::info!(
                task_id,
                retired,
                "retired the agents of a task that reached its terminal state"
            ),
            Ok(_) => {}
            Err(e) => tracing::warn!(
                task_id,
                "could not retire the agents of a terminal task: {e}"
            ),
        }
    }

    pub async fn complete_task(
        &self,
        task_id: &str,
        result: serde_json::Value,
    ) -> SFResult<Vec<String>> {
        if self.fg().is_some() {
            let scheduled = self.complete_task_store(task_id, result).await?;
            self.on_task_terminal(task_id).await;
            return Ok(scheduled);
        }
        self.ensure_task_present(task_id).await?;
        let mut inner = self.inner.write().await;
        let task = inner
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| cog_core::SFError::TaskFailed {
                task_id: task_id.into(),
                reason: "Task not found".into(),
            })?;

        // Guard against race with timeout detector: only complete if still Running.
        if task.status != TaskStatus::Running {
            return Err(cog_core::SFError::TaskFailed {
                task_id: task_id.into(),
                reason: format!(
                    "Cannot complete task in {:?} state — it may have been handled by timeout or retry",
                    task.status
                ),
            });
        }

        task.status = TaskStatus::Completed;
        task.result = Some(result.clone());

        // Auto-schedule dependents whose dependencies are now all completed.
        // 只判定并返回就绪 id，不翻转状态：Scheduled 的单一含义是"已发布到
        // ready 流"，翻转由 publish_ready_tasks → schedule_task 完成。
        let dependents_to_schedule: Vec<String> = inner
            .dependents
            .get(task_id)
            .map(|deps| deps.iter().cloned().collect())
            .unwrap_or_default();

        let mut scheduled = Vec::new();
        for dep_id in dependents_to_schedule {
            if let Some(dep_task) = inner.tasks.get(&dep_id) {
                let all_deps_completed = dep_task.blocked_by.iter().all(|bid| {
                    inner
                        .tasks
                        .get(bid)
                        .map(|t| t.status == TaskStatus::Completed)
                        .unwrap_or(false)
                });
                if all_deps_completed && dep_task.status == TaskStatus::Pending {
                    scheduled.push(dep_id.clone());
                }
            }
        }

        drop(inner);
        self.emit_event(cog_core::TaskEvent::TaskCompleted {
            task_id: task_id.into(),
            result: Some(result.clone()),
            scheduled_dependents: scheduled.clone(),
            timestamp: chrono::Utc::now(),
        })
        .await;

        // Fine-grained persist for completed task and newly scheduled dependents
        let completed_task = {
            let inner = self.inner.read().await;
            inner.tasks.get(task_id).cloned()
        };
        if let Some(ref t) = completed_task {
            self.persist_task_fine_grained(t).await;
        }
        for dep_id in &scheduled {
            let dep_task = {
                let inner = self.inner.read().await;
                inner.tasks.get(dep_id).cloned()
            };
            if let Some(ref t) = dep_task {
                self.persist_task_fine_grained(t).await;
            }
        }

        crate::observable::global_observable().record_task(true);

        self.on_task_terminal(task_id).await;
        Ok(scheduled)
    }

    fn collect_downstream(inner: &Inner, task_id: &str) -> Vec<String> {
        let mut result = Vec::new();
        let mut stack = vec![task_id.to_string()];
        let mut visited = HashSet::new();

        while let Some(current) = stack.pop() {
            if let Some(deps) = inner.dependents.get(&current) {
                for dep_id in deps {
                    if visited.insert(dep_id.clone()) {
                        result.push(dep_id.clone());
                        stack.push(dep_id.clone());
                    }
                }
            }
        }

        result
    }

    /// Fail a task permanently and cascade-cancel every non-terminal
    /// dependent. Failure never returns the row to the queue: a later remedy is
    /// a new intent and a new task, not a retry of this one.
    pub async fn fail_task(
        &self,
        task_id: &str,
        error: String,
        cause: Option<UpstreamFailure>,
        payer: Option<FailureCause>,
    ) -> SFResult<Vec<String>> {
        if self.fg().is_some() {
            let cancelled = self.fail_task_store(task_id, error, cause, payer).await?;
            self.on_task_terminal(task_id).await;
            for dep_id in &cancelled {
                self.on_task_terminal(dep_id).await;
            }
            return Ok(cancelled);
        }

        self.ensure_task_present(task_id).await?;
        let mut inner = self.inner.write().await;
        if inner
            .tasks
            .get(task_id)
            .is_some_and(|task| task.status == TaskStatus::Cancelled)
        {
            return Ok(Vec::new());
        }
        let downstream = Self::collect_downstream(&inner, task_id);
        let now = chrono::Utc::now();
        let failed_task = {
            let task =
                inner
                    .tasks
                    .get_mut(task_id)
                    .ok_or_else(|| cog_core::SFError::TaskFailed {
                        task_id: task_id.into(),
                        reason: "Task not found".into(),
                    })?;
            if task.status.is_terminal() {
                tracing::info!(
                    task_id = %task_id,
                    state = task.status.as_str(),
                    reported = %error,
                    "a failure arrived for a finished task; keeping the outcome it already had"
                );
                return Ok(Vec::new());
            }
            task.status = TaskStatus::Failed;
            task.error = Some(error.clone());
            task.error_cause = cause;
            task.failure_payer = payer;
            task.updated_at = now;
            task.clone()
        };

        let cascade_reason = format!(
            "Cascade cancelled: upstream task '{task_id}' permanently failed with error: {error}"
        );
        let mut cancelled = Vec::new();
        let mut cancelled_tasks = Vec::new();
        for dep_id in downstream {
            if let Some(dep) = inner.tasks.get_mut(&dep_id) {
                if !dep.status.is_terminal() {
                    dep.status = TaskStatus::Cancelled;
                    dep.error = Some(cascade_reason.clone());
                    dep.error_cause = None;
                    dep.updated_at = now;
                    cancelled.push(dep_id.clone());
                    cancelled_tasks.push(dep.clone());
                }
            }
        }
        drop(inner);

        for dep in &cancelled_tasks {
            self.emit_event(cog_core::TaskEvent::TaskCancelled {
                task_id: dep.id.clone(),
                reason: cascade_reason.clone(),
                timestamp: now,
            })
            .await;
        }
        self.emit_event(cog_core::TaskEvent::TaskFailed {
            task_id: task_id.into(),
            error,
            cancelled: cancelled.clone(),
            timestamp: now,
        })
        .await;
        self.persist_task_fine_grained(&failed_task).await;
        for dep in &cancelled_tasks {
            self.persist_task_fine_grained(dep).await;
        }
        crate::observable::global_observable().record_task(false);
        self.on_task_terminal(task_id).await;
        for dep_id in &cancelled {
            self.on_task_terminal(dep_id).await;
        }
        Ok(cancelled)
    }

    /// Return a running task to `Pending` without losing the facts the next
    /// dispatch must reuse. Store mode writes the transition through the
    /// append-only task ledger; memory mode changes the in-memory row.
    pub async fn requeue_task(&self, task_id: &str, reason: &str) -> SFResult<()> {
        if self.fg().is_some() {
            let be = self.fg().expect("store mode");
            let mut task = self.store_task(task_id).await?;
            let expected = [TaskStatus::Running, TaskStatus::Scheduled];
            if !expected.contains(&task.status) {
                return Err(cog_core::SFError::TaskFailed {
                    task_id: task_id.into(),
                    reason: format!("Cannot requeue task in {:?} state", task.status),
                });
            }
            let now = chrono::Utc::now();
            task.status = TaskStatus::Pending;
            task.started_at = None;
            task.error = Some(reason.to_string());
            task.error_cause = None;
            task.failure_payer = None;
            task.updated_at = now;
            be.dag_transition_task(&self.workspace_id, task_id, &expected, &task)
                .await?;
            tracing::info!(task_id, reason, "task returned to pending");
            return Ok(());
        }

        self.ensure_task_present(task_id).await?;
        let mut inner = self.inner.write().await;
        let task = inner
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| cog_core::SFError::TaskFailed {
                task_id: task_id.into(),
                reason: "Task not found".into(),
            })?;
        if !matches!(task.status, TaskStatus::Running | TaskStatus::Scheduled) {
            return Err(cog_core::SFError::TaskFailed {
                task_id: task_id.into(),
                reason: format!("Cannot requeue task in {:?} state", task.status),
            });
        }
        task.status = TaskStatus::Pending;
        task.started_at = None;
        task.error = Some(reason.to_string());
        task.error_cause = None;
        task.failure_payer = None;
        task.updated_at = chrono::Utc::now();
        let snapshot = task.clone();
        drop(inner);
        self.persist_task_fine_grained(&snapshot).await;
        Ok(())
    }

    /// Cancel a task and cascade its dependents. The context's actor, source
    /// and reason are written into the task row and transition fact.
    pub async fn cancel_task(
        &self,
        task_id: &str,
        cancellation: TaskCancellation,
    ) -> SFResult<Vec<String>> {
        if self.fg().is_some() {
            let cancelled = self.cancel_task_store_with(task_id, cancellation).await?;
            self.on_task_terminal(task_id).await;
            for dep_id in &cancelled {
                self.on_task_terminal(dep_id).await;
            }
            return Ok(cancelled);
        }
        let reason = cancellation.reason;
        self.ensure_task_present(task_id).await?;
        let mut inner = self.inner.write().await;
        let task = inner
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| cog_core::SFError::TaskFailed {
                task_id: task_id.into(),
                reason: "Task not found".into(),
            })?;

        task.status = TaskStatus::Cancelled;
        task.error = Some(reason.clone());

        let task_snapshot = task.clone();
        drop(inner);
        self.emit_event(cog_core::TaskEvent::TaskCancelled {
            task_id: task_id.into(),
            reason: reason.clone(),
            timestamp: chrono::Utc::now(),
        })
        .await;
        self.persist_task_fine_grained(&task_snapshot).await;

        let mut inner = self.inner.write().await;
        let mut cancelled = Vec::new();
        let downstream = Self::collect_downstream(&inner, task_id);
        for dep_id in downstream {
            if let Some(t) = inner.tasks.get_mut(&dep_id) {
                if t.status != TaskStatus::Cancelled
                    && t.status != TaskStatus::Failed
                    && t.status != TaskStatus::Completed
                {
                    t.status = TaskStatus::Cancelled;
                    t.error = Some(format!(
                        "Cascade cancelled: upstream task '{}' was cancelled: {}",
                        task_id, reason
                    ));
                    t.error_cause = None;
                    t.updated_at = chrono::Utc::now();
                    cancelled.push(dep_id.clone());
                    drop(inner);
                    self.emit_event(cog_core::TaskEvent::TaskCancelled {
                        task_id: dep_id.clone(),
                        reason: format!(
                            "Cascade cancelled: upstream task '{}' was cancelled: {}",
                            task_id, reason
                        ),
                        timestamp: chrono::Utc::now(),
                    })
                    .await;
                    let dep_snapshot = {
                        let inner = self.inner.read().await;
                        inner.tasks.get(&dep_id).cloned()
                    };
                    if let Some(ref t) = dep_snapshot {
                        self.persist_task_fine_grained(t).await;
                    }
                    inner = self.inner.write().await;
                }
            }
        }

        drop(inner);
        self.on_task_terminal(task_id).await;
        for dep_id in &cancelled {
            self.on_task_terminal(dep_id).await;
        }
        Ok(cancelled)
    }

    pub async fn all_completed(&self) -> bool {
        let tasks = self.all_tasks_unified().await;
        !tasks.is_empty() && tasks.iter().all(|t| t.status == TaskStatus::Completed)
    }

    pub async fn get_task(&self, task_id: &str) -> Option<Task> {
        cog_core::logged_default!(self.get_task_checked(task_id).await)
    }

    /// 同一行，但把读失败留成错误。
    ///
    /// 旧读把三层失败都折成 `None`：库那一次读、「这一行读不出来」、以及真的
    /// 没有这一行。任务详情页在 `None` 上答 404，于是库坏掉的时候，一条还在
    /// 跑的任务被答成「已经被删了」。内存模式下 `ensure_task_present` 的
    /// `TaskFailed` 是「没找到」那一句的载体，照旧读成 `None`；别的错误收口。
    pub async fn get_task_checked(&self, task_id: &str) -> SFResult<Option<Task>> {
        #[cfg(test)]
        if self
            .unreadable_tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(task_id)
        {
            return Err(SFError::Database(format!(
                "store unavailable: cannot read task {task_id}"
            )));
        }
        if let Some(be) = self.fg() {
            return be.dag_get_task(&self.workspace_id, task_id).await;
        }
        match self.ensure_task_present(task_id).await {
            Ok(()) => {}
            Err(SFError::TaskFailed { .. }) => return Ok(None),
            Err(e) => return Err(e),
        }
        let inner = self.inner.read().await;
        Ok(inner.tasks.get(task_id).cloned())
    }

    /// 测试用：让读到这些 id 的那一问答不上来。生产构建里不存在。
    ///
    /// 存储坏掉时读口答 `Err`，内存模式下这条读答 `None`——两种形状在这一格里
    /// 各自如实交出，调用方才分得清它处理的是哪一条。
    #[cfg(test)]
    pub(crate) fn fail_task_reads_of(&self, task_id: &str) {
        self.unreadable_tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(task_id.to_string());
    }

    pub async fn get_all_tasks(&self) -> Vec<Task> {
        self.all_tasks_unified().await
    }

    pub async fn get_dependents(&self, task_id: &str) -> Option<Vec<Task>> {
        cog_core::logged_default!(self.dependents_checked(task_id).await)
    }

    /// 同一份名单，但保留读失败。
    ///
    /// 旧读把三层失败都折成 `None`：名单那一读、名单里每一行的逐条读、以及
    /// 「这一条根本读不出来」。`None` 在任务详情页上画成一张空的关联列表，
    /// 也就是「这条任务没有下游」。库读不出来时这一读要带着错误收口。
    ///
    /// 名单点名的一行真的不在库里时照旧跳过：那是读到了「没有这个答案」，不是
    /// 读失败。
    pub async fn dependents_checked(&self, task_id: &str) -> SFResult<Option<Vec<Task>>> {
        if let Some(be) = self.fg() {
            let ids = be.dag_get_dependents(&self.workspace_id, task_id).await?;
            let mut out = Vec::with_capacity(ids.len());
            for id in ids {
                if let Some(t) = be.dag_get_task(&self.workspace_id, &id).await? {
                    out.push(t);
                }
            }
            return Ok(Some(out));
        }
        let inner = self.inner.read().await;
        Ok(inner.dependents.get(task_id).map(|ids| {
            ids.iter()
                .filter_map(|id| inner.tasks.get(id).cloned())
                .collect()
        }))
    }

    pub async fn get_dependencies(&self, task_id: &str) -> Option<Vec<Task>> {
        cog_core::logged_default!(self.dependencies_checked(task_id).await)
    }

    /// 同一份名单，但保留读失败。理由同 [`Self::dependents_checked`]：旧读把
    /// 任务行那一读与整图那一读的失败折成 `None`，详情页上于是显示「不依赖
    /// 任何任务」。任务真不存在时仍然是 `None`——那是读到的答案。
    pub async fn dependencies_checked(&self, task_id: &str) -> SFResult<Option<Vec<Task>>> {
        if self.fg().is_some() {
            let t = match self.store_task(task_id).await {
                Ok(t) => t,
                Err(SFError::TaskFailed { .. }) => return Ok(None),
                Err(e) => return Err(e),
            };
            let tasks = self.all_tasks_checked().await?;
            let by_id: std::collections::HashMap<&str, &Task> =
                tasks.iter().map(|t| (t.id.as_str(), t)).collect();
            return Ok(Some(
                t.blocked_by
                    .iter()
                    .filter_map(|id| by_id.get(id.as_str()).map(|t| (*t).clone()))
                    .collect(),
            ));
        }
        let inner = self.inner.read().await;
        Ok(inner.dependencies.get(task_id).map(|ids| {
            ids.iter()
                .filter_map(|id| inner.tasks.get(id).cloned())
                .collect()
        }))
    }

    pub async fn get_graph(&self) -> (Vec<Task>, Vec<(String, String)>) {
        cog_core::logged_default!(self.graph_checked().await)
    }

    /// 同一张图，但保留读失败。
    ///
    /// 图读接口交回的是一对空集合时，画出来正是一张干净的空图：没有节点、没有
    /// 边，与一个「一条任务都还没有」的部署同形。库读不出来时这一读要带着错误
    /// 收口，读的人才有东西可以报。
    pub async fn graph_checked(&self) -> SFResult<(Vec<Task>, Vec<(String, String)>)> {
        let tasks = self.all_tasks_checked().await?;
        Ok(Self::graph_from_tasks(&tasks))
    }

    /// 由行推出边：`blocked_by` 的每一项都是一条 `dep -> task` 的边。
    fn graph_from_tasks(tasks: &[Task]) -> (Vec<Task>, Vec<(String, String)>) {
        let mut edges = Vec::new();
        for t in tasks {
            for dep_id in &t.blocked_by {
                edges.push((dep_id.clone(), t.id.clone()));
            }
        }
        (tasks.to_vec(), edges)
    }

    pub async fn delete_task(&self, task_id: &str) -> SFResult<()> {
        if let Some(be) = self.fg() {
            self.store_task(task_id).await?;
            return be.dag_remove_task(&self.workspace_id, task_id).await;
        }
        self.ensure_task_present(task_id).await?;
        let mut inner = self.inner.write().await;
        if !inner.tasks.contains_key(task_id) {
            return Err(cog_core::SFError::TaskFailed {
                task_id: task_id.into(),
                reason: "Task not found".into(),
            });
        }

        // Remove this task from dependents of its dependencies
        if let Some(deps) = inner.dependencies.get(task_id) {
            for dep_id in deps.clone() {
                if let Some(dependents) = inner.dependents.get_mut(&dep_id) {
                    dependents.remove(task_id);
                }
            }
        }

        // Remove this task from dependencies of its dependents
        if let Some(dependents) = inner.dependents.get(task_id) {
            for dependent_id in dependents.clone() {
                if let Some(deps) = inner.dependencies.get_mut(&dependent_id) {
                    deps.remove(task_id);
                }
            }
        }

        inner.tasks.remove(task_id);
        inner.dependencies.remove(task_id);
        inner.dependents.remove(task_id);
        if let Some(ref backend) = self.state_backend {
            let workspace_id = self.workspace_id.clone();
            let task_id = task_id.to_string();
            let backend = backend.clone();
            tokio::spawn(async move {
                if let Err(e) = backend.dag_remove_task(&workspace_id, &task_id).await {
                    tracing::warn!("dag_remove_task failed for {}: {}", task_id, e);
                }
            });
        }

        Ok(())
    }
}

use async_trait::async_trait;

/// Whether `held` may stand for `incoming` when the id is already in the graph:
/// a redelivery of the same piece of work, or a verdict row written over an id
/// the caller already knows.
///
/// Only the submission is compared. Status and timestamps move on their own
/// after the row lands, so a replay days later still reads as the same task;
/// what a redelivery must reproduce is what was asked for.
///
/// A Failed or Cancelled row is a verdict, not work: the failure path
/// re-injects the plan's own rows with that status to record why they will not
/// run. It starts nothing and releases nothing, so a held id is the expected
/// outcome there even though its payload is not the payload of the held row.
fn may_be_skipped(held: &Task, incoming: &Task) -> bool {
    if matches!(incoming.status, TaskStatus::Failed | TaskStatus::Cancelled) {
        return true;
    }
    held.task_type == incoming.task_type && held.input == incoming.input
}

/// What the held row is missing that this submission carries.
///
/// A batch is idempotent by id: an id the graph already holds is dropped rather
/// than written. That is right for a redelivery of the same work and wrong for a
/// row that was persisted first and promoted second -- a caller that wanted a
/// row to read back before submitting it, and then submits a row carrying the
/// goal, the parent, the answer's carrier and the planner's verdict. The row's
/// existence is exactly the reason the promotion does not run, so the second
/// phase silently does nothing and the row stays half-written: it answers
/// `tasks/get`, it just never says which goal it serves or where its answer
/// lands. Nothing downstream can tell that apart from a submission whose
/// promotion is still in flight.
///
/// Only the fields a caller can fill *after* the row exists are listed, and only
/// to fill an absence: a held row that already carries a value keeps it, so a
/// re-drive of a decomposition cannot overwrite where the last one put the
/// answer. Writing over an existing value is a different decision -- who owns
/// this row -- and it is not made here.
fn missing_enrichment(held: &Task, incoming: &Task) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if held.event_id.is_none() && incoming.event_id.is_some() {
        missing.push("event_id");
    }
    if held.parent_task_id.is_none() && incoming.parent_task_id.is_some() {
        missing.push("parent_task_id");
    }
    if held.sink_task_id.is_none() && incoming.sink_task_id.is_some() {
        missing.push("sink_task_id");
    }
    if held.action_planner_meta.is_none() && incoming.action_planner_meta.is_some() {
        missing.push("action_planner_meta");
    }
    if held.face_id.is_none() && incoming.face_id.is_some() {
        missing.push("face_id");
    }
    if !held.states_how_it_ends() && incoming.states_how_it_ends() {
        missing.push("terminal");
    }
    missing
}

/// The acceptance criteria this row's own submission stated, for a row that
/// never received them.
///
/// A row submitted as verified skips decomposition, so no planner ever writes
/// "what done means" onto it: the submission is the only statement, and it
/// travels under `acceptance` in the row's input. Until the door that accepts
/// verified rows copied that field, the statement stayed in the input and the
/// row was held by the dispatcher forever -- it never starts, while the 202 the
/// caller got back reads exactly like work in progress. Three rows were live
/// that way on 2026-11-03, two of them with their criteria already written in
/// the input they still carry.
///
/// Absences only: a row that already carries criteria keeps them, whatever its
/// input says. Blank entries are dropped -- a list of empty strings is a list
/// that says nothing, and a dispatcher that only asks whether the list is empty
/// would take it as an answer.
fn acceptance_left_in_input(row: &Task) -> Vec<String> {
    if row.states_how_it_ends() {
        return Vec::new();
    }
    row.input
        .get("acceptance")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Give a row that states its acceptance in its own input the criteria it
/// states, and report what was given.
///
/// This is meant to run whenever the graph is touched by a submission, which is
/// what makes the repair independent of anybody re-submitting the same id: the
/// row carries its own statement, so nobody has to be told which rows are
/// broken. It is also the backstop for a writer that builds a row without going
/// through the door that now carries the criteria for verified submissions.
///
/// Returns `(task id, kind, number of criteria)` so the caller can log the names:
/// a count alone cannot be acted on.
///
/// Only a pending row: a row that already started had a criterion or the
/// dispatcher would not have opened it, and a terminal row's verdict does not
/// change because a field arrived late -- touching it would only move a
/// timestamp readers sort by.
fn carry_stated_acceptance(row: &mut Task) -> Option<(String, String, usize)> {
    if row.status != TaskStatus::Pending {
        return None;
    }
    let stated = acceptance_left_in_input(row);
    if stated.is_empty() {
        return None;
    }
    let given = (row.id.clone(), row.task_type.kind_key(), stated.len());
    row.terminal = stated.join("\n");
    row.updated_at = chrono::Utc::now();
    Some(given)
}

/// Fill what the held row lacks from the submission that carried it. Absences
/// only -- see [`missing_enrichment`] for why this never overwrites.
fn carry_enrichment(held: &mut Task, incoming: &Task) {
    if held.event_id.is_none() {
        held.event_id = incoming.event_id.clone();
    }
    if held.parent_task_id.is_none() {
        held.parent_task_id = incoming.parent_task_id.clone();
    }
    if held.sink_task_id.is_none() {
        held.sink_task_id = incoming.sink_task_id.clone();
    }
    if held.action_planner_meta.is_none() {
        held.action_planner_meta = incoming.action_planner_meta.clone();
    }
    if held.face_id.is_none() {
        held.face_id = incoming.face_id.clone();
    }
    if !held.states_how_it_ends() {
        held.terminal = incoming.terminal.clone();
    }
    // The row did change, so its timestamp has to move with it: a reader that
    // sorts by `updated_at` would otherwise show a promoted row as untouched
    // since the day it was persisted.
    held.updated_at = chrono::Utc::now();
}

/// One line per reused id: whose row holds it and what state that row is in.
/// The first question a reader has is which plan this submission would have
/// started depending on.
fn reused_id_note(held: &Task, incoming: &Task) -> String {
    format!(
        "'{}' is held by goal {} ({}) while this submission belongs to goal {}",
        incoming.id,
        held.event_id.as_deref().unwrap_or("unknown"),
        held.status.as_str(),
        incoming.event_id.as_deref().unwrap_or("unknown"),
    )
}

/// The refusal a batch gets when any id in it was reused for different work.
/// The whole batch is refused rather than the offending rows skipped: the rest
/// of the plan names those ids as predecessors, so queueing it would attach it
/// to rows that settle for unrelated reasons — or never settle, which is how
/// seven rows sat Pending for fifteen hours.
fn reused_ids_refusal(reused: &[String]) -> cog_core::SFError {
    cog_core::SFError::Validation(format!(
        "refusing the submission: task ids reused for different work — {}. \
         Skipping them would leave the rest of the plan waiting on the held rows",
        reused.join("; ")
    ))
}

/// 在依赖图（task → blocked_by 集合）上 DFS 检测环，两种模式共用。
fn detect_cycle_graph(deps: &HashMap<String, HashSet<String>>) -> Option<Vec<String>> {
    fn dfs(
        node: &str,
        deps: &HashMap<String, HashSet<String>>,
        visited: &mut HashSet<String>,
        stack: &mut HashSet<String>,
        path: &mut Vec<String>,
    ) -> Option<Vec<String>> {
        visited.insert(node.to_string());
        stack.insert(node.to_string());
        path.push(node.to_string());

        if let Some(children) = deps.get(node) {
            for dep in children {
                if !visited.contains(dep) {
                    if let Some(cycle) = dfs(dep, deps, visited, stack, path) {
                        return Some(cycle);
                    }
                } else if stack.contains(dep) {
                    let idx = path.iter().position(|p| p == dep).unwrap_or(0);
                    return Some(path[idx..].to_vec());
                }
            }
        }

        path.pop();
        stack.remove(node);
        None
    }

    let mut visited = HashSet::new();
    let mut stack = HashSet::new();
    let mut path = Vec::new();
    for task_id in deps.keys() {
        if !visited.contains(task_id) {
            if let Some(cycle) = dfs(task_id, deps, &mut visited, &mut stack, &mut path) {
                return Some(cycle);
            }
        }
    }
    None
}

#[async_trait]
impl cog_core::DagExecutor for DagExecutor {
    async fn submit_goal(&self, goal: &str, tasks: Vec<Task>) -> SFResult<()> {
        self.submit_goal(goal, tasks).await
    }

    async fn add_tasks_batch(&self, tasks: Vec<Task>) -> SFResult<Vec<String>> {
        self.add_tasks_batch(tasks).await
    }

    async fn add_task(&self, task: Task) -> SFResult<()> {
        self.add_task(task).await
    }

    async fn replace_task(&self, task: Task) -> SFResult<()> {
        self.replace_task(task).await
    }

    async fn start_task(&self, task_id: &str) -> SFResult<()> {
        self.start_task(task_id).await
    }

    async fn complete_task(
        &self,
        task_id: &str,
        result: serde_json::Value,
    ) -> SFResult<Vec<String>> {
        self.complete_task(task_id, result).await
    }

    async fn fail_task(
        &self,
        task_id: &str,
        error: String,
        cause: Option<UpstreamFailure>,
        payer: Option<FailureCause>,
    ) -> SFResult<Vec<String>> {
        DagExecutor::fail_task(self, task_id, error, cause, payer).await
    }

    async fn requeue_task(&self, task_id: &str, reason: &str) -> SFResult<()> {
        DagExecutor::requeue_task(self, task_id, reason).await
    }

    async fn cancel_task(
        &self,
        task_id: &str,
        cancellation: TaskCancellation,
    ) -> SFResult<Vec<String>> {
        self.cancel_task(task_id, cancellation).await
    }

    async fn find_ready_tasks(&self) -> Vec<Task> {
        self.find_ready_tasks().await
    }

    async fn get_ready_tasks(&self) -> Vec<Task> {
        self.get_ready_tasks().await
    }

    async fn get_ready_tasks_checked(&self) -> SFResult<Vec<Task>> {
        self.ready_tasks_checked().await
    }

    async fn get_all_tasks(&self) -> Vec<Task> {
        self.get_all_tasks().await
    }

    /// 委托给同名固有方法（与相邻几格同一形状）：那里的判断分有存储与无存储，
    /// 把读失败原样交回。控制面经 `Arc<dyn DagExecutor>` 拿到它是外部读的那条腿。
    async fn all_tasks_checked(&self) -> SFResult<Vec<Task>> {
        self.all_tasks_checked().await
    }

    async fn get_venue_tasks(&self) -> Vec<Task> {
        self.get_venue_tasks().await
    }

    async fn get_venue_tasks_checked(&self) -> SFResult<Vec<Task>> {
        self.venue_tasks_checked().await
    }

    async fn get_task(&self, task_id: &str) -> Option<Task> {
        self.get_task(task_id).await
    }

    async fn get_task_checked(&self, task_id: &str) -> SFResult<Option<Task>> {
        self.get_task_checked(task_id).await
    }

    async fn get_dependents(&self, task_id: &str) -> Option<Vec<Task>> {
        self.get_dependents(task_id).await
    }

    async fn get_dependents_checked(&self, task_id: &str) -> SFResult<Option<Vec<Task>>> {
        self.dependents_checked(task_id).await
    }

    async fn get_dependencies(&self, task_id: &str) -> Option<Vec<Task>> {
        self.get_dependencies(task_id).await
    }

    async fn get_dependencies_checked(&self, task_id: &str) -> SFResult<Option<Vec<Task>>> {
        self.dependencies_checked(task_id).await
    }

    async fn get_graph(&self) -> (Vec<Task>, Vec<(String, String)>) {
        self.get_graph().await
    }

    async fn get_graph_checked(&self) -> SFResult<(Vec<Task>, Vec<(String, String)>)> {
        self.graph_checked().await
    }

    async fn delete_task(&self, task_id: &str) -> SFResult<()> {
        self.delete_task(task_id).await
    }

    async fn all_completed(&self) -> bool {
        self.all_completed().await
    }
}

/// The pending rows the dispatcher is holding for want of a criterion, grouped
/// by the kind of work they are.
fn unclosable_kinds(tasks: &[Task]) -> std::collections::BTreeMap<String, Vec<String>> {
    let mut unclosable: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for t in tasks.iter().filter(|t| t.status == TaskStatus::Pending) {
        if crate::ready_queue::held_for_want_of_a_criterion(t) {
            unclosable
                .entry(t.task_type.kind_key())
                .or_default()
                .push(t.id.clone());
        }
    }
    unclosable
}

/// Say which kinds have pending work the dispatcher is holding for want of a
/// criterion, once per process per kind.
///
/// The scan runs on every poll, and a held row stays held, so the log line has
/// to be an event rather than a level: repeating it every poll trains the
/// reader to skip it, which is the same as not logging at all. Once per kind is
/// what makes it actionable -- the reader learns the kind, fixes its producer or
/// adds it to a settle pass, and the next deploy says whether that worked.
///
/// The line names the rows, not just how many. A reader given only a kind and a
/// count cannot act on it: the first two rows found this way had to be hunted
/// down in the database by hand, and one of them was holding a criterion the
/// whole time, in a field the dispatcher does not read.
fn name_unclosable_kinds(unclosable: &std::collections::BTreeMap<String, Vec<String>>) {
    static NAMED: std::sync::OnceLock<std::sync::Mutex<HashSet<String>>> =
        std::sync::OnceLock::new();
    let named = NAMED.get_or_init(|| std::sync::Mutex::new(HashSet::new()));
    let Ok(mut named) = named.lock() else {
        return;
    };
    for (kind, ids) in unclosable {
        if named.insert(kind.clone()) {
            // The first few are enough to go and look; a kind with hundreds
            // would otherwise put the same text on one line forever.
            // cap: fixed — 前几行够照着去查；行数本身在同一条日志里另印（rows=），
            // keep: 删掉后日志把整段行打出来，判词被行内容淹没；由「前几行够照着去查」兜住
            // 截断不丢事实，只丢重复
            const NAMED_ROWS: usize = 5;
            let shown: Vec<&str> = ids.iter().take(NAMED_ROWS).map(String::as_str).collect();
            tracing::warn!(
                kind,
                rows = ids.len(),
                task_ids = ?shown,
                "pending work is not dispatched because it states no acceptance criterion; the \
                 rows stay on the board until their producer or a settle pass gives them one"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::{AgentState, ContextBoard, Event, StateBackend, TaskType};

    /// 一条自我进化任务，落进过程内队列——与现网那批 `change-ledger-*` 同形。
    fn evolution_task(id: &str) -> Task {
        Task::new(
            id,
            TaskType::Generator,
            serde_json::json!({ "evolution_mode": "generate_change" }),
        )
    }

    /// 行自己的提交写了判据，行上就必须有。
    ///
    /// 带 `planner.verified` 的提交不经过分解，没有 planner 会把「怎样算做完」
    /// 写到行上；提交是唯一的出处，而它写在 `input.acceptance` 里。这一格判的是
    /// 图这个共同写者把它接过来：否则派发器永远扣住这条行，调用方拿到的 202 读起来
    /// 却像活正在做。
    #[tokio::test]
    async fn a_row_whose_input_states_its_acceptance_is_given_it() {
        let dag = DagExecutor::new("ws-carried-acceptance".into());
        let mut stated = evolution_task("states-it-in-input");
        stated.input = serde_json::json!({
            "goal": "把判据写在提交里",
            "acceptance": ["这条行的判据在行上读得回来", "  ", "第二句不为空白也留着"],
        });
        dag.add_task(stated).await.unwrap();

        let held = dag.get_task("states-it-in-input").await.unwrap();
        assert_eq!(
            held.how_it_ends(),
            vec![
                "这条行的判据在行上读得回来".to_string(),
                "第二句不为空白也留着".to_string()
            ],
            "空白条目不进判据，其余原样搬上来: {:?}",
            held.how_it_ends()
        );
        assert!(
            crate::ready_queue::is_dispatchable_work(&held),
            "带着判据的行必须可派发，否则这一格什么都没证明"
        );
    }

    /// 没说判据的行照旧被扣住：这条修的是「说了却没接过来」，不是替谁编一句。
    #[tokio::test]
    async fn a_row_that_states_no_acceptance_is_still_held() {
        let dag = DagExecutor::new("ws-no-acceptance".into());
        dag.add_task(evolution_task("says-nothing")).await.unwrap();

        let held = dag.get_task("says-nothing").await.unwrap();
        assert!(!held.states_how_it_ends());
        assert!(
            crate::ready_queue::held_for_want_of_a_criterion(&held),
            "说不出判据的行仍然要被扣住，而不是随便找一句话填上"
        );
    }

    /// 已经带着判据的行不被输入覆盖：输入是提交时说的，行上是活的当前判据。
    #[test]
    fn a_row_that_already_carries_criteria_keeps_them() {
        let mut row = evolution_task("already-states-it");
        row.terminal = ["行上的这一句"].join("；");
        row.input = serde_json::json!({ "acceptance": ["输入里的那一句"] });

        assert!(
            carry_stated_acceptance(&mut row).is_none(),
            "不该报告「补上了」"
        );
        assert_eq!(row.how_it_ends(), vec!["行上的这一句".to_string()]);
    }

    /// 终态行不动：它已经有过判词，晚到的字段改不了那个判词，只会挪动读面排序的时钟。
    #[test]
    fn a_row_that_is_already_over_is_not_touched() {
        let mut row = evolution_task("already-over");
        row.status = TaskStatus::Completed;
        row.input = serde_json::json!({ "acceptance": ["迟到的判据"] });
        let before = row.updated_at;

        assert!(carry_stated_acceptance(&mut row).is_none());
        assert!(!row.states_how_it_ends());
        assert_eq!(row.updated_at, before);
    }

    /// 盘上那批先落行、判据留在输入里的旧行，靠这趟补上——不需要谁重新提交同一个 id。
    #[test]
    fn a_row_written_before_the_copy_step_is_healed_in_place() {
        let mut row = evolution_task("written-before-the-door");
        row.input = serde_json::json!({ "acceptance": ["旧行自己的判据"] });
        row.updated_at = chrono::Utc::now() - chrono::Duration::hours(1);
        let before = row.updated_at;

        let healed = carry_stated_acceptance(&mut row);
        assert_eq!(
            healed,
            Some((
                "written-before-the-door".to_string(),
                "generator".to_string(),
                1
            ))
        );
        assert_eq!(row.how_it_ends(), vec!["旧行自己的判据".to_string()]);
        assert!(
            row.updated_at > before,
            "补过的行要推进 updated_at，否则按它排序的读面看不出这一行动过"
        );
    }

    /// A store that answers both listers and records which one was asked.
    ///
    /// The two read the same rows and differ only in the query they cost, so an
    /// assertion on the answer cannot tell them apart. The counters are the
    /// reading: a periodic pass that asks for every row in the workspace is the
    /// difference between a control plane that fits in the database's budget and
    /// one that does not.
    #[derive(Default)]
    struct CountingTaskStore {
        tasks: tokio::sync::Mutex<Vec<Task>>,
        wide_reads: std::sync::atomic::AtomicUsize,
        narrow_reads: std::sync::atomic::AtomicUsize,
        /// 问过整份 live 集几次。`wide_reads` 数的是整张表，这一格数的是判据只要
        /// 一个状态、却按「所有还能影响派发的行」去读的那一问。
        live_reads: std::sync::atomic::AtomicUsize,
        /// 读一列的那一问答不上来。零行与读不出来在准入守卫那里是两个方向相反
        /// 的结论，这一格就是用来把后者的形状交出来的。
        status_read_fails: std::sync::atomic::AtomicBool,
        /// 下一次读一行答不上来，只答一次。守卫靠这一读把「任务不存在」与「读
        /// 不出来」分开；只失败一次，才能让紧跟着的状态迁移照常读到那一行——否则
        /// 两条路径的错看起来一模一样，测不出守卫自己有没有跳过。
        task_read_fails: std::sync::atomic::AtomicBool,
        /// 读场地那一列的那一问答不上来。看板要把「读不出来」与「一块空板」
        /// 分开，这一格用来交出前者的形状。
        venue_read_fails: std::sync::atomic::AtomicBool,
        /// 读还能派发的那些行的那一问答不上来。派发那一趟要把「读不出来」与
        /// 「队列是空的」分开，这一格用来交出前者的形状。
        live_read_fails: std::sync::atomic::AtomicBool,
        /// 读整张图的那一问答不上来。就绪队列是把整张图按判据筛出来的，筛不出来
        /// 与「没有一条就绪」在集合面上同形，这一格用来交出前者的形状。
        all_read_fails: std::sync::atomic::AtomicBool,
        /// 读下游名单的那一问答不上来。详情页把「读不出来」与「没有下游」
        /// 画成同一张空列表，这一格用来交出前者的形状。
        dependents_read_fails: std::sync::atomic::AtomicBool,
        /// 第几次读一行答不上来（从 1 数；0 是关）。`task_read_fails` 只错第一读，
        /// 而「写被拒之后的复核读不出来」要的是第一读成功、第二读失败——次序
        /// 反过来的那一支只能按第几次来点。
        task_read_fail_on: std::sync::atomic::AtomicUsize,
        /// 读过一行几次。与上一格配成一对，两格合起来判的是次序。
        task_reads_taken: std::sync::atomic::AtomicUsize,
        /// 条件写答不上来。终态的写被拒之后紧跟着要复核那一行，复核读不出来的
        /// 那一支只有先让写失败才走得到。
        transition_fails: std::sync::atomic::AtomicBool,
        /// 一次慢读交出的陈旧 Running 列：夹具用它模拟「扫描读到过期快照，
        /// 期间持有者已经续期」的时序。`None` 时按当前任务表回答。
        stale_running_column: tokio::sync::Mutex<Option<Vec<Task>>>,
        /// 条件写被调用了几次，用来断言陈旧快照没有触发回收写。
        transition_calls: std::sync::atomic::AtomicUsize,
    }

    impl CountingTaskStore {
        fn wide_reads(&self) -> usize {
            self.wide_reads.load(std::sync::atomic::Ordering::Relaxed)
        }
        fn narrow_reads(&self) -> usize {
            self.narrow_reads.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    #[async_trait::async_trait]
    impl StateBackend for CountingTaskStore {
        fn dag_supports_fine_grained(&self) -> bool {
            true
        }
        async fn get_agent_state(&self, _agent_id: &str) -> SFResult<Option<AgentState>> {
            Ok(None)
        }
        async fn set_agent_state(&self, _agent_id: &str, _state: &AgentState) -> SFResult<()> {
            Ok(())
        }
        async fn cas_agent_state(
            &self,
            _agent_id: &str,
            _expected: &AgentState,
            _new: &AgentState,
        ) -> SFResult<bool> {
            Ok(true)
        }
        async fn append_event(&self, _task_id: &str, _event: &Event) -> SFResult<u64> {
            Ok(0)
        }
        async fn get_events(
            &self,
            _task_id: &str,
            _offset: u64,
            _limit: usize,
        ) -> SFResult<Vec<Event>> {
            Ok(Vec::new())
        }
        async fn get_board(&self, _task_id: &str) -> SFResult<Option<ContextBoard>> {
            Ok(None)
        }
        async fn set_board_field(
            &self,
            _task_id: &str,
            _field: &str,
            _value: &str,
        ) -> SFResult<()> {
            Ok(())
        }
        async fn delete_board(&self, _task_id: &str) -> SFResult<()> {
            Ok(())
        }
        async fn remove_board_field(&self, _task_id: &str, _field: &str) -> SFResult<()> {
            Ok(())
        }
        async fn dag_get_task(&self, _workspace_id: &str, task_id: &str) -> SFResult<Option<Task>> {
            let nth = self
                .task_reads_taken
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                + 1;
            if self
                .task_read_fail_on
                .load(std::sync::atomic::Ordering::Relaxed)
                == nth
            {
                return Err(SFError::Database(format!(
                    "store unavailable: cannot read task {task_id}"
                )));
            }
            if self
                .task_read_fails
                .swap(false, std::sync::atomic::Ordering::Relaxed)
            {
                return Err(SFError::Database(format!(
                    "store unavailable: cannot read task {task_id}"
                )));
            }
            Ok(self
                .tasks
                .lock()
                .await
                .iter()
                .find(|t| t.id == task_id)
                .cloned())
        }
        async fn dag_get_all_tasks(&self, _workspace_id: &str) -> SFResult<Vec<Task>> {
            self.wide_reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if self
                .all_read_fails
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                return Err(SFError::Database(
                    "store unavailable: cannot read the graph".into(),
                ));
            }
            Ok(self.tasks.lock().await.clone())
        }
        /// 下游名单：扫一遍行，谁的 `blocked_by` 点到这条任务，谁就是它的下游。
        /// 带一个开关，详情页把「读不出来」与「没有下游」画成同一张空列表。
        async fn dag_get_dependents(
            &self,
            _workspace_id: &str,
            task_id: &str,
        ) -> SFResult<Vec<String>> {
            if self
                .dependents_read_fails
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                return Err(SFError::Database(format!(
                    "store unavailable: cannot read the dependents of {task_id}"
                )));
            }
            Ok(self
                .tasks
                .lock()
                .await
                .iter()
                .filter(|t| t.blocked_by.iter().any(|dep| dep == task_id))
                .map(|t| t.id.clone())
                .collect())
        }
        async fn dag_get_live_tasks(&self, _workspace_id: &str) -> SFResult<Vec<Task>> {
            self.live_reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.narrow_reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if self
                .live_read_fails
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                return Err(SFError::Database(
                    "store unavailable: cannot read the live rows".into(),
                ));
            }
            Ok(self
                .tasks
                .lock()
                .await
                .iter()
                .filter(|t| t.status.affects_dispatch())
                .cloned()
                .collect())
        }
        async fn dag_get_tasks_in_status(
            &self,
            _workspace_id: &str,
            status: TaskStatus,
        ) -> SFResult<Vec<Task>> {
            self.narrow_reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if self
                .status_read_fails
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                return Err(SFError::Database(format!(
                    "store unavailable: cannot read the {status:?} column"
                )));
            }
            if status == TaskStatus::Running {
                if let Some(stale) = self.stale_running_column.lock().await.clone() {
                    return Ok(stale);
                }
            }
            Ok(self
                .tasks
                .lock()
                .await
                .iter()
                .filter(|t| t.status == status)
                .cloned()
                .collect())
        }
        /// 场地那一读，带一个开关：看板把「读不出来」与「一块空板」分开，
        /// 这一格用来交出前者的形状。
        async fn dag_get_venue_tasks(&self, _workspace_id: &str) -> SFResult<Vec<Task>> {
            if self
                .venue_read_fails
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                return Err(SFError::Database(
                    "store unavailable: cannot read the venue rows".into(),
                ));
            }
            Ok(self
                .tasks
                .lock()
                .await
                .iter()
                .filter(|t| t.venue_label().is_some())
                .cloned()
                .collect())
        }
        /// 与 postgres 那一份同形：数一条分组，不取行。这里必须覆盖，否则默认实现会
        /// 退回 `dag_get_all_tasks`，而 `wide_reads` 正是用来抓那种退回的。
        async fn dag_task_status_counts(
            &self,
            _workspace_id: &str,
        ) -> SFResult<Vec<(String, u64)>> {
            self.narrow_reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tasks = self.tasks.lock().await;
            let mut counts: Vec<(String, u64)> = Vec::new();
            for task in tasks.iter() {
                let key = task.status.as_str().to_string();
                match counts.iter_mut().find(|(state, _)| *state == key) {
                    Some(cell) => cell.1 += 1,
                    None => counts.push((key, 1)),
                }
            }
            Ok(counts)
        }
        async fn dag_get_tasks_in_states(
            &self,
            _workspace_id: &str,
            states: &[TaskStatus],
        ) -> SFResult<Vec<Task>> {
            self.narrow_reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(self
                .tasks
                .lock()
                .await
                .iter()
                .filter(|t| states.contains(&t.status))
                .cloned()
                .collect())
        }
        async fn dag_set_task(
            &self,
            _workspace_id: &str,
            task_id: &str,
            task: &Task,
        ) -> SFResult<()> {
            let mut tasks = self.tasks.lock().await;
            match tasks.iter_mut().find(|t| t.id == task_id) {
                Some(row) => *row = task.clone(),
                None => tasks.push(task.clone()),
            }
            Ok(())
        }
        async fn dag_transition_task(
            &self,
            _workspace_id: &str,
            _task_id: &str,
            _expected: &[TaskStatus],
            _updated: &Task,
        ) -> SFResult<()> {
            self.transition_calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if self
                .transition_fails
                .swap(false, std::sync::atomic::Ordering::Relaxed)
            {
                return Err(SFError::Conflict(
                    "store refused the conditional write".into(),
                ));
            }
            Ok(())
        }
    }

    /// 无共享存储时行为不变：仍然是 "Task not found"。
    #[tokio::test]
    async fn test_missing_task_without_backend_still_errors() {
        let pod = DagExecutor::new("ws-solo".into());
        let err = pod.start_task("nope").await.unwrap_err();
        assert!(err.to_string().contains("Task not found"));
    }

    /// 终态双副本：两个 DagExecutor 共享一个支持细粒度 dag_* 的后端，
    /// 模拟双 pod —— 内存不再权威，所有读写直落共享存储。
    fn fg_pods() -> (DagExecutor, DagExecutor) {
        let backend: Arc<dyn StateBackend> = Arc::new(cog_test_support::MemoryStateBackend::new());
        (
            DagExecutor::new("ws-fg".into()).with_state_backend(backend.clone()),
            DagExecutor::new("ws-fg".into()).with_state_backend(backend),
        )
    }

    fn chain(ids: &[&str]) -> Vec<Task> {
        ids.iter()
            .enumerate()
            .map(|(i, id)| {
                let mut t = Task::new(*id, TaskType::Generator, serde_json::json!({}));
                if i > 0 {
                    t.blocked_by = vec![ids[i - 1].to_string()];
                }
                t
            })
            .collect()
    }

    /// 幂等的边界是「同一份工作」，不是「同一个 id」：同一任务重投（类型与输入
    /// 逐字节相同）必须被吞掉，而拿旧 id 装新活要把整份提交判退——否则其余各行的
    /// `blocked_by` 会挂到别人的行上。
    #[tokio::test]
    async fn a_redelivery_of_the_same_task_is_still_idempotent() {
        let dag = DagExecutor::new("ws-replay".into());
        let task = Task::new("t1", TaskType::Generator, serde_json::json!({"goal": "a"}));
        assert_eq!(
            dag.add_tasks_batch(vec![task.clone()]).await.unwrap(),
            vec!["t1".to_string()]
        );
        let queued = dag.add_tasks_batch(vec![task]).await.unwrap();
        assert!(queued.is_empty(), "a replay queues nothing: {queued:?}");
        assert_eq!(dag.get_all_tasks().await.len(), 1);
    }

    #[tokio::test]
    async fn an_id_reused_for_different_work_refuses_the_whole_batch() {
        let dag = DagExecutor::new("ws-reuse".into());
        dag.add_tasks_batch(vec![Task::new(
            "t1",
            TaskType::Generator,
            serde_json::json!({"goal": "old"}),
        )])
        .await
        .unwrap();

        let mut dependent = Task::new(
            "t5",
            TaskType::Generator,
            serde_json::json!({"goal": "new"}),
        );
        dependent.blocked_by = vec!["t1".into()];
        let err = dag
            .add_tasks_batch(vec![
                Task::new(
                    "t1",
                    TaskType::Generator,
                    serde_json::json!({"goal": "new"}),
                ),
                dependent,
            ])
            .await
            .unwrap_err();
        let text = err.to_string();
        assert!(text.contains("reused for different work"), "{text}");
        assert!(text.contains("'t1'"), "{text}");
        // 整份判退：t5 也没有进图，否则它会挂到一条与它无关的前驱上。
        assert!(dag.get_task("t5").await.is_none());
        let held = dag.get_task("t1").await.unwrap();
        assert_eq!(
            held.input,
            serde_json::json!({"goal": "old"}),
            "the held row is untouched"
        );
    }

    #[tokio::test]
    async fn the_store_path_refuses_an_id_reused_for_different_work() {
        let backend: Arc<dyn StateBackend> = Arc::new(cog_test_support::MemoryStateBackend::new());
        let dag = DagExecutor::new("ws-reuse-fg".into()).with_state_backend(backend);
        dag.add_tasks_batch(vec![Task::new(
            "t1",
            TaskType::Generator,
            serde_json::json!({"goal": "old"}),
        )])
        .await
        .unwrap();
        let mut dependent = Task::new(
            "t5",
            TaskType::Generator,
            serde_json::json!({"goal": "new"}),
        );
        dependent.blocked_by = vec!["t1".into()];
        let err = dag
            .add_tasks_batch(vec![
                Task::new(
                    "t1",
                    TaskType::Generator,
                    serde_json::json!({"goal": "new"}),
                ),
                dependent,
            ])
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("reused for different work"),
            "{err}"
        );
        assert_eq!(dag.get_all_tasks().await.len(), 1);
        assert!(dag.get_task("t5").await.is_none());
    }

    /// 没有依赖边的批次照旧幂等跳过：一个面自己的任务、一条意图的单条重投都用稳定
    /// id，但没有边会挂到被占的那一行上，判退会把本来要跳过的工作挡死。
    #[tokio::test]
    async fn an_independent_id_reuse_is_still_skipped() {
        let dag = DagExecutor::new("ws-reuse-independent".into());
        dag.add_tasks_batch(vec![Task::new(
            "face:release",
            TaskType::Generator,
            serde_json::json!({"goal": "old text"}),
        )])
        .await
        .unwrap();
        let queued = dag
            .add_tasks_batch(vec![Task::new(
                "face:release",
                TaskType::Generator,
                serde_json::json!({"goal": "edited text"}),
            )])
            .await
            .unwrap();
        assert!(queued.is_empty(), "the held id is skipped: {queued:?}");
    }

    /// 判退本身也要落得下去：失败路径把自己的行以 Failed 重投，id 必然被占，
    /// 而那一行不是新工作——它不启动任何东西，也不挡任何东西。
    #[tokio::test]
    async fn a_failed_verdict_row_is_held_rather_than_refused() {
        let dag = DagExecutor::new("ws-verdict".into());
        dag.add_tasks_batch(vec![Task::new(
            "t1",
            TaskType::Generator,
            serde_json::json!({"goal": "old"}),
        )])
        .await
        .unwrap();
        let mut verdict = Task::new(
            "t1",
            TaskType::Generator,
            serde_json::json!({"goal": "new"}),
        );
        verdict.status = TaskStatus::Failed;
        let queued = dag.add_tasks_batch(vec![verdict]).await.unwrap();
        assert!(queued.is_empty(), "the verdict is held: {queued:?}");
    }

    /// A row persisted before it is promoted: the second submission carries the
    /// goal, the parent and the row that answers for it, and the id is already
    /// in the graph. Skipping it because "the row is already there" leaves the
    /// row exactly as empty as the pre-placed one — it answers `tasks/get` and
    /// never says which goal it serves or where its answer lands, which reads
    /// downstream as work still in flight.
    ///
    /// principle: feedback_an_idempotent_batch_skips_the_row_that_was_supposed_to_carry_the_new_fields
    #[tokio::test]
    async fn a_row_persisted_before_its_promotion_is_promoted_rather_than_skipped() {
        let dag = DagExecutor::new("ws-promote".into());
        let pre_placed = Task::new(
            "goal-1",
            TaskType::Generator,
            serde_json::json!({"goal": "pay the invoices"}),
        );
        dag.add_tasks_batch(vec![pre_placed]).await.unwrap();

        let mut promoted = Task::new(
            "goal-1",
            TaskType::Generator,
            serde_json::json!({"goal": "pay the invoices"}),
        );
        promoted.event_id = Some("g-1".into());
        promoted.sink_task_id = Some("sink-1".into());
        let queued = dag.add_tasks_batch(vec![promoted]).await.unwrap();
        assert!(queued.is_empty(), "nothing new is queued: {queued:?}");

        let held = dag
            .get_task("goal-1")
            .await
            .expect("the row is still there");
        assert_eq!(
            held.event_id.as_deref(),
            Some("g-1"),
            "the promotion's goal has to reach the row it was written for"
        );
        assert_eq!(
            held.sink_task_id.as_deref(),
            Some("sink-1"),
            "without the carrier declaration the row never publishes an answer"
        );
        assert_eq!(
            dag.get_all_tasks().await.len(),
            1,
            "the promotion writes the held row instead of adding a second one"
        );
    }

    /// The same on the store path, where "the row is already there" is a read of
    /// the backend rather than of memory — the path every pod actually takes.
    #[tokio::test]
    async fn the_store_path_promotes_a_pre_placed_row_too() {
        let backend: Arc<dyn StateBackend> = Arc::new(cog_test_support::MemoryStateBackend::new());
        let dag = DagExecutor::new("ws-promote-fg".into()).with_state_backend(backend);
        dag.add_tasks_batch(vec![Task::new(
            "goal-2",
            TaskType::Generator,
            serde_json::json!({"goal": "close the books"}),
        )])
        .await
        .unwrap();

        let mut promoted = Task::new(
            "goal-2",
            TaskType::Generator,
            serde_json::json!({"goal": "close the books"}),
        );
        promoted.event_id = Some("g-2".into());
        promoted.sink_task_id = Some("sink-2".into());
        dag.add_tasks_batch(vec![promoted]).await.unwrap();

        let held = dag
            .get_task("goal-2")
            .await
            .expect("the row is still there");
        assert_eq!(held.event_id.as_deref(), Some("g-2"));
        assert_eq!(held.sink_task_id.as_deref(), Some("sink-2"));
        assert_eq!(dag.get_all_tasks().await.len(), 1, "no second row appears");
    }

    /// The other half, so the fix cannot be "always overwrite": a re-drive that
    /// names a different carrier must not move where the first answer went.
    #[tokio::test]
    async fn a_promotion_never_moves_a_value_the_row_already_carries() {
        let dag = DagExecutor::new("ws-promote-keep".into());
        let mut first = Task::new(
            "goal-3",
            TaskType::Generator,
            serde_json::json!({"goal": "ship it"}),
        );
        first.event_id = Some("g-3".into());
        first.sink_task_id = Some("sink-first".into());
        dag.add_tasks_batch(vec![first]).await.unwrap();

        let mut again = Task::new(
            "goal-3",
            TaskType::Generator,
            serde_json::json!({"goal": "ship it"}),
        );
        again.event_id = Some("g-3".into());
        again.sink_task_id = Some("sink-second".into());
        dag.add_tasks_batch(vec![again]).await.unwrap();

        let held = dag.get_task("goal-3").await.unwrap();
        assert_eq!(
            held.sink_task_id.as_deref(),
            Some("sink-first"),
            "which row carries the answer is decided once; a re-drive that \
             quietly repointed it would leave the first answer nowhere"
        );
    }

    #[tokio::test]
    async fn test_fg_add_visible_across_pods_without_load() {
        let (pod_a, pod_b) = fg_pods();
        pod_a.add_tasks_batch(chain(&["t1", "t2"])).await.unwrap();

        // pod B 内存为空，依然全量可见
        assert!(pod_b.inner.read().await.tasks.is_empty());
        assert!(pod_b.get_task("t1").await.is_some());
        assert_eq!(pod_b.get_all_tasks().await.len(), 2);
        let (nodes, edges) = pod_b.get_graph().await;
        assert_eq!(nodes.len(), 2);
        assert_eq!(edges, vec![("t1".to_string(), "t2".to_string())]);
        let deps = pod_b.get_dependencies("t2").await.unwrap();
        assert_eq!(deps.len(), 1);
        assert_eq!(deps[0].id, "t1");
        let dependents = pod_b.get_dependents("t1").await.unwrap();
        assert_eq!(dependents.len(), 1);
        assert_eq!(dependents[0].id, "t2");
    }

    #[tokio::test]
    async fn test_fg_complete_cascades_ready_across_pods() {
        let (pod_a, pod_b) = fg_pods();
        pod_a.add_tasks_batch(chain(&["t1", "t2"])).await.unwrap();

        // 跨 pod 接力：B 从 Pending 直接启动并完成
        pod_b.start_task("t1").await.unwrap();
        let unlocked = pod_b
            .complete_task("t1", serde_json::json!({"ok": true}))
            .await
            .unwrap();
        assert_eq!(unlocked, vec!["t2".to_string()]);

        // complete 同事务判定 t2 就绪并返回其 id，t2 仍为 Pending 等待直接轮次启动。
        let t2_view = pod_a.get_task("t2").await.unwrap();
        assert_eq!(t2_view.status, TaskStatus::Pending);
        assert!(pod_a.get_ready_tasks().await.iter().any(|t| t.id == "t2"));
        assert!(!pod_a.all_completed().await);

        // 直接轮次启动 t2，随后完成
        pod_a.start_task("t2").await.unwrap();
        pod_b
            .complete_task("t2", serde_json::json!({"ok": true}))
            .await
            .unwrap();
        assert!(pod_a.all_completed().await);
    }

    #[tokio::test]
    async fn test_fg_fail_terminal_cascades_cancel_across_pods() {
        let (pod_a, pod_b) = fg_pods();
        pod_a
            .add_tasks_batch(chain(&["root", "mid", "leaf"]))
            .await
            .unwrap();

        pod_b.start_task("root").await.unwrap();
        let cancelled = pod_b
            .fail_task("root", "boom".into(), None, None)
            .await
            .unwrap();
        assert!(cancelled.contains(&"mid".to_string()));
        assert!(cancelled.contains(&"leaf".to_string()));

        // 级联取消跨 pod 可见
        assert_eq!(
            pod_a.get_task("root").await.unwrap().status,
            TaskStatus::Failed
        );
        assert_eq!(
            pod_a.get_task("mid").await.unwrap().status,
            TaskStatus::Cancelled
        );
        assert_eq!(
            pod_a.get_task("leaf").await.unwrap().status,
            TaskStatus::Cancelled
        );
    }

    /// 失败的类型随任务记录落库并跨 pod 可读：读记录的人（例如按类型决定
    /// 退避的消费方）拿到的是类型，不是那句文本。
    #[tokio::test]
    async fn test_fg_failure_cause_is_stored_and_readable_across_pods() {
        let (pod_a, pod_b) = fg_pods();
        pod_a
            .add_task(Task::new("t1", TaskType::Generator, serde_json::json!({})))
            .await
            .unwrap();
        pod_b.start_task("t1").await.unwrap();

        pod_b
            .fail_task(
                "t1",
                "LLM upstream refused (quota_exhausted): spent".into(),
                Some(UpstreamFailure::QuotaExhausted),
                None,
            )
            .await
            .unwrap();

        let view = pod_a.get_task("t1").await.unwrap();
        assert_eq!(view.error_cause, Some(UpstreamFailure::QuotaExhausted));
        // 文本照旧保存：类型是给判定的，人读的还是那一句。
        assert!(view.error.unwrap().contains("quota_exhausted"));
    }

    #[tokio::test]
    async fn test_fg_cas_conflict_rejects_stale_transition() {
        let (pod_a, pod_b) = fg_pods();
        pod_a
            .add_task(Task::new("t1", TaskType::Generator, serde_json::json!({})))
            .await
            .unwrap();
        pod_b.start_task("t1").await.unwrap(); // Running

        // pod A 持过期视图再 start：状态已不在 [Pending/Scheduled]，CAS 拒绝
        let err = pod_a.start_task("t1").await.unwrap_err();
        assert!(err.to_string().contains("Cannot start task"));
    }

    #[tokio::test]
    async fn test_fg_delete_and_cancel_across_pods() {
        let (pod_a, pod_b) = fg_pods();
        pod_a
            .add_tasks_batch(chain(&["root", "child"]))
            .await
            .unwrap();

        let cancelled = pod_b
            .cancel_task(
                "root",
                TaskCancellation::new("test", "test.direct", "direct cancellation"),
            )
            .await
            .unwrap();
        assert_eq!(cancelled, vec!["child".to_string()]);
        assert_eq!(
            pod_a.get_task("root").await.unwrap().status,
            TaskStatus::Cancelled
        );

        pod_a.delete_task("child").await.unwrap();
        assert!(pod_b.get_task("child").await.is_none());
        assert_eq!(pod_b.get_all_tasks().await.len(), 1);
    }

    /// 判定只看「前驱会不会变成 Completed」这一件事：Completed 与仍在路上的
    /// Pending 都不算，Failed、Cancelled、图里没有这个 id 都算。漏掉最后一种，
    /// 一个指向没落盘的 id 的依赖就又变回永久 Pending。
    #[tokio::test]
    async fn an_unblockable_pending_task_names_the_predecessor_that_settled_it() {
        let mut done = Task::new("done", TaskType::DagNode, serde_json::json!({}));
        done.status = TaskStatus::Completed;
        let mut failed = Task::new("failed", TaskType::DagNode, serde_json::json!({}));
        failed.status = TaskStatus::Failed;
        let mut cancelled = Task::new("cancelled", TaskType::DagNode, serde_json::json!({}));
        cancelled.status = TaskStatus::Cancelled;
        let pending = Task::new("pending", TaskType::DagNode, serde_json::json!({}));

        let mut after_done = Task::new("after-done", TaskType::DagNode, serde_json::json!({}));
        after_done.blocked_by = vec!["done".into()];
        let mut after_failed = Task::new("after-failed", TaskType::DagNode, serde_json::json!({}));
        after_failed.blocked_by = vec!["failed".into()];
        let mut after_cancelled =
            Task::new("after-cancelled", TaskType::DagNode, serde_json::json!({}));
        after_cancelled.blocked_by = vec!["cancelled".into()];
        let mut after_ghost = Task::new("after-ghost", TaskType::DagNode, serde_json::json!({}));
        after_ghost.blocked_by = vec!["ghost".into()];
        let mut after_pending =
            Task::new("after-pending", TaskType::DagNode, serde_json::json!({}));
        after_pending.blocked_by = vec!["pending".into()];

        let tasks = vec![
            done,
            failed,
            cancelled,
            pending,
            after_done,
            after_failed,
            after_cancelled,
            after_ghost,
            after_pending,
        ];
        let got = DagExecutor::unblockable_dependents(tasks.iter());
        assert_eq!(
            got,
            vec![
                (
                    "after-failed".to_string(),
                    "failed".to_string(),
                    "failed".to_string()
                ),
                (
                    "after-cancelled".to_string(),
                    "cancelled".to_string(),
                    "cancelled".to_string()
                ),
                (
                    "after-ghost".to_string(),
                    "ghost".to_string(),
                    "missing".to_string()
                ),
            ],
            "only settled predecessors — and absent ones — make a task unblockable"
        );
    }

    /// 生产标本（2026-10-18 12:19Z 的 `DSC-20261018-CB9687C9`）：一条依赖在被
    /// 写进来之前就已经 Cancelled 的任务，清扫器若不当场收掉，它会永远停在
    /// Pending，`oldest_untouched` 一路涨而执行器没有任何毛病。收掉时理由要点名
    /// 前驱，并顺着级联把它的下游一起收掉。
    #[tokio::test]
    async fn a_task_added_after_its_predecessor_settled_is_cancelled_with_the_reason() {
        let dag = DagExecutor::new("ws-unblockable".into());
        dag.add_task(Task::new("pre", TaskType::DagNode, serde_json::json!({})))
            .await
            .unwrap();
        dag.cancel_task(
            "pre",
            TaskCancellation::new("test", "test.direct", "direct cancellation"),
        )
        .await
        .unwrap();

        let mut dep = Task::new("dep", TaskType::DagNode, serde_json::json!({}));
        dep.blocked_by = vec!["pre".into()];
        dag.add_task(dep).await.unwrap();
        let mut grand = Task::new("grand", TaskType::DagNode, serde_json::json!({}));
        grand.blocked_by = vec!["dep".into()];
        dag.add_task(grand).await.unwrap();

        assert_eq!(
            dag.reclaim_unblockable_dependents(chrono::Duration::zero())
                .await,
            vec!["dep".to_string()]
        );

        let view = dag.get_task("dep").await.unwrap();
        assert_eq!(view.status, TaskStatus::Cancelled);
        let reason = view.error.expect("the cancellation has to say why");
        assert!(reason.contains("'pre' is cancelled"), "{reason}");
        assert_eq!(
            dag.get_task("grand").await.unwrap().status,
            TaskStatus::Cancelled,
            "the cascade has to take the downstream rows too"
        );
        assert!(
            dag.reclaim_unblockable_dependents(chrono::Duration::zero())
                .await
                .is_empty(),
            "a settled row must not be reported twice"
        );
    }

    /// 存储模式走的是 `dag_cancel_task` 那一笔条件写，reason 也必须落进去。
    #[tokio::test]
    async fn the_store_path_cancels_an_unblockable_dependent_with_the_reason() {
        let backend: Arc<dyn StateBackend> = Arc::new(cog_test_support::MemoryStateBackend::new());
        let dag = DagExecutor::new("ws-unblockable-fg".into()).with_state_backend(backend);
        dag.add_task(Task::new("pre", TaskType::DagNode, serde_json::json!({})))
            .await
            .unwrap();
        dag.cancel_task(
            "pre",
            TaskCancellation::new("test", "test.direct", "direct cancellation"),
        )
        .await
        .unwrap();

        let mut dep = Task::new("dep", TaskType::DagNode, serde_json::json!({}));
        dep.blocked_by = vec!["pre".into()];
        dag.add_task(dep).await.unwrap();

        assert_eq!(
            dag.reclaim_unblockable_dependents(chrono::Duration::zero())
                .await,
            vec!["dep".to_string()]
        );
        let view = dag.get_task("dep").await.unwrap();
        assert_eq!(view.status, TaskStatus::Cancelled);
        assert!(
            view.error
                .as_deref()
                .unwrap_or_default()
                .contains("can never become ready"),
            "{:?}",
            view.error
        );
    }

    /// 缺前驱需要宽限：批量是一行一行写的，同批里排在后面的前驱在被读到的那一刻
    /// 就是「图里没有这个 id」。宽限内不动它，宽限后才按「这个 id 从未落过盘」收掉。
    #[tokio::test]
    async fn a_missing_predecessor_is_only_acted_on_after_the_grace() {
        let dag = DagExecutor::new("ws-unblockable-missing".into());
        let mut dep = Task::new("dep", TaskType::DagNode, serde_json::json!({}));
        dep.blocked_by = vec!["later-in-the-same-batch".into()];
        dag.add_task(dep).await.unwrap();

        assert!(
            dag.reclaim_unblockable_dependents(chrono::Duration::minutes(10))
                .await
                .is_empty(),
            "a row younger than the grace may be waiting for a predecessor in its own batch"
        );
        assert_eq!(
            dag.get_task("dep").await.unwrap().status,
            TaskStatus::Pending
        );

        assert_eq!(
            dag.reclaim_unblockable_dependents(chrono::Duration::zero())
                .await,
            vec!["dep".to_string()]
        );
        assert_eq!(
            dag.get_task("dep").await.unwrap().status,
            TaskStatus::Cancelled
        );
    }

    /// 取消是别人对这一行做出的决定，执行侧随后交回来的结局不能把它改写回去。
    ///
    /// 2026-11-06 实测：部署器按「这一版已经被后一版走过」把修复行主动取消，执行
    /// 侧紧接着交回「没留下 handle，说不清为什么结束」——取消的状态与理由被一起
    /// 覆盖成一次环境故障，于是 13 轮修复全都以「环境故障」收尾，还进了下一轮的
    /// 题面当证据。这里判的是两条路径上的同一件事：先取消的赢。
    #[tokio::test]
    async fn a_failure_arriving_after_a_cancellation_keeps_the_cancellation() {
        const REASON: &str = "the revision this fix was for has been walked past; the fix is stale";

        for stored in [false, true] {
            let workspace = format!("ws-cancel-{stored}");
            let dag = if stored {
                DagExecutor::new(workspace.clone())
                    .with_state_backend(Arc::new(cog_test_support::MemoryStateBackend::new()))
            } else {
                DagExecutor::new(workspace.clone())
            };
            let task = Task::new("t-cancel", TaskType::DagNode, serde_json::json!({}));
            let task_id = task.id.clone();
            dag.add_task(task).await.unwrap();
            dag.cancel_task(
                &task_id,
                TaskCancellation::new("test", "test.direct", REASON),
            )
            .await
            .unwrap();

            let cancelled = dag
                .fail_task(
                    &task_id,
                    "Task ended without answering, and no handle was left to say why".into(),
                    None,
                    None,
                )
                .await
                .unwrap();

            assert!(
                cancelled.is_empty(),
                "取消掉的一行被判死后又级联取消了下游（stored={stored}）: {cancelled:?}"
            );
            let after = dag.get_task(&task_id).await.unwrap();
            assert_eq!(
                after.status,
                TaskStatus::Cancelled,
                "取消被执行交回来的结局改写成了 {:?}（stored={stored}）",
                after.status
            );
            assert_eq!(
                after.error.as_deref(),
                Some(REASON),
                "取消的理由被执行的结局覆盖了（stored={stored}）"
            );
        }
    }

    /// 任务图读数按状态数，并且只取还能动的那几个状态的行。
    ///
    /// 两种读法给同一份答案（整表读回来再数 / 分组数 + 窄取），差别只在库那边付多少：
    /// 实测 2026-11-09，一个工作区 3,598 行、一次整表读 1.0–1.8 秒，而这条读数每小时
    /// 走 1,628 次。答案正确区分不了这两种读法，`wide_reads` 区分得了——所以判据
    /// 落在它上面，落在「交回来的行里有几条」上面。
    #[tokio::test]
    async fn the_graph_reading_counts_by_state_and_takes_only_movable_rows() {
        let backend = Arc::new(CountingTaskStore::default());
        let dag = DagExecutor::new("ws-graph-reading".into()).with_state_backend(backend.clone());

        let mut pending = Task::new("t-pending", TaskType::DagNode, serde_json::json!({}));
        pending.status = TaskStatus::Pending;
        let mut done = Task::new("t-done", TaskType::DagNode, serde_json::json!({}));
        done.status = TaskStatus::Completed;
        let mut failed = Task::new("t-failed", TaskType::DagNode, serde_json::json!({}));
        failed.status = TaskStatus::Failed;
        backend.tasks.lock().await.extend([pending, done, failed]);

        let (counts, rows) = dag.graph_reading_checked().await.unwrap();
        let count_of = |state: &str| counts.iter().find(|(s, _)| s == state).map(|(_, n)| *n);
        assert_eq!(count_of("pending"), Some(1));
        assert_eq!(count_of("completed"), Some(1), "终态行仍然要计数");
        assert_eq!(count_of("failed"), Some(1));
        assert_eq!(rows.len(), 1, "明细只拿还能动的那几个状态");
        assert_eq!(rows[0].id, "t-pending");
        assert_eq!(
            backend.wide_reads(),
            0,
            "这一问一次整表读都不该发生——库那边付多少才是它与整表读的区别"
        );
        assert!(
            backend.narrow_reads() >= 2,
            "两次窄读：一次分组数数、一次取可动的行（narrow={}）",
            backend.narrow_reads()
        );
    }

    /// 看板列上限那一问只读同状态的行，不读整张图。
    ///
    /// 「这个项目的 running 列满了吗」在每一次开工尝试上都要问一次，而积压时
    /// 一条就绪消息每被重投一次就是一次尝试：整表读读回的是近万行、几十 MB 的
    /// 一整张图（本机实测 2026-11-06），而要数的只是其中一个看板列的那几行。答案
    /// 两种读法都一样，只有请求的字节数不一样，所以这里钉的是读的范围。
    #[tokio::test]
    async fn the_column_limit_check_reads_only_the_column_it_counts() {
        let backend = Arc::new(CountingTaskStore::default());
        let dag = DagExecutor::new("ws-column-read".into()).with_state_backend(backend.clone());
        let (limits, problems) = cog_core::BoardWipLimits::from_spec("running=1");
        assert!(problems.is_empty(), "这条规格发布侧读不动: {problems:?}");
        dag.set_board_wip_limits(limits);

        let mut running = Task::new(
            "t-already-running",
            TaskType::DagNode,
            serde_json::json!({}),
        );
        running.status = TaskStatus::Running;
        let next = Task::new("t-wants-to-run", TaskType::DagNode, serde_json::json!({}));
        let next_id = next.id.clone();
        backend.tasks.lock().await.extend([running, next]);

        let refusal = dag
            .start_task(&next_id)
            .await
            .expect_err("running 列已满（1/1）时第二条不该开工");
        assert!(
            refusal.to_string().contains("running 列已满"),
            "拒绝的理由必须点名是哪一列满了: {refusal}"
        );
        assert_eq!(
            backend.wide_reads(),
            0,
            "数一列不该付整表读的价钱：这条问句在每次开工尝试上都要问一次"
        );
        assert!(
            backend.narrow_reads() >= 1,
            "这一问至少要读一次 running 那些行，否则答案是从别处猜的"
        );
    }

    /// 数不出来，不等于一条都没在跑。
    ///
    /// 准入守卫问的是「这一条能不能放行」，而「running 列有几条」读失败被折成零，
    /// 给出的正是放行——库坏掉的时候，那道守卫反而成了最宽的门。两个形状必须分开：
    /// 真读到零行才放行，读不出来按拒绝收口，理由带着原始错误，调用方才能看出这是
    /// 库的问题、值得重试，而不是列真的满了。
    ///
    /// 库里放的是**真有一条在跑**：判据要拦的就是它。读不出来时它没有消失，只是
    /// 数不出来。
    #[tokio::test]
    async fn a_running_column_that_cannot_be_read_does_not_admit() {
        let backend = Arc::new(CountingTaskStore::default());
        let dag =
            DagExecutor::new("ws-column-unreadable".into()).with_state_backend(backend.clone());
        let (limits, problems) = cog_core::BoardWipLimits::from_spec("running=1");
        assert!(problems.is_empty(), "这条规格发布侧读不动: {problems:?}");
        dag.set_board_wip_limits(limits);

        let mut running = Task::new(
            "t-already-running",
            TaskType::DagNode,
            serde_json::json!({}),
        );
        running.status = TaskStatus::Running;
        let next = Task::new("t-wants-to-run", TaskType::DagNode, serde_json::json!({}));
        let next_id = next.id.clone();
        backend.tasks.lock().await.extend([running, next]);

        backend
            .status_read_fails
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let refusal = dag
            .start_task(&next_id)
            .await
            .expect_err("running 列数不出来时不能放行：零行正是这道守卫要拦的那个答案");
        let message = refusal.to_string();
        assert!(
            message.contains("store unavailable"),
            "拒绝的理由要带原始错误，让人看得出这是读失败而不是列满: {message}"
        );
        assert!(
            !message.contains("running 列已满"),
            "读失败不能说成列满——那是另一件事，而且可能是真的: {message}"
        );
    }

    /// 任务那一读失败，不是「没有这条任务」。
    ///
    /// 守卫读这一行只为拿它的项目键，而「读不出来」与「真不存在」被折成同一个
    /// `None` 时，守卫整个跳过的代价是：这一条绕过上限被开起来。两种形状在这里分得
    /// 开，靠的是只让第一次读失败——下一读（状态迁移自己的那一读）照常应答。旧行为
    /// 下守卫读到 `None` 就放行，迁移接着把任务开起来；新行为下守卫拒绝。
    #[tokio::test]
    async fn an_unreadable_task_row_does_not_skip_the_column_limit_check() {
        let backend = Arc::new(CountingTaskStore::default());
        let dag = DagExecutor::new("ws-task-unreadable".into()).with_state_backend(backend.clone());
        let (limits, problems) = cog_core::BoardWipLimits::from_spec("running=1");
        assert!(problems.is_empty(), "这条规格发布侧读不动: {problems:?}");
        dag.set_board_wip_limits(limits);

        let mut running = Task::new(
            "t-already-running",
            TaskType::DagNode,
            serde_json::json!({}),
        );
        running.status = TaskStatus::Running;
        let mut next = Task::new("t-wants-to-run", TaskType::DagNode, serde_json::json!({}));
        next.status = TaskStatus::Scheduled;
        let next_id = next.id.clone();
        backend.tasks.lock().await.extend([running, next]);

        // 只让守卫那一读失败。
        backend
            .task_read_fails
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let refusal = dag
            .start_task(&next_id)
            .await
            .expect_err("任务那一读失败不是「没有这条任务」：守卫不能因此整个跳过");
        let message = refusal.to_string();
        assert!(
            message.contains("store unavailable"),
            "理由要带原始错误: {message}"
        );
        assert!(
            message.contains(&next_id),
            "理由要点名是哪一条任务读不出来: {message}"
        );
    }

    /// 场地那一读失败，在保留失败的那条路上仍然是失败。
    ///
    /// 看板把「读不出来」与「一块空板」分开画，分界就在这一读上：旧读把失败
    /// 折成空集，两种形状于是同形；带检查的这一读必须让错误原样穿过去。空集
    /// 本身是合法答案，所以判据落在 `is_err` 上，而不是「交回的行有几条」。
    #[tokio::test]
    async fn an_unreadable_venue_read_stays_unreadable() {
        let backend = Arc::new(CountingTaskStore::default());
        let dag = DagExecutor::new("ws-venue-read".into()).with_state_backend(backend.clone());
        let mut labelled = Task::new("t-memory", TaskType::DagNode, serde_json::json!({}));
        labelled.venue = Some("memory".into());
        backend.tasks.lock().await.push(labelled);

        assert_eq!(
            dag.venue_tasks_checked().await.unwrap().len(),
            1,
            "读得出来时这一读照常交回带标签的行"
        );
        backend
            .venue_read_fails
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let failure = dag
            .venue_tasks_checked()
            .await
            .expect_err("读不出来时带检查的这一读必须保留失败，不能折成一条空集");
        assert!(
            failure.to_string().contains("store unavailable"),
            "错误要带着库那一边的原话: {failure}"
        );
        assert!(
            dag.get_venue_tasks().await.is_empty(),
            "旧的这一读仍然按折叠语义交回空集：改的是新读，不是它"
        );
    }

    /// 就绪队列读不出来，不等于「没有一条就绪」。
    ///
    /// `ready` 这一个筛法交回的是一份 id 集合，读的人手上没有行可以拿它对：
    /// 空集合正是队列安静时的答案。旧读把库故障折成它，于是一个读不动图的网关
    /// 在标签页和计数上看起来与一个没活等的部署一模一样。判据落在 `is_err` 上：
    /// 真读到空队列是合法答案，读失败不是它。
    #[tokio::test]
    async fn a_ready_queue_that_cannot_be_read_is_not_an_empty_queue() {
        let backend = Arc::new(CountingTaskStore::default());
        let dag = DagExecutor::new("ws-ready-queue".into()).with_state_backend(backend.clone());
        let waiting = Task::new("t-waiting", TaskType::DagNode, serde_json::json!({}));
        backend.tasks.lock().await.push(waiting);

        let ready = dag
            .ready_tasks_checked()
            .await
            .expect("读得出来时照常交回队列");
        assert_eq!(ready.len(), 1, "库里那一条本来就在就绪队列里");

        backend
            .all_read_fails
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let failure = dag
            .ready_tasks_checked()
            .await
            .expect_err("读不出来时带检查的这一读必须保留失败，不能交回一个空队列");
        assert!(
            failure.to_string().contains("store unavailable"),
            "错误要带着库那一边的原话: {failure}"
        );
        // 网关拿到的就是这个形状：trait 上的默认实现会把失败折成空队列，
        // 所以 override 必须真的接上，否则调用方那一层看起来永远是绿的。
        let as_executor: &dyn cog_core::DagExecutor = &dag;
        let through_trait = as_executor
            .get_ready_tasks_checked()
            .await
            .expect_err("走 trait 对象的那一条必须保留失败，不能被默认实现折成空队列");
        assert!(
            through_trait.to_string().contains("store unavailable"),
            "trait 那一条交回的也要是库的错误: {through_trait}"
        );
        assert!(
            dag.get_ready_tasks().await.is_empty(),
            "旧的这一读仍然按折叠语义交回空集：改的是新读，不是它"
        );
    }

    /// 图读不出来，不等于「图上什么都没有」。
    ///
    /// 图这一读交回的是一对集合，画出来时零节点零边与一个刚建好的部署同形：
    /// 界面上一片空白，读起来正是一句「还没有任务」。旧读把库故障折成它，于是
    /// 一次读失败以最干净的那个形状出现。判据落在 `is_err` 与错误原文上，空图
    /// 本身仍是合法答案。
    #[tokio::test]
    async fn a_graph_read_that_cannot_be_read_is_not_an_empty_graph() {
        let backend = Arc::new(CountingTaskStore::default());
        let dag = DagExecutor::new("ws-graph-read".into()).with_state_backend(backend.clone());
        let mut row = Task::new("t-node", TaskType::DagNode, serde_json::json!({}));
        row.blocked_by = vec!["t-upstream".into()];
        backend.tasks.lock().await.push(row);

        let (nodes, edges) = dag.graph_checked().await.expect("读得出来时照常交回图");
        assert_eq!(nodes.len(), 1, "库里那一条本来就是一个节点");
        assert_eq!(
            edges,
            vec![("t-upstream".to_string(), "t-node".to_string())],
            "每条 blocked_by 都是一条 dep -> task 的边"
        );

        backend
            .all_read_fails
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let failure = dag
            .graph_checked()
            .await
            .expect_err("读不出来时带检查的这一读必须保留失败，不能交回一张空图");
        assert!(
            failure.to_string().contains("store unavailable"),
            "错误要带着库那一边的原话: {failure}"
        );
        // 网关拿到的就是这个形状：默认实现会把失败折成零节点零边。
        let as_executor: &dyn cog_core::DagExecutor = &dag;
        let through_trait = as_executor
            .get_graph_checked()
            .await
            .expect_err("走 trait 对象的那一条必须保留失败，不能被默认实现折成空图");
        assert!(
            through_trait.to_string().contains("store unavailable"),
            "trait 那一条交回的也要是库的错误: {through_trait}"
        );
        let (folded_nodes, folded_edges) = dag.get_graph().await;
        assert!(
            folded_nodes.is_empty() && folded_edges.is_empty(),
            "旧的这一读仍然按折叠语义交回空图：改的是新读，不是它"
        );
    }

    /// 下游名单读不出来，不等于「这条任务没有下游」。
    ///
    /// 详情页把「读不出来」与「一条下游都没有」画成同一张空列表。旧读把名单
    /// 那一读、名单里每一行的逐条读都折成 `None`，于是一个读不动库的网关会
    /// 说「这条任务没人等它」。判据落在 `is_err` 上：`None` 仍是合法答案。
    #[tokio::test]
    async fn an_unreadable_dependents_read_is_not_a_task_with_no_dependents() {
        let backend = Arc::new(CountingTaskStore::default());
        let dag = DagExecutor::new("ws-dependents-read".into()).with_state_backend(backend.clone());
        let mut child = Task::new("t-child", TaskType::DagNode, serde_json::json!({}));
        child.blocked_by = vec!["t-parent".into()];
        backend.tasks.lock().await.push(child);

        let rows = dag
            .dependents_checked("t-parent")
            .await
            .expect("读得出来时照常交回")
            .expect("库里有这条下游关系");
        assert_eq!(
            rows.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["t-child"],
            "读得出来时名单里就是那条点了它的行"
        );

        // 名单读得出来、名单里某一行的逐条读失败：那一行不是「不存在」，是没
        // 读到。交回一份少了一行的名单，与交回一份空名单是同一句假话。
        backend
            .task_read_fails
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let failure = dag
            .dependents_checked("t-parent")
            .await
            .expect_err("名单里那一行读不出来时要保留失败，不能悄悄少一行");
        assert!(
            failure.to_string().contains("store unavailable"),
            "错误要带着库那一边的原话: {failure}"
        );

        backend
            .dependents_read_fails
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let failure = dag
            .dependents_checked("t-parent")
            .await
            .expect_err("读不出来时带检查的这一读必须保留失败，不能交回「没有下游」");
        assert!(
            failure.to_string().contains("store unavailable"),
            "错误要带着库那一边的原话: {failure}"
        );
        let as_executor: &dyn cog_core::DagExecutor = &dag;
        as_executor
            .get_dependents_checked("t-parent")
            .await
            .expect_err("走 trait 对象的那一条必须保留失败，不能被默认实现折成空名单");
        assert!(
            dag.get_dependents("t-parent").await.is_none(),
            "旧的这一读仍然按折叠语义交回 None：改的是新读，不是它"
        );
    }

    /// 依赖名单读不出来，不等于「这条任务不依赖任何任务」。
    ///
    /// 这一读在存储模式下要读两处：任务自己那一行、以及整张图（按 id 找回
    /// blocker 的行）。旧读把两处的失败都折成 `None`，详情页上于是显示一张
    /// 空的依赖列表。任务真不存在时仍然是 `None`——那是读到的答案。
    #[tokio::test]
    async fn an_unreadable_dependencies_read_is_not_a_task_with_no_dependencies() {
        let backend = Arc::new(CountingTaskStore::default());
        let dag =
            DagExecutor::new("ws-dependencies-read".into()).with_state_backend(backend.clone());
        let parent = Task::new("t-parent", TaskType::DagNode, serde_json::json!({}));
        let mut child = Task::new("t-child", TaskType::DagNode, serde_json::json!({}));
        child.blocked_by = vec!["t-parent".into()];
        backend.tasks.lock().await.extend([parent, child]);

        let rows = dag
            .dependencies_checked("t-child")
            .await
            .expect("读得出来时照常交回")
            .expect("库里有这条依赖关系");
        assert_eq!(
            rows.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["t-parent"],
            "读得出来时名单里就是那条 blocker 的行"
        );

        // 整图那一读失败：找不回 blocker 的行，不等于它不存在。
        backend
            .all_read_fails
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let failure = dag
            .dependencies_checked("t-child")
            .await
            .expect_err("图读不出来时要保留失败，不能交回「不依赖任何任务」");
        assert!(
            failure.to_string().contains("store unavailable"),
            "错误要带着库那一边的原话: {failure}"
        );
        let as_executor: &dyn cog_core::DagExecutor = &dag;
        as_executor
            .get_dependencies_checked("t-child")
            .await
            .expect_err("走 trait 对象的那一条必须保留失败，不能被默认实现折成空名单");
        assert!(
            dag.get_dependencies("t-child").await.is_none(),
            "旧的这一读仍然按折叠语义交回 None：改的是新读，不是它"
        );
        backend
            .all_read_fails
            .store(false, std::sync::atomic::Ordering::Relaxed);

        // 任务自己那一行读失败：只失败一次，好让后面那一读照常应答。
        backend
            .task_read_fails
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let failure = dag
            .dependencies_checked("t-child")
            .await
            .expect_err("任务行读失败不是「没有这条任务」");
        let message = failure.to_string();
        assert!(
            message.contains("store unavailable"),
            "理由要带原始错误: {message}"
        );
        assert!(
            message.contains("t-child"),
            "理由要点名是哪一条任务读不出来: {message}"
        );

        // 真读到「没有这条任务」才是 `None`。
        assert!(
            dag.dependencies_checked("t-missing")
                .await
                .unwrap()
                .is_none(),
            "任务真不存在时是读到的答案，不是失败"
        );
    }

    /// 一行任务读不出来，不是「没有这条任务」。
    ///
    /// 详情页在 `None` 上答 404，而 404 对客户端是有后果的：它据此认为那一行
    /// 已经被删。库读不出来时这一行完全可能还在跑，旧读却把两者答成同一个形状。
    #[tokio::test]
    async fn a_task_that_cannot_be_read_is_not_a_task_that_does_not_exist() {
        let backend = Arc::new(CountingTaskStore::default());
        let dag = DagExecutor::new("ws-task-read".into()).with_state_backend(backend.clone());
        let row = Task::new("t-1", TaskType::DagNode, serde_json::json!({}));
        backend.tasks.lock().await.push(row);

        let found = dag
            .get_task_checked("t-1")
            .await
            .expect("读得出来时照常交回")
            .expect("库里有这一行");
        assert_eq!(found.id, "t-1");

        // 库那一次读失败：不能交回 `None`。
        backend
            .task_read_fails
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let failure = dag
            .get_task_checked("t-1")
            .await
            .expect_err("读失败不是「没有这条任务」");
        assert!(
            failure.to_string().contains("store unavailable"),
            "错误要带着库那一边的原话: {failure}"
        );

        // 走 trait 对象的那一条必须保留失败，不能被默认实现折掉。
        backend
            .task_read_fails
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let as_executor: &dyn cog_core::DagExecutor = &dag;
        as_executor
            .get_task_checked("t-1")
            .await
            .expect_err("trait 对象的读也要保留失败");

        // 旧的这一读仍然按折叠语义交回 `None`：改的是新读，不是它。
        backend
            .task_read_fails
            .store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(dag.get_task("t-1").await.is_none(), "旧的这一读仍然折叠");

        // 真读到「没有这一行」才是 `None`。
        assert!(
            dag.get_task_checked("t-missing").await.unwrap().is_none(),
            "任务真不存在时是读到的答案，不是失败"
        );
    }

    /// 播种用的那一串 kind 与 `event_kind` 的 match 是同一份规格的两处写法：
    /// 这里逐个造一个变体走一遍 match，把结果与那串比。任一边加了变体而另一边
    /// 没跟上，`increase()` 都会给它留下一条永远缺席的序列——而未写的格与
    /// 值为 0 的格在读数面上同形。
    #[test]
    fn the_seeded_kind_set_is_what_event_kind_produces() {
        let now = chrono::Utc::now();
        let events = [
            cog_core::TaskEvent::TaskCreated {
                task_id: "t".into(),
                timestamp: now,
            },
            cog_core::TaskEvent::TaskStarted {
                task_id: "t".into(),
                timestamp: now,
            },
            cog_core::TaskEvent::TaskCompleted {
                task_id: "t".into(),
                result: None,
                scheduled_dependents: Vec::new(),
                timestamp: now,
            },
            cog_core::TaskEvent::TaskFailed {
                task_id: "t".into(),
                error: "e".into(),
                cancelled: Vec::new(),
                timestamp: now,
            },
            cog_core::TaskEvent::TaskCancelled {
                task_id: "t".into(),
                reason: "r".into(),
                timestamp: now,
            },
        ];

        let produced: HashSet<&str> = events.iter().map(DagExecutor::event_kind).collect();
        let seeded: HashSet<&str> = DagExecutor::TASK_EVENT_KINDS.into_iter().collect();

        assert_eq!(
            produced.len(),
            events.len(),
            "两个变体映射到同一个 kind：播种会把两条序列当成一条"
        );
        assert_eq!(
            produced, seeded,
            "播种的 kind 串与 event_kind 的 match 漂开了：差额的那一个会永远缺席"
        );
    }
}
