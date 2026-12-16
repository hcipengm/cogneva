//! The task ledger: definition revisions, state transitions, attempts, and the
//! projection the dispatcher reads.
//!
//! A task used to be one jsonb document rewritten in place under a
//! compare-and-set on its status column. Three failures came out of that shape
//! and each of them is a property of a mutable document rather than of the
//! code that wrote it:
//!
//!   * A lost update is one interleaving away. Two writers that read the same
//!     document and each change a different field overwrite each other, and no
//!     constraint can say which of the two the second one meant to keep.
//!   * A value read once is frozen forever. `declared_duration_seconds` was computed from
//!     measured samples at planning time and copied into the document; nothing
//!     recomputed it, so tasks planned on 2026-11-08 still carried 3600 when
//!     the export of that hour said 3463.
//!   * A key that is not there answers NULL instead of failing. A query using
//!     `task->>'goal_id'` returned zero rows without an error and was read as
//!     "nothing was completed today".
//!
//! So: every state change is a row that is never updated, the definition is
//! versioned rather than overwritten, each execution is its own row, and the
//! row the dispatcher reads is a projection that only holds tasks that can
//! still move.
//!
//! # What a rebuild can and cannot restore
//!
//! [`project_sql`] is the whole projection, and the write path and the rebuild
//! command run the same statement -- a projection whose rebuild is written
//! twice is a projection whose rebuild is wrong once. Everything it produces is
//! derived from the ledger except the lease: `lease_owner` and
//! `lease_expires_at` are presence, not history, and a rebuild leaves them
//! NULL. That reads as "no evidence this is running", which is the conservative
//! answer and the one the reclaim path already handles (it falls back to
//! `started_at` plus the lease length for exactly this case).

use chrono::{DateTime, Utc};
use sqlx::PgConnection;

use cog_core::{SFError, Task, TaskStatus, TaskType, UpstreamFailure};

/// The spelling an upstream failure takes in the attempt's `error_code`, and
/// the spelling back.
///
/// Written out rather than derived from the enum's `Debug`, because this string
/// is a reading: a caller groups failures by it and must not have the grouping
/// move when a variant is renamed for readability. The two directions live in
/// one place for the same reason -- a write and a read that spell a code
/// differently do not fail, they quietly lose the cause.
pub(crate) fn cause_code(cause: Option<UpstreamFailure>) -> Option<&'static str> {
    cause.map(|c| match c {
        UpstreamFailure::RateLimited => "rate_limited",
        UpstreamFailure::QuotaExhausted => "quota_exhausted",
        UpstreamFailure::Auth => "auth",
        UpstreamFailure::ServerError => "server_error",
        UpstreamFailure::BadRequest => "bad_request",
        UpstreamFailure::Transport => "transport",
    })
}

/// The cause a stored code names. A code this build does not write reads as
/// `None` rather than as a guess: the failure still says what it says, and
/// inventing a cause would credit it to an environment nobody measured.
pub(crate) fn cause_from_code(code: Option<&str>) -> Option<UpstreamFailure> {
    Some(match code? {
        "rate_limited" => UpstreamFailure::RateLimited,
        "quota_exhausted" => UpstreamFailure::QuotaExhausted,
        "auth" => UpstreamFailure::Auth,
        "server_error" => UpstreamFailure::ServerError,
        "bad_request" => UpstreamFailure::BadRequest,
        "transport" => UpstreamFailure::Transport,
        _ => return None,
    })
}

/// Turn the column back into the enum it came from.
///
/// A kind outside the list is a custom one, which is what the old document
/// spelled as `{"custom": "..."}`. Keeping that reading here is what lets a
/// task type added by a caller survive a round trip without this table knowing
/// it.
pub(crate) fn task_type_from_kind(kind: &str) -> TaskType {
    match kind {
        cog_core::roles::PLANNER => TaskType::Planner,
        cog_core::roles::GENERATOR => TaskType::Generator,
        cog_core::roles::EVALUATOR => TaskType::Evaluator,
        "reviewer" => TaskType::Reviewer,
        "llm_call" => TaskType::LlmCall,
        "tool_call" => TaskType::ToolCall,
        "file_op" => TaskType::FileOp,
        "db_transaction" => TaskType::DbTransaction,
        "network_request" => TaskType::NetworkRequest,
        "wasm_skill" => TaskType::WasmSkill,
        "skill" => TaskType::Skill,
        "dag_node" => TaskType::DagNode,
        other => TaskType::Custom(other.to_string()),
    }
}

/// The spelling a [`TaskType`] takes in the `kind` column.
pub(crate) fn kind_of(task_type: &TaskType) -> String {
    match task_type {
        TaskType::Planner => cog_core::roles::PLANNER,
        TaskType::Generator => cog_core::roles::GENERATOR,
        TaskType::Evaluator => cog_core::roles::EVALUATOR,
        TaskType::Reviewer => "reviewer",
        TaskType::LlmCall => "llm_call",
        TaskType::ToolCall => "tool_call",
        TaskType::FileOp => "file_op",
        TaskType::DbTransaction => "db_transaction",
        TaskType::NetworkRequest => "network_request",
        TaskType::WasmSkill => "wasm_skill",
        TaskType::Skill => "skill",
        TaskType::DagNode => "dag_node",
        TaskType::Custom(name) => name,
    }
    .to_string()
}

/// The SQL grouping key of a kind, matching [`TaskType::kind_key`]: a custom
/// One row of [`LEDGER_SELECT`], in its column order.
///
/// A named struct rather than a tuple because the read is wider than the
/// sixteen columns a tuple decode stops at, and because a missing field would
/// otherwise fail at the call site rather than here.
#[derive(sqlx::FromRow)]
pub(crate) struct LedgerRow {
    pub workspace_id: String,
    pub task_id: String,
    pub kind: String,
    pub input: String,
    pub terminal: String,
    pub now: String,
    pub gap: String,
    pub design_docs: String,
    pub created_at: DateTime<Utc>,
    pub priority: i32,
    pub max_retries: i32,
    pub declared_duration_seconds: i64,
    pub is_executable: bool,
    pub blocked_by: Vec<String>,
    pub agent_id: Option<String>,
    pub goal_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub sink_task_id: Option<String>,
    pub face_id: Option<String>,
    pub venue: Option<String>,
    pub owner_unit: Option<String>,
    pub bound_by_handover_id: Option<String>,
    pub submitted_by: Option<String>,
    pub planner_verified: Option<bool>,
    pub planner_version: Option<String>,
    pub planner_note: Option<String>,
    pub planner_source: Option<String>,
    pub planner_confidence: Option<f64>,
    pub planner_at: Option<DateTime<Utc>>,
    pub to_state: String,
    pub state_at: DateTime<Utc>,
    pub not_before: Option<DateTime<Utc>>,
    pub started_at: Option<DateTime<Utc>>,
    pub lease_owner: Option<String>,
    pub lease_expires_at: Option<DateTime<Utc>>,
    pub retry_count: i32,
    pub error_code: Option<String>,
    pub error_text: Option<String>,
    pub attempt_agent: Option<String>,
    pub attempt_result: Option<String>,
    pub blocks: Vec<String>,
}

