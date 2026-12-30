//! Orchestrator plugin — implements [`cog_core::SystemPlugin`].
//! 它在插件框架里自组装 DAG 执行器及其后台循环。

use std::sync::Arc;
use tracing::{info, warn};

/// Loop name reported through the background-loop liveness family.
pub const READY_TASK_PUBLISHER_LOOP: &str = "orchestrator_ready_task_publisher";

/// How many stall windows a task may wait behind a queue's undelivered
/// entries before the sweep takes it back anyway.
///
/// A backlog explains a slow message, not an absent one, but only for as long
/// as it could plausibly drain: the count says how many entries are waiting,
/// not whether anything is reading them. Three windows is long enough that a
/// queue merely behind on capacity still gets its turn, and short enough that
/// a queue nobody drains stops being an excuse — past it the row is re-armed
/// and counted apart, so the queue's refusal to move becomes a reading instead
/// of an indefinite silence.
// cap: fixed — 三个窗口之后，没人排空的队列不再是借口：行被重新上膛并单独计数，队列不动变成一条读数而不是无限沉默
// keep: 删掉后没人排空的队列一直沉默，行不被重新上膛；由「队列不动变成一条读数」兜住
pub const BACKLOG_WINDOWS_BEFORE_RECLAIM: u64 = 3;

/// Orchestrator plugin that self-assembles the DAG executor and related services.
pub struct OrchestratorPlugin {
    initialized: bool,
    shared_orchestrator: Option<Arc<crate::DagExecutor>>,
    exec_loop: Option<Arc<crate::TaskExecutorRouter>>,
    action_planner: Option<Arc<crate::ActionPlanOrchestrator>>,
    /// The outward loop's reading. Published in `init` because that is when
    /// the scrapers take their snapshot; `start` attaches the loop to it.
    outward_census: Option<Arc<crate::outward::OutwardCensus>>,
    /// 停机信号：与内核排空共用同一份预算，后跑的那一段只花剩下的。
    shutdown_signal: std::sync::Mutex<Option<cog_core::ShutdownSignal>>,
    /// Semaphore and total permits of the direct execution loop, so shutdown
    /// can wait for every in-flight task to reach its turn boundary.
    direct_slots: std::sync::Mutex<Option<(Arc<tokio::sync::Semaphore>, usize)>>,
}

impl OrchestratorPlugin {
    /// Create a plugin that will build orchestrator services during `init`.
    pub fn new() -> Self {
        Self {
            initialized: false,
            shared_orchestrator: None,
            exec_loop: None,
            action_planner: None,
            outward_census: None,
            shutdown_signal: std::sync::Mutex::new(None),
            direct_slots: std::sync::Mutex::new(None),
        }
    }
}

impl Default for OrchestratorPlugin {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl cog_core::SystemPlugin for OrchestratorPlugin {
    fn name(&self) -> &'static str {
        "orchestrator"
    }

