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
//!     `task->>'event_id'` returned zero rows without an error and was read as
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

use cog_core::contract::outcome::FailureCause;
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
    // db-column: task_ledger_fold.declared_duration_seconds — not-a-bound — 读视图复制的任务声明时长（输入，不是我们设的界）
    // db-column: task_ledger_read.declared_duration_seconds — not-a-bound — 兼容读视图复制的任务声明时长（输入，不是我们设的界）
    // db-column: task_ledger_cache.declared_duration_seconds — not-a-bound — 兼容读视图复制的任务声明时长（输入，不是我们设的界）
    // db-column: task_definition_read.declared_duration_seconds — not-a-bound — 任务自己声明的时长（输入，不是我们设的界）
    pub declared_duration_seconds: i64,
    pub blocked_by: Vec<String>,
    pub agent_id: Option<String>,
    pub event_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub sink_task_id: Option<String>,
    pub face_id: Option<String>,
    pub venue: Option<String>,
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
    pub failure_payer: Option<String>,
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
            failure_payer: self
                .failure_payer
                .as_deref()
                .and_then(FailureCause::from_name),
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
            event_id: self.event_id,
            parent_task_id: self.parent_task_id,
            sink_task_id: self.sink_task_id,
            face_id: self.face_id,
            venue: self.venue,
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
/// The rows come from the event stream folded inline as `task_ledger_fold`, a non-materialized set-based query
/// over the event-stream read views (one row per task). `filter` narrows that set
/// before the reverse `blocked_by` edges are aggregated, so a filtered read
/// computes `blocks` over the same rows it returned; `outer` runs last like an
/// ordinary WHERE.
pub(crate) fn ledger_sql(inner: &str, outer: &str) -> String {
    const INLINE_CTES: &str = r#"def_heads(task_id, rev, at) AS (
    (SELECT task_id, COALESCE(task_rev, 1::bigint), at
       FROM cogneva_event
      WHERE kind IN ('task_defined', 'task.defined') AND task_id IS NOT NULL
      ORDER BY task_id, COALESCE(task_rev, 1::bigint) DESC, at DESC
      LIMIT 1)
  UNION ALL
    SELECT n.task_id, n.rev, n.at
      FROM def_heads h
      CROSS JOIN LATERAL (
        SELECT task_id, COALESCE(task_rev, 1::bigint) rev, at
          FROM cogneva_event
         WHERE kind IN ('task_defined', 'task.defined') AND task_id IS NOT NULL AND task_id > h.task_id
         ORDER BY task_id, COALESCE(task_rev, 1::bigint) DESC, at DESC
         LIMIT 1
      ) n
     WHERE h.task_id IS NOT NULL
),
tr_heads(task_id, to_state, at, not_before, failure_payer, event_seq) AS (
    (SELECT task_id, to_state, at, not_before, failure_payer, event_seq
       FROM task_transition_latest
      ORDER BY task_id, task_seq DESC, event_seq DESC
      LIMIT 1)
  UNION ALL
    SELECT n.task_id, n.to_state, n.at, n.not_before, n.failure_payer, n.event_seq
      FROM tr_heads h
      CROSS JOIN LATERAL (
        SELECT task_id, to_state, at, not_before, failure_payer, event_seq
          FROM task_transition_latest
         WHERE task_id > h.task_id
         ORDER BY task_id, task_seq DESC, event_seq DESC
         LIMIT 1
      ) n
     WHERE h.task_id IS NOT NULL
),
attempt_facts AS (
    SELECT e.task_id, (e.attr_attempt_no)::integer AS attempt_no,
           e.seq AS event_seq, e.event_id,
           e.attr_started_at AS started_at,
           e.attr_agent_id AS agent_id,
           e.attr_result AS result,
           e.attr_error_code AS error_code,
           e.attr_error_text AS error_text
      FROM cogneva_event e
     WHERE e.kind = 'task.attempted' AND e.task_id IS NOT NULL
),
attempt_rows AS (
    SELECT task_id, attempt_no,
           (array_agg(NULLIF(started_at, '')::timestamptz ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(started_at, '') IS NOT NULL))[1] AS started_at,
           (array_agg(NULLIF(agent_id, '') ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(agent_id, '') IS NOT NULL))[1] AS agent_id,
           (array_agg(NULLIF(result, '') ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(result, '') IS NOT NULL))[1] AS result,
           (array_agg(NULLIF(error_code, '') ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(error_code, '') IS NOT NULL))[1] AS error_code,
           (array_agg(NULLIF(error_text, '') ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(error_text, '') IS NOT NULL))[1] AS error_text
      FROM attempt_facts
     WHERE task_id IS NOT NULL AND attempt_no IS NOT NULL
     GROUP BY task_id, attempt_no
),
attempts AS (
    SELECT DISTINCT ON (task_id)
           task_id, attempt_no, started_at, agent_id, result, error_code, error_text
      FROM attempt_rows
     ORDER BY task_id, attempt_no DESC
),
task_ledger_fold AS (
SELECT
    d."workspace_id", d."task_id", d."kind", d."input", d."terminal", d."now", d."gap",
    d."design_docs", d."created_at", d."priority", d."max_retries", d."declared_duration_seconds",
    d."blocked_by", d."agent_id", d."event_id", d."parent_task_id", d."sink_task_id", d."face_id",
    d."venue", d."submitted_by", d."planner_verified",
    d."planner_version", d."planner_note", d."planner_source", d."planner_confidence", d."planner_at",
    th."to_state", th."at" AS "state_at", th."not_before",
    a."started_at", l."lease_owner", l."lease_expires_at",
    GREATEST(COALESCE(a."attempt_no", 0) - 1, 0) AS "retry_count",
    a."error_code", a."error_text", a."agent_id" AS "attempt_agent",
    a."result" AS "attempt_result", th."failure_payer"
FROM def_heads dh
JOIN LATERAL (
    SELECT * FROM task_definition_read d0
     WHERE d0.task_id = dh.task_id AND d0.rev = dh.rev AND d0.at = dh.at
     LIMIT 1
) d ON TRUE
JOIN tr_heads th ON th.task_id = dh.task_id
LEFT JOIN attempts a ON a.task_id = dh.task_id
LEFT JOIN LATERAL (
    SELECT NULLIF(le.attr_owner, '') AS "lease_owner",
           NULLIF(le.attr_expires_at, '')::timestamptz AS "lease_expires_at"
      FROM cogneva_event le
     WHERE le.task_id = dh.task_id AND th."to_state" = 'running'
       AND le.kind IN ('task', 'task.leased') AND le.step = 'leased'
     ORDER BY le.seq DESC, le.at DESC, le.event_id DESC
     LIMIT 1
) l ON TRUE
),
"#;
    ledger_sql_with_ctes(
        Some(INLINE_CTES),
        &format!("SELECT * FROM task_ledger_fold WHERE {inner}"),
        outer,
    )
}