impl LedgerRow {
    /// The task as the rest of the platform knows it.
    ///
    /// A state this build cannot name is an error rather than a default: filing
    /// an unrecognised state under one of the six would keep counting rows
    /// while the states stopped being told apart.
    pub(crate) fn into_task(self) -> Result<Task, SFError> {
        let status = TaskStatus::parse(&self.to_state).ok_or_else(|| {
            SFError::Database(format!(
                "task {} is in state {:?}, which this build does not name",
                self.task_id, self.to_state
            ))
        })?;
        let input: serde_json::Value = serde_json::from_str(&self.input)?;
        let design_docs: Vec<cog_core::DesignDocRef> = serde_json::from_str(&self.design_docs)?;
        let result = match self.attempt_result.as_deref() {
            Some(text) => Some(serde_json::from_str(text)?),
            None => None,
        };
        let action_planner_meta = match self.planner_verified {
            Some(verified) => Some(cog_core::ActionPlannerMeta {
                verified,
                version: self.planner_version,
                note: self.planner_note,
                source: self
                    .planner_source
                    .as_deref()
                    .and_then(planner_source_from_str),
                confidence: self.planner_confidence,
                timestamp: self.planner_at,
            }),
            None => None,
        };
        Ok(Task {
            id: self.task_id,
            task_type: task_type_from_kind(&self.kind),
            status,
            input,
            terminal: self.terminal,
            now: self.now,
            gap: self.gap,
            design_docs,
            result,
            error: self.error_text,
            // The cause is read from its code, never guessed from the text:
            // `error` is prose the upstream wrote, and a machine grouping
            // failures by what it says would be reading a description.
            error_cause: cause_from_code(self.error_code.as_deref()),
            failure_payer: None,
            blocked_by: self.blocked_by,
            blocks: self.blocks,
            priority: self.priority,
            created_at: self.created_at,
            updated_at: self.state_at,
            agent_id: self.attempt_agent.or(self.agent_id),
            workspace_id: Some(self.workspace_id),
            retry_count: self.retry_count.max(0) as u32,
            max_retries: self.max_retries.max(0) as u32,
            retry_not_before: self.not_before,
            started_at: self.started_at,
            declared_duration_seconds: self.declared_duration_seconds.max(0) as u64,
            lease_owner: self.lease_owner,
            lease_expires_at: self.lease_expires_at,
            action_planner_meta,
            goal_id: self.goal_id,
            parent_task_id: self.parent_task_id,
            sink_task_id: self.sink_task_id,
            is_executable: self.is_executable,
            face_id: self.face_id,
            venue: self.venue,
            owner_unit: self.owner_unit,
            bound_by_handover_id: self.bound_by_handover_id,
            submitted_by: self.submitted_by,
        })
    }
}

/// The variant a planner source spelling names, or nothing.
fn planner_source_from_str(text: &str) -> Option<cog_core::ActionPlannerSource> {
    match text {
        "UserProvided" | "user_provided" => Some(cog_core::ActionPlannerSource::UserProvided),
        "Optimized" | "optimized" => Some(cog_core::ActionPlannerSource::Optimized),
        "Decomposed" | "decomposed" => Some(cog_core::ActionPlannerSource::Decomposed),
        _ => None,
    }
}

/// Everything a read of the ledger selects, and the only place that knows the
/// shape of the join.
///
/// `filter` is interpolated into the definition subquery rather than applied
/// outside it: the latest revision of a task is decided per task id, so a
/// filter that ran after the `DISTINCT ON` would first fold every revision in
/// the table and then throw almost all of them away.
pub(crate) fn ledger_sql(inner: &str, outer: &str) -> String {
    let outer = if outer.trim().is_empty() {
        String::new()
    } else {
        format!(" WHERE {outer}")
    };
    format!(
        r#"
WITH latest_def AS (
    SELECT DISTINCT ON (task_id) * FROM task_defined WHERE {inner}
     ORDER BY task_id, rev DESC
), blocking AS (
    -- 「谁被谁挡」对整批算一次。从前它是逐行一个 LATERAL 子查询，每一行都去扫
    -- 一遍全部定义（`blocked_by @> ARRAY[这一行]`），是任务数的平方：现网一千多个
    -- 任务时这条读要十秒，而读它的是调度器的主循环——一轮十秒，它就再也挤不出余量
    -- 干活。一次 unnest + 分组是同一句话，代价是线性的。
    SELECT unnest(x.blocked_by) AS blocked_task,
           array_agg(x.task_id ORDER BY x.task_id) AS blocks
      FROM (SELECT DISTINCT ON (task_id) task_id, blocked_by
              FROM task_defined
             ORDER BY task_id, rev DESC) x
     GROUP BY 1
)
SELECT d.workspace_id       AS workspace_id,
       d.task_id            AS task_id,
       d.kind               AS kind,
       d.input              AS input,
       d.terminal           AS terminal,
       d.now                AS now,
       d.gap                AS gap,
       COALESCE((SELECT jsonb_agg(jsonb_build_object(
                       'doc_path', dd.doc_path,
                       'source_rev', dd.source_rev,
                       'sha256', dd.sha256)
                   ORDER BY dd.ordinal)
                   FROM task_design_docs dd
                  WHERE dd.task_id = d.task_id AND dd.rev = d.rev),
                '[]'::jsonb)::text AS design_docs,
       d.created_at         AS created_at,
       d.priority           AS priority,
       d.max_retries        AS max_retries,
       d.declared_duration_seconds    AS declared_duration_seconds,
       d.is_executable      AS is_executable,
       d.blocked_by         AS blocked_by,
       d.agent_id           AS agent_id,
       d.goal_id            AS goal_id,
       d.parent_task_id     AS parent_task_id,
       d.sink_task_id       AS sink_task_id,
       d.face_id            AS face_id,
       d.venue              AS venue,
       d.owner_unit         AS owner_unit,
       d.bound_by_handover_id AS bound_by_handover_id,
       d.submitted_by       AS submitted_by,
       d.planner_verified   AS planner_verified,
       d.planner_version    AS planner_version,
       d.planner_note       AS planner_note,
       d.planner_source     AS planner_source,
       d.planner_confidence AS planner_confidence,
       d.planner_at         AS planner_at,
       t.to_state           AS to_state,
       t.at                 AS state_at,
       t.not_before         AS not_before,
       COALESCE(c.started_at, a.started_at)   AS started_at,
       c.lease_owner                          AS lease_owner,
       c.lease_expires_at                     AS lease_expires_at,
       COALESCE(c.retry_count, GREATEST(a.attempt_no - 1, 0)) AS retry_count,
       COALESCE(c.error_code, a.error_code)   AS error_code,
       COALESCE(c.error_text, a.error_text)   AS error_text,
       a.agent_id                             AS attempt_agent,
       a.result                               AS attempt_result,
       COALESCE(b.blocks, '{{}}'::text[])     AS blocks
  FROM latest_def d
  JOIN LATERAL (
        SELECT to_state, at, seq, not_before FROM task_transition
         WHERE task_id = d.task_id ORDER BY seq DESC LIMIT 1
       ) t ON TRUE
  LEFT JOIN task_current c
         ON c.task_id = d.task_id AND c.workspace_id = d.workspace_id
  LEFT JOIN LATERAL (
        SELECT attempt_no, started_at, owner, agent_id, outcome, error_code,
               error_text, result
          FROM task_attempt WHERE task_id = d.task_id
         ORDER BY attempt_no DESC LIMIT 1
       ) a ON TRUE
  LEFT JOIN blocking b ON b.blocked_task = d.task_id{outer}
"#
    )
}

