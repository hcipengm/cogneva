use crate::common;

use common::orchestrator::control;

use chrono::{Duration as ChronoDuration, Utc};
use cog_core::{
    MetricsBackend, ObservabilityGateway, OrchestratorControl, StateBackend, SupervisorEvent, Task,
    TaskType,
};
use cog_storage::{MemoryObservabilityGateway, MemoryStateBackend};
use cog_supervisor::registry::AgentRegistry;
use cog_supervisor::{
    AutonomousConfig, HealthCheckerConfig, SchedulerGate, Supervisor, SupervisorConfig,
    TaskRebalancerConfig,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, watch};

fn fake_quota_source(remaining: u64) -> Arc<dyn cog_core::WorkspaceQuotaSource> {
    struct StaticQuota(AtomicU64);
    #[async_trait::async_trait]
    impl cog_core::WorkspaceQuotaSource for StaticQuota {
        async fn workspace_remaining(&self, _ws: &str) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }
    Arc::new(StaticQuota(AtomicU64::new(remaining)))
}

fn build_supervisor(
    registry: Arc<AgentRegistry>,
    state_backend: Arc<dyn StateBackend>,
    orchestrator: Arc<dyn OrchestratorControl>,
    quota_source: Arc<dyn cog_core::WorkspaceQuotaSource>,
    gateway: Arc<dyn ObservabilityGateway>,
    gate: Arc<SchedulerGate>,
) -> Arc<Supervisor> {
    build_supervisor_with_config_rx(
        registry,
        state_backend,
        orchestrator,
        quota_source,
        gateway,
        gate,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_supervisor_with_config_rx(
    registry: Arc<AgentRegistry>,
    state_backend: Arc<dyn StateBackend>,
    orchestrator: Arc<dyn OrchestratorControl>,
    quota_source: Arc<dyn cog_core::WorkspaceQuotaSource>,
    gateway: Arc<dyn ObservabilityGateway>,
    gate: Arc<SchedulerGate>,
    config_rx: Option<watch::Receiver<SupervisorConfig>>,
) -> Arc<Supervisor> {
    let config = SupervisorConfig {
        health_interval: Duration::from_millis(50),
        quota_interval: Duration::from_millis(50),
        rebalance_interval: Duration::from_millis(50),
        event_window: Duration::from_millis(50),
        broadcast_capacity: 64,
        health_checker: HealthCheckerConfig::default(),
        task_rebalancer: TaskRebalancerConfig::default(),
        autonomous: AutonomousConfig::default(),
        quota_threshold: 1_000,
        control_plane_interval: Duration::from_secs(30),
        control_plane_url: None,
        behavior_history_max: 20,
        heartbeat_history_max: 1_000,
        alert_history_max: 10_000,
    };

    let (agent_event_tx, _agent_event_rx) = broadcast::channel(64);
    let mut supervisor = Supervisor::new(
        config,
        registry,
        state_backend,
        orchestrator,
        quota_source,
        gateway,
        gate,
        agent_event_tx,
        None,
    );
    if let Some(rx) = config_rx {
        supervisor = supervisor.with_config_watch(rx);
    }
    Arc::new(supervisor)
}

#[tokio::test]
async fn health_pass_emits_unhealthy_event() {
    let registry = Arc::new(AgentRegistry::new());
    let backend: Arc<dyn StateBackend> = Arc::new(MemoryStateBackend::new());
    let orchestrator = control("ws");
    let gateway: Arc<dyn ObservabilityGateway> =
        Arc::new(MemoryObservabilityGateway::new(backend.clone()));
    let gate = Arc::new(SchedulerGate::new());

    // Insert an agent whose heartbeat is well in the past.
    let agent = cog_supervisor::registry::AgentInfo {
        agent_id: "a-stuck".into(),
        role: None,
        crew_id: None,
        squad_id: None,
        task_ids: vec![],
        last_heartbeat: Utc::now() - ChronoDuration::seconds(120),
        state_since: Utc::now(),
        registered_at: Utc::now(),
    };
    registry.register_agent(agent);

    let supervisor = build_supervisor(
        registry,
        backend,
        orchestrator.clone(),
        fake_quota_source(2_000),
        gateway,
        gate,
    );
    let mut rx = supervisor.subscribe();
    supervisor.run_health_pass().await.unwrap();

    let mut saw = false;
    for _ in 0..8 {
        if let Ok(event) = rx.try_recv() {
            if matches!(event, SupervisorEvent::AgentUnhealthy { .. }) {
                saw = true;
                break;
            }
        } else {
            break;
        }
    }
    assert!(saw, "expected an AgentUnhealthy event");
}

/// An agent whose heartbeat has been gone past the grace period leaves the
/// registry, and the health pass says so on the event stream; one that has only
/// just stopped beating stays.
///
/// Without the reap the registry keeps every agent that ever sent a heartbeat,
/// and every pass after this one announces the same agent again — forever. That
/// is what makes the bus volume grow with the number of agents that have ever
/// existed rather than with the number alive, and what every subscriber falls
/// behind by. The second agent in this test is the other half of the rule: the
/// reap must not take an agent the respawner is still working on.
#[tokio::test]
async fn health_pass_reaps_agents_dead_past_the_grace() {
    let registry = Arc::new(AgentRegistry::new());
    let backend: Arc<dyn StateBackend> = Arc::new(MemoryStateBackend::new());
    let orchestrator = control("ws");
    let gateway: Arc<dyn ObservabilityGateway> =
        Arc::new(MemoryObservabilityGateway::new(backend.clone()));
    let gate = Arc::new(SchedulerGate::new());

    let agent = |id: &str, beat_secs_ago: i64| cog_supervisor::registry::AgentInfo {
        agent_id: id.into(),
        role: None,
        crew_id: None,
        squad_id: None,
        task_ids: vec![],
        last_heartbeat: Utc::now() - ChronoDuration::seconds(beat_secs_ago),
        state_since: Utc::now(),
        registered_at: Utc::now(),
    };
    // Dead by a wide margin against the grace, and dead only just now.
    registry.register_agent(agent("a-long-gone", 7_200));
    registry.register_agent(agent("a-just-stopped", 120));

    let supervisor = build_supervisor(
        registry.clone(),
        backend,
        orchestrator.clone(),
        fake_quota_source(2_000),
        gateway,
        gate,
    );
    let mut rx = supervisor.subscribe();
    supervisor.run_health_pass().await.unwrap();

    assert!(
        registry.get_agent("a-long-gone").is_none(),
        "an agent dead past the grace must leave the registry"
    );
    assert!(
        registry.get_agent("a-just-stopped").is_some(),
        "an agent the respawner may still recover must stay in the registry"
    );

    // The event is the other half: it is what settles the alert row the agent
    // left firing, so the reap without it would leave a row open forever.
    let mut reaped: Option<String> = None;
    let mut reaped_a_live_one = false;
    for _ in 0..16 {
        match rx.try_recv() {
            Ok(SupervisorEvent::AgentKilled { agent_id, .. }) => {
                if agent_id == "a-long-gone" {
                    reaped = Some(agent_id);
                } else {
                    reaped_a_live_one = true;
                }
            }
            Ok(_) => continue,
            Err(_) => break,
        }
    }
    assert_eq!(
        reaped.as_deref(),
        Some("a-long-gone"),
        "expected AgentKilled for the reaped agent"
    );
    assert!(
        !reaped_a_live_one,
        "the reap must not announce an agent it kept"
    );
}

#[tokio::test]
async fn quota_pass_pauses_scheduler_on_breach() {
    let registry = Arc::new(AgentRegistry::new());
    let backend: Arc<dyn StateBackend> = Arc::new(MemoryStateBackend::new());
    let orchestrator = control("ws");
    let gateway: Arc<dyn ObservabilityGateway> =
        Arc::new(MemoryObservabilityGateway::new(backend.clone()));
    let gate = Arc::new(SchedulerGate::new());

    let supervisor = build_supervisor(
        registry,
        backend,
        orchestrator.clone(),
        fake_quota_source(500),
        gateway,
        gate.clone(),
    );
    supervisor.track_workspace("ws-a");

    supervisor.run_quota_pass().await.unwrap();
    assert!(gate.is_paused());
}

#[tokio::test]
async fn rebalance_pass_emits_event_when_ready_tasks_exist() {
    let registry = Arc::new(AgentRegistry::new());
    let backend: Arc<dyn StateBackend> = Arc::new(MemoryStateBackend::new());
    let orchestrator = control("ws");
    orchestrator
        .submit_goal(
            "g",
            vec![Task::new("t-1", TaskType::Planner, serde_json::json!({}))],
        )
        .await
        .unwrap();

    let gateway: Arc<dyn ObservabilityGateway> =
        Arc::new(MemoryObservabilityGateway::new(backend.clone()));
    let gate = Arc::new(SchedulerGate::new());
    let supervisor = build_supervisor(
        registry,
        backend,
        orchestrator.clone(),
        fake_quota_source(2_000),
        gateway,
        gate,
    );

    let mut rx = supervisor.subscribe();
    supervisor.run_rebalance_pass().await.unwrap();
    let mut saw = false;
    for _ in 0..4 {
        match rx.try_recv() {
            Ok(SupervisorEvent::Rebalance { ready_tasks, .. }) => {
                assert_eq!(ready_tasks, 1);
                saw = true;
                break;
            }
            _ => continue,
        }
    }
    assert!(saw, "expected a Rebalance event");
}

/// A rebalance pass reports ready work but never writes an owner onto it.
///
/// A row carrying `owner_unit` is held off the shared ready queue until that
/// owner claims it. A periodic pass that stamps an agent id there therefore
/// strands every pending task: the agent never claims an owned row, and each
/// pass rewrites the owner again, spinning `task.defined` revisions while the
/// work waits forever.
#[tokio::test]
async fn rebalance_pass_does_not_bind_pending_tasks_to_agents() {
    let registry = Arc::new(AgentRegistry::new());
    registry.register_agent(cog_supervisor::registry::AgentInfo {
        agent_id: "alice-0fca56bd".into(),
        role: None,
        crew_id: None,
        squad_id: None,
        task_ids: vec![],
        last_heartbeat: Utc::now(),
        state_since: Utc::now(),
        registered_at: Utc::now(),
    });
    let backend: Arc<dyn StateBackend> = Arc::new(MemoryStateBackend::new());
    let orchestrator = control("ws");
    orchestrator
        .submit_goal(
            "g",
            vec![Task::new(
                "t-owned",
                TaskType::Planner,
                serde_json::json!({}),
            )],
        )
        .await
        .unwrap();

    let gateway: Arc<dyn ObservabilityGateway> =
        Arc::new(MemoryObservabilityGateway::new(backend.clone()));
    let gate = Arc::new(SchedulerGate::new());
    let supervisor = build_supervisor(
        registry,
        backend,
        orchestrator.clone(),
        fake_quota_source(2_000),
        gateway,
        gate,
    );

    supervisor.run_rebalance_pass().await.unwrap();

    let task = orchestrator.get_task("t-owned").await.unwrap();
    assert_eq!(
        task.owner_unit, None,
        "the rebalance pass must leave the shared ready queue to offer the row"
    );
}

#[tokio::test]
async fn config_reload_updates_state() {
    let registry = Arc::new(AgentRegistry::new());
    let backend: Arc<dyn StateBackend> = Arc::new(MemoryStateBackend::new());
    let orchestrator = control("ws");
    let gateway: Arc<dyn ObservabilityGateway> =
        Arc::new(MemoryObservabilityGateway::new(backend.clone()));
    let gate = Arc::new(SchedulerGate::new());

    let initial_config = SupervisorConfig {
        health_interval: Duration::from_secs(3600),
        quota_interval: Duration::from_secs(3600),
        rebalance_interval: Duration::from_secs(3600),
        event_window: Duration::from_secs(3600),
        broadcast_capacity: 64,
        health_checker: HealthCheckerConfig::default(),
        task_rebalancer: TaskRebalancerConfig::default(),
        autonomous: AutonomousConfig::default(),
        quota_threshold: 1_000,
        control_plane_interval: Duration::from_secs(3600),
        control_plane_url: None,
        behavior_history_max: 10,
        heartbeat_history_max: 1_000,
        alert_history_max: 10_000,
    };

    let (config_tx, config_rx) = watch::channel(initial_config.clone());

    let supervisor = build_supervisor_with_config_rx(
        registry,
        backend,
        orchestrator.clone(),
        fake_quota_source(2_000),
        gateway,
        gate,
        Some(config_rx),
    );

    let sup_clone = supervisor.clone();
    let handle = tokio::spawn(async move {
        let shutdown = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
        };
        sup_clone.run(shutdown).await;
    });

    // Allow run() to enter the select loop.
    tokio::time::sleep(Duration::from_millis(50)).await;

    let mut new_config = initial_config.clone();
    new_config.behavior_history_max = 42;
    new_config.health_interval = Duration::from_secs(1800);
    cog_core::ignore_lost!(config_tx.send(new_config));

    // Wait for the config change to be processed.
    tokio::time::sleep(Duration::from_millis(200)).await;

    let current = supervisor.config.read().unwrap().clone();
    assert_eq!(current.behavior_history_max, 42);
    assert_eq!(current.health_interval, Duration::from_secs(1800));

    handle.abort();
}

/// Build a supervisor whose passes report to a local metrics backend, so a test
/// can drive the real loop and read what each arm recorded.
#[allow(clippy::too_many_arguments)]
fn build_measured_supervisor(
    registry: Arc<AgentRegistry>,
    state_backend: Arc<dyn StateBackend>,
    orchestrator: Arc<dyn OrchestratorControl>,
    quota_source: Arc<dyn cog_core::WorkspaceQuotaSource>,
    gateway: Arc<dyn ObservabilityGateway>,
    gate: Arc<SchedulerGate>,
    metrics: Arc<cog_observability::metrics::PrometheusMetricsBackend>,
) -> Arc<Supervisor> {
    let config = SupervisorConfig {
        health_interval: Duration::from_millis(20),
        quota_interval: Duration::from_millis(20),
        rebalance_interval: Duration::from_millis(20),
        event_window: Duration::from_millis(20),
        broadcast_capacity: 64,
        health_checker: HealthCheckerConfig::default(),
        task_rebalancer: TaskRebalancerConfig::default(),
        autonomous: AutonomousConfig::default(),
        quota_threshold: 1_000,
        control_plane_interval: Duration::from_secs(3600),
        control_plane_url: None,
        behavior_history_max: 20,
        heartbeat_history_max: 1_000,
        alert_history_max: 10_000,
    };
    let (agent_event_tx, _agent_event_rx) = broadcast::channel(64);
    Arc::new(
        Supervisor::new(
            config,
            registry,
            state_backend,
            orchestrator,
            quota_source,
            gateway,
            gate,
            agent_event_tx,
            None,
        )
        .with_metrics(Some(metrics as Arc<dyn MetricsBackend>)),
    )
}

#[tokio::test]
async fn every_loop_arm_reports_its_rounds() {
    let registry = Arc::new(AgentRegistry::new());
    let backend: Arc<dyn StateBackend> = Arc::new(MemoryStateBackend::new());
    let orchestrator = control("ws");
    let gateway: Arc<dyn ObservabilityGateway> =
        Arc::new(MemoryObservabilityGateway::new(backend.clone()));
    let gate = Arc::new(SchedulerGate::new());
    let metrics = Arc::new(cog_observability::metrics::PrometheusMetricsBackend::new(
        "",
    ));

    let supervisor = build_measured_supervisor(
        registry,
        backend,
        orchestrator,
        fake_quota_source(2_000),
        gateway,
        gate,
        metrics.clone(),
    );

    // Drive the real loop rather than the arms directly: the point of this
    // reading is that every arm reaches the sink from inside `run`, so a test
    // that called the passes itself would not notice an arm whose recording was
    // never wired in.
    let sup = supervisor.clone();
    let handle = tokio::spawn(async move {
        sup.run(async { tokio::time::sleep(Duration::from_millis(600)).await })
            .await;
    });
    tokio::time::sleep(Duration::from_millis(400)).await;
    handle.abort();

    let totals = metrics
        .query_counter_totals("cogneva_supervisor_pass_total")
        .await
        .unwrap();
    let cells: std::collections::BTreeSet<(String, String)> = totals
        .iter()
        .map(|s| {
            (
                s.labels.get("pass").cloned().unwrap_or_default(),
                s.labels.get("outcome").cloned().unwrap_or_default(),
            )
        })
        .collect();
    for pass in ["health", "quota", "rebalance", "event", "autonomous"] {
        assert!(
            cells.contains(&(pass.to_string(), "ok".to_string())),
            "arm {pass} did not report an ok round: {cells:?}"
        );
    }
    // No control plane URL is configured here, so that arm has no work -- but it
    // still has to say so. The failing rule selects `pass="control_plane",
    // outcome="failed"`, and an arm that writes no cell leaves that rule silent
    // for exactly the same reason a healthy arm does; an installation that lost
    // its control plane URL would read the silence as health. Skipped is the
    // cell that separates the two without claiming a report was made.
    assert!(
        cells.contains(&("control_plane".to_string(), "skipped".to_string())),
        "the control-plane arm has no control plane and did not report a skipped round: {cells:?}"
    );
    assert!(
        !cells
            .iter()
            .any(|(pass, outcome)| pass == "control_plane" && outcome != "skipped"),
        "the control-plane arm claimed an outcome without a control plane: {cells:?}"
    );
}