/// One task's ledger row, folded from that task's own event-stream rows.
/// Binds `$1` as the workspace and `$2` as the task id, like [`ledger_sql`].
pub(crate) fn ledger_row_sql(outer: &str) -> String {
    ledger_sql_from_filtered(
        "SELECT * FROM task_ledger_fold_row($2) WHERE workspace_id = $1",
        outer,
    )
}

/// A named set of ledger rows, folded one task at a time.
/// Binds `$1` as the workspace and `$2` as the task id array.
pub(crate) fn ledger_rows_sql(outer: &str) -> String {
    ledger_sql_from_filtered(
        "SELECT r.* FROM unnest($2::text[]) AS id CROSS JOIN LATERAL task_ledger_fold_row(id) r WHERE r.workspace_id = $1",
        outer,
    )
}

fn ledger_sql_from_filtered(filtered: &str, outer: &str) -> String {
    ledger_sql_with_ctes(None, filtered, outer)
}

fn ledger_sql_with_ctes(inline_ctes: Option<&str>, filtered: &str, outer: &str) -> String {
    let outer = if outer.trim().is_empty() {
        String::new()
    } else {
        format!(" WHERE {outer}")
    };
    let with = match inline_ctes {
        Some(ctes) => format!("WITH RECURSIVE\n{ctes}"),
        None => "WITH\n".to_string(),
    };
    format!(
        r#"
{with}filtered AS (
    {filtered}
), blocking AS (
    -- 「谁被谁挡」对整批算一次。从前它是逐行一个 LATERAL 子查询，每一行都去扫
    -- 一遍全部定义（`blocked_by @> ARRAY[这一行]`），是任务数的平方：现网一千多个
    -- 任务时这条读要十秒，而读它的是调度器的主循环——一轮十秒，它就再也挤不出余量
    -- 干活。一次 unnest + 分组是同一句话，代价是线性的。
    SELECT unnest(x.blocked_by) AS blocked_task,
           array_agg(x.task_id ORDER BY x.task_id) AS blocks
      FROM filtered x
     WHERE cardinality(x.blocked_by) > 0
     GROUP BY 1
)
SELECT t.workspace_id       AS workspace_id,
       t.task_id            AS task_id,
       t.kind               AS kind,
       t.input              AS input,
       t.terminal           AS terminal,
       t.now                AS now,
       t.gap                AS gap,
       t.design_docs        AS design_docs,
       t.created_at         AS created_at,
       t.priority           AS priority,
       t.max_retries        AS max_retries,
       t.declared_duration_seconds    AS declared_duration_seconds,
       t.blocked_by         AS blocked_by,
       t.agent_id           AS agent_id,
       t.event_id            AS event_id,
       t.parent_task_id     AS parent_task_id,
       t.sink_task_id       AS sink_task_id,
       t.face_id            AS face_id,
       t.venue              AS venue,
       t.submitted_by       AS submitted_by,
       t.planner_verified   AS planner_verified,
       t.planner_version    AS planner_version,
       t.planner_note       AS planner_note,
       t.planner_source     AS planner_source,
       t.planner_confidence AS planner_confidence,
       t.planner_at         AS planner_at,
       t.to_state           AS to_state,
       t.state_at           AS state_at,
       t.not_before         AS not_before,
       t.started_at         AS started_at,
       t.lease_owner        AS lease_owner,
       t.lease_expires_at   AS lease_expires_at,
       t.retry_count        AS retry_count,
       t.error_code         AS error_code,
       t.error_text         AS error_text,
       t.attempt_agent      AS attempt_agent,
       t.attempt_result     AS attempt_result,
       t.failure_payer      AS failure_payer,
       COALESCE(b.blocks, '{{}}'::text[]) AS blocks
  FROM filtered t
  LEFT JOIN blocking b ON b.blocked_task = t.task_id{outer}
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
          FROM task_definition_read
         WHERE blocked_by @> ARRAY[$2]
         ORDER BY task_id, rev DESC) x
 WHERE x.workspace_id = $1
 ORDER BY x.task_id
"#;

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
    let mut lifted = task.clone();
    // Postgres timestamptz 只有微秒精度：事件里的时间戳由 JSON 文本转回去时会
    // 四舍五入到微秒，而 Rust 绑定会把纳秒截掉。先把定义里的时间戳对齐到微秒，
    // 同一份任务重写时才不会被判成不同的一版。
    fn micros(t: chrono::DateTime<Utc>) -> chrono::DateTime<Utc> {
        chrono::DateTime::from_timestamp_micros(t.timestamp_micros()).unwrap_or(t)
    }
    lifted.created_at = micros(lifted.created_at);
    if let Some(meta) = lifted.action_planner_meta.as_mut() {
        if let Some(ts) = meta.timestamp {
            meta.timestamp = Some(micros(ts));
        }
    }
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
                   AND kind = $3 AND NULLIF(input, '')::jsonb = $4::jsonb AND created_at = $5
                   AND priority = $6 AND max_retries = $7
                   AND declared_duration_seconds = $8
                   AND blocked_by = $9
                   AND agent_id IS NOT DISTINCT FROM $10
                   AND event_id IS NOT DISTINCT FROM $11
                   AND parent_task_id IS NOT DISTINCT FROM $12
                   AND sink_task_id IS NOT DISTINCT FROM $13
                   AND face_id IS NOT DISTINCT FROM $14
                   AND venue IS NOT DISTINCT FROM $15
                   AND submitted_by IS NOT DISTINCT FROM $16
                   AND planner_verified IS NOT DISTINCT FROM $17
                   AND planner_source IS NOT DISTINCT FROM $18
                   AND planner_version IS NOT DISTINCT FROM $19
                   AND planner_note IS NOT DISTINCT FROM $20
                   AND planner_confidence IS NOT DISTINCT FROM $21
                   AND planner_at IS NOT DISTINCT FROM $22
                   AND terminal = $23 AND now = $24 AND gap = $25
                   AND design_docs::jsonb = $26::jsonb
               ), FALSE)
          FROM task_definition_read
         WHERE task_id = $1 AND rev = (SELECT MAX(rev) FROM task_definition_read WHERE task_id = $1)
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
    .bind(&task.blocked_by)
    .bind(&task.agent_id)
    .bind(&task.event_id)
    .bind(&task.parent_task_id)
    .bind(&task.sink_task_id)
    .bind(&task.face_id)
    .bind(&task.venue)
    .bind(&task.submitted_by)
    .bind(task.action_planner_meta.as_ref().map(|m| m.verified))
    .bind(task.action_planner_meta.as_ref().and_then(|m| {
        m.source.as_ref().map(|s| match s {
            cog_core::ActionPlannerSource::UserProvided => "user_provided",
            cog_core::ActionPlannerSource::Optimized => "optimized",
            cog_core::ActionPlannerSource::Decomposed => "decomposed",
        })
    }))
    .bind(
        task.action_planner_meta
            .as_ref()
            .and_then(|m| m.version.as_deref()),
    )
    .bind(
        task.action_planner_meta
            .as_ref()
            .and_then(|m| m.note.as_deref()),
    )
    .bind(task.action_planner_meta.as_ref().and_then(|m| m.confidence))
    .bind(task.action_planner_meta.as_ref().and_then(|m| m.timestamp))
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

    // 旧定义上已有终态、这一版却把它换了字：换终态只有一条合法路——先追加
    // 带理由的 `task.terminal_revised` 事实。就地写一版新 `task.defined` 会把
    // 旧判据悄悄抹掉，历史里再也读不出为什么换。
    if rev > 0 {
        let previous_terminal: Option<String> = sqlx::query_scalar(
            "SELECT terminal FROM task_definition_read \
              WHERE task_id = $1 ORDER BY rev DESC LIMIT 1",
        )
        .bind(&task.id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
        if let Some(previous) = previous_terminal.filter(|t| !t.trim().is_empty()) {
            if previous != task.terminal {
                let revisions: Vec<String> = sqlx::query_scalar(
                    "SELECT attributes FROM cogneva_event \
                      WHERE task_id = $1 \
                        AND kind IN ('task', 'task.terminal_revised') \
                        AND step = 'terminal_revised'",
                )
                .bind(&task.id)
                .fetch_all(&mut *conn)
                .await
                .map_err(|e| SFError::Database(e.to_string()))?;
                let revised = revisions.iter().any(|raw| {
                    serde_json::from_str::<serde_json::Value>(raw)
                        .ok()
                        .is_some_and(|value| {
                            value.get("previous").and_then(|v| v.as_str())
                                == Some(previous.as_str())
                                && value.get("terminal").and_then(|v| v.as_str())
                                    == Some(task.terminal.as_str())
                                && value
                                    .get("reason")
                                    .and_then(|v| v.as_str())
                                    .is_some_and(|reason| !reason.trim().is_empty())
                        })
                });
                if !revised {
                    return Err(SFError::Validation(format!(
                        "task {} changed its terminal without a matching task.terminal_revised fact carrying a reason",
                        task.id
                    )));
                }
            }
        }
    }

    let at = chrono::Utc::now();
    // 定义也是流上的一条事实，同一事务里写，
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
    // A planner-derived task may cite its triage fact only by `task_id` on the
    // triage event itself (the batch call writes the fact before the sub-task
    // definition exists). Walk that edge too so every task definition that has
    // a triage fact reaches it.
    if intent.is_none() {
        intent = sqlx::query_scalar::<_, String>(
            "SELECT event_id FROM cogneva_event \
              WHERE kind = 'intent_triaged' AND task_id = $1 \
              ORDER BY at DESC, event_id DESC LIMIT 1",
        )
        .bind(&task.id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?
        .filter(|id| !id.trim().is_empty());
    }
    if intent.is_none() {
        if let Some(parent) = task.parent_task_id.as_deref().filter(|id| !id.is_empty()) {
            intent = sqlx::query_scalar::<_, Option<String>>(
                "SELECT (input::jsonb)->>'intent_id' FROM task_definition_read \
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
    if fields.kind != "task.defined" && fields.kind != "task_defined" {
        return Err(SFError::Validation(format!(
            "relay expected task.defined, got {}",
            fields.kind
        )));
    }
    // 老节点的 outbox 可能仍带旧 kind；落库按新写入口统一成 task.defined。
    let mut normalized = fields.clone();
    if normalized.kind == "task_defined" {
        normalized.kind = "task.defined".to_string();
    }
    let fact: cog_core::types::task::TaskDefinedFact = serde_json::from_str(&fields.attributes)?;
    let workspace = fields
        .workspace
        .as_deref()
        .filter(|workspace| !workspace.trim().is_empty())
        .ok_or_else(|| {
            SFError::Validation("a relayed task.defined needs its workspace".to_string())
        })?;
    if fact.rev <= 0 {
        return Err(SFError::Validation(format!(
            "task.defined for {} has revision {}; only positive revisions are facts",
            fact.task.id, fact.rev
        )));
    }
    if fields.task_id.as_deref() != Some(fact.task.id.as_str()) {
        return Err(SFError::Validation(format!(
            "task.defined envelope names {:?}, payload names {}",
            fields.task_id, fact.task.id
        )));
    }

    // The outbox may have been replayed after a crash between the database
    // commit and the cursor write. `append_on`'s identity slot makes the replay
    // idempotent; the workspace lock serialises two relays.
    lock_workspace(conn, workspace).await?;
    super::event_log::append_on(conn, &normalized).await
}

/// 一条定义行的输入里带着的交接身份，按侧表的行序给出。
///
/// 复数 `change_identities` 是一次交接携带的**全部**身份；单数 `change_identity`
/// 是更老的写者留下的形状，两边并列时它是数组的第一行。所以先看数组，没有数组
/// 再看单数——只看复数会把老形状读成「没有交接」（现网 15 个存量），而账本那一
/// 侧一直认得出它们。
#[cfg(test)]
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

/// 从事件流读取定义账的行数：定义没有物理投影表可重建，`task_definition_read`
/// 就是从唯一正本折出来的读模型。
pub(crate) async fn rebuild_definitions(
    conn: &mut PgConnection,
    task_id: Option<&str>,
) -> Result<u64, SFError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM task_definition_read \
          WHERE ($1::text IS NULL OR task_id = $1)",
    )
    .bind(task_id)
    .fetch_one(&mut *conn)
    .await
    .map_err(|e| SFError::Database(e.to_string()))?;
    Ok(count.max(0) as u64)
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
    pub failure_payer: Option<FailureCause>,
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
    let seq: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(seq), 0) + 1 FROM task_transition_read WHERE task_id = $1",
    )
    .bind(move_.task_id)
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
            detail: move_.detail.map(str::to_string),
            not_before: move_.not_before,
            failure_payer: move_.failure_payer,
        });
    // 唯一写口在事务路径上的形态：同一条 SQL、同一份信封检查，只是不另开连接。
    let fields = payload.envelope(&event_id, "storage", chrono::Utc::now());
    super::event_log::append_on(conn, &fields).await?;

    Ok(seq)
}

