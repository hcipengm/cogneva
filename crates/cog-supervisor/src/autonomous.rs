//! Autonomous collaboration engine for the Supervisor.
//! Watches AgentEvents and automatically triggers downstream actions:
//! - Task hand-off (Agent A completes → Agent B starts)
//! - Terminal failure observation
//! - Load-based squad scaling

use std::collections::HashMap;
use std::sync::Arc;

use chrono::Utc;
use cog_core::{AgentEvent, OrchestratorControl, StateBackend};
use tokio::sync::broadcast;
use tracing::{debug, info, warn};

use crate::scheduler_gate::SchedulerGate;
use cog_core::SupervisorEvent;

/// Threshold for pending-handoffs / active-agents ratio that triggers a
/// scale-out recommendation in [`AutonomousCollaborator::run_decision_pass`].
// cap: fixed — 待办交接比在跑 agent 多到这个倍数就建议扩容：再低会把正常排队当不足，再高就是排到没人干
// keep: 删掉后正常的排队被读成不足，或排到没人干才扩容；由「再低会把正常排队当不足」兜住
const LOAD_RATIO_THRESHOLD: f64 = 0.8;

/// Configuration for autonomous collaboration decisions.
#[derive(Debug, Clone)]
pub struct AutonomousConfig {
    /// Interval between autonomous decision passes.
    pub decision_interval_secs: u64,
}

// 五秒一拍：编排决策读的是队列与 agent 的当前状态，一拍的下限要短于一次交接的
// 往返，否则决策看到的是上一拍的现场。
// cap: fixed — 五秒：短于一次交接的往返，否则决策看到的是上一拍的现场
// keep: 删掉后决策看到的是上一拍的现场；由「短于一次交接的往返」兜住
const AUTONOMOUS_DECISION_INTERVAL_SECS: u64 = 5;

impl Default for AutonomousConfig {
    fn default() -> Self {
        Self {
            decision_interval_secs: AUTONOMOUS_DECISION_INTERVAL_SECS,
        }
    }
}

/// AutonomousCollaborator makes编排 decisions without human intervention.
pub struct AutonomousCollaborator {
    _gate: Arc<SchedulerGate>,
    _state_backend: Arc<dyn StateBackend>,
    orchestrator: Arc<dyn OrchestratorControl>,
    event_tx: broadcast::Sender<SupervisorEvent>,
    /// Pending downstream tasks waiting for a predecessor to complete.
    pending_handoffs: tokio::sync::Mutex<HashMap<String, Vec<cog_core::Task>>>,
}

/// 循环名：自主协作环，报在 `cogneva_loop_*` 的 `loop` 标签上。
///
/// 与它落后时写的 `consumer` 标签值
/// （[`crate::consumer_lag::LAG_CONSUMER_AUTONOMOUS_EVENT`]）同字面：两个面
/// 说的是同一个消费者，字面一致才能把「它丢了事件」和「它停了」并排读。
pub const AUTONOMOUS_EVENT_LOOP: &str = "autonomous_event_loop";

/// Async event consumer for the autonomous collaborator.
pub async fn run_autonomous_event_loop(
    collaborator: Arc<AutonomousCollaborator>,
    rx: Arc<tokio::sync::Mutex<broadcast::Receiver<cog_core::AgentEvent>>>,
    metrics: Option<Arc<dyn cog_core::MetricsBackend>>,
    stop: cog_core::ShutdownSignal,
    beat: cog_core::loop_health::Beat,
) {
    // 三种结局要分开写，`while let Ok(..)` 分不开它们：`Lagged` 也是一个 `Err`，
    // 于是广播里一次普通的背压会被读成「通道关了」，整条循环静静退出——从此不再
    // 消费任何事件，也没有一行日志。丢几条事件与从此不再消费，是两种量级完全
    // 不同的故障，而后者当时看起来与「上游没动静」一模一样。
    loop {
        // 每一轮都盖一次章，无论队列里有没有东西：事件驱动的环大部分时间停在空
        // 队列上，只在有事件时才盖，报出来的是队列的安静。
        beat.beat();
        // 锁只在取事件这一段里：句柄跨尝试共用是为了让重启落在原来的位置上，
        // 不是为了把处理也串进去。
        let received = {
            let mut rx = rx.lock().await;
            tokio::select! {
                biased;
                _ = stop.wait() => return,
                received = rx.recv() => received,
            }
        };
        match received {
            Ok(event) => collaborator.handle_event(&event).await,
            // 落后：丢掉的几环补不回来，接着消费即可。
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                warn!(
                    skipped,
                    "autonomous event loop fell behind; it keeps consuming"
                );
                crate::consumer_lag::record_consumer_lag(
                    &metrics,
                    crate::consumer_lag::LAG_CONSUMER_AUTONOMOUS_EVENT,
                    skipped,
                )
                .await;
            }
            // 生产者没了：再等也等不到事件，这条环的活干完了。
            Err(broadcast::error::RecvError::Closed) => return,
        }
    }
}

