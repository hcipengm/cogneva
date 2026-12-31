use std::collections::HashSet;
use std::sync::Arc;

use cog_core::OrchestratorControl;

use crate::error::{SupervisorError, SupervisorResult};
use crate::registry::{AgentRegistry, CrewInfo};

/// Outcome of a single Respawner pass.
#[derive(Debug, Clone, Default)]
pub struct RespawnReport {
    /// Crews whose dead agent needs a replacement; tasks are never retried.
    pub respawn_requested: Vec<RespawnAction>,
}

/// Detailed action taken for a single crew.
#[derive(Debug, Clone)]
pub struct RespawnAction {
    pub crew_id: String,
    pub task_ids: Vec<String>,
    pub reason: String,
    pub executed: bool,
}

/// On a dead agent, groups affected crews and reports that a replacement is
/// needed. Task failure is terminal; this component never re-queues a task.
pub struct Respawner {
    registry: Arc<AgentRegistry>,
    _orchestrator: Arc<dyn OrchestratorControl>,
    fault_classifier: Option<Arc<dyn cog_core::FaultClassifier>>,
}

impl Respawner {
    pub fn new(registry: Arc<AgentRegistry>, orchestrator: Arc<dyn OrchestratorControl>) -> Self {
        Self {
            registry,
            _orchestrator: orchestrator,
            fault_classifier: None,
        }
    }

    pub fn set_fault_classifier(&mut self, classifier: Arc<dyn cog_core::FaultClassifier>) {
        self.fault_classifier = Some(classifier);
    }

    pub fn with_fault_classifier(mut self, classifier: Arc<dyn cog_core::FaultClassifier>) -> Self {
        self.set_fault_classifier(classifier);
        self
    }

    /// Append a root-cause annotation to a terminal failure reason when a
    /// classifier is available; without one the reason is returned unchanged.
    fn annotate(&self, reason: &str) -> String {
        match &self.fault_classifier {
            Some(c) => {
                let f = c.classify(reason);
                format!(
                    "{reason} [root_cause={:?} strategy={:?} rule={} confidence={:.2}]",
                    f.category, f.strategy, f.matched_rule, f.confidence
                )
            }
            None => reason.to_string(),
        }
    }

    /// Process the set of dead agent ids reported by the HealthChecker.
    pub async fn handle_dead_agents(
        &self,
        dead_agent_ids: &[String],
    ) -> SupervisorResult<RespawnReport> {
        let mut report = RespawnReport::default();
        if dead_agent_ids.is_empty() {
            return Ok(report);
        }

        let crews = self.collect_affected_crews(dead_agent_ids);

        for (crew_id, info) in crews {
            let task_ids = info.task_ids.clone();
            let reason = if task_ids.is_empty() {
                self.annotate("crew has no tracked tasks; squad respawn requested")
            } else {
                self.annotate(
                    "crew agent is dead; task failures are terminal and a remedy needs a new intent",
                )
            };
            tracing::warn!(crew_id=%crew_id, %reason, "dead crew agent");
            report.respawn_requested.push(RespawnAction {
                crew_id,
                task_ids,
                reason,
                executed: false,
            });
        }

        Ok(report)
    }

    /// Group the dead agents by crew and return the affected crew snapshots.
    fn collect_affected_crews(&self, dead_agent_ids: &[String]) -> Vec<(String, CrewInfo)> {
        let mut affected: Vec<(String, CrewInfo)> = Vec::new();
        let mut seen = HashSet::new();
        for id in dead_agent_ids {
            if let Some(agent) = self.registry.get_agent(id) {
                if let Some(crew_id) = agent.crew_id.as_ref() {
                    if seen.insert(crew_id.clone()) {
                        if let Some(crew) = self.registry.get_crew(crew_id) {
                            affected.push((crew_id.clone(), crew));
                        } else {
                            affected.push((crew_id.clone(), CrewInfo::new(crew_id)));
                        }
                    }
                }
            }
        }
        affected
    }

    /// Forcibly mark an agent as dead in the registry: useful when the
    /// Supervisor takes administrative action.
    pub fn mark_dead(&self, agent_id: &str) -> SupervisorResult<()> {
        if self.registry.get_agent(agent_id).is_none() {
            return Err(SupervisorError::Registry(format!(
                "unknown agent {}",
                agent_id
            )));
        }
        // We update the state-change timestamp so that subsequent
        // checks see this is a recent transition.
        self.registry.mark_state_change(agent_id);
        Ok(())
    }
}
