//! In-memory implementations of core backend traits.
//! All types here are intended for testing and local development.
//! They are re-exported from the crate root for convenience.

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};
use cog_core::contract::outcome::FailureCause;
use cog_core::{
    AgentEvent, AgentState, ClusterOverview, ContextBoard, Event, EventFilter, HistogramTotals,
    LogEntry, MetricName, MetricSample, MetricType, MetricsBackend, ObservabilityGateway,
    RawLogIndex, RawLogIndexEntry, RawLogIndexStore, RawLogQuery, SFError, SFResult, SquadState,
    SquadStatus, StateBackend, TaskCheckpoint, TaskMetrics, UpstreamFailure, VectorBackend,
    VectorSearchResult,
};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use tokio::sync::broadcast;

// ─── In-memory implementation ───

#[derive(Debug, Default)]
struct MemoryStore {
    agent_states: HashMap<String, AgentState>,
    checkpoints: HashMap<String, TaskCheckpoint>,
    events: HashMap<String, Vec<Event>>,
    boards: HashMap<String, ContextBoard>,
    dag_states: HashMap<String, serde_json::Value>,
    dag_tasks: HashMap<String, HashMap<String, cog_core::Task>>,
    dag_retries: HashMap<String, HashMap<String, Vec<cog_core::RetryAttempt>>>,
    promotions: Vec<cog_core::PromotionRecord>,
}

/// In-memory state backend for testing.
pub struct MemoryStateBackend {
    store: RwLock<MemoryStore>,
}

impl MemoryStateBackend {
    pub fn new() -> Self {
        Self {
            store: RwLock::new(MemoryStore::default()),
        }
    }
}

impl Default for MemoryStateBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl StateBackend for MemoryStateBackend {
    /// Count the stored tasks by state across every workspace in the store.
    async fn task_status_counts(&self) -> SFResult<Option<cog_core::TaskStatusCounts>> {
        let store = self
            .store
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(Some(cog_core::TaskStatusCounts::of(
            store
                .dag_tasks
                .values()
                .flat_map(|tasks| tasks.values())
                .map(|task| &task.status),
        )))
    }

    async fn get_agent_state(&self, agent_id: &str) -> SFResult<Option<AgentState>> {
        let store = self
            .store
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(store.agent_states.get(agent_id).copied())
    }