/// Append one completion-review verdict fact inside the caller's transaction.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn append_completion_reviewed(
    conn: &mut PgConnection,
    workspace_id: &str,
    task_id: &str,
    actor: &str,
    ok: bool,
    reason: &str,
    terminal_sha256: &str,
    change_fingerprint: Option<&str>,
    items: Vec<cog_core::types::task::CompletionReviewItem>,
    verdict: &serde_json::Value,
) -> Result<(), SFError> {
    let fact = cog_core::types::task::CompletionReviewedFact {
        ok,
        reason: reason.to_string(),
        terminal_sha256: terminal_sha256.to_string(),
        change_fingerprint: change_fingerprint.map(str::to_string),
        items,
        verdict: verdict.clone(),
        task_id: task_id.to_string(),
        workspace_id: workspace_id.to_string(),
        actor: actor.to_string(),
    };
    let key = fact.idempotency_key();
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("task.completion_reviewed:{key}").as_bytes());
    let event_id: String = digest
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<String>()
        .chars()
        .take(26)
        .collect();
    let payload = cog_core::EventPayload::TaskCompletionReviewed(fact);
    let fields = payload.envelope(&event_id, "storage", chrono::Utc::now());
    super::event_log::append_on(conn, &fields).await
}

/// 一条定义事件的 id：由「任务身份＋第几版」哈希出 26 位。
///
/// 与转移同一条派生法：同一个任务的第 N 版定义重放得到同一个主键；不同版不会
/// 撞——任务 id 很长时直接截断会把版本号截掉，所以用哈希。
fn definition_event_id(task_id: &str, rev: i64) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("task.defined:{task_id}:{rev}").as_bytes());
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
    let digest = Sha256::digest(format!("task.transitioned:{task_id}:{seq}").as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02X}")).collect();
    hex.chars().take(26).collect()
}

