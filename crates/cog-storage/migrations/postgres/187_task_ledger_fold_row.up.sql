-- 186: Answer a single-task ledger read from that task's own event-stream
-- rows instead of folding every task first and filtering afterwards. The
-- full ledger view stays for workspace lists; single-task reads were scanning
-- all tasks and stalled the pool under concurrent metadata reads.
--
-- Create the transition view only when it is absent: a running replica of the
-- new image reads it, and CREATE OR REPLACE VIEW takes an exclusive lock that
-- would wait behind those reads and stall the rolling migration.
DO $mig$
BEGIN
    IF to_regclass('public.task_transition_latest') IS NULL THEN
        EXECUTE $view$
CREATE VIEW "task_transition_latest" AS
SELECT task_id,
       COALESCE(NULLIF(attributes::jsonb ->> 'seq', '')::bigint,
                NULLIF(substring(idempotency_key, '([0-9]+)$'), '')::bigint,
                seq) AS task_seq,
       at,
       seq AS event_seq,
       event_id,
       attributes::jsonb ->> 'to' AS to_state,
       NULLIF(attributes::jsonb ->> 'not_before', '')::timestamptz AS not_before,
       NULLIF(attributes::jsonb ->> 'failure_payer', '') AS failure_payer
  FROM cogneva_event
 WHERE kind IN ('task_transition', 'task.transitioned') AND task_id IS NOT NULL;
$view$;
    END IF;
END
$mig$;

CREATE OR REPLACE FUNCTION "task_ledger_fold_row"(p_task_id TEXT)
RETURNS TABLE (
    workspace_id TEXT, task_id TEXT, kind TEXT, input TEXT, terminal TEXT,
    now TEXT, gap TEXT, design_docs TEXT, created_at TIMESTAMPTZ,
    priority INTEGER, max_retries INTEGER, declared_duration_seconds BIGINT,
    blocked_by TEXT[], agent_id TEXT, event_id TEXT, parent_task_id TEXT,
    sink_task_id TEXT, face_id TEXT, venue TEXT, owner_unit TEXT,
    bound_by_handover_id TEXT, submitted_by TEXT, planner_verified BOOLEAN,
    planner_version TEXT, planner_note TEXT, planner_source TEXT,
    planner_confidence DOUBLE PRECISION, planner_at TIMESTAMPTZ,
    to_state TEXT, state_at TIMESTAMPTZ, not_before TIMESTAMPTZ,
    started_at TIMESTAMPTZ, lease_owner TEXT, lease_expires_at TIMESTAMPTZ,
    retry_count INTEGER, error_code TEXT, error_text TEXT,
    attempt_agent TEXT, attempt_result TEXT, failure_payer TEXT
)
LANGUAGE sql STABLE AS $$
WITH
def_heads(task_id, rev, at) AS (
    SELECT task_id, COALESCE(task_rev, 1::bigint), at
      FROM cogneva_event
     WHERE kind IN ('task_defined', 'task.defined') AND task_id = p_task_id
     ORDER BY COALESCE(task_rev, 1::bigint) DESC, at DESC
     LIMIT 1
),
tr_heads(task_id, seq_expr) AS (
    SELECT task_id,
           COALESCE(NULLIF(attributes::jsonb ->> 'seq', '')::bigint,
                    NULLIF(substring(idempotency_key, '([0-9]+)$'), '')::bigint,
                    seq)
      FROM cogneva_event
     WHERE kind IN ('task_transition', 'task.transitioned') AND task_id = p_task_id
     ORDER BY 2 DESC, seq DESC
     LIMIT 1
),
attempts AS (
    SELECT DISTINCT ON (task_id)
           task_id, attempt_no, started_at, agent_id, result, error_code, error_text
      FROM task_attempt_read
     WHERE task_id = p_task_id
     ORDER BY task_id, attempt_no DESC
)
SELECT
    d."workspace_id", d."task_id", d."kind", d."input", d."terminal", d."now", d."gap",
    d."design_docs", d."created_at", d."priority", d."max_retries", d."declared_duration_seconds",
    d."blocked_by", d."agent_id", d."event_id", d."parent_task_id", d."sink_task_id", d."face_id",
    d."venue", d."owner_unit", d."bound_by_handover_id", d."submitted_by", d."planner_verified",
    d."planner_version", d."planner_note", d."planner_source", d."planner_confidence", d."planner_at",
    t."to_state", t."at" AS "state_at", t."not_before",
    a."started_at", l."lease_owner", l."lease_expires_at",
    GREATEST(COALESCE(a."attempt_no", 0) - 1, 0) AS "retry_count",
    a."error_code", a."error_text", a."agent_id" AS "attempt_agent",
    a."result" AS "attempt_result", t."failure_payer"
FROM def_heads dh
JOIN LATERAL (
    SELECT * FROM task_definition_read d0
     WHERE d0.task_id = dh.task_id AND d0.rev = dh.rev AND d0.at = dh.at
     LIMIT 1
) d ON TRUE
JOIN tr_heads th ON th.task_id = dh.task_id
JOIN LATERAL (
    SELECT tr.* FROM task_transition_read tr
     WHERE tr.task_id = th.task_id AND tr.seq = th.seq_expr
     LIMIT 1
) t ON TRUE
LEFT JOIN attempts a ON a.task_id = dh.task_id
LEFT JOIN LATERAL (
    SELECT tl."lease_owner", tl."lease_expires_at"
      FROM task_leases tl
     WHERE tl.task_id = dh.task_id AND t."to_state" = 'running'
     ORDER BY tl.seq DESC, tl.at DESC, tl.event_id DESC
     LIMIT 1
) l ON TRUE
$$;