    async fn set_agent_state(&self, agent_id: &str, state: &AgentState) -> SFResult<()> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        store.agent_states.insert(agent_id.into(), *state);
        Ok(())
    }

    async fn cas_agent_state(
        &self,
        agent_id: &str,
        expected: &AgentState,
        new: &AgentState,
    ) -> SFResult<bool> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let current = store.agent_states.get(agent_id);
        if current == Some(expected) {
            store.agent_states.insert(agent_id.into(), *new);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    async fn get_checkpoint(&self, task_id: &str) -> SFResult<Option<TaskCheckpoint>> {
        let store = self
            .store
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(store.checkpoints.get(task_id).cloned())
    }

    async fn save_checkpoint(&self, checkpoint: &TaskCheckpoint) -> SFResult<()> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        store
            .checkpoints
            .insert(checkpoint.task_id.clone(), checkpoint.clone());
        Ok(())
    }

    async fn append_event(&self, task_id: &str, event: &Event) -> SFResult<u64> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let list = store.events.entry(task_id.into()).or_default();
        list.push(event.clone());
        Ok(list.len() as u64)
    }

    async fn get_events(&self, task_id: &str, offset: u64, limit: usize) -> SFResult<Vec<Event>> {
        let store = self
            .store
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        match store.events.get(task_id) {
            Some(list) => {
                let start = offset as usize;
                let end = (start + limit).min(list.len());
                if start >= list.len() {
                    Ok(Vec::new())
                } else {
                    Ok(list[start..end].to_vec())
                }
            }
            None => Ok(Vec::new()),
        }
    }

    async fn get_board(&self, task_id: &str) -> SFResult<Option<ContextBoard>> {
        let store = self
            .store
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(store.boards.get(task_id).cloned())
    }

    async fn set_board_field(&self, task_id: &str, field: &str, value: &str) -> SFResult<()> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let board = store
            .boards
            .entry(task_id.into())
            .or_insert_with(|| ContextBoard {
                task_id: task_id.into(),
                fields: HashMap::new(),
                updated_at: Utc::now(),
            });
        board.fields.insert(field.into(), value.into());
        board.updated_at = Utc::now();
        Ok(())
    }

    async fn delete_checkpoint(&self, task_id: &str) -> SFResult<()> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        store.checkpoints.remove(task_id);
        Ok(())
    }

    async fn delete_board(&self, task_id: &str) -> SFResult<()> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        store.boards.remove(task_id);
        Ok(())
    }

    async fn remove_board_field(&self, task_id: &str, field: &str) -> SFResult<()> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        if let Some(board) = store.boards.get_mut(task_id) {
            board.fields.remove(field);
            board.updated_at = Utc::now();
        }
        Ok(())
    }

    async fn save_dag_state(&self, workspace_id: &str, state: &serde_json::Value) -> SFResult<()> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        store.dag_states.insert(workspace_id.into(), state.clone());
        Ok(())
    }

    async fn load_dag_state(&self, workspace_id: &str) -> SFResult<Option<serde_json::Value>> {
        let store = self
            .store
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(store.dag_states.get(workspace_id).cloned())
    }

    fn dag_supports_fine_grained(&self) -> bool {
        true
    }

    async fn dag_get_task(
        &self,
        workspace_id: &str,
        task_id: &str,
    ) -> SFResult<Option<cog_core::Task>> {
        let store = self
            .store
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(store
            .dag_tasks
            .get(workspace_id)
            .and_then(|m| m.get(task_id).cloned()))
    }

    async fn dag_set_task(
        &self,
        workspace_id: &str,
        task_id: &str,
        task: &cog_core::Task,
    ) -> SFResult<()> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        store
            .dag_tasks
            .entry(workspace_id.into())
            .or_default()
            .insert(task_id.into(), task.clone());
        Ok(())
    }

    async fn dag_transition_task(
        &self,
        workspace_id: &str,
        task_id: &str,
        expected: &[cog_core::TaskStatus],
        updated: &cog_core::Task,
    ) -> SFResult<()> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let tasks = store.dag_tasks.entry(workspace_id.into()).or_default();
        let current = tasks.get(task_id).ok_or_else(|| SFError::TaskFailed {
            task_id: task_id.into(),
            reason: "Task not found".into(),
        })?;
        if !expected.contains(&current.status) {
            return Err(SFError::TaskFailed {
                task_id: task_id.into(),
                reason: format!("Cannot transition task in {:?} state", current.status),
            });
        }
        tasks.insert(task_id.into(), updated.clone());
        Ok(())
    }

    async fn dag_claim_task(
        &self,
        workspace_id: &str,
        task_id: &str,
        expected: &[cog_core::TaskStatus],
        updated: &cog_core::Task,
    ) -> SFResult<()> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let tasks = store.dag_tasks.entry(workspace_id.into()).or_default();
        let current = tasks.get(task_id).ok_or_else(|| SFError::TaskFailed {
            task_id: task_id.into(),
            reason: "Task not found".into(),
        })?;
        if !expected.contains(&current.status) {
            return Err(SFError::Conflict(format!(
                "task {task_id} is in {:?} state, not one of the states a claim accepts",
                current.status
            )));
        }
        // 守卫读的是存储里那一行自己的认领，不是调用方的快照：两个认领者读到同
        // 一份「待接」时，第二个的写必须落不下来。只拦**租约还活着**的认领：
        // 过期的认领是「那个人不在了」，与判据（`approve_claim`）同一个口径，
        // 否则一条回到队里、名字还没清掉的行会永远没人接得走。
        if let Some(held) = current.claim_held_now(chrono::Utc::now()) {
            return Err(SFError::Conflict(format!(
                "task {task_id} is already claimed by {held}"
            )));
        }
        tasks.insert(task_id.into(), updated.clone());
        Ok(())
    }

    async fn dag_transition_owned_task(
        &self,
        workspace_id: &str,
        task_id: &str,
        expected: &[cog_core::TaskStatus],
        updated: &cog_core::Task,
        owner: &str,
    ) -> SFResult<()> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let tasks = store.dag_tasks.entry(workspace_id.into()).or_default();
        let current = tasks.get(task_id).ok_or_else(|| SFError::TaskFailed {
            task_id: task_id.into(),
            reason: "Task not found".into(),
        })?;
        if current.owner_unit.as_deref() != Some(owner) {
            return Err(SFError::Conflict(format!(
                "task {task_id} is owned by {}, not {owner}",
                current.owner_unit.as_deref().unwrap_or("nobody")
            )));
        }
        if !expected.contains(&current.status) {
            return Err(SFError::Conflict(format!(
                "task {task_id} is in {:?} state, not one of the states this transition accepts",
                current.status
            )));
        }
        // 交接才改归属；一次状态迁移顺手把 owner 换掉，等于那次决定被悄悄做了。
        if updated.owner_unit.as_deref() != Some(owner) {
            return Err(SFError::Conflict(format!(
                "task {task_id}: the updated row names owner {}, not {owner}",
                updated.owner_unit.as_deref().unwrap_or("nobody")
            )));
        }
        tasks.insert(task_id.into(), updated.clone());
        Ok(())
    }

    async fn dag_remove_task(&self, workspace_id: &str, task_id: &str) -> SFResult<()> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        if let Some(m) = store.dag_tasks.get_mut(workspace_id) {
            m.remove(task_id);
        }
        if let Some(m) = store.dag_retries.get_mut(workspace_id) {
            m.remove(task_id);
        }
        Ok(())
    }

    async fn dag_list_tasks(&self, workspace_id: &str) -> SFResult<Vec<String>> {
        let store = self
            .store
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(store
            .dag_tasks
            .get(workspace_id)
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default())
    }

    async fn dag_get_all_tasks(&self, workspace_id: &str) -> SFResult<Vec<cog_core::Task>> {
        let store = self
            .store
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(store
            .dag_tasks
            .get(workspace_id)
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default())
    }

    async fn dag_get_dependencies(
        &self,
        workspace_id: &str,
        task_id: &str,
    ) -> SFResult<Vec<String>> {
        let store = self
            .store
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(store
            .dag_tasks
            .get(workspace_id)
            .and_then(|m| m.get(task_id))
            .map(|t| t.blocked_by.clone())
            .unwrap_or_default())
    }

    async fn dag_get_dependents(&self, workspace_id: &str, task_id: &str) -> SFResult<Vec<String>> {
        let store = self
            .store
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(store
            .dag_tasks
            .get(workspace_id)
            .map(|m| {
                m.values()
                    .filter(|t| t.blocked_by.iter().any(|b| b == task_id))
                    .map(|t| t.id.clone())
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn dag_complete_task(
        &self,
        workspace_id: &str,
        task_id: &str,
        result: serde_json::Value,
    ) -> SFResult<Vec<String>> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let tasks = store.dag_tasks.entry(workspace_id.into()).or_default();

        let task = tasks.get_mut(task_id).ok_or_else(|| SFError::TaskFailed {
            task_id: task_id.into(),
            reason: "Task not found".into(),
        })?;
        if task.status != cog_core::TaskStatus::Running {
            return Err(SFError::TaskFailed {
                task_id: task_id.into(),
                reason: format!(
                    "Cannot complete task in {:?} state — it may have been handled by timeout or retry",
                    task.status
                ),
            });
        }
        task.status = cog_core::TaskStatus::Completed;
        task.result = Some(result);
        task.updated_at = chrono::Utc::now();

        let dependent_ids: Vec<String> = tasks
            .values()
            .filter(|t| t.blocked_by.iter().any(|b| b == task_id))
            .map(|t| t.id.clone())
            .collect();

        let mut ready = Vec::new();
        for dep_id in dependent_ids {
            let all_ready = tasks
                .get(&dep_id)
                .map(|d| {
                    d.status == cog_core::TaskStatus::Pending
                        && d.blocked_by.iter().all(|b| {
                            tasks
                                .get(b)
                                .map(|t| t.status == cog_core::TaskStatus::Completed)
                                .unwrap_or(false)
                        })
                })
                .unwrap_or(false);
            if all_ready {
                // 只报告就绪，不翻转状态：Scheduled 的单一含义是"已发布到
                // ready 流"，翻转由发布方（publish_ready_tasks → schedule_task）
                // 完成，否则下游会卡在 Scheduled 永远不被发布。
                ready.push(dep_id);
            }
        }

        Ok(ready)
    }

    async fn dag_fail_task(
        &self,
        workspace_id: &str,
        task_id: &str,
        error: String,
        cause: Option<UpstreamFailure>,
        payer: Option<FailureCause>,
        max_retries: u32,
        retry_delay: std::time::Duration,
    ) -> SFResult<(bool, Vec<String>)> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let tasks = store.dag_tasks.entry(workspace_id.into()).or_default();

        let task = tasks.get_mut(task_id).ok_or_else(|| SFError::TaskFailed {
            task_id: task_id.into(),
            reason: "Task not found".into(),
        })?;

        // 已经被取消的一行不再判一次。理由与 Postgres 那份同源（见
        // `postgres/state_backend.rs` 的 `dag_fail_task`）：取消是别人做出的决定，
        // 执行侧随后交回来的结局不能把它覆盖成「环境故障」。
        if task.status == cog_core::TaskStatus::Cancelled {
            return Ok((false, Vec::new()));
        }

        task.error = Some(error.clone());
        task.error_cause = cause;
        task.failure_payer = payer;
        task.updated_at = chrono::Utc::now();

        if task.retry_count < max_retries {
            task.retry_count += 1;
            task.status = cog_core::TaskStatus::Pending;
            task.retry_not_before = chrono::Duration::from_std(retry_delay)
                .ok()
                .map(|d| chrono::Utc::now() + d);
            return Ok((true, Vec::new()));
        }

        task.status = cog_core::TaskStatus::Failed;
        task.retry_not_before = None;
        let downstream = collect_downstream_derived(tasks, task_id);
        let mut cancelled = Vec::new();
        for dep_id in downstream {
            if let Some(t) = tasks.get_mut(&dep_id) {
                if !matches!(
                    t.status,
                    cog_core::TaskStatus::Cancelled
                        | cog_core::TaskStatus::Failed
                        | cog_core::TaskStatus::Completed
                ) {
                    t.status = cog_core::TaskStatus::Cancelled;
                    t.error = Some(format!(
                        "Cascade cancelled: upstream task '{}' permanently failed with error: {}",
                        task_id, error
                    ));
                    t.error_cause = None;
                    t.updated_at = chrono::Utc::now();
                    cancelled.push(dep_id.clone());
                }
            }
        }
        Ok((false, cancelled))
    }

    async fn dag_cancel_task(
        &self,
        workspace_id: &str,
        task_id: &str,
        reason: String,
    ) -> SFResult<Vec<String>> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let tasks = store.dag_tasks.entry(workspace_id.into()).or_default();

        let task = tasks.get_mut(task_id).ok_or_else(|| SFError::TaskFailed {
            task_id: task_id.into(),
            reason: "Task not found".into(),
        })?;
        if matches!(
            task.status,
            cog_core::TaskStatus::Cancelled
                | cog_core::TaskStatus::Failed
                | cog_core::TaskStatus::Completed
        ) {
            return Err(SFError::TaskFailed {
                task_id: task_id.into(),
                reason: format!("Cannot cancel task in {:?} state", task.status),
            });
        }
        task.status = cog_core::TaskStatus::Cancelled;
        task.error = Some(reason.clone());
        // 取消的理由是编排层给的，不是上游给的：类型跟着理由一起换掉，
        // 别让上一次失败的 cause 留在一条已取消的记录上。
        task.error_cause = None;
        task.updated_at = chrono::Utc::now();

        let downstream = collect_downstream_derived(tasks, task_id);
        let mut cancelled = Vec::new();
        for dep_id in downstream {
            if let Some(t) = tasks.get_mut(&dep_id) {
                if !matches!(
                    t.status,
                    cog_core::TaskStatus::Cancelled
                        | cog_core::TaskStatus::Failed
                        | cog_core::TaskStatus::Completed
                ) {
                    t.status = cog_core::TaskStatus::Cancelled;
                    t.error = Some(format!(
                        "Cascade cancelled: upstream task '{}' was cancelled",
                        task_id
                    ));
                    t.updated_at = chrono::Utc::now();
                    cancelled.push(dep_id.clone());
                }
            }
        }
        Ok(cancelled)
    }

    async fn dag_append_retry(
        &self,
        workspace_id: &str,
        task_id: &str,
        attempt: &cog_core::RetryAttempt,
    ) -> SFResult<()> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        store
            .dag_retries
            .entry(workspace_id.into())
            .or_default()
            .entry(task_id.into())
            .or_default()
            .push(attempt.clone());
        Ok(())
    }

    async fn dag_get_retry_history(
        &self,
        workspace_id: &str,
        task_id: &str,
    ) -> SFResult<Vec<cog_core::RetryAttempt>> {
        let store = self
            .store
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(store
            .dag_retries
            .get(workspace_id)
            .and_then(|m| m.get(task_id).cloned())
            .unwrap_or_default())
    }

    async fn dag_clear_workspace(&self, workspace_id: &str) -> SFResult<()> {
        let mut store = self
            .store
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        store.dag_tasks.remove(workspace_id);
        store.dag_retries.remove(workspace_id);
        store.dag_states.remove(workspace_id);
        Ok(())
    }
}