/// 一条尝试事实的 id：由任务、尝试序号与 phase 哈希出 26 位。
fn attempt_event_id(task_id: &str, attempt_no: i32, phase: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest =
        Sha256::digest(format!("task.attempted:{task_id}:{attempt_no}:{phase}").as_bytes());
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
          WHERE kind IN ('task', 'task.leased') AND step = 'leased' AND task_id = $1 \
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

/// 一条租约事件的 id：由任务、持有者与到期时刻哈希出 26 位。
///
/// 续租是同一持有者把到期时刻往后挪，因而也要成为一条新的 `task.leased`
/// 事实；把到期时刻放进 id 才不会与上一次租约撞主键。
pub(crate) fn lease_event_id(task_id: &str, owner: &str, expires_at: DateTime<Utc>) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(
        format!(
            "task.leased:{task_id}:{owner}:{}",
            expires_at.timestamp_millis()
        )
        .as_bytes(),
    );
    let hex: String = digest.iter().map(|b| format!("{b:02X}")).collect();
    hex.chars().take(26).collect()
}

/// 记下一条租约事实（接活或续租）。同一持有者同一到期时刻重放不会写第二条。
pub(crate) async fn record_lease_event(
    conn: &mut PgConnection,
    task_id: &str,
    owner: &str,
    expires_at: DateTime<Utc>,
    actor: &str,
) -> Result<(), SFError> {
    if owner.trim().is_empty() {
        return Ok(());
    }
    let payload = cog_core::EventPayload::TaskLeased(cog_core::types::task::TaskLeasedFact {
        task_id: task_id.to_string(),
        owner: owner.to_string(),
        expires_at,
        actor: actor.to_string(),
    });
    let fields = payload.envelope(
        &lease_event_id(task_id, owner, expires_at),
        "storage",
        chrono::Utc::now(),
    );
    super::event_log::append_on(conn, &fields).await
}

