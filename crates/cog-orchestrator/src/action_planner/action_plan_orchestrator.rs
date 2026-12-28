//! Submit a batch of real tasks to the graph.
//!
//! There is no goal decomposition stage here: every submission arrives as the
//! task rows it wants to run, and this type is the single write into the
//! [`cog_core::DagExecutor`] used by `submit_goal_auto`.

use cog_core::{SFError, SFResult, SkillRegistry, Task};
use std::sync::Arc;

/// ActionPlanOrchestrator is the submission boundary between callers and the
/// task graph. It fills the two submission fields the caller does not own
/// (`event_id`, planner verification) and injects every row as given.
#[derive(Default)]
pub struct ActionPlanOrchestrator {
    dag_executor: Option<Arc<dyn cog_core::DagExecutor>>,
}

impl std::fmt::Debug for ActionPlanOrchestrator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActionPlanOrchestrator")
            .field("has_dag_executor", &self.dag_executor.is_some())
            .finish_non_exhaustive()
    }
}

impl ActionPlanOrchestrator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Attach the graph every submission is written into.
    pub fn with_dag_executor(mut self, dag: Arc<dyn cog_core::DagExecutor>) -> Self {
        self.dag_executor = Some(dag);
        self
    }

    /// 一条行自己带着待办三格时，它的终态就是它的验收标准。
    ///
    /// 「按定义整段做、判据按 items 判」在入口上的落地：调用方或员工已经知道
    /// 拆法时，每件活自带 `terminal / now / gap`。没有这一格，行读起来像「只说
    /// 了要做什么」，会被派发器按住，因为一条行必须说得出怎样算完。
    fn fill_acceptance_from_task_cells(tasks: &mut [Task]) {
        for task in tasks {
            if task.states_how_it_ends() {
                continue;
            }
            let Some(terminal) = task
                .cells()
                .map(|item| item.terminal)
                .map(|terminal| terminal.trim().to_string())
                .filter(|terminal| !terminal.is_empty())
            else {
                continue;
            };
            task.terminal = terminal;
        }
    }

    /// 那一行的状态，读失败时说明读失败。
    ///
    /// 日志里的 `status: None` 有两种来源：图里没有这一行，和这一行读不出来。
    /// 读的人只有这一个字段可看，两种来源印成同一个值，这一面就在替一次没发生的
    /// 读作答。读走带报错的那条，失败连同原因一起印出来。
    async fn held_status(dag: &dyn cog_core::DagExecutor, task_id: &str) -> String {
        match dag.get_task_checked(task_id).await {
            Ok(Some(row)) => format!("{:?}", row.status),
            Ok(None) => "absent".to_string(),
            Err(e) => format!("unreadable: {e}"),
        }
    }

    /// High-level entry point: submit a batch of real tasks.
    ///
    /// 定批里的任务原样直接注入；没有分解元任务，也不再补占位行。
    /// Returns the ids this call actually added to the DagExecutor; an id the
    /// graph already held is an idempotent no-op and is not among them.
    pub async fn process_goal_impl(
        &self,
        goal: &str,
        tasks: Vec<Task>,
        _skill_registry: &SkillRegistry,
    ) -> SFResult<Vec<String>> {
        let mut batch = tasks;
        Self::fill_acceptance_from_task_cells(&mut batch);
        if batch.is_empty() {
            return Err(SFError::Validation(
                "a submission must carry at least one executable task; there is no decomposition meta-task"
                    .into(),
            ));
        }
        let event_id = batch
            .first()
            .and_then(|t| t.event_id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let now = chrono::Utc::now();
        for task in &mut batch {
            task.event_id = Some(event_id.clone());
            if task.action_planner_meta.is_none() {
                task.action_planner_meta = Some(cog_core::ActionPlannerMeta {
                    verified: true,
                    version: None,
                    note: None,
                    source: Some(cog_core::ActionPlannerSource::UserProvided),
                    confidence: None,
                    timestamp: Some(now),
                });
            }
        }
        let requested: Vec<String> = batch.iter().map(|t| t.id.clone()).collect();
        let Some(dag) = self.dag_executor.as_deref() else {
            tracing::warn!("process_goal_impl called without DagExecutor; nothing scheduled");
            return Ok(Vec::new());
        };
        let queued = dag.add_tasks_batch(batch).await?;
        for held in requested.iter().filter(|id| !queued.contains(id)) {
            let status = Self::held_status(dag, held).await;
            tracing::warn!(
                task_id = %held,
                status = %status,
                "submitted task held by an existing task; nothing was queued"
            );
        }
        tracing::info!(
            goal = %goal,
            task_count = queued.len(),
            "batch injected directly; no decomposition"
        );
        Ok(queued)
    }
}