/// Which tasks name `$2` in their `blocked_by`, in workspace `$1`.
///
/// The same reverse read [`ledger_sql`] does for one task's `blocks` column,
/// asked on its own. It goes through the GIN index on `blocked_by`: reading the
/// whole definition table and testing containment in Rust would make the
/// dispatcher's dependency check cost the size of the ledger.
pub(crate) const DEPENDENTS_SQL: &str = r#"
SELECT x.task_id
  FROM (SELECT DISTINCT ON (task_id) task_id, workspace_id, blocked_by
          FROM task_defined
         WHERE blocked_by @> ARRAY[$2]
         ORDER BY task_id, rev DESC) x
 WHERE x.workspace_id = $1
 ORDER BY x.task_id
"#;

/// The projection, as one statement that either inserts a row or removes it.
///
/// Run for one task by the write path and for all of them by the rebuild, so
/// there is exactly one definition of what the projection means.
pub(crate) const PROJECT_SQL_TEMPLATE: &str = r#"
WITH latest AS (
    SELECT DISTINCT ON (task_id) task_id, workspace_id, rev FROM task_defined
     WHERE ($1::text IS NULL OR task_id = $1)
     ORDER BY task_id, rev DESC
), state AS (
    SELECT DISTINCT ON (task_id) task_id, to_state, seq, at, not_before
      FROM task_transition
     WHERE ($1::text IS NULL OR task_id = $1)
       AND seq > $2
     ORDER BY task_id, seq DESC
), attempt AS (
    SELECT DISTINCT ON (task_id) task_id, attempt_no, started_at, owner,
           error_code, error_text, outcome
      FROM task_attempt
     WHERE ($1::text IS NULL OR task_id = $1)
     ORDER BY task_id, attempt_no DESC
), projected AS (
    SELECT l.workspace_id, l.task_id, s.to_state, s.seq, l.rev, s.at,
           COALESCE(a.attempt_no, 0) AS attempt_no,
           a.started_at,
           s.not_before,
           GREATEST(COALESCE(a.attempt_no, 0) - 1, 0) AS retry_count,
           a.error_code, a.error_text
      FROM latest l
      JOIN state s ON s.task_id = l.task_id
      LEFT JOIN attempt a ON a.task_id = l.task_id
     WHERE s.to_state IN ('{task_status:pending}', '{task_status:scheduled}',
                          '{task_status:running}')
)
INSERT INTO task_current (
    workspace_id, task_id, state, as_of_seq, def_rev, updated_at, attempt_no,
    started_at, retry_not_before, retry_count, error_code, error_text)
SELECT workspace_id, task_id, to_state, seq, rev, at, attempt_no, started_at,
       not_before, retry_count, error_code, error_text
  FROM projected
ON CONFLICT (workspace_id, task_id) DO UPDATE SET
    state = EXCLUDED.state,
    as_of_seq = EXCLUDED.as_of_seq,
    def_rev = EXCLUDED.def_rev,
    updated_at = EXCLUDED.updated_at,
    attempt_no = EXCLUDED.attempt_no,
    started_at = EXCLUDED.started_at,
    retry_not_before = EXCLUDED.retry_not_before,
    retry_count = EXCLUDED.retry_count,
    error_code = EXCLUDED.error_code,
    error_text = EXCLUDED.error_text
"#;

/// The other half of [`project_sql`]: a task that reached a terminal state
/// leaves the projection. Its outcome is the transition and the attempt that
/// closed it, and a terminal row sitting in the table the dispatcher locks is
/// the thing that made that table grow without bound.
pub(crate) const UNPROJECT_SQL_TEMPLATE: &str = r#"
DELETE FROM task_current c
 WHERE ($1::text IS NULL OR c.task_id = $1)
   AND NOT EXISTS (
        SELECT 1 FROM (SELECT DISTINCT ON (task_id) task_id, to_state
                         FROM task_transition
                        WHERE ($1::text IS NULL OR task_id = $1)
                        ORDER BY task_id, seq DESC) s
         WHERE s.task_id = c.task_id
           AND s.to_state IN ('{task_status:pending}', '{task_status:scheduled}',
                              '{task_status:running}'))
"#;

/// The states a projection row may be in: everything it is still possible to
/// leave. Written from the enum rather than copied beside the queries, because
/// the two copies agree until a variant is renamed, and then the statement
/// matches no rows -- which reads as "no task is waiting" to every caller.
pub(crate) fn live_status_slots() -> Vec<(&'static str, &'static str)> {
    TaskStatus::ALL
        .iter()
        .filter(|status| !status.is_terminal())
        .map(|status| ("task_status", status.as_str()))
        .collect()
}

/// [`PROJECT_SQL_TEMPLATE`] with the live states filled in.
pub(crate) fn project_sql() -> String {
    crate::postgres::fill_slots(PROJECT_SQL_TEMPLATE, &live_status_slots())
}

/// [`UNPROJECT_SQL_TEMPLATE`] with the live states filled in.
pub(crate) fn unproject_sql() -> String {
    crate::postgres::fill_slots(UNPROJECT_SQL_TEMPLATE, &live_status_slots())
}

/// Serialise the ledger write for one workspace.
///
/// Every write to a task takes this before it reads anything it then decides
/// on. The document shape got its serialisation from a row lock on the row
/// being rewritten; a ledger has no such row -- an insert does not block
/// another insert -- so the serialisation has to be named. Keyed on the
/// workspace rather than the task because the bulk paths (complete, fail,
/// cancel) decide for a whole workspace at once and a per-task key would let
/// them race the single-task writes.
pub(crate) async fn lock_workspace(
    conn: &mut PgConnection,
    workspace_id: &str,
) -> Result<(), SFError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("task-ws:{workspace_id}"))
        .execute(conn)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    Ok(())
}