/// The state the last transition left the task in, if the task has one.
pub(crate) async fn current_state(
    conn: &mut PgConnection,
    task_id: &str,
) -> Result<Option<TaskStatus>, SFError> {
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT to_state FROM task_transition_read WHERE task_id = $1 ORDER BY seq DESC LIMIT 1",
    )
    .bind(task_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|e| SFError::Database(e.to_string()))?;
    Ok(row.and_then(|(s,)| TaskStatus::parse(&s)))
}

/// Open the attempt a move into `running` starts.
///
/// 尝试也落在事件流上：`task.attempted` 的 `started` 事实带尝试号、开始时刻、
/// 座位持有者、职务与工号；结束事实由 [`close_attempt`] / [`record_failed_attempt`]
/// 追加，读视图按 `(task_id, attempt_no)` 把两条事实折成一行。
pub(crate) async fn open_attempt(
    conn: &mut PgConnection,
    task_id: &str,
    owner: Option<&str>,
    person: Option<&str>,
) -> Result<i32, SFError> {
    let role = owner.and_then(|owner| cog_core::role_of_seat(task_id, owner));
    let max: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX((attr_attempt_no)::integer), 0) \
           FROM cogneva_event \
          WHERE kind = 'task.attempted' AND task_id = $1",
    )
    .bind(task_id)
    .fetch_one(&mut *conn)
    .await
    .map_err(|e| SFError::Database(e.to_string()))?;
    let attempt_no = max + 1;
    let now = chrono::Utc::now();
    let fact = cog_core::types::task::TaskAttemptedFact {
        phase: "started".into(),
        attempt_no,
        started_at: Some(now),
        ended_at: None,
        owner: owner.map(str::to_string),
        agent_id: None,
        outcome: None,
        error_code: None,
        error_text: None,
        result: None,
        role: role.map(str::to_string),
        person: person.map(str::to_string),
        task_id: task_id.to_string(),
    };
    append_attempt_fact(conn, &fact, now).await?;
    Ok(attempt_no)
}