#[async_trait::async_trait]
impl cog_core::ActionPlanner for ActionPlanOrchestrator {
    async fn process_goal(
        &self,
        goal: &str,
        tasks: Vec<cog_core::Task>,
        skill_registry: &cog_core::SkillRegistry,
    ) -> cog_core::SFResult<Vec<String>> {
        self.process_goal_impl(goal, tasks, skill_registry).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::{TaskType, UpstreamFailure};

    fn hint_task(id: &str) -> Task {
        Task::new(id, TaskType::Custom("fix".into()), serde_json::json!({}))
    }

    /// 入图时被同一 id 顶掉的那一行，日志里要说出「读不到」而不是 `None`。
    #[tokio::test]
    async fn a_held_row_whose_state_cannot_be_read_says_so_in_the_log() {
        let warns = crate::test_support::warn_text();
        let inner = Arc::new(crate::DagExecutor::new("ws-unreadable-held".to_string()));
        let dag: Arc<dyn cog_core::DagExecutor> = inner.clone();
        dag.add_task(hint_task("probe-1"))
            .await
            .expect("the held row lands");

        let planner = ActionPlanOrchestrator::new().with_dag_executor(dag);
        let registry = SkillRegistry::new();

        let mut probe = hint_task("probe-1");
        probe.add_how_it_ends("探针跑完并带回一条可判的结局");
        probe.input["task_kind"] = serde_json::json!("capability_discovery");

        inner.fail_task_reads_of("probe-1");
        let ids = planner
            .process_goal_impl("run the probe as written", vec![probe], &registry)
            .await
            .expect("a held row is an idempotent no-op, not a refusal");
        assert!(
            ids.is_empty(),
            "nothing was queued: the id was already held"
        );
        assert!(
            warns.any("unreadable"),
            "the log line must say the row could not be read, not that no row exists"
        );
    }

    #[tokio::test]
    async fn evolution_marker_task_is_injected_as_written() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-evolution-route".to_string()));
        let planner = ActionPlanOrchestrator::new().with_dag_executor(dag.clone());

        let registry = SkillRegistry::new();
        let marked = Task::new(
            "github-issue-10",
            TaskType::Custom("platform_issue_fix".into()),
            serde_json::json!({"goal": "fix it", "evolution_mode": "generate_change"}),
        );
        let ids = planner
            .process_goal_impl("fix it", vec![marked], &registry)
            .await
            .unwrap();

        assert_eq!(ids, vec!["github-issue-10".to_string()]);
        let stored = dag.get_task("github-issue-10").await.unwrap();
        assert_eq!(stored.status, cog_core::TaskStatus::Pending);
        assert_eq!(
            stored.declared_duration_seconds,
            Task::new("probe", TaskType::DagNode, serde_json::json!({})).declared_duration_seconds,
            "计划器不该覆盖任务自带的那个数：它已经不是一条可回收的界了"
        );
        assert_eq!(
            stored.input["evolution_mode"],
            serde_json::json!("generate_change")
        );
    }

    /// The same intent can arrive twice — a retry after a transient failure, a
    /// re-drive, a redelivered message — and carries the same stable task id
    /// each time. Submitting the second copy must be an idempotent no-op.
    #[tokio::test]
    async fn resubmitting_an_intent_is_idempotent() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-evolution-replay".to_string()));
        let planner = ActionPlanOrchestrator::new().with_dag_executor(dag.clone());
        let registry = SkillRegistry::new();
        let marked = || {
            let mut t = Task::new(
                "github-issue-11",
                TaskType::Custom("platform_issue_fix".into()),
                serde_json::json!({"goal": "fix it", "evolution_mode": "generate_change"}),
            );
            t.declared_duration_seconds = 1234;
            t
        };

        let first = planner
            .process_goal_impl("fix it", vec![marked()], &registry)
            .await
            .unwrap();
        let replay = planner
            .process_goal_impl("fix it", vec![marked()], &registry)
            .await
            .expect("a resent intent must be recognized, not rejected as a duplicate");