/// Append a definition revision if the definition changed, and answer the
/// revision the task now has.
///
/// "Changed" is every column this table holds, compared with the newest row.
/// An unchanged save is the common case -- a task moves through five states
/// without its definition moving once -- and writing a revision for each would
/// make the table's growth a function of state traffic instead of of
/// re-planning.
pub(crate) async fn save_definition(
    conn: &mut PgConnection,
    workspace_id: &str,
    task: &Task,
) -> Result<i64, SFError> {
    // 过渡期：还有入口把三格塞在 `input[ITEM_INPUT_KEY]` 里。写事实之前提一次，
    // 流上那条定义就带着三格；字段已经是正本，输入里的副本由下一段退休。
    let mut lifted = task.clone();
    lifted.lift_item_cells();
    // 字段是正本：写下去的这一份不再留输入里的副本。旧事件里的副本不动，
    // 重建与读法仍有回退（`insert_definition_row` 不退休，写什么就落什么）。
    lifted.retire_item_cells_copy();
    let task = &lifted;
    let kind = kind_of(&task.task_type);
    let input = serde_json::to_string(&task.input)?;
    // Revisions are keyed by (task_id, rev), so the next one is allocated past
    // every workspace's latest row; a same-row match only counts when that
    // latest row belongs to this workspace. Filtering the probe by workspace
    // read zero beside another workspace's row and reused its rev 1.
    let (rev, same): (i64, bool) = sqlx::query_as(
        r#"
        SELECT COALESCE(MAX(rev), 0),
               COALESCE(bool_or(
                   workspace_id = $2
                   AND kind = $3 AND input = $4 AND created_at = $5
                   AND priority = $6 AND max_retries = $7
                   AND declared_duration_seconds = $8 AND is_executable = $9
                   AND blocked_by = $10
                   AND agent_id IS NOT DISTINCT FROM $11
                   AND goal_id IS NOT DISTINCT FROM $12
                   AND parent_task_id IS NOT DISTINCT FROM $13
                   AND sink_task_id IS NOT DISTINCT FROM $14
                   AND face_id IS NOT DISTINCT FROM $15
                   AND venue IS NOT DISTINCT FROM $16
                   AND owner_unit IS NOT DISTINCT FROM $17
                   AND bound_by_handover_id IS NOT DISTINCT FROM $18
                   AND submitted_by IS NOT DISTINCT FROM $19
                   AND planner_verified IS NOT DISTINCT FROM $20
                   AND planner_source IS NOT DISTINCT FROM $21
                   AND terminal = $22 AND now = $23 AND gap = $24
                   AND COALESCE((SELECT jsonb_agg(jsonb_build_object(
                           'doc_path', dd.doc_path,
                           'source_rev', dd.source_rev,
                           'sha256', dd.sha256)
                       ORDER BY dd.ordinal)
                       FROM task_design_docs dd
                      WHERE dd.task_id = task_defined.task_id
                        AND dd.rev = task_defined.rev),
                       '[]'::jsonb) = $25::jsonb
               ), FALSE)
          FROM task_defined
         WHERE task_id = $1 AND rev = (SELECT MAX(rev) FROM task_defined WHERE task_id = $1)
        "#,
    )
    .bind(&task.id)
    .bind(workspace_id)
    .bind(&kind)
    .bind(&input)
    .bind(task.created_at)
    .bind(task.priority)
    .bind(task.max_retries as i32)
    .bind(task.declared_duration_seconds as i64)
    .bind(task.is_executable)
    .bind(&task.blocked_by)
    .bind(&task.agent_id)
    .bind(&task.goal_id)
    .bind(&task.parent_task_id)
    .bind(&task.sink_task_id)
    .bind(&task.face_id)
    .bind(&task.venue)
    .bind(&task.owner_unit)
    .bind(&task.bound_by_handover_id)
    .bind(&task.submitted_by)
    .bind(task.action_planner_meta.as_ref().map(|m| m.verified))
    .bind(
        task.action_planner_meta
            .as_ref()
            .and_then(|m| m.source.as_ref())
            .map(|s| format!("{s:?}")),
    )
    .bind(&task.terminal)
    .bind(&task.now)
    .bind(&task.gap)
    .bind(serde_json::to_string(&task.design_docs)?)
    .fetch_one(&mut *conn)
    .await
    .map_err(|e| SFError::Database(e.to_string()))?;

    if same && rev > 0 {
        return Ok(rev);
    }

    let at = chrono::Utc::now();
    insert_definition_row(conn, task, workspace_id, rev + 1, at).await?;
    // 定义也是流上的一条事实：`task_defined` 表是它的投影。同一事务里写，
    // 「这一版定义」与描述它的那条事件不会分家。
    let next_rev = rev + 1;
    // 载荷带**整条定义**，不是摘要：删掉 `task_defined` 表之后，只有这一条能把
    // 那一行逐字节拼回来。带上 `rev` 与 `workspace_id` 是因为表里这两列不在
    // `Task` 上。
    let payload = cog_core::EventPayload::TaskDefined(cog_core::types::task::TaskDefinedFact {
        task: Box::new(task.clone()),
        rev: next_rev,
        workspace_id: workspace_id.to_string(),
    });
    let mut fields = payload.envelope(&definition_event_id(&task.id, next_rev), "storage", at);
    // 任务是因一条到达事实而来的，就把它指回去：生成任务沿 `causation_id` 往上走
    // 必须落在一条 `intent_received` 上（scripts/db-generation-lineage-census.py）。
    // 写 `task_defined` 的入口只有这一处，所以因果只在这里接一次；输入里没有
    // `intent_id` 的任务保持一线，不编造上游。
    let mut intent = task
        .input
        .get("intent_id")
        .and_then(|value| value.as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    // 子任务不各自记到达：一条意图派出的活会再派生活，派生出来的那一行沿用
    // 父任务已经钉住的到达事实。查的是投影表里父任务最新一版——定义写入口与
    // 重建都走这张表，两边读到的因此是同一格。
    if intent.is_none() {
        if let Some(parent) = task.parent_task_id.as_deref().filter(|id| !id.is_empty()) {
            intent = sqlx::query_scalar::<_, Option<String>>(
                "SELECT (input::jsonb)->>'intent_id' FROM task_defined \
                  WHERE task_id = $1 ORDER BY rev DESC LIMIT 1",
            )
            .bind(parent)
            .fetch_optional(&mut *conn)
            .await
            .map_err(|e| SFError::Database(e.to_string()))?
            .flatten()
            .filter(|id| !id.is_empty());
        }
    }
    if let Some(intent) = intent {
        fields.causation_id = Some(intent);
    }
    super::event_log::append_on(conn, &fields).await?;
    Ok(next_rev)
}

/// Apply a definition envelope that was written while the node was offline.
///
/// This is the relay's half of the outbox. It cannot call
/// [`save_definition`]: that function allocates the next revision and its own
/// event id, while the outbox already carries the exact envelope the node
/// observed. The projection and the event still belong to one transaction, so a
/// crash cannot leave `task_defined` without its `cogneva_event` row.
pub(crate) async fn apply_definition_envelope(
    conn: &mut PgConnection,
    fields: &cog_core::EnvelopeFields,
) -> Result<(), SFError> {
    if fields.kind != "task_defined" {
        return Err(SFError::Validation(format!(
            "relay expected task_defined, got {}",
            fields.kind
        )));
    }
    let fact: cog_core::types::task::TaskDefinedFact = serde_json::from_str(&fields.attributes)?;
    let workspace = fields
        .workspace
        .as_deref()
        .filter(|workspace| !workspace.trim().is_empty())
        .ok_or_else(|| {
            SFError::Validation("a relayed task_defined needs its workspace".to_string())
        })?;
    if fact.rev <= 0 {
        return Err(SFError::Validation(format!(
            "task_defined for {} has revision {}; only positive revisions are facts",
            fact.task.id, fact.rev
        )));
    }
    if fields.task_id.as_deref() != Some(fact.task.id.as_str()) {
        return Err(SFError::Validation(format!(
            "task_defined envelope names {:?}, payload names {}",
            fields.task_id, fact.task.id
        )));
    }

    // The outbox may have been replayed after a crash between the database
    // commit and the cursor write. The workspace lock serialises two relays;
    // the presence check then makes the projection insert idempotent, while
    // `append_on` still repairs an event that is missing for an existing row.
    lock_workspace(conn, workspace).await?;
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM task_defined WHERE task_id = $1 AND rev = $2)",
    )
    .bind(&fact.task.id)
    .bind(fact.rev)
    .fetch_one(&mut *conn)
    .await
    .map_err(|e| SFError::Database(e.to_string()))?;
    if !exists {
        insert_definition_row(conn, &fact.task, workspace, fact.rev, fields.at).await?;
    }
    super::event_log::append_on(conn, fields).await
}