async fn append_attempt_fact(
    conn: &mut PgConnection,
    fact: &cog_core::types::task::TaskAttemptedFact,
    at: DateTime<Utc>,
) -> Result<(), SFError> {
    let event_id = attempt_event_id(&fact.task_id, fact.attempt_no, &fact.phase);
    let payload = cog_core::EventPayload::TaskAttempted(fact.clone());
    let fields = payload.envelope(&event_id, "storage", at);
    super::event_log::append_on(conn, &fields).await
}

/// Latest attempt row for one task, folded inline from `task.attempted`.
const LATEST_ATTEMPT_SQL: &str = r#"
WITH attempt_facts AS (
    SELECT (attr_attempt_no)::integer AS attempt_no,
           seq AS event_seq, event_id,
           attr_started_at AS started_at,
           attr_owner AS owner,
           attr_role AS role,
           attr_person AS person,
           attr_ended_at AS ended_at
      FROM cogneva_event
     WHERE kind = 'task.attempted' AND task_id = $1
),
folded AS (
    SELECT attempt_no,
           (array_agg(NULLIF(started_at, '')::timestamptz ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(started_at, '') IS NOT NULL))[1] AS started_at,
           (array_agg(NULLIF(owner, '') ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(owner, '') IS NOT NULL))[1] AS owner,
           (array_agg(NULLIF(role, '') ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(role, '') IS NOT NULL))[1] AS role,
           (array_agg(NULLIF(person, '') ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(person, '') IS NOT NULL))[1] AS person,
           (array_agg(NULLIF(ended_at, '')::timestamptz ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(ended_at, '') IS NOT NULL))[1] AS ended_at
      FROM attempt_facts
     WHERE attempt_no IS NOT NULL
     GROUP BY attempt_no
)
SELECT attempt_no, started_at, owner, role, person, ended_at
  FROM folded
 ORDER BY attempt_no DESC
  LIMIT 1