impl AutonomousCollaborator {
    pub fn new(
        gate: Arc<SchedulerGate>,
        state_backend: Arc<dyn StateBackend>,
        orchestrator: Arc<dyn OrchestratorControl>,
        event_tx: broadcast::Sender<SupervisorEvent>,
    ) -> Self {
        Self {
            _gate: gate,
            _state_backend: state_backend,
            orchestrator,
            event_tx,
            pending_handoffs: tokio::sync::Mutex::new(HashMap::new()),
        }
    }

    /// Register a task hand-off: when `predecessor_task_id` completes,
    /// `successor_task` should be scheduled.
    pub async fn register_handoff(
        &self,
        predecessor_task_id: impl Into<String>,
        successor_task: cog_core::Task,
    ) {
        let mut map = self.pending_handoffs.lock().await;
        map.entry(predecessor_task_id.into())
            .or_default()
            .push(successor_task);
    }

    /// Process a single AgentEvent and make autonomous decisions.
    pub async fn handle_event(&self, event: &AgentEvent) {
        match event {
            AgentEvent::TaskStatusChange {
                task_id,
                status,
                agent_id,
                crew_id,
                ..
            } => {
                let status_lower = status.to_lowercase();
                if status_lower == "completed" || status_lower == "success" {
                    self.on_task_complete(task_id, agent_id.as_deref(), crew_id.as_deref())
                        .await;
                } else if status_lower == "failed" || status_lower == "error" {
                    self.on_task_fail(task_id, agent_id.as_deref(), crew_id.as_deref())
                        .await;
                }
            }
            AgentEvent::AgentStart {
                agent_id,
                crew_id,
                squad_id,
                ..
            } => {
                self.on_agent_start(agent_id, crew_id.as_deref(), squad_id.as_deref())
                    .await;
            }
            AgentEvent::AgentEnd {
                agent_id,
                crew_id,
                squad_id,
                ..
            } => {
                self.on_agent_end(agent_id, crew_id.as_deref(), squad_id.as_deref())
                    .await;
            }
            _ => {}
        }
    }

    async fn on_task_complete(&self, task_id: &str, agent_id: Option<&str>, crew_id: Option<&str>) {
        info!(
            "Autonomous: task {} completed by agent {:?}. Checking hand-offs...",
            task_id, agent_id
        );

        // Trigger downstream hand-offs.
        let successors = {
            let mut map = self.pending_handoffs.lock().await;
            map.remove(task_id).unwrap_or_default()
        };

        for successor_task in successors {
            let successor_id = successor_task.id.clone();
            info!(
                "Autonomous: handing off {} → {} (direct execution)",
                task_id, successor_id
            );

            // Direct execution: add successor task to orchestrator
            if let Err(e) = self.orchestrator.add_task(successor_task).await {
                warn!(
                    "Autonomous: failed to add successor task {}: {}",
                    successor_id, e
                );
            } else {
                info!(
                    "Autonomous: successor task {} added to orchestrator",
                    successor_id
                );
            }

            let _ = self.event_tx.send(SupervisorEvent::TaskHandOff {
                predecessor_task_id: task_id.into(),
                successor_task_id: successor_id.clone(),
                agent_id: agent_id.map(|s| s.into()),
                crew_id: crew_id.map(|s| s.into()),
                timestamp: Utc::now(),
            });
        }
    }