/// 把一版定义写进 `task_defined`。写入口与重建都走它——两处各写一份绑定顺序，
/// 重建出来的行就会与写进去的那一行差一格，而差的那一格不会自己红。
pub(crate) async fn insert_definition_row(
    conn: &mut PgConnection,
    task: &Task,
    workspace_id: &str,
    rev: i64,
    at: DateTime<Utc>,
) -> Result<(), SFError> {
    // 重建拿到的是一条流上的旧定义：三格可能只在 `input.ledger_item` 里。
    // 落列之前提一次，写入口与重建长出来的行因此逐列相同。
    let mut lifted = task.clone();
    lifted.lift_item_cells();
    let task = &lifted;
    let kind = kind_of(&task.task_type);
    let input = serde_json::to_string(&task.input)?;
    let meta = task.action_planner_meta.as_ref();
    sqlx::query(
        r#"
        INSERT INTO task_defined (
            task_id, rev, at, workspace_id, kind, input, created_at, priority,
            max_retries, declared_duration_seconds, is_executable, blocked_by,
            agent_id, goal_id, parent_task_id, sink_task_id, face_id, venue,
            owner_unit, bound_by_handover_id, submitted_by, planner_verified,
            planner_version, planner_note, planner_source, planner_confidence,
            planner_at, terminal, now, gap)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12,
                $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23,
                $24, $25, $26, $27, $28, $29, $30)
        "#,
    )
    .bind(&task.id)
    .bind(rev)
    .bind(at)
    .bind(workspace_id)
    .bind(&kind)
    .bind(&input)
    .bind(task.created_at)
    .bind(task.priority)
    .bind(task.max_retries as i32)
    .bind(task.declared_duration_seconds as i64)
    .bind(task.is_executable)
    .bind(&task.blocked_by)
    .bind(&task.agent_id)
    .bind(&task.goal_id)
    .bind(&task.parent_task_id)
    .bind(&task.sink_task_id)
    .bind(&task.face_id)
    .bind(&task.venue)
    .bind(&task.owner_unit)
    .bind(&task.bound_by_handover_id)
    .bind(&task.submitted_by)
    .bind(meta.map(|m| m.verified))
    .bind(meta.and_then(|m| m.version.clone()))
    .bind(meta.and_then(|m| m.note.clone()))
    .bind(meta.and_then(|m| m.source.as_ref().map(|s| format!("{s:?}"))))
    .bind(meta.and_then(|m| m.confidence))
    .bind(meta.and_then(|m| m.timestamp))
    .bind(&task.terminal)
    .bind(&task.now)
    .bind(&task.gap)
    .execute(&mut *conn)
    .await
    .map_err(|e| SFError::Database(e.to_string()))?;
    // 派发出去的身份在**写的那一刻**从输入文本里取出来落成行：两跳对账要按身份查，
    // 而一个任务可以一次带多条身份，所以是一张侧表。查询侧因此不再解析输入文本。
    // keep: 只重写这一版定义的侧表行（投影）；事实在事件里，删掉的行下一次写同一版由事件重建
    sqlx::query("DELETE FROM task_change_identity WHERE task_id = $1 AND rev = $2")
        .bind(&task.id)
        .bind(rev)
        .execute(&mut *conn)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    for (ordinal, (kind, scope, literal)) in
        handover_identities(&task.input).into_iter().enumerate()
    {
        sqlx::query(
            "INSERT INTO task_change_identity (task_id, rev, ordinal, kind, scope, literal) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(&task.id)
        .bind(rev)
        .bind(ordinal as i32)
        .bind(kind)
        .bind(scope)
        .bind(literal)
        .execute(&mut *conn)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    }
    // Design-document references of this revision: a projection of
    // `Task.design_docs`, rewritten with the definition row. The full list
    // lives in the `task_defined` event; these rows are for lookup by document
    // and revision.
    sqlx::query("DELETE FROM task_design_docs WHERE task_id = $1 AND rev = $2")
        .bind(&task.id)
        .bind(rev)
        .execute(&mut *conn)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    for (ordinal, doc) in task.design_docs.iter().enumerate() {
        sqlx::query(
            "INSERT INTO task_design_docs              (task_id, rev, ordinal, doc_path, source_rev, sha256)              VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(&task.id)
        .bind(rev)
        .bind(ordinal as i32)
        .bind(&doc.doc_path)
        .bind(&doc.source_rev)
        .bind(&doc.sha256)
        .execute(&mut *conn)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    }
    Ok(())
}

/// 一条定义行的输入里带着的交接身份，按侧表的行序给出。
///
/// 复数 `change_identities` 是一次交接携带的**全部**身份；单数 `change_identity`
/// 是更老的写者留下的形状，两边并列时它是数组的第一行。所以先看数组，没有数组
/// 再看单数——只看复数会把老形状读成「没有交接」（现网 15 个存量），而账本那一
/// 侧一直认得出它们。
fn handover_identities(input: &serde_json::Value) -> Vec<(String, String, String)> {
    let fields = |identity: &serde_json::Value| {
        let field = |key: &str| {
            identity
                .get(key)
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string()
        };
        (field("kind"), field("scope"), field("literal"))
    };
    if let Some(identities) = input
        .get(cog_core::INPUT_CHANGE_IDENTITIES)
        .and_then(|value| value.as_array())
    {
        return identities.iter().map(fields).collect();
    }
    match input.get(cog_core::INPUT_CHANGE_IDENTITY) {
        Some(single) if single.is_object() => vec![fields(single)],
        _ => Vec::new(),
    }
}

/// 从流重建 `task_defined`：只读 `task_defined` 事件，重放每一版。
///
/// 这是那一族「删掉表也能重建」的写侧。它只认事件里的 `rev`、`workspace_id` 与
/// 整条 `task`；这三样是 `save_definition` 写进去的全部。
pub(crate) async fn rebuild_definitions(
    conn: &mut PgConnection,
    task_id: Option<&str>,
) -> Result<u64, SFError> {
    // `workspace` 是信封上的可空列：写下这条事实的进程不一定在一个工作区里。
    // 读成非空会在「没有工作区」的那种行上把整次重建停掉，而那不是数据坏了。
    let rows: Vec<(String, String, DateTime<Utc>, Option<String>)> = sqlx::query_as(
        "SELECT task_id, attributes, at, workspace FROM cogneva_event \
          WHERE kind = 'task_defined' AND ($1::text IS NULL OR task_id = $1) \
          ORDER BY task_id, at, event_id",
    )
    .bind(task_id)
    .fetch_all(&mut *conn)
    .await
    .map_err(|e| SFError::Database(e.to_string()))?;
    let mut written = 0u64;
    for (id, raw, at, workspace) in rows {
        // 读回文本，在这里解：这一句只取值、不按它筛行。
        let attributes: serde_json::Value = raw.parse().unwrap_or_default();
        let rev = attributes.get("rev").and_then(|v| v.as_i64()).unwrap_or(0);
        // 工作区在信封上；老行可能还把它留在载荷里，读的时候回退一次。
        let workspace = workspace
            .filter(|w| !w.is_empty())
            .or_else(|| {
                attributes
                    .get("workspace_id")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
            })
            .unwrap_or_default();
        let Some(task_value) = attributes.get("task") else {
            continue;
        };
        let mut task: Task = serde_json::from_value(task_value.clone())?;
        if task.id.is_empty() {
            task.id = id;
        }
        insert_definition_row(conn, &task, &workspace, rev, at).await?;
        written += 1;
    }
    Ok(written)
}

/// One state transition the writer has in hand.
///
/// A struct rather than eight positional arguments: every field is a short
/// word, and a call that passed `cause` where `actor` belonged would insert a
/// row that reads as a different act without failing anything.
pub(crate) struct Transition<'a> {
    pub task_id: &'a str,
    pub from: Option<TaskStatus>,
    pub to: TaskStatus,
    pub actor: &'a str,
    pub cause: &'a str,
    pub detail: Option<&'a str>,
    pub not_before: Option<DateTime<Utc>>,
}