        assert_eq!(first, vec!["github-issue-11".to_string()]);
        assert!(
            replay.is_empty(),
            "the held id is not among the queued ones"
        );
        let stored = dag.get_task("github-issue-11").await.unwrap();
        assert_eq!(
            stored.declared_duration_seconds, 1234,
            "planner 把提交方声明的耐心覆盖成了自己的快照"
        );
        assert_eq!(dag.get_all_tasks().await.len(), 1);
    }

    #[tokio::test]
    async fn a_row_that_states_its_own_work_is_injected_as_written() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-stated-work".to_string()));
        let planner = ActionPlanOrchestrator::new().with_dag_executor(dag.clone());
        let registry = SkillRegistry::new();

        let mut probe = Task::new(
            "DSC-20261105-AAAA/t0",
            TaskType::Custom("capability_discovery".into()),
            serde_json::json!({
                "goal": "Combining read_file and write_file may yield a new composite capability.",
                "task_kind": "capability_discovery",
                "explored_key": "tool:read_file+write_file",
                "tools": ["read_file", "write_file"],
            }),
        );
        probe.add_how_it_ends("探针 `tool:read_file+write_file` 跑完并带回一条可判的结局");

        let ids = planner
            .process_goal_impl(
                "Combining read_file and write_file may yield a new composite capability.",
                vec![probe],
                &registry,
            )
            .await
            .unwrap();

        assert_eq!(
            ids,
            vec!["DSC-20261105-AAAA/t0".to_string()],
            "the probe itself reaches the graph — that is the id its outcome is read back by"
        );
        let stored = dag.get_task("DSC-20261105-AAAA/t0").await.unwrap();
        assert!(stored.action_planner_meta.as_ref().unwrap().verified);
    }

    #[tokio::test]
    async fn a_row_that_carries_its_ledger_cell_takes_its_terminal_from_it() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-cell-row".to_string()));
        let planner = ActionPlanOrchestrator::new().with_dag_executor(dag.clone());
        let registry = SkillRegistry::new();

        let mut row = Task::new(
            "goal-cell/t1",
            TaskType::Custom("work".into()),
            serde_json::json!({
                "query": "把三处收进一处",
                "task_kind": "work",
                "definition": "这一类：把三处收进一处；做完＝只剩一处。",
            }),
        );
        row.terminal = "只剩一处".into();
        row.now = "三处".into();
        row.gap = "两处".into();

        let ids = planner
            .process_goal_impl("把三处收进一处", vec![row], &registry)
            .await
            .unwrap();

        assert_eq!(ids, vec!["goal-cell/t1".to_string()]);
        let stored = dag.get_task("goal-cell/t1").await.unwrap();
        assert_eq!(
            stored.how_it_ends(),
            vec!["只剩一处".to_string()],
            "the terminal has to reach the row: a dispatcher that reads acceptance would \
             otherwise treat this row as one that never said what done means"
        );
        assert!(stored.action_planner_meta.as_ref().unwrap().verified);
    }

    #[tokio::test]
    async fn a_verified_task_submission_is_injected_as_is() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-verified-direct".to_string()));
        let planner = ActionPlanOrchestrator::new().with_dag_executor(dag.clone());
        let registry = SkillRegistry::new();

        let rows: Vec<Task> = ["t-a", "t-b"]
            .iter()
            .map(|id| {
                let mut t = hint_task(id);
                t.action_planner_meta = Some(cog_core::ActionPlannerMeta {
                    verified: true,
                    version: None,
                    note: None,
                    source: Some(cog_core::ActionPlannerSource::UserProvided),
                    confidence: None,
                    timestamp: Some(chrono::Utc::now()),
                });
                t
            })
            .collect();

        let ids = planner
            .process_goal_impl("run these as given", rows, &registry)
            .await
            .unwrap();
        assert_eq!(ids, vec!["t-a".to_string(), "t-b".to_string()]);
        assert_eq!(
            dag.get_all_tasks().await.len(),
            2,
            "one graph node per submitted task, and no other nodes besides"
        );
    }

    #[tokio::test]
    async fn an_empty_submission_is_refused() {
        let dag: Arc<dyn cog_core::DagExecutor> =
            Arc::new(crate::DagExecutor::new("ws-empty".to_string()));
        let planner = ActionPlanOrchestrator::new().with_dag_executor(dag);
        let err = planner
            .process_goal_impl("nothing", vec![], &SkillRegistry::new())
            .await
            .expect_err("an empty submission has no task to run");
        assert!(err.to_string().contains("at least one executable task"));
    }

    // Keep the unused import warning away in test builds where only some
    // helpers above are exercised.
    #[allow(dead_code)]
    fn _upstream_failure_is_not_a_submission_field(_: UpstreamFailure) {}
}
