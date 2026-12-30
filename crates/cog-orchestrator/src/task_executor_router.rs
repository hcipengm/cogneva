//! Executor registry and the direct task runner's execution dispatch.

use std::sync::Arc;
use tokio::sync::RwLock;

use cog_core::{SFError, SFResult, Task, TaskExecutor, TaskResult};

/// The in-flight execution bound's deployment knob; absence asks for the derived bound.
pub const CLAIM_CONCURRENCY_ENV: &str = "COGNEVA_TASK_CLAIM_CONCURRENCY";
/// The process-local lane's bound knob; kept for deployment parity.
pub const LOCAL_CLAIM_CONCURRENCY_ENV: &str = "COGNEVA_LOCAL_CLAIM_CONCURRENCY";
/// Bound used until a window reading supplies the derived value.
// cap: fixed — process-level permit floor, not a dial
pub const DEFAULT_CLAIM_CONCURRENCY: usize = 4;

pub fn claim_concurrency_override(raw: &str) -> Result<Option<usize>, String> {
    let raw = raw.trim();
    if raw == "0" || raw.is_empty() {
        return Ok(None);
    }
    raw.parse::<usize>()
        .map(Some)
        .map_err(|_| format!("`{}` is not a count of tasks", raw.trim()))
}

pub fn claim_concurrency() -> usize {
    match std::env::var(CLAIM_CONCURRENCY_ENV) {
        Err(_) => DEFAULT_CLAIM_CONCURRENCY,
        Ok(raw) => match claim_concurrency_override(&raw) {
            Ok(Some(n)) => n,
            _ => DEFAULT_CLAIM_CONCURRENCY,
        },
    }
}

#[derive(Default)]
pub struct TaskExecutorRouter {
    executors: RwLock<Vec<Arc<dyn TaskExecutor>>>,
}

impl TaskExecutorRouter {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn with_executor(self, executor: Arc<dyn TaskExecutor>) -> Self {
        self.executors.write().await.push(executor);
        self
    }

    pub async fn register(&self, executor: Arc<dyn TaskExecutor>) {
        self.executors.write().await.push(executor);
    }

    pub async fn execute(&self, task: &Task) -> SFResult<TaskResult> {
        let executor = self
            .executors
            .read()
            .await
            .iter()
            .find(|e| e.supports(&task.task_type))
            .cloned()
            .ok_or_else(|| {
                SFError::Agent(format!(
                    "No executor supports task type {:?}",
                    task.task_type
                ))
            })?;
        executor.execute(task).await
    }

    pub async fn wait_for_in_flight(&self) {}
}

#[async_trait::async_trait]
impl cog_core::TaskExecutor for TaskExecutorRouter {
    fn supports(&self, _task_type: &cog_core::TaskType) -> bool {
        true
    }

    async fn execute(&self, task: &Task) -> SFResult<TaskResult> {
        TaskExecutorRouter::execute(self, task).await
    }
}
