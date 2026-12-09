use async_trait::async_trait;
use cog_core::{OrchestratorControl, SFError, SFResult, Task, UpstreamFailure};
use std::sync::Arc;

/// High-level orchestrator control that composes a [`cog_core::DagExecutor`]
/// and an [`cog_core::ActionPlanner`] to provide the unified
/// [`OrchestratorControl`] interface.
/// This struct lives in `cog-orchestrator` and delegates DAG state
/// transitions to the internally-mutable [`cog_core::DagExecutor`]
/// implementation, while `submit_goal_auto` routes through
/// [`cog_core::ActionPlanner`] for goal decomposition when needed.
pub struct OrchestratorControlImpl {
    dag_executor: Arc<dyn cog_core::DagExecutor>,
    action_planner: Option<Arc<dyn cog_core::ActionPlanner>>,
    skill_registry: Option<Arc<tokio::sync::RwLock<cog_core::SkillRegistry>>>,
    /// 计划基线所在的后端与它所属的 workspace。与 `dag_executor` 用的是同一份
    /// 存储——基线和任务行分家，读面就会拿 A 库的现状去配 B 库的计划。
    /// 没接时 [`OrchestratorControl::task_plans`] 返回 `NotImplemented`，
    /// 而不是一个空集合冒充「都没排期」。
    state_backend: Option<Arc<dyn cog_core::StateBackend>>,
    workspace_id: String,
    /// 最近一次算出来的三格快照。由变更账的 `live_revision_pass` 每次覆盖写，
    /// 读面只取最新这一份——三格是读数，不是账本里的一列。
    change_cells: Option<Arc<tokio::sync::RwLock<Option<cog_core::ChangeCellsSnapshot>>>>,
}

impl OrchestratorControlImpl {
    pub fn new(dag_executor: Arc<dyn cog_core::DagExecutor>) -> Self {
        Self {
            dag_executor,
            action_planner: None,
            skill_registry: None,
            state_backend: None,
            workspace_id: "default".into(),
            change_cells: None,
        }
    }

    /// 接上三格快照的唯一一份。谁产、谁读都拿同一个 `Arc`：两份快照会长成
    /// 两个答案，而它们本来就该是同一件事。
    pub fn with_change_cells(
        mut self,
        cells: Arc<tokio::sync::RwLock<Option<cog_core::ChangeCellsSnapshot>>>,
    ) -> Self {
        self.change_cells = Some(cells);
        self
    }

    pub fn with_plan_store(
        mut self,
        backend: Arc<dyn cog_core::StateBackend>,
        workspace_id: impl Into<String>,
    ) -> Self {
        self.state_backend = Some(backend);
        self.workspace_id = workspace_id.into();
        self
    }

    pub fn with_action_planner(mut self, planner: Arc<dyn cog_core::ActionPlanner>) -> Self {
        self.action_planner = Some(planner);
        self
    }

    pub fn with_skill_registry(
        mut self,
        registry: Option<Arc<tokio::sync::RwLock<cog_core::SkillRegistry>>>,
    ) -> Self {
        self.skill_registry = registry;
        self
    }
}

#[async_trait]
impl OrchestratorControl for OrchestratorControlImpl {
    async fn submit_goal(&self, goal: &str, tasks: Vec<Task>) -> SFResult<()> {
        self.dag_executor.submit_goal(goal, tasks).await
    }

    async fn submit_goal_auto(&self, goal: &str, tasks: Vec<Task>) -> SFResult<Vec<String>> {
        if let (Some(ref planner), Some(ref skill_registry)) =
            (&self.action_planner, &self.skill_registry)
        {
            let registry = skill_registry.read().await;
            let ids = planner.process_goal(goal, tasks, &registry).await?;
            return Ok(ids);
        }
        // No planner: still answer with what the graph took, not with what was
        // asked of it. `submit_goal` returns nothing and drops the ids the
        // batch insert skipped, so a held id would read back as queued.
        let added = self.dag_executor.add_tasks_batch(tasks).await?;
        tracing::info!(%goal, added_tasks = %added.len(), "submitted goal directly to the DAG");
        Ok(added)
    }

    async fn assign_task(&self, task_id: &str, agent_id: &str) -> SFResult<()> {
        self.dag_executor.assign_task(task_id, agent_id).await
    }

    async fn add_task(&self, task: Task) -> SFResult<()> {
        self.dag_executor.add_task(task).await
    }

    async fn replace_task(&self, task: Task) -> SFResult<()> {
        self.dag_executor.replace_task(task).await
    }

    /// 写一条基线。与 [`Self::task_plans`] 共用同一个后端与 workspace：读回
    /// 来的必须就是刚写进去的那一条，两边各算一份就会对不上。
    async fn save_task_plan(&self, plan: &cog_core::TaskPlan) -> SFResult<()> {
        match self.state_backend.as_ref() {
            Some(backend) => backend.save_task_plan(plan).await,
            None => Err(SFError::NotImplemented(
                "save_task_plan: this orchestrator holds no plan store, so a baseline \
                 written here would be readable by nobody"
                    .into(),
            )),
        }
    }

    async fn crew_can_retry(&self, task_ids: &[String]) -> bool {
        self.dag_executor.crew_can_retry(task_ids).await
    }

    async fn crew_retry_all(&self, task_ids: &[String]) -> usize {
        self.dag_executor.crew_retry_all(task_ids).await
    }

    /// The task rows that name this change, read off the graph. A graph that
    /// cannot be read stays `None`, and a reader reports the cost as
    /// unmeasurable rather than as zero.
    async fn change_task_ids(&self, identity: &cog_core::ChangeIdentity) -> Option<Vec<String>> {
        let tasks = self.get_all_tasks_checked().await.ok()?;
        Some(
            tasks
                .iter()
                .filter(|task| crate::task_landing::changes_of_task(task).contains(identity))
                .map(|task| task.id.clone())
                .collect(),
        )
    }