    async fn init(&mut self, ctx: &cog_core::PluginContext) -> cog_core::SFResult<()> {
        if self.initialized {
            return Ok(());
        }

        // ── Consume dependencies ──
        let task_event_tx =
            (*ctx.require::<tokio::sync::broadcast::Sender<cog_core::TaskEvent>>()?).clone();

        let state_backend = ctx.require_service::<dyn cog_core::StateBackend>()?;

        let raw_logger = ctx.require_service::<dyn cog_core::RawLogger>()?;

        let message_backend = ctx.consume_service::<dyn cog_core::MessageBackend>();

        // Consume all TaskExecutors from plugins (pin-style)
        let task_executors: Vec<Arc<dyn cog_core::TaskExecutor>> =
            ctx.consume_all_services::<dyn cog_core::TaskExecutor>();
        info!(
            "OrchestratorPlugin found {} TaskExecutor(s)",
            task_executors.len()
        );

        // Snapshot config values to drop immutable borrow before publishing.
        let (
            workspace_id,
            archive_enabled,
            archive_after_secs,
            archive_poll_interval_secs,
            redis_url,
            consumer_group,
            max_retries,
            task_lease_secs,
        ) = {
            let config = ctx.config();
            (
                config.dag_executor.workspace_id.clone(),
                config.dag_executor.archive_enabled,
                config.dag_executor.archive_after_secs,
                config.dag_executor.archive_poll_interval_secs,
                config.dag_executor.redis_url.clone(),
                config.dag_executor.consumer_group.clone(),
                config.dag_executor.max_retries,
                config.dag_executor.task_lease_secs,
            )
        };

        // ── Dead-letter queue ──
        //
        // The executor writes a task here once `fail_task` reports it can never
        // succeed. The concrete backend is the storage plugin's to own; this
        // plugin speaks the `cog-core` trait and consumes the service, exactly
        // as it takes the state backend, raw logger and message backend above.
        // Taken with `require_service`, not `consume_service`, so a deployment
        // that publishes no queue fails here by name rather than starting an
        // executor whose permanently-failed tasks silently go nowhere -- which
        // is the state this wiring exists to end.
        let dlq = ctx.require_service::<dyn cog_core::DeadLetterQueue>()?;

        // ── Build DagExecutor ──
        //
        // The circuit-breaker registry is deliberately not wired here. The
        // executor records successes and failures into it, but nothing ever
        // calls the registry's `allow()` gate and no metric reads its state, so
        // a wired registry would accumulate breaker state nobody consumes -- a
        // mechanism with no reader, which is a second source of truth about
        // task health rather than a control on it. Making it live is a separate
        // change that has to add the reader (a dispatch-site `allow()` check);
        // until then the field stays `None` on purpose, and the reason is
        // written down here so "never built" and "built but never read" do not
        // look the same from outside.
        let dag_executor = crate::DagExecutor::new(workspace_id.clone())
            .with_event_tx(task_event_tx.clone())
            .with_raw_logger(raw_logger.clone())
            .with_state_backend(state_backend.clone())
            .with_dlq(dlq)
            .with_archive_config(
                archive_enabled,
                archive_after_secs,
                archive_poll_interval_secs,
            )
            .with_task_lease_secs(task_lease_secs);
        // Immediately archive old terminal tasks
        dag_executor.archive_terminated_tasks().await;
        let shared_orchestrator = Arc::new(dag_executor);
        self.shared_orchestrator = Some(shared_orchestrator.clone());
        ctx.publish(shared_orchestrator.clone());
        // Note: control is built after action_planner is ready (see below).
        info!("OrchestratorPlugin DAG executor published");

        // ── Build TaskExecutorRouter (task_executors) ──
        let mut exec_loop = crate::TaskExecutorRouter::new();
        // Add all TaskExecutors collected from pin-style
        for executor in task_executors {
            exec_loop = exec_loop.with_executor(executor).await;
        }
        let exec_loop_arc = Arc::new(exec_loop);
        ctx.publish(exec_loop_arc.clone());
        self.exec_loop = Some(exec_loop_arc.clone());
        info!("OrchestratorPlugin executor loop published");

        // ── Build ActionPlanOrchestrator ──
        let plan_workspace_id = workspace_id.clone();
        let action_plan_orchestrator =
            crate::ActionPlanOrchestrator::new().with_dag_executor(shared_orchestrator.clone());

        let planner_concrete = Arc::new(action_plan_orchestrator);
        self.action_planner = Some(planner_concrete.clone());
        let planner: Arc<dyn cog_core::ActionPlanner> = planner_concrete;

        // ── Build DagExecutorRuntime ──
        let runtime_backend = match message_backend.clone() {
            Some(b) => b,
            None => {
                return Err(cog_core::SFError::Config(
                    "No message backend available for DagExecutorRuntime".into(),
                ));
            }
        };
        let runtime_config = crate::DagExecutorConfig {
            redis_url,
            workspace_id,
            consumer_group,
            max_retries,
            result_claim_idle_secs: ctx.config().dag_executor.result_claim_idle_secs,
            result_claim_interval_secs: ctx.config().dag_executor.result_claim_interval_secs,
            result_claim_batch: ctx.config().dag_executor.result_claim_batch,
            ready_task_poll_interval_secs: ctx
                .config()
                .dag_executor
                .effective_ready_task_poll_interval_secs(),
        };
        let skill_registry: Option<Arc<tokio::sync::RwLock<cog_core::SkillRegistry>>> =
            ctx.consume::<tokio::sync::RwLock<cog_core::SkillRegistry>>();
        let dag_executor_runtime =
            crate::DagExecutorRuntime::new_with_dyn_backend(runtime_config, runtime_backend)
                .with_orchestrator(shared_orchestrator.clone())
                .with_action_planner(planner.clone())
                .with_skill_registry(skill_registry.clone());

        ctx.publish(Arc::new(dag_executor_runtime));
        info!("OrchestratorPlugin DAG executor runtime published");

        let skill_registry: Option<Arc<tokio::sync::RwLock<cog_core::SkillRegistry>>> =
            ctx.consume::<tokio::sync::RwLock<cog_core::SkillRegistry>>();

        // 三格快照的唯一一份：变更账那一趟写它（现网 revision 只有那边读得到），
        // 变更账读面取它。同一个 `Arc` 两头接，两份快照会长成两个答案。
        let change_cells_slot: Arc<tokio::sync::RwLock<Option<cog_core::ChangeCellsSnapshot>>> =
            Arc::new(tokio::sync::RwLock::new(None));
        // 同一个 `Arc` 也放开成服务：`start` 里那个循环不在 `init` 的作用域内，而
        // 两份快照会长成两个答案。
        ctx.publish(change_cells_slot.clone());

        // Build OrchestratorControlImpl with action_planner + skill_registry for auto-decomposition.
        let control_impl = Arc::new(
            crate::OrchestratorControlImpl::new(shared_orchestrator.clone())
                .with_action_planner(planner.clone())
                .with_skill_registry(skill_registry.clone())
                .with_plan_store(state_backend.clone(), plan_workspace_id.clone())
                .with_change_cells(change_cells_slot.clone()),
        );
        let control: Arc<dyn cog_core::OrchestratorControl> = control_impl.clone();
        ctx.publish_service(control);
        info!("OrchestratorPlugin DAG executor control published");

        ctx.publish_service(planner);
        info!("OrchestratorPlugin action plan orchestrator published");

        // Observable publish (pin-style)
        ctx.publish_observable(crate::observable::global_observable());
        // Stream pending state is a live gauge of what the consumer loops are
        // holding unacked, not a per-dimension rollup, so it goes up as its own
        // observable that answers whatever dimension is asked.
        ctx.publish_observable(crate::observable::stream_pending_observable());
        // The other half of the same question. A read loop can be quiet because
        // the bus stopped answering or because this process had no permit to
        // take another message, and only these series can tell a reader which.
        ctx.publish_observable(crate::observable::claim_slots_observable());
        // The current shape of the task graph, read from the executor that owns
        // it. Separate from the D1 counters above: those meter this process's
        // outcomes, this one reports the graph itself, which outlives the
        // process and is what a task ledger's readers ask about.
        ctx.publish_observable(Arc::new(crate::observable::TaskGraphObservable::new(
            shared_orchestrator.clone(),
        )));
        // The outward loop's reading. It goes up here, not in `start`: the
        // scrapers take their snapshot at the end of init, and an observable
        // published after that is one no reader ever sees -- a capability
        // that is running would then read exactly like one that is not.
        let outward_census = Arc::new(crate::outward::OutwardCensus::new());
        ctx.publish_observable(outward_census.clone());
        self.outward_census = Some(outward_census);

        info!("OrchestratorPlugin observable published");

        self.initialized = true;
        Ok(())
    }