"#;

/// Close the attempt that is still open, if there is one.
///
/// 结束事实与开始事实同一条流、同一个尝试号；`outcome` 是任务转入的状态，
/// 结果正文按 JSON 文本落进载荷，读面不必回查转移表。
pub(crate) async fn close_attempt(
    conn: &mut PgConnection,
    task_id: &str,
    outcome: TaskStatus,
    error_code: Option<&str>,
    error_text: Option<&str>,
    result: Option<&serde_json::Value>,
    agent_id: Option<&str>,
) -> Result<(), SFError> {
    type Row = (
        i32,
        Option<DateTime<Utc>>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<DateTime<Utc>>,
    );
    let latest: Option<Row> = sqlx::query_as(LATEST_ATTEMPT_SQL)
        .bind(task_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    let Some((attempt_no, started_at, owner, role, person, ended_at)) = latest else {
        return Ok(());
    };
    if ended_at.is_some() {
        return Ok(());
    }
    let now = chrono::Utc::now();
    let result = match result {
        Some(value) => Some(serde_json::to_string(value)?),
        None => None,
    };
    let fact = cog_core::types::task::TaskAttemptedFact {
        phase: "ended".into(),
        attempt_no,
        started_at,
        ended_at: Some(now),
        owner,
        agent_id: agent_id.map(str::to_string),
        outcome: Some(outcome.as_str().to_string()),
        error_code: error_code.map(str::to_string),
        error_text: error_text.map(str::to_string),
        result,
        role,
        person,
        task_id: task_id.to_string(),
    };
    append_attempt_fact(conn, &fact, now).await
}

/// Record a failure as a closed attempt without starting the next one.
///
/// Used by the retry path: an open attempt ends with the error; when no
/// attempt was open, the failure is still a fact about the task, so a closed
/// attempt of its own is appended rather than disappearing.
pub(crate) async fn record_failed_attempt(
    conn: &mut PgConnection,
    task_id: &str,
    error_code: Option<&str>,
    error_text: &str,
) -> Result<(), SFError> {
    type Row = (
        i32,
        Option<DateTime<Utc>>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<DateTime<Utc>>,
    );
    let latest: Option<Row> = sqlx::query_as(LATEST_ATTEMPT_SQL)
        .bind(task_id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    let now = chrono::Utc::now();
    let (attempt_no, started_at, owner, role, person) = match latest {
        Some((no, started, owner, role, person, None)) => (no, started, owner, role, person),
        Some((no, ..)) => (no + 1, Some(now), None, None, None),
        None => (1, Some(now), None, None, None),
    };
    let fact = cog_core::types::task::TaskAttemptedFact {
        phase: "ended".into(),
        attempt_no,
        started_at,
        ended_at: Some(now),
        owner,
        agent_id: None,
        outcome: Some(TaskStatus::Failed.as_str().to_string()),
        error_code: error_code.map(str::to_string),
        error_text: Some(error_text.to_string()),
        result: None,
        role,
        person,
        task_id: task_id.to_string(),
    };
    append_attempt_fact(conn, &fact, now).await
}

/// 读视图已经取代物理投影：`task_current_read` 直接从事件流折叠。
pub(crate) async fn project(conn: &mut PgConnection, task_id: Option<&str>) -> Result<(), SFError> {
    let _ = (conn, task_id);
    Ok(())
}

/// 增量投影退场：当前状态由 `task_current_read` 从事件流折叠。
pub(crate) async fn project_incremental(
    conn: &mut PgConnection,
    task_id: &str,
) -> Result<(), SFError> {
    let _ = (conn, task_id);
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
    write_task_as(tx, workspace_id, task, "store", "set_task", None).await
}

/// 同 [`write_task`]，但转移的 actor、cause 与 detail 由调用方给出（例如编辑改完
/// 验证的唯一收口写者）。定义修订、转移与尝试关闭仍在同一事务里。
pub(crate) async fn write_task_as(
    tx: &mut PgConnection,
    workspace_id: &str,
    task: &Task,
    actor: &str,
    cause: &str,
    detail: Option<&str>,
) -> Result<(), SFError> {
    lock_workspace(tx, workspace_id).await?;
    save_definition(tx, workspace_id, task).await?;

    let current = current_state(tx, &task.id).await?;
    if current != Some(task.status) {
        match (current, task.status) {
            (_, TaskStatus::Running) => {
                open_attempt(tx, &task.id, task.lease_owner.as_deref(), None).await?;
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
                actor,
                cause,
                detail,
                not_before: task.retry_not_before,
                failure_payer: task.failure_payer,
            },
        )
        .await?;
    }

    if task.status == TaskStatus::Running {
        if let Some(owner) = task.lease_owner.as_deref() {
            record_lease_event(
                tx,
                &task.id,
                owner,
                task.lease_expires_at.unwrap_or_else(chrono::Utc::now),
                "store",
            )
            .await?;
        }
    }

    project(tx, Some(&task.id)).await?;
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
    let done: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM task_current_read WHERE ($1::text IS NULL OR task_id = $1)",
    )
    .bind(task_id)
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

    /// 任务写入只追加事件；读模型全部来自事件流上的 *_read 视图，
    /// 写路径里不能再出现任何物理投影表的 INSERT。
    #[test]
    fn task_writes_do_not_target_physical_projection_tables() {
        let source = include_str!("task_ledger.rs");
        for table in [
            "task_defined",
            "task_current",
            "task_transition",
            "task_attempt",
            "task_change_identity",
            "task_design_docs",
        ] {
            let needle = format!("INSERT {} {}", "INTO", table);
            assert!(
                !source.contains(&needle),
                "任务写入仍然直接写物理投影表：{needle}"
            );
        }
        assert!(source.contains("FROM task_transition_read"));
        assert!(source.contains("FROM cogneva_event"));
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

    #[test]
    fn single_task_reads_fold_only_that_task_instead_of_the_whole_ledger() {
        let one = ledger_row_sql("");
        assert!(
            one.contains("task_ledger_fold_row($2)"),
            "single-task read must use the per-task fold: {one}"
        );
        assert!(
            !one.contains("SELECT * FROM task_ledger_fold_v2 WHERE"),
            "single-task read must not scan the whole ledger view: {one}"
        );
        let many = ledger_rows_sql("");
        assert!(many.contains("unnest($2::text[])"));
        assert!(many.contains("task_ledger_fold_row(id)"));
        assert!(!many.contains("SELECT * FROM task_ledger_fold_v2 WHERE"));
    }
}