    fn change_cells(&self) -> Option<cog_core::ChangeCellsSnapshot> {
        // 没有接上快照（或一次都还没算过）就是 `None`：读面因此印「量不到」，
        // 而不是印一份所有格都空着的快照——后者读作「全都没做」。
        let slot = self.change_cells.as_ref()?;
        slot.try_read().ok().and_then(|guard| guard.clone())
    }

    async fn get_ready_tasks(&self) -> Vec<Task> {
        self.dag_executor.get_ready_tasks().await
    }

    async fn get_ready_tasks_checked(&self) -> SFResult<Vec<Task>> {
        self.dag_executor.get_ready_tasks_checked().await
    }

    async fn get_all_tasks(&self) -> Vec<Task> {
        self.dag_executor.get_all_tasks().await
    }

    async fn get_all_tasks_checked(&self) -> SFResult<Vec<Task>> {
        self.dag_executor.all_tasks_checked().await
    }

    async fn get_venue_tasks(&self) -> Vec<Task> {
        self.dag_executor.get_venue_tasks().await
    }

    async fn get_venue_tasks_checked(&self) -> SFResult<Vec<Task>> {
        self.dag_executor.get_venue_tasks_checked().await
    }

    async fn task_plans(&self) -> SFResult<Vec<cog_core::TaskPlan>> {
        match self.state_backend.as_ref() {
            Some(backend) => backend.task_plans(&self.workspace_id).await,
            None => Err(SFError::NotImplemented(
                "task_plans: this orchestrator holds no plan store, so whether a task was \
                 ever planned cannot be read here"
                    .into(),
            )),
        }
    }

    async fn push_to_dlq(&self, task_id: &str, error: String) -> SFResult<bool> {
        self.dag_executor.push_to_dlq(task_id, error).await
    }

    async fn retry_task(&self, task_id: &str) -> SFResult<()> {
        self.dag_executor.retry_task(task_id).await
    }

    async fn dlq_len(&self) -> SFResult<usize> {
        self.dag_executor.dlq_len().await
    }

    async fn start_task(&self, task_id: &str) -> SFResult<()> {
        self.dag_executor.start_task(task_id).await
    }

    async fn complete_task(
        &self,
        task_id: &str,
        result: serde_json::Value,
    ) -> SFResult<Vec<String>> {
        self.dag_executor.complete_task(task_id, result).await
    }

    async fn fail_task(
        &self,
        task_id: &str,
        error: String,
        cause: Option<UpstreamFailure>,
    ) -> SFResult<(bool, Vec<String>, bool)> {
        self.dag_executor.fail_task(task_id, error, cause).await
    }

    async fn fail_task_after(
        &self,
        task_id: &str,
        error: String,
        cause: Option<UpstreamFailure>,
        retry_after_secs: Option<u64>,
    ) -> SFResult<(bool, Vec<String>, bool)> {
        self.dag_executor
            .fail_task_after(task_id, error, cause, retry_after_secs)
            .await
    }

    async fn cancel_task(&self, task_id: &str) -> SFResult<Vec<String>> {
        self.dag_executor.cancel_task(task_id).await
    }

    async fn cancel_task_with_reason(
        &self,
        task_id: &str,
        reason: String,
    ) -> SFResult<Vec<String>> {
        self.dag_executor
            .cancel_task_with_reason(task_id, reason)
            .await
    }

    async fn get_task(&self, task_id: &str) -> Option<Task> {
        self.dag_executor.get_task(task_id).await
    }

    async fn get_task_checked(&self, task_id: &str) -> SFResult<Option<Task>> {
        self.dag_executor.get_task_checked(task_id).await
    }

    async fn schedule_task(&self, task_id: &str) -> SFResult<()> {
        self.dag_executor.schedule_task(task_id).await
    }

    async fn claim_task(&self, task_id: &str, claimant: &str) -> SFResult<Task> {
        self.dag_executor.claim_task(task_id, claimant).await
    }

    async fn check_timeouts(&self) -> Vec<(String, bool, Vec<String>, bool)> {
        self.dag_executor.check_timeouts().await
    }

    async fn get_dependents(&self, task_id: &str) -> Option<Vec<Task>> {
        self.dag_executor.get_dependents(task_id).await
    }

    async fn get_dependents_checked(&self, task_id: &str) -> SFResult<Option<Vec<Task>>> {
        self.dag_executor.get_dependents_checked(task_id).await
    }

    async fn get_dependencies(&self, task_id: &str) -> Option<Vec<Task>> {
        self.dag_executor.get_dependencies(task_id).await
    }

    async fn get_dependencies_checked(&self, task_id: &str) -> SFResult<Option<Vec<Task>>> {
        self.dag_executor.get_dependencies_checked(task_id).await
    }

    async fn get_graph(&self) -> (Vec<Task>, Vec<(String, String)>) {
        self.dag_executor.get_graph().await
    }

    async fn get_graph_checked(&self) -> SFResult<(Vec<Task>, Vec<(String, String)>)> {
        self.dag_executor.get_graph_checked().await
    }

    async fn delete_task(&self, task_id: &str) -> SFResult<()> {
        self.dag_executor.delete_task(task_id).await
    }

    async fn all_completed(&self) -> bool {
        self.dag_executor.all_completed().await
    }

    async fn replay_dlq(&self, task_id: &str) -> SFResult<bool> {
        self.dag_executor.replay_dlq(task_id).await
    }
}