/// Append one state transition and answer the sequence it took.
///
/// The caller has already checked that the row is in one of the states this
/// move accepts; [`lock_workspace`] is what makes that check still true by the
/// time this runs.
pub(crate) async fn append_transition(
    conn: &mut PgConnection,
    move_: &Transition<'_>,
) -> Result<i64, SFError> {
    let (seq,): (i64,) = sqlx::query_as(
        r#"
        INSERT INTO task_transition (task_id, seq, at, from_state, to_state,
                                     actor, cause, detail, not_before)
        SELECT $1,
               COALESCE((SELECT MAX(seq) FROM task_transition WHERE task_id = $1), 0) + 1,
               NOW(), $2, $3, $4, $5, $6, $7
        RETURNING seq
        "#,
    )
    .bind(move_.task_id)
    .bind(move_.from.map(|s| s.as_str()))
    .bind(move_.to.as_str())
    .bind(move_.actor)
    .bind(move_.cause)
    .bind(move_.detail)
    .bind(move_.not_before)
    .fetch_one(&mut *conn)
    .await
    .map_err(|e| SFError::Database(e.to_string()))?;

    // 同一条连接、同一个事务里再落一条事件：转移是事实，表是它的第一份读法，
    // 流是正本。主键与幂等键都取「任务 + 序号」——重放写不出第二条。
    //
    // 只拿序号做主键是不够的：**每个任务的第一次转移序号都是 1**，第二条任务
    // 落下时主键就撞了（2026-11-23 CI 实测：三条真库用例都死在
    // 主键冲突（`duplicate key value violates unique constraint`，撞的是流的主键））。
    let event_id = transition_event_id(move_.task_id, seq);
    let payload =
        cog_core::EventPayload::TaskTransition(cog_core::types::task::TaskTransitionFact {
            task_id: move_.task_id.to_string(),
            from: move_.from.map(|s| s.as_str().to_string()),
            to: move_.to.as_str().to_string(),
            actor: move_.actor.to_string(),
            cause: move_.cause.to_string(),
            seq,
        });
    // 唯一写口在事务路径上的形态：同一条 SQL、同一份信封检查，只是不另开连接。
    let fields = payload.envelope(&event_id, "storage", chrono::Utc::now());
    super::event_log::append_on(conn, &fields).await?;

    Ok(seq)
}

/// 一条定义事件的 id：由「任务身份＋第几版」哈希出 26 位。
///
/// 与转移同一条派生法：同一个任务的第 N 版定义重放得到同一个主键；不同版不会
/// 撞——任务 id 很长时直接截断会把版本号截掉，所以用哈希。
fn definition_event_id(task_id: &str, rev: i64) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("task_defined:{task_id}:{rev}").as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02X}")).collect();
    hex.chars().take(26).collect()
}

/// 一条转移事件的 id：由「任务身份 + 序号」哈希出 26 位，不足补 `0`。
///
/// 与别的写入器同一条派生法：由身份算出，重放同一个转移得到同一个主键。
/// **要用哈希而不是直接截断**：任务 id 很长时，直接截断会把序号截掉，同一个任务的
/// 第二次转移就会与第一次撞主键。
fn transition_event_id(task_id: &str, seq: i64) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("task_transition:{task_id}:{seq}").as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02X}")).collect();
    hex.chars().take(26).collect()
}

/// 一条任务最近一次被谁租下、租到什么时候——从流上读。
///
/// 当前行 `task_current` 也记着这两格，但那是投影；删掉它，这个读法仍答得出来。
/// 回收不另立事件，所以这里答的是「最后一次有人接下它」，不是「租约还有效」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseReading {
    pub event_id: String,
    pub owner: String,
    pub expires_at: DateTime<Utc>,
    pub at: DateTime<Utc>,
}

pub async fn lease_from_stream(
    pool: &sqlx::PgPool,
    task_id: &str,
) -> Result<Option<LeaseReading>, cog_core::SFError> {
    let row: Option<(String, String, DateTime<Utc>, String)> = sqlx::query_as(
        "SELECT event_id, task_id, at, attributes FROM cogneva_event \
          WHERE kind = 'task' AND step = 'leased' AND task_id = $1 \
          ORDER BY seq DESC LIMIT 1",
    )
    .bind(task_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| cog_core::SFError::Database(format!("read lease of {task_id}: {e}")))?;
    let Some((event_id, _subject, at, attributes)) = row else {
        return Ok(None);
    };
    let value: serde_json::Value = serde_json::from_str(&attributes)
        .map_err(|e| cog_core::SFError::Database(format!("task leased payload: {e}")))?;
    let owner = value
        .get("owner")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let expires_at = value
        .get("expires_at")
        .and_then(|v| v.as_str())
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.with_timezone(&Utc))
        .unwrap_or(at);
    Ok(Some(LeaseReading {
        event_id,
        owner,
        expires_at,
        at,
    }))
}

