//! Orchestrator plugin — implements [`cog_core::SystemPlugin`].
//! 它在插件框架里自组装 DAG 执行器及其后台循环。

use std::sync::Arc;
use tracing::{info, warn};

/// Background loop name for the direct task runner.
pub const DIRECT_RUNNER_LOOP: &str = "orchestrator_direct_runner";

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
    /// Tasks this process is executing, so shutdown waits for every one to
    /// reach its turn boundary instead of trying to acquire a moving bound.
    direct_running: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    direct_progress: Arc<tokio::sync::Notify>,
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
            direct_running: Arc::new(std::sync::Mutex::new(std::collections::HashSet::new())),
            direct_progress: Arc::new(tokio::sync::Notify::new()),
        }
    }
}

fn direct_runner_may_touch(task: &cog_core::Task) -> bool {
    !(task.status == cog_core::TaskStatus::Running && task.awaits_external_fact())
}

async fn execute_and_settle_task(
    orchestrator: Arc<crate::DagExecutor>,
    executors: Arc<crate::TaskExecutorRouter>,
    task_id: String,
    task: cog_core::Task,
) {
    let route = task.orchestration();
    match executors.execute(&task).await {
        Ok(result) => match orchestrator.get_task_checked(&task_id).await {
            Ok(Some(fresh)) => {
                if fresh.status != cog_core::TaskStatus::Running {
                    return;
                }
                if route == cog_core::TaskOrchestration::DirectEmployee {
                    match fresh.completion_review_state() {
                        Some("waiting") => {
                            info!(
                                task_id = %task_id,
                                "direct employee is waiting on its external fact; the source watcher will wake it when that fact changes"
                            );
                            return;
                        }
                        Some("passed") => return,
                        Some("failed") => {
                            let reason = fresh
                                .completion_review()
                                .and_then(|review| review.get("reason"))
                                .and_then(|reason| reason.as_str())
                                .filter(|reason| !reason.trim().is_empty())
                                .unwrap_or("the declared acceptance criterion failed")
                                .to_string();
                            if let Err(error) =
                                orchestrator.fail_task(&task_id, reason, None, None).await
                            {
                                warn!(task_id = %task_id, error = %error, "direct runner could not record a failed acceptance verdict");
                            }
                            return;
                        }
                        _ => {
                            let reason = "the direct employee ended without a completion verdict"
                                .to_string();
                            if let Err(error) =
                                orchestrator.fail_task(&task_id, reason, None, None).await
                            {
                                warn!(task_id = %task_id, error = %error, "direct runner could not fail a task with no verdict");
                            }
                            return;
                        }
                    }
                }
                let must_review = fresh.completion_review().is_some()
                    || route == cog_core::TaskOrchestration::Pge
                    || fresh.orchestration() == cog_core::TaskOrchestration::Pge;
                if must_review {
                    let reason = fresh
                        .completion_review()
                        .and_then(|review| review.get("reason"))
                        .and_then(|reason| reason.as_str())
                        .filter(|reason| !reason.trim().is_empty())
                        .unwrap_or("the run ended without establishing the terminal")
                        .to_string();
                    if let Err(error) = orchestrator.requeue_task(&task_id, &reason).await {
                        warn!(task_id = %task_id, error = %error, "direct runner could not requeue task");
                    }
                } else if let Err(error) = orchestrator.complete_task(&task_id, result.output).await
                {
                    warn!(task_id = %task_id, error = %error, "direct runner could not complete task");
                }
            }
            Ok(None) => warn!(
                task_id = %task_id,
                "the task disappeared before its result could be settled"
            ),
            Err(error) => warn!(
                task_id = %task_id,
                error = %error,
                "the task could not be re-read after execution; leaving its row for the next pass"
            ),
        },
        Err(error) => {
            if route == cog_core::TaskOrchestration::DirectEmployee {
                if let Ok(Some(fresh)) = orchestrator.get_task_checked(&task_id).await {
                    if fresh.status != cog_core::TaskStatus::Running {
                        return;
                    }
                    if fresh.awaits_external_fact() {
                        info!(
                            task_id = %task_id,
                            error = %error,
                            "direct employee left a persisted wait fact after an environment refusal; not requeueing until the source changes"
                        );
                        return;
                    }
                }
            }
            if error.is_environment_failure() {
                let reason = error.to_string();
                if let Err(error) = orchestrator.requeue_task(&task_id, &reason).await {
                    warn!(task_id = %task_id, error = %error, "direct runner could not requeue task after an environment refusal");
                }
            } else {
                let cause = error.upstream_failure();
                let payer = error.environment_cause();
                let text = error.to_string();
                if let Err(error) = orchestrator.fail_task(&task_id, text, cause, payer).await {
                    warn!(task_id = %task_id, error = %error, "direct runner could not apply task failure");
                }
            }
        }
    }
}