    async fn start(&self, ctx: &cog_core::PluginContext) -> cog_core::SFResult<()> {
        if let Some(signal) = ctx.consume::<cog_core::ShutdownSignal>() {
            *self
                .shutdown_signal
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some((*signal).clone());
        }
        if let Some(ref orch) = self.shared_orchestrator {
            // Where the DAG's own repairs report themselves. Taken here rather
            // than at init: the storage plugin's layer sits after this one, so
            // the service table does not hold it yet during init. Absent, a
            // repair is only a log line, which does not change what it repairs.
            if let Some(metrics) = ctx.consume_service::<dyn cog_core::MetricsBackend>() {
                orch.attach_metrics(metrics);
            } else {
                warn!("no MetricsBackend; DAG self-repairs report as log lines only");
            }
            // Who lets go of a task's agents once the task is terminal. Absent,
            // every task-scoped agent outlives its task: its object, its bus
            // connection and its inbox subscription all stay, and a rerun adds
            // another set beside them. That is a leak that grows with every
            // retry, so say so here rather than trace it from a rising gauge.
            if let Some(manager) = ctx.consume_service::<dyn cog_core::AgentManager>() {
                orch.attach_agent_manager(manager);
            } else {
                warn!("no AgentManager; task-scoped agents are never retired at task end");
            }
            // Start archive background loop
            if ctx.config().dag_executor.archive_enabled {
                orch.start_archive_loop();
            }
        }

        // Re-register TaskExecutor services now that all plugins have finished
        // init. This avoids ordering races when collaboration/reflection publish
        // executors in later layers.
        if let Some(ref exec_loop) = self.exec_loop {
            for executor in ctx.consume_all_services::<dyn cog_core::TaskExecutor>() {
                exec_loop.register(executor).await;
            }
        }

        // ── DagExecutorRuntime consumers (message-queue-driven mode) ──
        if let Some(runtime_holder) = ctx.consume::<crate::DagExecutorRuntime>() {
            // 入队准入读的是池自己的读数。在这里取而不是 init：supervisor 与
            // 本插件都在 init 发布，谁先谁后不由本 crate 决定，而 start 是所有
            // init 都跑完之后才开始的。取不到就是一个进程内的部署——池的判定
            // 本来也没有第二个读者，准入随之不设界（读不到不等于关窗）。
            match ctx.consume_service::<dyn cog_core::LlmPoolStatusSource>() {
                Some(source) => runtime_holder.attach_pool_status_source(source),
                None => info!(
                    "OrchestratorPlugin: no LLM pool status source; ready-queue admission admits everything"
                ),
            }
            // 计划预算那道准入读的是每条任务自己的 token 清点。取不到就是没有
            // 这个读面：预算不设界，而不是拦下全部——读不到花销不等于花销是零。
            match ctx.consume_service::<dyn cog_core::ObservabilityGateway>() {
                Some(gateway) => runtime_holder.attach_observability(gateway),
                None => info!(
                    "OrchestratorPlugin: no observability gateway; the plan budget does not gate dispatch"
                ),
            }
            // 门类与产品活之间那道先后，读的是变更账上最近落地的构成。取不到
            // 就是没有账可读（进程内后端、或者没跑迁移的部署）：这一拍不按类
            // 分先后，而不是把门类整类拦下——读不到一个占比不等于门类该停。
            match ctx.consume_service::<dyn cog_core::ChangeLedgerStore>() {
                Some(store) => runtime_holder.attach_change_ledger(store),
                None => info!(
                    "OrchestratorPlugin: no change ledger store; the principle gate's share of the ready queue is not read, so no class is ordered ahead of another"
                ),
            }
            runtime_holder.orchestrator().seed_event_bus_kinds().await;
            if let Some(ref exec_loop) = self.exec_loop {
                let slots = Arc::new(tokio::sync::Semaphore::new(
                    crate::task_executor_router::claim_concurrency(),
                ));
                let total = crate::task_executor_router::claim_concurrency();
                *self.direct_slots.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some((slots.clone(), total));
                let orchestrator = self
                    .shared_orchestrator
                    .clone()
                    .expect("shared orchestrator");
                let exec_loop = exec_loop.clone();
                let poll_secs = ctx
                    .config()
                    .dag_executor
                    .effective_ready_task_poll_interval_secs()
                    .max(1);
                let owns_executor_role = ctx.config().self_evolution.executor_enabled;
                if let Some(broadcast_tx) = ctx.consume::<cog_core::ShutdownBroadcastTx>() {
                    let mut shutdown_rx = broadcast_tx.0.subscribe();
                    let slots_in_loop = slots.clone();
                    tokio::spawn(async move {
                        let mut ticker =
                            tokio::time::interval(std::time::Duration::from_secs(poll_secs));
                        let running = Arc::new(std::sync::Mutex::new(std::collections::HashSet::<
                            String,
                        >::new(
                        )));
                        loop {
                            tokio::select! {
                                _ = shutdown_rx.recv() => break,
                                _ = ticker.tick() => {}
                            }
                            if !owns_executor_role {
                                continue;
                            }
                            let tasks = match orchestrator.all_tasks_checked().await {
                                Ok(tasks) => tasks,
                                Err(e) => {
                                    warn!(error = %e, "direct runner could not read tasks");
                                    continue;
                                }
                            };
                            let by_id: std::collections::HashMap<&str, &cog_core::Task> =
                                tasks.iter().map(|t| (t.id.as_str(), t)).collect();
                            let now = chrono::Utc::now();
                            let mut candidates: Vec<cog_core::Task> = tasks
                                .iter()
                                .filter(|t| match t.status {
                                    cog_core::TaskStatus::Running => true,
                                    cog_core::TaskStatus::Scheduled => true,
                                    cog_core::TaskStatus::Pending => {
                                        crate::ready_queue::is_dispatchable_work(t)
                                            && t.retry_not_before.is_none_or(|due| due <= now)
                                            && t.blocked_by.iter().all(|dep| {
                                                by_id.get(dep.as_str()).is_some_and(|d| {
                                                    d.status == cog_core::TaskStatus::Completed
                                                })
                                            })
                                    }
                                    _ => false,
                                })
                                .cloned()
                                .collect();
                            candidates.sort_by_key(|t| -t.priority);
                            for task in candidates {
                                let id = task.id.clone();
                                if running
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .contains(&id)
                                {
                                    continue;
                                }
                                let Ok(permit) = slots_in_loop.clone().try_acquire_owned() else {
                                    break;
                                };
                                if task.status == cog_core::TaskStatus::Pending {
                                    if let Err(e) = orchestrator.schedule_task(&id).await {
                                        warn!(task_id = %id, error = %e, "direct runner could not schedule task");
                                        continue;
                                    }
                                }
                                if task.status != cog_core::TaskStatus::Running {
                                    if let Err(e) = orchestrator.start_task(&id).await {
                                        warn!(task_id = %id, error = %e, "direct runner could not start task");
                                        continue;
                                    }
                                }
                                let run_task = orchestrator.get_task(&id).await.unwrap_or(task);
                                running
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .insert(id.clone());
                                let orch = orchestrator.clone();
                                let execs = exec_loop.clone();
                                let run_id = id.clone();
                                let running_done = running.clone();
                                tokio::spawn(async move {
                                    let result = execs.execute(&run_task).await;
                                    match result {
                                        Ok(r) => {
                                            if let Err(e) =
                                                orch.complete_task(&run_id, r.output).await
                                            {
                                                warn!(task_id = %run_id, error = %e, "direct runner could not complete task");
                                            }
                                        }
                                        Err(e) => {
                                            let cause = e.upstream_failure();
                                            let payer = e.environment_cause();
                                            let retry_after = e.retry_after_secs();
                                            let text = e.to_string();
                                            let applied = if payer.is_some() {
                                                orch.fail_task_after_paid(
                                                    &run_id,
                                                    text,
                                                    cause,
                                                    payer,
                                                    retry_after,
                                                )
                                                .await
                                                .map(|_| ())
                                            } else {
                                                orch.fail_task(&run_id, text, cause)
                                                    .await
                                                    .map(|_| ())
                                            };
                                            if let Err(e) = applied {
                                                warn!(task_id = %run_id, error = %e, "direct runner could not apply task failure");
                                            }
                                        }
                                    }
                                    running_done
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .remove(&run_id);
                                    drop(permit);
                                });
                            }
                        }
                    });
                }
            }
        }

        // Change ledger loop.
        //
        // The ledger's authoritative copy is the platform's own table, and this
        // is the one loop that maintains it: resident, elected through the owner
        // lease, reporting through the background-loop liveness family. It is
        // started only where a ledger store was published -- a process whose
        // storage holds no shared database cannot keep one account, and a
        // process-local ledger would report its own state as the platform's.
        // Not started is not a fault here: a deployment without a shared
        // database is one that has no ledger to keep.
        match ctx.consume_service::<dyn cog_core::ChangeLedgerStore>() {
            Some(store) => {
                let ledger_shutdown = ctx
                    .consume::<cog_core::ShutdownSignal>()
                    .map(|s| (*s).clone())
                    .unwrap_or_default();
                crate::change_ledger::spawn_change_ledger_loop(
                    store,
                    ctx.consume_service::<dyn cog_core::OwnerLeaseBroker>(),
                    ctx.consume_service::<dyn cog_core::OrchestratorControl>(),
                    ctx.consume_service::<dyn cog_core::MetricsBackend>(),
                    ledger_shutdown,
                    crate::change_measure::tree_from_environment(),
                    // The principle ledger is the third intake: the rows it calls
                    // unpaid are what this account aims a change at. Optional,
                    // the same way the arbitrating role is -- a process whose
                    // storage holds no shared database keeps no principle ledger
                    // either, and refusing to keep the change account over that
                    // would trade a missing intake for a missing ledger.
                    ctx.consume_service::<dyn cog_core::PrincipleLedgerStore>(),
                    // The second face of "is it done": whoever can read which
                    // revision the workloads are running publishes it, and this
                    // loop compares its landed rows against that. Optional, like
                    // the other collaborators -- a process with no client or no
                    // grant to the cluster has no such reading to offer, and a
                    // loop that refused to keep the account over that would
                    // trade a missing reading for a missing ledger. Which it is
                    // is said at start-up.
                    ctx.consume_service::<dyn cog_core::LiveRevisionSource>(),
                    // The alert surface, for the third place work with no owner
                    // shows up: a rule that fires with no face on it is work
                    // nobody was handed, and the same comparison that nominates
                    // a face for unowned rows nominates one for these.
                    ctx.consume_service::<dyn cog_core::ActiveAlertSource>(),
                    ctx.consume_service::<dyn cog_core::EventStore>(),
                    // 三格快照的写端：接上之后变更账读面能回答「哪一行填了哪几格」。
                    ctx.consume::<tokio::sync::RwLock<Option<cog_core::ChangeCellsSnapshot>>>(),
                );
            }
            None => info!("change ledger loop not started: no ChangeLedgerStore published"),
        }

        // Principle ledger loop.
        //
        // Same shape as the change ledger's and for the same reasons: the
        // account's authoritative copy is the platform's own table, this is the
        // one loop that maintains it, and it is elected through the owner lease
        // so the table has one writer. It is started only where a ledger store
        // was published, and not being started is not a fault -- a deployment
        // without a shared database has no account to keep.
        match ctx.consume_service::<dyn cog_core::PrincipleLedgerStore>() {
            Some(store) => {
                let principle_shutdown = ctx
                    .consume::<cog_core::ShutdownSignal>()
                    .map(|s| (*s).clone())
                    .unwrap_or_default();
                crate::principle_ledger::spawn_principle_ledger_loop(
                    store,
                    ctx.consume_service::<dyn cog_core::OwnerLeaseBroker>(),
                    principle_shutdown,
                    // The same tree the change ledger measures against: what the
                    // platform's own source declares about itself is read out of
                    // the commit this deployment builds from, one repository and
                    // one mount.
                    crate::change_measure::tree_from_environment(),
                    // The census the loop reads is the account's headline
                    // reading, so it goes out where the rest of the process's
                    // numbers do rather than only into a log line.
                    ctx.consume_service::<dyn cog_core::MetricsBackend>(),
                );
            }
            None => info!("principle ledger loop not started: no PrincipleLedgerStore published"),
        }

        // Resource ledger loop.
        //
        // The same four parts the accounts above play -- authoritative table,
        // resident reader, consumer, write back -- over the two facts this
        // platform makes about resources that leave nothing behind: a bound the
        // control law moved at runtime, and a piece of work a gate turned away.
        // Started only where an event store was published, and not being
        // started is not a fault: a deployment without a shared database has
        // nowhere to put either, and the process still counts its own refusals
        // on the reading face it already publishes.
        match ctx.consume_service::<dyn cog_core::ResourceEventStore>() {
            Some(store) => {
                let resource_shutdown = ctx
                    .consume::<cog_core::ShutdownSignal>()
                    .map(|s| (*s).clone())
                    .unwrap_or_default();
                crate::resource_ledger::spawn_resource_ledger_loop(
                    store,
                    ctx.consume_service::<dyn cog_core::OwnerLeaseBroker>(),
                    ctx.consume_service::<dyn cog_core::MetricsBackend>(),
                    resource_shutdown,
                );
            }
            None => info!("resource ledger loop not started: no ResourceEventStore published"),
        }

        // Backup account loop.
        //
        // The account's rows are written by the backup runs -- separate
        // processes on a schedule, each with its own connection -- and this is
        // the only reader. It is resident rather than part of the backup program
        // because the case it exists for is a run that was killed: the process
        // that would have published a reading for it is the one that died, so
        // nothing inside a run can report that the run never came back. The same
        // residency is what lets this loop be the one that concludes such a row:
        // a run that was killed cannot come back to close its own row, and the
        // next run is a day away at best -- long after every reader has spent
        // that day counting a run that is not going.
        //
        // Started only where the store was published, and not started is not a
        // fault: a deployment without a shared database holds no account to
        // read, and the backup runner writes its rows there too.
        match ctx.consume_service::<dyn cog_core::BackupRunStore>() {
            Some(store) => {
                let backup_shutdown = ctx
                    .consume::<cog_core::ShutdownSignal>()
                    .map(|s| (*s).clone())
                    .unwrap_or_default();
                crate::backup_runs::spawn_backup_runs_loop(
                    store,
                    ctx.consume_service::<dyn cog_core::OwnerLeaseBroker>(),
                    ctx.consume_service::<dyn cog_core::MetricsBackend>(),
                    backup_shutdown,
                );
            }
            None => info!("backup account loop not started: no BackupRunStore published"),
        }

        // Face drift.
        //
        // The reading itself has no table and no loop-held state: a face is a
        // node in the task graph and the verdict is computed from the graph and
        // the agents' heartbeats. What this loop adds is dispatch -- a red face
        // is submitted as a goal through the action planner, so the work to fix
        // it travels the same path every other goal does. The scrape-only view
        // is published beside it and computes the same reading on every scrape,
        // which is why a stopped loop cannot keep a stale verdict looking
        // current.
        // SOP dispatch loop.
        //
        // Which faces to keep planned is configuration, not code: the loop runs
        // only where the environment names them, and a deployment that names
        // none carries the capability dormant and makes no outbound call. Every
        // missing piece is a reason not to start rather than a reason to run
        // half-wired -- a dispatch loop that cannot fetch, cannot inject, or
        // cannot say which hands exist would report a face's plan as kept while
        // nothing about it was.
        match crate::sop::SopDispatchConfig::from_env() {
            None => info!("SOP dispatch not started: no task face sources configured"),
            Some(config) => {
                let http = ctx.consume_service::<dyn cog_core::HttpClient>();
                let skills = ctx.consume::<tokio::sync::RwLock<cog_core::SkillRegistry>>();
                match (self.action_planner.clone(), http, skills) {
                    (Some(planner), Some(http), Some(skills)) => {
                        let shutdown = ctx
                            .consume::<cog_core::ShutdownSignal>()
                            .map(|s| (*s).clone())
                            .unwrap_or_default();
                        crate::sop::spawn_sop_dispatch_loop(
                            planner as Arc<dyn cog_core::ActionPlanner>,
                            skills,
                            http,
                            ctx.consume_service::<dyn cog_core::MetricsBackend>(),
                            ctx.consume_service::<dyn cog_core::OwnerLeaseBroker>(),
                            shutdown,
                            config,
                        );
                    }
                    (planner, http, skills) => warn!(
                        planner = planner.is_some(),
                        http = http.is_some(),
                        skills = skills.is_some(),
                        "SOP dispatch not started: a face list is configured but the \
                         planner, the fetch client, or the skill registry is not published"
                    ),
                }
            }
        }

        // Outward loop.
        //
        // The one loop in this function that reads something other than this
        // platform: it asks the deployment's own search backend what is new on
        // the subjects configuration names, and hands each result to the goal
        // path -- the same handover every other piece of work arrives by.
        // Whether a result matters is answered by whoever takes that goal; this
        // loop only says what was found.
        //
        // With no subjects configured it makes no outbound call at all, and the
        // reading says which of "not configured", "configured and unreadable"
        // and "running" this process is in. That is why the census records the
        // decision itself: a capability that is quietly idle and one that is
        // broken would otherwise read the same from a loop that never started.
        // The handle was published in `init`, where the readers take their
        // snapshot; this function only attaches the loop to it.
        let Some(outward_census) = self.outward_census.clone() else {
            warn!("outward loop not started: the census was never published");
            return Ok(());
        };
        match crate::outward::OutwardConfig::from_env() {
            Err(fault) => {
                outward_census.record_config(fault.cell(), 0).await;
                info!(reason = fault.why(), "outward loop not started");
            }
            Ok(config) => {
                outward_census
                    .record_config("ok", config.sources.len())
                    .await;
                match (
                    ctx.consume_service::<dyn cog_core::EventStore>(),
                    ctx.consume_service::<dyn cog_core::HttpClient>(),
                ) {
                    (Some(intents), Some(http)) => {
                        let shutdown = ctx
                            .consume::<cog_core::ShutdownSignal>()
                            .map(|s| (*s).clone())
                            .unwrap_or_default();
                        crate::outward::spawn_outward_loop(
                            http,
                            ctx.consume_service::<dyn cog_core::OwnerLeaseBroker>(),
                            shutdown,
                            config,
                            outward_census,
                            // 收件台与网关那一侧是同一份：外循环只写到达，
                            // 分诊与建任务由唯一入口路径接手。
                            Some(intents),
                        );
                    }
                    (intents, http) => warn!(
                        intents = intents.is_some(),
                        http = http.is_some(),
                        "outward loop not started: queries are configured but the intent desk \
                         or HTTP client is not published"
                    ),
                }
            }
        }

        Ok(())
    }