/// 一条租约事件的 id：由「任务身份 + 那次转移的序号」哈希出 26 位。
///
/// 不直接用转移的 id：两个 kind 各要一个主键，同一个 id 落两次是主键冲突。
pub(crate) fn lease_event_id(task_id: &str, seq: i64) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("task:leased:{task_id}:{seq}").as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02X}")).collect();
    hex.chars().take(26).collect()
}

/// The state the last transition left the task in, if the task has one.
pub(crate) async fn current_state(
    conn: &mut PgConnection,
    task_id: &str,
) -> Result<Option<TaskStatus>, SFError> {
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT to_state FROM task_transition WHERE task_id = $1 ORDER BY seq DESC LIMIT 1",
    )
    .bind(task_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|e| SFError::Database(e.to_string()))?;
    Ok(row.and_then(|(s,)| TaskStatus::parse(&s)))
}

/// Open the attempt a move into `running` starts.
///
/// 这一段的职务从执行地址里读：进 `running` 那一刻手里只有租约持有者，而角色
/// 只写在座位上（`squad:<任务>-<座位>`）。带外员工报的是人形地址，它是人不是
/// 座位，这一格因此为空——那是「这一段没有座位角色」，不是「角色没读到」。
///
/// 做这一段的人由调用方给出：派工那一刻已经把工号写进任务行的 owner 格，执行
/// 开始时抄到这一行上。座位地址自己答不出人（`squad:<任务>-<座位>` 里没有工号），
/// 所以这里不猜，只记调用方知道的那一个——`None` 是「没记人」，不是「人未知」。
pub(crate) async fn open_attempt(
    conn: &mut PgConnection,
    task_id: &str,
    owner: Option<&str>,
    person: Option<&str>,
) -> Result<i32, SFError> {
    let role = owner.and_then(|owner| cog_core::role_of_seat(task_id, owner));
    let (no,): (i32,) = sqlx::query_as(
        r#"
        INSERT INTO task_attempt (task_id, attempt_no, started_at, owner, role, person)
        SELECT $1,
               COALESCE((SELECT MAX(attempt_no) FROM task_attempt WHERE task_id = $1), 0) + 1,
               NOW(), $2, $3, $4
        RETURNING attempt_no
        "#,
    )
    .bind(task_id)
    .bind(owner)
    .bind(role)
    .bind(person)
    .fetch_one(&mut *conn)
    .await
    .map_err(|e| SFError::Database(e.to_string()))?;
    Ok(no)
}

/// Close the attempt that is still open, if there is one.
///
/// The outcome is the state the task moved to, so a reader that counts
/// outcomes never has to join back to the transition table to learn what the
/// attempt produced.
pub(crate) async fn close_attempt(
    conn: &mut PgConnection,
    task_id: &str,
    outcome: TaskStatus,
    error_code: Option<&str>,
    error_text: Option<&str>,
    result: Option<&serde_json::Value>,
    agent_id: Option<&str>,
) -> Result<(), SFError> {
    let result = match result {
        Some(value) => Some(serde_json::to_string(value)?),
        None => None,
    };
    sqlx::query(
        r#"
        UPDATE task_attempt
           SET ended_at = NOW(),
               outcome = $2,
               error_code = COALESCE($3, error_code),
               error_text = COALESCE($4, error_text),
               result = COALESCE($5, result),
               agent_id = COALESCE($6, agent_id)
         WHERE task_id = $1 AND attempt_no = (
               SELECT MAX(attempt_no) FROM task_attempt WHERE task_id = $1)
           AND ended_at IS NULL
        "#,
    )
    .bind(task_id)
    .bind(outcome.as_str())
    .bind(error_code)
    .bind(error_text)
    .bind(result)
    .bind(agent_id)
    .execute(&mut *conn)
    .await
    .map_err(|e| SFError::Database(e.to_string()))?;
    Ok(())
}

/// Record a failure as a closed attempt without starting the next one.
///
/// Used by the retry path: the attempt that failed ends with the error, and the
/// attempt that follows is opened when the task moves back to `running`. Keeping
/// them separate is what makes "how many attempts did this task take" a count
/// rather than a field that has to be incremented in step with everything else.
pub(crate) async fn record_failed_attempt(
    conn: &mut PgConnection,
    task_id: &str,
    error_code: Option<&str>,
    error_text: &str,
) -> Result<(), SFError> {
    let open = sqlx::query(
        r#"
        UPDATE task_attempt
           SET ended_at = NOW(), outcome = $2, error_code = $3,
               error_text = $4
         WHERE task_id = $1 AND attempt_no = (
               SELECT MAX(attempt_no) FROM task_attempt WHERE task_id = $1)
           AND ended_at IS NULL
        "#,
    )
    .bind(task_id)
    .bind(TaskStatus::Failed.as_str())
    .bind(error_code)
    .bind(error_text)
    .execute(&mut *conn)
    .await
    .map_err(|e| SFError::Database(e.to_string()))?;

    if open.rows_affected() == 0 {
        // No attempt was open: a failure that arrived for a task nobody opened
        // an attempt for is still a fact about the task, so it gets a row of
        // its own rather than disappearing.
        let (no,): (i32,) = sqlx::query_as(
            r#"
            INSERT INTO task_attempt (task_id, attempt_no, started_at, ended_at,
                                      outcome, error_code, error_text)
            SELECT $1,
                   COALESCE((SELECT MAX(attempt_no) FROM task_attempt WHERE task_id = $1), 0) + 1,
                   NOW(), NOW(), $2, $3, $4
            RETURNING attempt_no
            "#,
        )
        .bind(task_id)
        .bind(TaskStatus::Failed.as_str())
        .bind(error_code)
        .bind(error_text)
        .fetch_one(&mut *conn)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
        let _ = no;
    }
    Ok(())
}

/// Rewrite one task's projection row from the ledger.
pub(crate) async fn project(conn: &mut PgConnection, task_id: Option<&str>) -> Result<(), SFError> {
    // 全量：从账本的第一条转移折起。重建走这一条。
    project_from(conn, task_id, 0).await
}

