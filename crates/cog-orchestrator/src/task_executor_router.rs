//! Executor registry and the direct task runner's execution dispatch.

use std::sync::Arc;
use tokio::sync::RwLock;

use cog_core::{SFError, SFResult, Task, TaskExecutor, TaskResult};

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