/// BFS over derived dependents (blocked_by 反向)收集全部下游任务 id。
fn collect_downstream_derived(
    tasks: &HashMap<String, cog_core::Task>,
    task_id: &str,
) -> Vec<String> {
    let mut result = Vec::new();
    let mut stack = vec![task_id.to_string()];
    let mut visited = std::collections::HashSet::new();
    visited.insert(task_id.to_string());

    while let Some(current) = stack.pop() {
        for t in tasks.values() {
            if t.blocked_by.iter().any(|b| b == &current) && visited.insert(t.id.clone()) {
                result.push(t.id.clone());
                stack.push(t.id.clone());
            }
        }
    }
    result
}

/// In-memory snapshot store for testing.
#[derive(Debug, Default)]
pub struct MemorySnapshotStore {
    snapshots: std::sync::RwLock<HashMap<String, AgentCheckpoint>>,
}

impl MemorySnapshotStore {
    pub fn new() -> Self {
        Self {
            snapshots: std::sync::RwLock::new(HashMap::new()),
        }
    }
}

// ==========================================================================
// CheckpointStore implementation
// ==========================================================================

use cog_core::{AgentCheckpoint, CheckpointStore};

#[async_trait]
impl CheckpointStore for MemorySnapshotStore {
    async fn save(&self, checkpoint: &AgentCheckpoint) -> SFResult<String> {
        let mut store = self
            .snapshots
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        // Snapshot is a deprecated alias for AgentCheckpoint, so they share
        // the same fields.  We can store directly.
        store.insert(checkpoint.checkpoint_id.clone(), checkpoint.clone());
        Ok(checkpoint.checkpoint_id.clone())
    }

    async fn load(&self, checkpoint_id: &str) -> SFResult<Option<AgentCheckpoint>> {
        let store = self
            .snapshots
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(store.get(checkpoint_id).cloned())
    }

    async fn delete(&self, checkpoint_id: &str) -> SFResult<()> {
        let mut store = self
            .snapshots
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        store.remove(checkpoint_id);
        Ok(())
    }

    async fn list(&self, limit: usize) -> SFResult<Vec<AgentCheckpoint>> {
        let store = self
            .snapshots
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let mut cps: Vec<AgentCheckpoint> = store.values().cloned().collect();
        cps.sort_by_key(|a| std::cmp::Reverse(a.timestamp));
        cps.truncate(limit);
        Ok(cps)
    }
}