/// 增量：只折水位之后的转移。写路径走这一条——投影已经跟到哪，就只问那之后
/// 有没有新的；没有就一行也不动。
pub(crate) async fn project_incremental(
    conn: &mut PgConnection,
    task_id: &str,
) -> Result<(), SFError> {
    let after: i64 =
        sqlx::query_scalar("SELECT as_of_seq FROM task_current WHERE task_id = $1 LIMIT 1")
            .bind(task_id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(|e| SFError::Database(e.to_string()))?
            .unwrap_or(0);
    project_from(conn, Some(task_id), after).await
}

async fn project_from(
    conn: &mut PgConnection,
    task_id: Option<&str>,
    after_seq: i64,
) -> Result<(), SFError> {
    sqlx::query(&project_sql())
        .bind(task_id)
        .bind(after_seq)
        .execute(&mut *conn)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    sqlx::query(&unproject_sql())
        .bind(task_id)
        .execute(&mut *conn)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    Ok(())
}

/// Write one whole task: its definition, its state if that moved, and its
/// projection row.
///
/// The one place that spells "a task was written", shared by the state backend
/// and the governance store. Two copies would be two answers to what a write
/// means -- and the governance rows are tasks too, so a copy that forgot to
/// open an attempt would make their durations unmeasurable while every other
/// task's were fine.
pub(crate) async fn write_task(
    tx: &mut PgConnection,
    workspace_id: &str,
    task: &Task,
) -> Result<(), SFError> {
    lock_workspace(tx, workspace_id).await?;
    save_definition(tx, workspace_id, task).await?;

    let current = current_state(tx, &task.id).await?;
    if current != Some(task.status) {
        match (current, task.status) {
            (_, TaskStatus::Running) => {
                open_attempt(
                    tx,
                    &task.id,
                    task.lease_owner.as_deref(),
                    task.owner_unit.as_deref(),
                )
                .await?;
            }
            (Some(TaskStatus::Running), landed) => {
                close_attempt(
                    tx,
                    &task.id,
                    landed,
                    None,
                    task.error.as_deref(),
                    task.result.as_ref(),
                    task.agent_id.as_deref(),
                )
                .await?;
            }
            _ => {}
        }
        append_transition(
            tx,
            &Transition {
                task_id: &task.id,
                from: current,
                to: task.status,
                actor: "store",
                cause: "set_task",
                detail: None,
                not_before: task.retry_not_before,
            },
        )
        .await?;
    }

    project(tx, Some(&task.id)).await?;
    // Presence is not derivable from history and a rebuild is right to drop
    // it, so the write path is the only place it is set.
    sqlx::query(
        "UPDATE task_current SET lease_owner = $2, lease_expires_at = $3 WHERE task_id = $1",
    )
    .bind(&task.id)
    .bind(&task.lease_owner)
    .bind(task.lease_expires_at)
    .execute(&mut *tx)
    .await
    .map_err(|e| SFError::Database(e.to_string()))?;
    Ok(())
}

/// Rebuild the projection from the ledger, for every task or for one.
///
/// This is the command the projection's claim of being rebuildable rests on.
/// It runs the same statements the write path runs, so a rebuild cannot drift
/// from what the writes mean.
pub(crate) async fn rebuild(pool: &sqlx::PgPool, task_id: Option<&str>) -> Result<u64, SFError> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|e: sqlx::Error| SFError::Database(e.to_string()))?;
    // 先投影再撤回：两半合起来才是「投影恰好是账本上还活着的那批任务」。
    // 只跑前半条，一个已经走到终态、却被某个旧写入留了行的任务会在重建之后
    // 继续待在派发要锁的那张表里。
    project(&mut tx, task_id).await?;
    sqlx::query(&unproject_sql())
        .bind(task_id)
        .execute(&mut *tx)
        .await
        .map_err(|e: sqlx::Error| SFError::Database(e.to_string()))?;
    let done: i64 = sqlx::query_scalar("SELECT count(*) FROM task_current")
        .fetch_one(&mut *tx)
        .await
        .map_err(|e: sqlx::Error| SFError::Database(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e: sqlx::Error| SFError::Database(e.to_string()))?;
    Ok(done as u64)
}

#[cfg(test)]
mod parameter_numbering {
    //! 一条 SQL 里参数的编号必须是 1..N 连续：`sqlx` 按位置绑定，服务器只会给
    //! **在语句里出现过的**参数推类型。缺号（例如给新增的三格留了 29/30/31，却
    //! 没有 23..28）时，服务器在准备阶段答「could not determine data type of
    //! parameter $26」——而这一条每次 `start_task` 都会走到（2026-11-28 现网实测：
    //! 部署之后 start_task 全部失败，就是这一处）。

    /// 语句里用到的参数号，按出现顺序去重。
    fn parameter_numbers(sql: &str) -> Vec<u32> {
        let mut out = Vec::new();
        let bytes = sql.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'$' {
                let mut j = i + 1;
                let mut n = 0u64;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    n = n * 10 + (bytes[j] - b'0') as u64;
                    j += 1;
                }
                if j > i + 1 && !out.contains(&(n as u32)) {
                    out.push(n as u32);
                }
                i = j;
                continue;
            }
            i += 1;
        }
        out
    }

    #[test]
    fn the_definition_comparison_numbers_its_parameters_without_gaps() {
        let source = include_str!("task_ledger.rs");
        let start = source
            .find("SELECT COALESCE(MAX(rev), 0),")
            .expect("同版定义的比较语句搬走了：这条判据要跟着它");
        let end = source[start..]
            .find("\"#,")
            .map(|offset| start + offset)
            .expect("比较语句的收尾变了");
        let sql = &source[start..end];
        let mut used = parameter_numbers(sql);
        used.sort_unstable();
        let max = *used.iter().max().expect("比较语句里一个参数都没有");
        let expected: Vec<u32> = (1..=max).collect();
        assert_eq!(
            used, expected,
            "参数编号缺号：sqlx 按位置绑定，服务器只给语句里出现过的参数推类型"
        );
    }

    #[test]
    fn the_scanner_sees_a_deliberate_gap() {
        assert_eq!(parameter_numbers("WHERE a = $1 AND b = $3"), vec![1, 3]);
    }
}

#[cfg(test)]
mod watermark_tests {
    use super::*;

    /// 写路径的增量投影只折水位之后的转移：模板里必须带这个界，去掉它这一条就退回全量，
    /// 而全量在长账本上会把每次写都变成一次整本重放。
    #[test]
    fn the_incremental_projection_folds_only_after_its_watermark() {
        let sql = project_sql();
        assert!(
            sql.contains("seq > $2"),
            "增量投影的 SQL 里没有水位界：{sql}"
        );
        let source = include_str!("task_ledger.rs");
        assert!(source.contains("SELECT as_of_seq FROM task_current"));
    }

    /// 侧表的行来自输入的哪一种形状：数组全量、老单数一行、两边都没有就是零行。
    /// 只看复数会把现网那 15 个只带单数的定义行读成「没有交接」——账本那一侧的
    /// pending 就一条也对不上，而读的人看到的是「挂空」。
    #[test]
    fn the_side_table_rows_come_from_the_plural_list_or_the_old_single_one() {
        let one = serde_json::json!({"kind": "criterion", "scope": "a.rs", "literal": "L1"});
        let two = serde_json::json!({"kind": "capability", "scope": "b.rs", "literal": "L2"});

        let plural = serde_json::json!({(cog_core::INPUT_CHANGE_IDENTITIES): [one, two]});
        assert_eq!(
            handover_identities(&plural),
            vec![
                ("criterion".into(), "a.rs".into(), "L1".into()),
                ("capability".into(), "b.rs".into(), "L2".into()),
            ],
            "复数数组的每一行都要按顺序落成侧表的一行"
        );

        let single = serde_json::json!({(cog_core::INPUT_CHANGE_IDENTITY): {
            "kind": "criterion", "scope": "a.rs", "literal": "L1"
        }});
        assert_eq!(
            handover_identities(&single),
            vec![("criterion".into(), "a.rs".into(), "L1".into())],
            "只有老单数形状时也要落一行，不能读成没有交接"
        );

        assert!(handover_identities(&serde_json::json!({"goal": "x"})).is_empty());
    }
}