    async fn shutdown(&self) -> cog_core::SFResult<()> {
        if let Some(ref exec_loop) = self.exec_loop {
            exec_loop.wait_for_in_flight().await;
        }
        let slots = self
            .direct_slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some((slots, total)) = slots {
            let _ = slots.acquire_many(total as u32).await;
        }
        info!("every in-flight task finished before shutdown");
        info!("OrchestratorPlugin shutdown");
        Ok(())
    }
}

/// Static descriptor for auto-discovery.
pub const DESCRIPTOR: cog_core::PluginDescriptor = cog_core::PluginDescriptor {
    name: "orchestrator",
    // `agent` is a strong edge because this plugin's `init` wires up the agent
    // manager: only `requires` orders `init` in this framework, and a soft edge
    // would leave that read racing the pool's publish — losing the race does not
    // fail, it silently leaves the
    // resume chain without its write side, which is the state this edge exists
    // to end.
    requires: &["storage", "agent"],
    // `observability` is soft: the ledger loop reads the firing alerts as a
    // second pile of work nobody has a name on, and a process without that
    // surface simply reads one pile instead of two. It stays optional so an
    // orchestrator-only process still starts; what must not happen is the read
    // racing the publish, which is why the edge is declared at all.
    optional_requires: &[
        "llm",
        "stream",
        "collaboration",
        "extension",
        "observability",
    ],
    factory: || Box::new(OrchestratorPlugin::new()),
};