// ==========================================================================
// MemoryTraceStore — in-memory TraceStore for testing
// ==========================================================================

use cog_core::{AgentTrace, TraceStore};

/// In-memory trace store for testing.
#[derive(Debug, Default)]
pub struct MemoryTraceStore {
    traces: RwLock<HashMap<String, AgentTrace>>,
}

impl MemoryTraceStore {
    pub fn new() -> Self {
        Self {
            traces: RwLock::new(HashMap::new()),
        }
    }
}

#[async_trait]
impl TraceStore for MemoryTraceStore {
    async fn save(&self, trace: &AgentTrace) -> SFResult<String> {
        let mut store = self
            .traces
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        store.insert(trace.trace_id.clone(), trace.clone());
        Ok(trace.trace_id.clone())
    }

    async fn load(&self, trace_id: &str) -> SFResult<Option<AgentTrace>> {
        let store = self
            .traces
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(store.get(trace_id).cloned())
    }

    async fn delete(&self, trace_id: &str) -> SFResult<()> {
        let mut store = self
            .traces
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        store.remove(trace_id);
        Ok(())
    }

    async fn list(&self, limit: usize) -> SFResult<Vec<AgentTrace>> {
        let store = self
            .traces
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let mut result: Vec<_> = store.values().cloned().collect();
        result.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        result.truncate(limit);
        Ok(result)
    }

    async fn list_meta(&self, limit: usize) -> SFResult<Vec<cog_core::TraceMeta>> {
        let store = self
            .traces
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let mut result: Vec<_> = store
            .values()
            .map(cog_core::TraceMeta::from_trace)
            .collect();
        result.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        result.truncate(limit);
        Ok(result)
    }

    async fn list_meta_in_tier(
        &self,
        tier: cog_core::StorageTier,
        limit: usize,
    ) -> SFResult<Vec<cog_core::TraceMeta>> {
        let store = self
            .traces
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let mut result: Vec<_> = store
            .values()
            .filter(|t| t.tier == tier)
            .map(cog_core::TraceMeta::from_trace)
            .collect();
        result.sort_by_key(|a| a.created_at);
        result.truncate(limit);
        Ok(result)
    }
}

pub use crate::mem::object_backends::MemoryObjectBackend;

// ─── In-memory implementation ───

#[derive(Debug, Default)]
pub struct MemoryMetricsBackend {
    gauges: RwLock<HashMap<String, Vec<MetricSample>>>,
    counters: RwLock<HashMap<String, Vec<MetricSample>>>,
    histograms: RwLock<HashMap<String, Vec<MetricSample>>>,
}

impl MemoryMetricsBackend {
    pub fn new() -> Self {
        Self {
            gauges: RwLock::new(HashMap::new()),
            counters: RwLock::new(HashMap::new()),
            histograms: RwLock::new(HashMap::new()),
        }
    }

    fn push_sample(
        store: &mut HashMap<String, Vec<MetricSample>>,
        name: &str,
        value: f64,
        labels: HashMap<String, String>,
    ) {
        store.entry(name.into()).or_default().push(MetricSample {
            timestamp: Utc::now(),
            value,
            labels,
        });
    }