    async fn on_task_fail(&self, task_id: &str, agent_id: Option<&str>, crew_id: Option<&str>) {
        warn!(
            task_id = %task_id,
            agent_id = ?agent_id,
            crew_id = ?crew_id,
            "Autonomous: task reached a terminal failure; a remedy must be filed as a new intent"
        );
    }

    async fn on_agent_start(&self, agent_id: &str, crew_id: Option<&str>, squad_id: Option<&str>) {
        debug!(
            "Autonomous: agent {} started (crew={:?}, squad={:?})",
            agent_id, crew_id, squad_id
        );
        // Future: evaluate load and spawn additional agents if needed.
    }

    async fn on_agent_end(&self, agent_id: &str, crew_id: Option<&str>, squad_id: Option<&str>) {
        debug!(
            "Autonomous: agent {} ended (crew={:?}, squad={:?})",
            agent_id, crew_id, squad_id
        );
        // Future: release resources and re-evaluate squad composition.
    }

    /// Return the total number of pending handoff tasks.
    pub async fn pending_count(&self) -> usize {
        let map = self.pending_handoffs.lock().await;
        map.values().map(|v| v.len()).sum()
    }

    /// Run a periodic decision pass (independent of events).
    /// Evaluates the pending-handoffs / ready-tasks ratio and emits a
    /// scale-out event when the load exceeds `LOAD_RATIO_THRESHOLD`.
    pub async fn run_decision_pass(&self) {
        let pending = self.pending_count().await;
        // 读不到**不是**「这一拍没有可派的活」：那会让扩容判断把一次库抖动读成空闲
        // （CC27）。这一拍不给出结论，把读失败说出来。
        let ready = match self.orchestrator.get_ready_tasks_checked().await {
            Ok(tasks) => tasks.len(),
            Err(e) => {
                warn!(error = %e, "Autonomous: could not read the ready queue; this decision pass draws no conclusion");
                return;
            }
        };

        if ready == 0 {
            debug!("Autonomous: decision pass — no ready tasks");
            return;
        }

        let ratio = pending as f64 / ready as f64;
        if ratio > LOAD_RATIO_THRESHOLD {
            info!(
                pending = pending,
                ready = ready,
                ratio = %format!("{:.2}", ratio),
                "Autonomous: load ratio exceeds threshold — recommending scale-out"
            );
            let _ = self.event_tx.send(SupervisorEvent::ScaleRecommendation {
                reason: format!(
                    "pending_handoffs={} / ready_tasks={} ratio {:.2} > threshold {:.2}",
                    pending, ready, ratio, LOAD_RATIO_THRESHOLD
                ),
                recommended_agents: (pending as u32).saturating_sub(ready as u32) + 1,
                timestamp: Utc::now(),
            });
        } else {
            debug!(
                pending = pending,
                ready = ready,
                ratio = %format!("{:.2}", ratio),
                "Autonomous: decision pass — load within bounds"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 决策节拍只有一处声明：默认值读常量，源码面 `impl Default` 的字段里不再有
    /// 数字（下一笔写回裸字面量就红）。
    #[test]
    fn the_autonomous_default_reads_its_names() {
        let cfg = AutonomousConfig::default();
        assert_eq!(
            cfg.decision_interval_secs,
            AUTONOMOUS_DECISION_INTERVAL_SECS
        );

        let body = include_str!("autonomous.rs")
            .split("impl Default for AutonomousConfig")
            .nth(1)
            .expect("the impl is in this file")
            .split("\n}\n")
            .next()
            .unwrap();
        let bare: Vec<&str> = body
            .lines()
            .filter(|line| {
                line.split_once(':').is_some_and(|(field, value)| {
                    let value = value.trim().trim_end_matches(',');
                    !field.is_empty()
                        && field.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                        && value.starts_with(|c: char| c.is_ascii_digit())
                        && value != "0"
                })
            })
            .map(str::trim)
            .collect();
        assert!(bare.is_empty(), "默认值要读具名常量：{bare:?}");
    }
}