async fn launch_task(
    orchestrator: Arc<crate::DagExecutor>,
    executors: Arc<crate::TaskExecutorRouter>,
    running: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    progress: Arc<tokio::sync::Notify>,
    task: cog_core::Task,
    permit: tokio::sync::OwnedSemaphorePermit,
) {
    let task_id = task.id.clone();
    running
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(task_id.clone());
    let finish = |running: &Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
                  progress: &Arc<tokio::sync::Notify>| {
        running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&task_id);
        progress.notify_waiters();
    };
    if task.status != cog_core::TaskStatus::Running {
        if let Err(error) = orchestrator.start_task(&task_id).await {
            warn!(task_id = %task_id, error = %error, "direct runner could not start task");
            finish(&running, &progress);
            return;
        }
    }
    let run_task = match orchestrator.get_task_checked(&task_id).await {
        Ok(Some(task)) if task.status == cog_core::TaskStatus::Running => task,
        Ok(Some(task)) => {
            warn!(task_id = %task_id, status = ?task.status, "task left running before execution");
            finish(&running, &progress);
            return;
        }
        Ok(None) => {
            warn!(task_id = %task_id, "task disappeared between start and execution");
            if task.status != cog_core::TaskStatus::Running {
                let _ = orchestrator
                    .requeue_task(&task_id, "the task disappeared before execution")
                    .await;
            }
            finish(&running, &progress);
            return;
        }
        Err(error) => {
            warn!(task_id = %task_id, error = %error, "direct runner could not re-read the started task");
            if task.status != cog_core::TaskStatus::Running {
                let _ = orchestrator
                    .requeue_task(
                        &task_id,
                        &format!("could not re-read started task: {error}"),
                    )
                    .await;
            }
            finish(&running, &progress);
            return;
        }
    };
    let running_done = running.clone();
    let progress_done = progress.clone();
    tokio::spawn(async move {
        execute_and_settle_task(orchestrator, executors, task_id.clone(), run_task).await;
        running_done
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&task_id);
        progress_done.notify_waiters();
        drop(permit);
    });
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

        // Consume all TaskExecutors from plugins (pin-style)
        let task_executors: Vec<Arc<dyn cog_core::TaskExecutor>> =
            ctx.consume_all_services::<dyn cog_core::TaskExecutor>();
        info!(
            "OrchestratorPlugin found {} TaskExecutor(s)",
            task_executors.len()
        );

        // Snapshot config values to drop immutable borrow before publishing.
        let (workspace_id, archive_enabled, archive_after_secs, archive_poll_interval_secs) = {
            let config = ctx.config();
            (
                config.dag_executor.workspace_id.clone(),
                config.dag_executor.archive_enabled,
                config.dag_executor.archive_after_secs,
                config.dag_executor.archive_poll_interval_secs,
            )
        };

        let dag_executor = crate::DagExecutor::new(workspace_id.clone())
            .with_event_tx(task_event_tx.clone())
            .with_raw_logger(raw_logger.clone())
            .with_state_backend(state_backend.clone())
            .with_archive_config(
                archive_enabled,
                archive_after_secs,
                archive_poll_interval_secs,
            );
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

        if let Some(ref orch) = self.shared_orchestrator {
            orch.seed_event_bus_kinds().await;
        }
        if let Some(ref exec_loop) = self.exec_loop {
            let initial_bound = crate::lane_memory::BOOTSTRAP_PERMITS;
            let slots = Arc::new(tokio::sync::Semaphore::new(initial_bound));
            let observable = crate::observable::claim_slots_observable();
            observable.register(
                "tasks",
                slots.clone(),
                initial_bound,
                crate::observable::SOURCE_DERIVED,
            );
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
            let loop_shutdown = ctx
                .consume::<cog_core::ShutdownSignal>()
                .map(|s| (*s).clone())
                .unwrap_or_default();
            crate::lane_memory::spawn_lane_memory_bound(
                "tasks".to_string(),
                slots.clone(),
                initial_bound,
                loop_shutdown.clone(),
                std::path::PathBuf::from(crate::lane_memory::CGROUP_ROOT),
            );
            let slots_in_loop = slots.clone();
            let running_in_loop = self.direct_running.clone();
            let progress_in_loop = self.direct_progress.clone();
            {
                let orchestrator = orchestrator.clone();
                let exec_loop = exec_loop.clone();
                let slots_in_loop = slots_in_loop.clone();
                let running_in_loop = running_in_loop.clone();
                let progress_in_loop = progress_in_loop.clone();
                let shutdown = loop_shutdown.clone();
                drop(cog_core::loop_health::spawn(
                    DIRECT_RUNNER_LOOP,
                    cog_core::loop_health::Cadence::Periodic(std::time::Duration::from_secs(
                        poll_secs,
                    )),
                    loop_shutdown.clone(),
                    move |beat| {
                        let orchestrator = orchestrator.clone();
                        let exec_loop = exec_loop.clone();
                        let slots_in_loop = slots_in_loop.clone();
                        let running = running_in_loop.clone();
                        let progress = progress_in_loop.clone();
                        let shutdown = shutdown.clone();
                        async move {
                            let mut ticker =
                                tokio::time::interval(std::time::Duration::from_secs(poll_secs));
                            loop {
                                beat.beat();
                                tokio::select! {
                                    _ = shutdown.wait() => break,
                                    // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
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
                                let mut candidates: Vec<cog_core::Task> = tasks
                                    .iter()
                                    .filter(|t| direct_runner_may_touch(t))
                                    .filter(|t| match t.status {
                                        cog_core::TaskStatus::Running => true,
                                        cog_core::TaskStatus::Scheduled => true,
                                        cog_core::TaskStatus::Pending => {
                                            crate::ready_queue::is_dispatchable_work(t)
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
                                crate::ready_queue::sort_dispatch_order(&mut candidates);
                                let mut pge_workspaces = std::collections::HashSet::new();
                                for task in candidates {
                                    let orchestration = task.orchestration();
                                    if orchestration == cog_core::TaskOrchestration::Pge {
                                        if task.cells().is_some_and(|cells| cells.gap_is_empty()) {
                                            continue;
                                        }
                                        // One PGE trigger opens the workspace's fixed batch.
                                        // Other PGE tasks are batch members, not extra triggers.
                                        let workspace = task
                                            .workspace_id
                                            .clone()
                                            .or_else(|| {
                                                std::env::var(cog_core::env::WORKSPACE_ID)
                                                    .ok()
                                                    .map(|value| value.trim().to_string())
                                                    .filter(|value| !value.is_empty())
                                            })
                                            .unwrap_or_else(|| "default".to_string());
                                        if !pge_workspaces.insert(workspace) {
                                            continue;
                                        }
                                    }
                                    let id = task.id.clone();
                                    if running
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .contains(&id)
                                    {
                                        continue;
                                    }
                                    let Ok(permit) = slots_in_loop.clone().try_acquire_owned()
                                    else {
                                        break;
                                    };
                                    launch_task(
                                        orchestrator.clone(),
                                        exec_loop.clone(),
                                        running.clone(),
                                        progress.clone(),
                                        task,
                                        permit,
                                    )
                                    .await;
                                }
                            }
                        }
                    },
                ));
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
        loop {
            let notified = self.direct_progress.notified();
            let empty = self
                .direct_running
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty();
            if empty {
                break;
            }
            notified.await;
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

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::{Task, TaskExecutor, TaskResult, TaskResultMetadata, TaskStatus, TaskType};

    fn direct_task(id: &str) -> Task {
        let input = serde_json::json!({
            cog_core::INPUT_EVIDENCE: [{
                "source": "direct-test",
                "body": {
                    "oid": 1,
                    "sha256": "0".repeat(64),
                    "bytes": 1
                }
            }],
            cog_core::INPUT_VERIFICATION: {
                "mode": "external",
                "source": "direct-test.external"
            }
        });
        Task::new(
            id.to_string(),
            TaskType::Custom("direct_test".into()),
            input,
        )
        .with_cells("done is observable", "not done yet", "wait for source")
    }

    struct PersistWaiting {
        orchestrator: Arc<crate::DagExecutor>,
        fail_with_environment_refusal: bool,
    }

    #[async_trait::async_trait]
    impl TaskExecutor for PersistWaiting {
        fn supports(&self, _task_type: &TaskType) -> bool {
            true
        }

        async fn execute(&self, task: &Task) -> cog_core::SFResult<TaskResult> {
            let mut waiting = task.clone();
            waiting.result = Some(serde_json::json!({
                "completion_review": {
                    "state": "waiting",
                    "facts": { "current_rev": "abc123", "waiting_for": "source" }
                }
            }));
            self.orchestrator.replace_task(waiting).await?;
            if self.fail_with_environment_refusal {
                return Err(cog_core::SFError::LLM("temporary upstream refusal".into()));
            }
            Ok(TaskResult {
                success: true,
                output: serde_json::json!({
                    "completion_review": { "state": "waiting" }
                }),
                metadata: TaskResultMetadata::new("waiting-executor"),
            })
        }
    }

    async fn run_waiting_direct_employee(id: &str, fail_with_environment_refusal: bool) -> Task {
        let orchestrator = Arc::new(crate::DagExecutor::new("ws-direct-wait".into()));
        let task = direct_task(id);
        assert_eq!(
            task.orchestration(),
            cog_core::TaskOrchestration::DirectEmployee
        );
        orchestrator.add_task(task.clone()).await.unwrap();
        orchestrator.start_task(&task.id).await.unwrap();
        let running = orchestrator
            .get_task_checked(&task.id)
            .await
            .unwrap()
            .expect("started task");
        let executors = Arc::new(
            crate::TaskExecutorRouter::new()
                .with_executor(Arc::new(PersistWaiting {
                    orchestrator: orchestrator.clone(),
                    fail_with_environment_refusal,
                }))
                .await,
        );
        execute_and_settle_task(orchestrator.clone(), executors, task.id.clone(), running).await;
        orchestrator
            .get_task_checked(id)
            .await
            .unwrap()
            .expect("the task remains in the graph")
    }

    #[tokio::test]
    async fn a_waiting_direct_employee_is_not_requeued() {
        let after = run_waiting_direct_employee("direct-waiting", false).await;
        assert_eq!(after.status, TaskStatus::Running);
        assert_eq!(after.completion_review_state(), Some("waiting"));
        assert!(
            after.error.is_none(),
            "waiting is not a requeue or a failure: {after:?}"
        );
    }

    #[tokio::test]
    async fn an_environment_refusal_does_not_requeue_a_waiting_direct_employee() {
        let after = run_waiting_direct_employee("direct-waiting-refused", true).await;
        assert_eq!(after.status, TaskStatus::Running);
        assert!(after.awaits_external_fact());
        assert!(after.error.is_none(), "{after:?}");
    }

    #[test]
    fn the_direct_runner_skips_a_waiting_running_employee() {
        let mut waiting = direct_task("direct-candidate");
        waiting.status = TaskStatus::Running;
        waiting.result = Some(serde_json::json!({
            "completion_review": { "state": "waiting" }
        }));
        assert!(!direct_runner_may_touch(&waiting));

        let mut running = direct_task("direct-running");
        running.status = TaskStatus::Running;
        assert!(direct_runner_may_touch(&running));
        running.status = TaskStatus::Pending;
        assert!(direct_runner_may_touch(&running));
    }
}