    /// Group key for a label set. Derived from label names so that two samples
    /// carrying the same labels never land in different groups just because
    /// their maps happen to iterate differently.
    fn label_key(labels: &HashMap<String, String>) -> String {
        let mut pairs: Vec<(&String, &String)> = labels.iter().collect();
        pairs.sort_unstable();
        pairs
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// The newest sample of each label set, in no particular order.
    fn latest_per_label_set(samples: &[MetricSample]) -> Vec<MetricSample> {
        let mut latest: HashMap<String, MetricSample> = HashMap::new();
        for sample in samples {
            let key = Self::label_key(&sample.labels);
            match latest.get(&key) {
                Some(existing) if existing.timestamp >= sample.timestamp => {}
                _ => {
                    latest.insert(key, sample.clone());
                }
            }
        }
        latest.into_values().collect()
    }

    fn query_range(
        store: &HashMap<String, Vec<MetricSample>>,
        name: &str,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Vec<MetricSample> {
        store
            .get(name)
            .map(|samples| {
                samples
                    .iter()
                    .filter(|s| s.timestamp >= start && s.timestamp <= end)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[async_trait]
impl MetricsBackend for MemoryMetricsBackend {
    async fn record_gauge(
        &self,
        name: MetricName,
        value: f64,
        labels: HashMap<String, String>,
    ) -> SFResult<()> {
        let mut store = self
            .gauges
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Self::push_sample(&mut store, name.as_str(), value, labels);
        Ok(())
    }

    async fn record_counter(
        &self,
        name: MetricName,
        value: f64,
        labels: HashMap<String, String>,
    ) -> SFResult<()> {
        let mut store = self
            .counters
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Self::push_sample(&mut store, name.as_str(), value, labels);
        Ok(())
    }

    async fn record_histogram(
        &self,
        name: MetricName,
        value: f64,
        labels: HashMap<String, String>,
    ) -> SFResult<()> {
        let mut store = self
            .histograms
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Self::push_sample(&mut store, name.as_str(), value, labels);
        Ok(())
    }

    async fn query_gauge_range(
        &self,
        name: &str,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> SFResult<Vec<MetricSample>> {
        let store = self
            .gauges
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(Self::query_range(&store, name, start, end))
    }

    async fn query_counter_range(
        &self,
        name: &str,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> SFResult<Vec<MetricSample>> {
        let store = self
            .counters
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(Self::query_range(&store, name, start, end))
    }

    async fn query_counter_totals(&self, name: &str) -> SFResult<Vec<MetricSample>> {
        let store = self
            .counters
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let mut totals: HashMap<String, MetricSample> = HashMap::new();
        for sample in store.get(name).map(Vec::as_slice).unwrap_or_default() {
            let key = Self::label_key(&sample.labels);
            match totals.get_mut(&key) {
                Some(existing) => existing.value += sample.value,
                None => {
                    totals.insert(key, sample.clone());
                }
            }
        }
        Ok(totals.into_values().collect())
    }

    async fn query_histogram_range(
        &self,
        name: &str,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> SFResult<Vec<MetricSample>> {
        let store = self
            .histograms
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(Self::query_range(&store, name, start, end))
    }

    async fn query_gauge_latest(&self, name: &str) -> SFResult<Vec<MetricSample>> {
        let store = self
            .gauges
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(Self::latest_per_label_set(
            store.get(name).map(Vec::as_slice).unwrap_or_default(),
        ))
    }

    async fn query_histogram_totals(&self, name: &str) -> SFResult<Vec<HistogramTotals>> {
        let store = self
            .histograms
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let bounds = cog_core::histogram_bucket_bounds(name);

        let mut series: HashMap<String, HistogramTotals> = HashMap::new();
        for sample in store.get(name).map(Vec::as_slice).unwrap_or_default() {
            let key = Self::label_key(&sample.labels);
            let totals = series.entry(key).or_insert_with(|| HistogramTotals {
                labels: sample.labels.clone(),
                buckets: bounds.iter().map(|b| (*b, 0)).collect(),
                overflow: 0,
                count: 0,
                sum: 0.0,
                updated_at: sample.timestamp,
            });

            match bounds.iter().position(|bound| sample.value <= *bound) {
                Some(index) => totals.buckets[index].1 += 1,
                None => totals.overflow += 1,
            }
            totals.count += 1;
            totals.sum += sample.value;
            totals.updated_at = totals.updated_at.max(sample.timestamp);
        }

        Ok(series.into_values().collect())
    }

    async fn list_metric_names(&self, metric_type: MetricType) -> SFResult<Vec<String>> {
        let store = match metric_type {
            MetricType::Gauge => &self.gauges,
            MetricType::Counter => &self.counters,
            MetricType::Histogram => &self.histograms,
        }
        .read()
        .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let mut names: Vec<String> = store.keys().cloned().collect();
        names.sort_unstable();
        Ok(names)
    }

    async fn health_check(&self) -> SFResult<()> {
        let _guard = self
            .gauges
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(())
    }
}

// ─── In-memory implementation ───

#[derive(Debug, Clone)]
struct VectorEntry {
    vector: Vec<f32>,
    sparse: Option<cog_core::SparseEmbedding>,
    metadata: Value,
}

/// In-memory vector backend for testing and local development.
/// Uses brute-force cosine similarity — accurate but not scalable.
#[derive(Debug, Default)]
pub struct MemoryVectorBackend {
    collections: RwLock<HashMap<String, HashMap<String, VectorEntry>>>,
}

impl MemoryVectorBackend {
    pub fn new() -> Self {
        Self {
            collections: RwLock::new(HashMap::new()),
        }
    }

    fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
        let dot: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
        let norm_a: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
        let norm_b: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm_a == 0.0 || norm_b == 0.0 {
            0.0
        } else {
            dot / (norm_a * norm_b)
        }
    }
}

#[async_trait]
impl VectorBackend for MemoryVectorBackend {
    async fn create_collection(&self, collection: &str, _dimension: usize) -> SFResult<()> {
        let mut cols = self
            .collections
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        cols.entry(collection.into()).or_default();
        Ok(())
    }

    async fn delete_collection(&self, collection: &str) -> SFResult<()> {
        let mut cols = self
            .collections
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        cols.remove(collection);
        Ok(())
    }

    async fn insert(
        &self,
        collection: &str,
        vectors: Vec<Vec<f32>>,
        metadata: Vec<Value>,
    ) -> SFResult<Vec<String>> {
        if vectors.len() != metadata.len() {
            return Err(SFError::Agent(
                "vectors and metadata length mismatch".into(),
            ));
        }

        let mut cols = self
            .collections
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let store = cols.entry(collection.into()).or_default();

        let mut ids = Vec::with_capacity(vectors.len());
        for (vec, meta) in vectors.into_iter().zip(metadata) {
            // The caller's own id when it has one, which is the rule the durable
            // backend follows: an entry's dense and sparse vectors have to land on one
            // point, and a point has to be removable by the id the caller knows it by.
            // Minting a local id here instead gave one entry two points, so a dense
            // search returned it twice and deleting the entry left its sparse half
            // behind — a shape no deployment could have.
            let id = match meta
                .get("id")
                .or_else(|| meta.get("path"))
                .and_then(|v| v.as_str())
            {
                Some(caller_id) => caller_id.to_string(),
                None => {
                    let mut n = store.len();
                    while store.contains_key(&format!("vec-{n}")) {
                        n += 1;
                    }
                    format!("vec-{n}")
                }
            };
            store.insert(
                id.clone(),
                VectorEntry {
                    vector: vec,
                    sparse: None,
                    metadata: meta,
                },
            );
            ids.push(id);
        }
        Ok(ids)
    }

    async fn search(
        &self,
        collection: &str,
        vector: &[f32],
        top_k: usize,
    ) -> SFResult<Vec<VectorSearchResult>> {
        let cols = self
            .collections
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let store = cols
            .get(collection)
            .ok_or_else(|| SFError::Agent(format!("collection {} not found", collection)))?;

        let mut results: Vec<VectorSearchResult> = store
            .iter()
            .map(|(id, entry)| VectorSearchResult {
                id: id.clone(),
                score: Self::cosine_similarity(vector, &entry.vector),
                metadata: entry.metadata.clone(),
            })
            .collect();

        results.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        results.truncate(top_k);
        Ok(results)
    }

    async fn insert_sparse(
        &self,
        collection: &str,
        sparse: Vec<cog_core::SparseEmbedding>,
        metadata: Vec<Value>,
    ) -> SFResult<Vec<String>> {
        if sparse.len() != metadata.len() {
            return Err(SFError::Agent("sparse and metadata length mismatch".into()));
        }

        let mut cols = self
            .collections
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let store = cols.entry(collection.into()).or_default();

        let mut ids = Vec::with_capacity(sparse.len());
        for (s, meta) in sparse.into_iter().zip(metadata) {
            let id = meta
                .get("id")
                .or_else(|| meta.get("path"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("vec-{}", store.len()));

            store
                .entry(id.clone())
                .and_modify(|e| e.sparse = Some(s.clone()))
                .or_insert(VectorEntry {
                    vector: Vec::new(),
                    sparse: Some(s),
                    metadata: meta,
                });
            ids.push(id);
        }
        Ok(ids)
    }

    async fn search_sparse(
        &self,
        collection: &str,
        sparse: &cog_core::SparseEmbedding,
        top_k: usize,
    ) -> SFResult<Vec<VectorSearchResult>> {
        let cols = self
            .collections
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        let store = cols
            .get(collection)
            .ok_or_else(|| SFError::Agent(format!("collection {} not found", collection)))?;

        fn dot_product(a: &cog_core::SparseEmbedding, b: &cog_core::SparseEmbedding) -> f32 {
            let mut score = 0.0f32;
            let mut i = 0usize;
            let mut j = 0usize;
            while i < a.indices.len() && j < b.indices.len() {
                let ai = a.indices[i];
                let bj = b.indices[j];
                if ai == bj {
                    score += a.values[i] * b.values[j];
                    i += 1;
                    j += 1;
                } else if ai < bj {
                    i += 1;
                } else {
                    j += 1;
                }
            }
            score
        }

        let mut results: Vec<VectorSearchResult> = store
            .iter()
            .filter_map(|(id, entry)| {
                entry.sparse.as_ref().map(|s| VectorSearchResult {
                    id: id.clone(),
                    score: dot_product(sparse, s),
                    metadata: entry.metadata.clone(),
                })
            })
            .collect();

        results.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        results.truncate(top_k);
        Ok(results)
    }

    async fn delete(&self, collection: &str, ids: &[String]) -> SFResult<()> {
        let mut cols = self
            .collections
            .write()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        if let Some(store) = cols.get_mut(collection) {
            for id in ids {
                store.remove(id);
            }
        }
        Ok(())
    }

    async fn collection_exists(&self, collection: &str) -> SFResult<bool> {
        let cols = self
            .collections
            .read()
            .map_err(|_| SFError::Agent("lock poisoned".into()))?;
        Ok(cols.contains_key(collection))
    }
}

// ─── In-memory implementation for testing / local dev ───

/// In-memory observability gateway for testing and local development.
/// Stores all data in RAM.  Events are broadcast via a bounded
/// [`tokio::sync::broadcast`] channel so that multiple consumers can
/// [`cog_core::ObservabilityGateway::subscribe_events`] simultaneously.
pub struct MemoryObservabilityGateway {
    state_backend: Arc<dyn cog_core::StateBackend>,
    logs: RwLock<HashMap<String, Vec<LogEntry>>>,
    metrics: RwLock<HashMap<String, TaskMetrics>>,
    raw_index: RwLock<Vec<RawLogIndex>>,
    snapshots: RwLock<HashMap<String, String>>,
    squads: RwLock<HashMap<String, SquadState>>,
    event_tx: broadcast::Sender<AgentEvent>,
    event_channel_capacity: usize,
    /// 订阅流落后广播时，丢掉的条数写到哪里。字段名带 `_backend` 是为了跟上面的
    /// `metrics`（这个是**任务指标表**，不是平台指标后端）分开——两者同名过，
    /// 而它们一个存任务读数、一个写平台指标面，混起来正好是最难发现的那种错。
    /// 见 [`crate::consumer_lag::record_consumer_lag`]。
    metrics_backend: Option<Arc<dyn cog_core::MetricsBackend>>,
}

impl MemoryObservabilityGateway {
    pub fn new(state_backend: Arc<dyn cog_core::StateBackend>) -> Self {
        let (event_tx, _rx) = broadcast::channel(256);
        Self {
            state_backend,
            logs: RwLock::new(HashMap::new()),
            metrics: RwLock::new(HashMap::new()),
            raw_index: RwLock::new(Vec::new()),
            snapshots: RwLock::new(HashMap::new()),
            squads: RwLock::new(HashMap::new()),
            event_tx,
            event_channel_capacity: 256,
            metrics_backend: None,
        }
    }

    /// 接上指标面。缺席是正常的（嵌入式运行没有后端），不是错误。
    pub fn with_metrics_backend(
        mut self,
        metrics: Option<Arc<dyn cog_core::MetricsBackend>>,
    ) -> Self {
        self.metrics_backend = metrics;
        self
    }

    pub fn with_event_channel_capacity(mut self, capacity: usize) -> Self {
        self.event_channel_capacity = capacity;
        self
    }

    /// Publish an event to all active subscribers.
    ///
    /// Forwards to the trait arm so this backend has one implementation, not
    /// two. The two used to be identical, and an identical pair is still a
    /// pair: the persistent backend's copies drifted (one wrote the row, the
    /// other did not) and callers through `dyn` silently took the arm that did
    /// not. Nothing here can drift while there is only one method that does the
    /// work.
    pub fn publish_event(&self, event: AgentEvent) {
        <Self as ObservabilityGateway>::publish_event(self, event);
    }

    /// Record a log entry for the given task.
    pub fn record_log(&self, task_id: &str, entry: LogEntry) {
        let mut logs = self.logs.write().unwrap();
        logs.entry(task_id.into()).or_default().push(entry);
    }

    /// Add one run's metrics to its task's row.
    ///
    /// Same rule as the persistent writer: one task id can span several runs,
    /// so the counters add rather than replace, and only the timestamp takes
    /// the latest value. A store that replaced here would make the memory
    /// backend disagree with production about what a task cost.
    pub fn record_metrics(&self, metrics: TaskMetrics) {
        let mut m = self.metrics.write().unwrap();
        match m.get_mut(&metrics.task_id) {
            Some(row) => {
                row.total_tokens += metrics.total_tokens;
                row.prompt_tokens += metrics.prompt_tokens;
                row.completion_tokens += metrics.completion_tokens;
                row.tool_calls += metrics.tool_calls;
                row.iterations += metrics.iterations;
                row.duration_ms += metrics.duration_ms;
                row.timestamp = metrics.timestamp;
            }
            None => {
                m.insert(metrics.task_id.clone(), metrics);
            }
        }
    }

    /// Register a raw-log index entry.
    pub fn register_raw_index(&self, entry: RawLogIndex) {
        let mut idx = self.raw_index.write().unwrap();
        idx.push(entry);
    }

    /// Register a snapshot URL.
    pub fn register_snapshot(&self, snapshot_id: &str, url: &str) {
        let mut snaps = self.snapshots.write().unwrap();
        snaps.insert(snapshot_id.into(), url.into());
    }

    /// Update squad state in memory.
    pub fn update_squad_state(&self, squad_id: &str, update: SquadState) {
        let mut squads = self.squads.write().unwrap();
        squads.insert(squad_id.into(), update);
    }
}

#[async_trait]
impl ObservabilityGateway for MemoryObservabilityGateway {
    async fn subscribe_events(
        &self,
        filter: EventFilter,
    ) -> SFResult<cog_core::observability::AgentEventStream> {
        let rx = self.event_tx.subscribe();
        // 随闭包一起走的一份句柄：返回的流是 `'static` 的，借不到 `self`。
        let lag_metrics = self.metrics_backend.clone();
        let stream = futures::stream::unfold(
            (rx, filter, lag_metrics),
            |(mut rx, filter, metrics)| async move {
                loop {
                    match rx.recv().await {
                        Ok(event) => {
                            if crate::event_filter::event_matches(&filter, &event) {
                                return Some((Ok(event), (rx, filter, metrics)));
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => return None,
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            crate::consumer_lag::record_consumer_lag(&metrics, skipped).await;
                        }
                    }
                }
            },
        );
        Ok(Box::pin(stream))
    }

    async fn get_agent_state(&self, agent_id: &str) -> SFResult<cog_core::AgentState> {
        match self.state_backend.get_agent_state(agent_id).await? {
            Some(s) => Ok(s),
            None => Err(SFError::Agent(format!("agent {} not found", agent_id))),
        }
    }

    async fn get_task_checkpoint(
        &self,
        task_id: &str,
    ) -> SFResult<Option<cog_core::TaskCheckpoint>> {
        self.state_backend.get_checkpoint(task_id).await
    }

    async fn get_task_metrics(&self, task_id: &str) -> SFResult<TaskMetrics> {
        let metrics = self.metrics.read().unwrap();
        metrics
            .get(task_id)
            .cloned()
            .ok_or_else(|| SFError::Agent(format!("metrics not found for task {}", task_id)))
    }

    async fn record_task_metrics(&self, metrics: TaskMetrics) -> SFResult<()> {
        self.record_metrics(metrics);
        Ok(())
    }

    async fn record_task_log(&self, task_id: &str, entry: LogEntry) -> SFResult<()> {
        self.record_log(task_id, entry);
        Ok(())
    }

    async fn get_task_logs(&self, task_id: &str, limit: usize) -> SFResult<Vec<LogEntry>> {
        let logs = self.logs.read().unwrap();
        match logs.get(task_id) {
            Some(entries) => {
                let start = entries.len().saturating_sub(limit);
                Ok(entries[start..].to_vec())
            }
            None => Ok(Vec::new()),
        }
    }

    async fn get_snapshot_url(&self, snapshot_id: &str) -> SFResult<String> {
        let snaps = self.snapshots.read().unwrap();
        snaps
            .get(snapshot_id)
            .cloned()
            .ok_or_else(|| SFError::Agent(format!("snapshot {} not found", snapshot_id)))
    }

    async fn get_raw_log_index(&self, stream: &str, date: NaiveDate) -> SFResult<Vec<RawLogIndex>> {
        let idx = self.raw_index.read().unwrap();
        Ok(idx
            .iter()
            .filter(|i| i.stream == stream && i.date == date)
            .cloned()
            .collect())
    }

    async fn get_cluster_overview(&self) -> SFResult<ClusterOverview> {
        // Task counts come from the task-state store this gateway was built
        // with — the run census holds only finished runs and no status, so it
        // cannot say how many tasks are queued or running.
        let counts = self.state_backend.task_status_counts().await?;

        let metrics = self.metrics.read().unwrap();
        let avg_duration = if metrics.is_empty() {
            None
        } else {
            Some(metrics.values().map(|m| m.duration_ms).sum::<u64>() / metrics.len() as u64)
        };
        drop(metrics);

        let squads = self.squads.read().unwrap();
        let total_squads = squads.len();
        let active_squads = squads
            .values()
            .filter(|s| matches!(s.status, SquadStatus::Running))
            .count();

        // Agents are not counted here. Squad membership is not presence: a
        // deployment with live workers and no squads would read zero, which is
        // the same string an empty cluster prints. Presence lives in the agent
        // registry an agent writes itself into, and the surface holding that
        // registry fills these two cells before delivering the overview.
        let total_agents = None;
        let active_agents = None;

        Ok(ClusterOverview {
            total_agents,
            active_agents,
            total_tasks: counts.map(|c| c.total),
            active_tasks: counts.map(|c| c.active),
            queued_tasks: counts.map(|c| c.queued),
            failed_tasks: counts.map(|c| c.failed),
            avg_task_duration_ms: avg_duration,
            // No alert evidence lives here; the surface that has it fills this
            // in before delivery.
            cluster_health: cog_core::ClusterHealth::Unknown,
            timestamp: Utc::now(),
            total_squads: Some(total_squads),
            active_squads: Some(active_squads),
        })
    }

    async fn get_squad_state(&self, squad_id: &str) -> SFResult<SquadState> {
        let squads = self.squads.read().unwrap();
        squads
            .get(squad_id)
            .cloned()
            .ok_or_else(|| SFError::Agent(format!("squad {} not found", squad_id)))
    }

    fn publish_event(&self, event: AgentEvent) {
        cog_core::ignore_lost!(self.event_tx.send(event));
    }
}

/// In-memory store used for tests and single-node deployments without
/// PostgreSQL.
#[derive(Debug, Default)]
pub struct MemoryRawLogIndexStore {
    entries: Mutex<Vec<RawLogIndexEntry>>,
}

impl MemoryRawLogIndexStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.lock().map(|v| v.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[async_trait]
impl RawLogIndexStore for MemoryRawLogIndexStore {
    async fn upsert(&self, entry: RawLogIndexEntry) -> SFResult<()> {
        let mut guard = self
            .entries
            .lock()
            .map_err(|_| SFError::Agent("raw_log_index lock poisoned".into()))?;
        // The primary key is (stream_name, log_date, format) so re-runs are
        // idempotent without collapsing the two files one date can hold when the
        // configured format changed mid-day.
        if let Some(slot) = guard.iter_mut().find(|e| {
            e.stream_name == entry.stream_name
                && e.log_date == entry.log_date
                && e.format == entry.format
        }) {
            *slot = entry;
        } else {
            guard.push(entry);
        }
        Ok(())
    }

    async fn query(&self, q: &RawLogQuery) -> SFResult<Vec<RawLogIndexEntry>> {
        let guard = self
            .entries
            .lock()
            .map_err(|_| SFError::Agent("raw_log_index lock poisoned".into()))?;
        let mut out: Vec<RawLogIndexEntry> = guard
            .iter()
            .filter(|e| {
                q.stream
                    .as_deref()
                    .map(|s| s == e.stream_name)
                    .unwrap_or(true)
            })
            .filter(|e| q.tier.map(|t| t == e.tier).unwrap_or(true))
            .filter(|e| q.start.map(|s| e.end_time >= s).unwrap_or(true))
            .filter(|e| q.end.map(|t| e.start_time <= t).unwrap_or(true))
            .filter(|e| q.hour.map(|h| e.hour == h).unwrap_or(true))
            .cloned()
            .collect();

        out.sort_by_key(|e| e.start_time);
        if let Some(limit) = q.limit {
            out.truncate(limit);
        }
        Ok(out)
    }
}

// ─── PromotionLedger (in-memory) ───

#[async_trait]
impl cog_core::PromotionLedger for MemoryStateBackend {
    async fn record(&self, rec: cog_core::PromotionRecord) -> SFResult<()> {
        let mut guard = self
            .store
            .write()
            .map_err(|_| SFError::Agent("promotion ledger lock poisoned".into()))?;
        guard.promotions.push(rec);
        Ok(())
    }

    async fn update_status(
        &self,
        id: &str,
        status: cog_core::PromotionStatus,
        outcome: &str,
    ) -> SFResult<()> {
        let mut guard = self
            .store
            .write()
            .map_err(|_| SFError::Agent("promotion ledger lock poisoned".into()))?;
        let Some(rec) = guard.promotions.iter_mut().find(|r| r.id == id) else {
            return Err(SFError::Validation(format!(
                "promotion record {id} not found"
            )));
        };
        rec.status = status;
        rec.outcome = outcome.to_string();
        rec.updated_at = Utc::now();
        Ok(())
    }

    async fn count_promoted_since(&self, since: DateTime<Utc>) -> SFResult<u64> {
        let guard = self
            .store
            .read()
            .map_err(|_| SFError::Agent("promotion ledger lock poisoned".into()))?;
        Ok(guard
            .promotions
            .iter()
            .filter(|r| r.status == cog_core::PromotionStatus::Promoted && r.updated_at >= since)
            .count() as u64)
    }

    async fn recent(&self, limit: usize) -> SFResult<Vec<cog_core::PromotionRecord>> {
        let guard = self
            .store
            .read()
            .map_err(|_| SFError::Agent("promotion ledger lock poisoned".into()))?;
        let mut out = guard.promotions.clone();
        out.sort_by_key(|r| std::cmp::Reverse(r.updated_at));
        out.truncate(limit);
        Ok(out)
    }

    async fn for_change(
        &self,
        cluster: &str,
        change_id: &str,
        statuses: &[cog_core::PromotionStatus],
        limit: usize,
    ) -> SFResult<Vec<cog_core::PromotionRecord>> {
        let guard = self
            .store
            .read()
            .map_err(|_| SFError::Agent("promotion ledger lock poisoned".into()))?;
        let mut out: Vec<_> = guard
            .promotions
            .iter()
            .filter(|r| {
                r.cluster == cluster && r.change_id == change_id && statuses.contains(&r.status)
            })
            .cloned()
            .collect();
        out.sort_by_key(|r| std::cmp::Reverse(r.updated_at));
        out.truncate(limit);
        Ok(out)
    }

    async fn awaiting(
        &self,
        cluster: &str,
        limit: usize,
    ) -> SFResult<Vec<cog_core::PromotionRecord>> {
        let guard = self
            .store
            .read()
            .map_err(|_| SFError::Agent("promotion ledger lock poisoned".into()))?;
        let mut out: Vec<_> = guard
            .promotions
            .iter()
            .filter(|r| {
                r.cluster == cluster && r.status == cog_core::PromotionStatus::AwaitingApproval
            })
            .cloned()
            .collect();
        out.sort_by_key(|r| r.updated_at);
        out.truncate(limit);
        Ok(out)
    }
}

#[cfg(test)]
mod owned_transition_tests {
    use super::*;
    use cog_core::{Task, TaskStatus, TaskType};

    fn owned(id: &str, owner: &str) -> Task {
        let mut task = Task::new(id, TaskType::DagNode, serde_json::json!({}));
        task.owner_unit = Some(owner.into());
        task
    }

    #[tokio::test]
    async fn a_transition_only_lands_for_the_owner_named_on_the_row() {
        let backend = MemoryStateBackend::new();
        backend
            .dag_set_task("ws", "t-1", &owned("t-1", "8b"))
            .await
            .unwrap();

        let mut updated = owned("t-1", "8b");
        updated.status = TaskStatus::Scheduled;
        let refused = backend
            .dag_transition_owned_task("ws", "t-1", &[TaskStatus::Pending], &updated, "6e")
            .await;
        assert!(
            matches!(refused, Err(SFError::Conflict(_))),
            "another unit must not move a task it does not own: {refused:?}"
        );
        assert_eq!(
            backend
                .dag_get_task("ws", "t-1")
                .await
                .unwrap()
                .unwrap()
                .status,
            TaskStatus::Pending,
            "a refused transition must not have written anything"
        );

        backend
            .dag_transition_owned_task("ws", "t-1", &[TaskStatus::Pending], &updated, "8b")
            .await
            .unwrap();
        assert_eq!(
            backend
                .dag_get_task("ws", "t-1")
                .await
                .unwrap()
                .unwrap()
                .status,
            TaskStatus::Scheduled
        );
    }

    /// 派发读回的行正好是「还能改变一个派发决定」的那些：`completed` 必须留下
    /// （依赖只从它解开），`failed` / `cancelled` 必须走开。
    ///
    /// 反向那一半同样要立住——全量读仍然看得到全部六行，否则这条只证明了读得少，
    /// 没证明读得对。
    #[tokio::test]
    async fn a_live_read_keeps_only_the_states_that_can_change_a_decision() {
        let backend = MemoryStateBackend::new();
        for status in TaskStatus::ALL {
            let mut task = cog_core::Task::new(
                format!("t-{}", status.as_str()),
                cog_core::TaskType::DagNode,
                serde_json::json!({}),
            );
            task.status = status;
            let id = task.id.clone();
            backend.dag_set_task("ws", &id, &task).await.unwrap();
        }
        let mut live: Vec<&str> = backend
            .dag_get_live_tasks("ws")
            .await
            .unwrap()
            .into_iter()
            .map(|task| task.status.as_str())
            .collect();
        live.sort_unstable();
        assert_eq!(live, vec!["completed", "pending", "running", "scheduled"]);
        assert_eq!(
            backend.dag_get_all_tasks("ws").await.unwrap().len(),
            TaskStatus::ALL.len(),
            "the narrowing belongs to the dispatch read, not to the store"
        );
    }

    #[tokio::test]
    async fn a_transition_cannot_move_a_task_to_another_owner() {
        // Ownership change is the handover's decision; a state transition that
        // carried a different owner would be that decision made silently.
        let backend = MemoryStateBackend::new();
        backend
            .dag_set_task("ws", "t-2", &owned("t-2", "8b"))
            .await
            .unwrap();
        let mut updated = owned("t-2", "6e");
        updated.status = TaskStatus::Running;
        let refused = backend
            .dag_transition_owned_task("ws", "t-2", &[TaskStatus::Pending], &updated, "8b")
            .await;
        assert!(matches!(refused, Err(SFError::Conflict(_))), "{refused:?}");
        assert_eq!(
            backend
                .dag_get_task("ws", "t-2")
                .await
                .unwrap()
                .unwrap()
                .owner_unit
                .as_deref(),
            Some("8b")
        );
    }

    #[tokio::test]
    async fn a_stale_state_read_is_reported_as_a_conflict_not_a_failure() {
        let backend = MemoryStateBackend::new();
        let mut running = owned("t-3", "8b");
        running.status = TaskStatus::Running;
        backend.dag_set_task("ws", "t-3", &running).await.unwrap();
        let mut updated = owned("t-3", "8b");
        updated.status = TaskStatus::Scheduled;
        let refused = backend
            .dag_transition_owned_task("ws", "t-3", &[TaskStatus::Pending], &updated, "8b")
            .await;
        assert!(
            matches!(refused, Err(SFError::Conflict(_))),
            "a row that moved on is a conflict, not a failed task: {refused:?}"
        );
    }
}
