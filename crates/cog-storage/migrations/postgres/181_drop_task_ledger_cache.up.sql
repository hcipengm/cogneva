-- 181: The wide ledger reads from the event-stream views; the materialized
-- task_ledger_cache table, its trigger and rebuild functions are gone. The
-- non-materialized view answers from the same task_definition_read /
-- task_transition_read / task_attempt_read / task_leases projections.

BEGIN;

DROP TRIGGER IF EXISTS "cogneva_event_task_ledger_cache_sync" ON "cogneva_event";
DROP FUNCTION IF EXISTS "rebuild_task_ledger_cache"();
DROP FUNCTION IF EXISTS "task_ledger_cache_recompute"(TEXT);
DROP FUNCTION IF EXISTS "task_ledger_cache_sync"();
DROP TABLE IF EXISTS "task_ledger_cache";
CREATE OR REPLACE FUNCTION "task_ledger_read_row"(p_task_id TEXT)
RETURNS TABLE ("workspace_id" TEXT, "task_id" TEXT, "kind" TEXT, "input" TEXT, "terminal" TEXT, "now" TEXT, "gap" TEXT, "design_docs" TEXT, "created_at" TIMESTAMPTZ, "priority" INTEGER, "max_retries" INTEGER, "declared_duration_seconds" BIGINT, "blocked_by" TEXT[], "agent_id" TEXT, "event_id" TEXT, "parent_task_id" TEXT, "sink_task_id" TEXT, "face_id" TEXT, "venue" TEXT, "owner_unit" TEXT, "bound_by_handover_id" TEXT, "submitted_by" TEXT, "planner_verified" BOOLEAN, "planner_version" TEXT, "planner_note" TEXT, "planner_source" TEXT, "planner_confidence" DOUBLE PRECISION, "planner_at" TIMESTAMPTZ, "to_state" TEXT, "state_at" TIMESTAMPTZ, "not_before" TIMESTAMPTZ, "started_at" TIMESTAMPTZ, "lease_owner" TEXT, "lease_expires_at" TIMESTAMPTZ, "retry_count" INTEGER, "error_code" TEXT, "error_text" TEXT, "attempt_agent" TEXT, "attempt_result" TEXT, "failure_payer" TEXT)
LANGUAGE sql STABLE AS $$
    SELECT
    d."workspace_id", d."task_id", d."kind", d."input", d."terminal", d."now", d."gap", d."design_docs", d."created_at", d."priority", d."max_retries", d."declared_duration_seconds", d."blocked_by", d."agent_id", d."event_id", d."parent_task_id", d."sink_task_id", d."face_id", d."venue", d."owner_unit", d."bound_by_handover_id", d."submitted_by", d."planner_verified", d."planner_version", d."planner_note", d."planner_source", d."planner_confidence", d."planner_at",
    t.to_state, t.at, t.not_before, a.started_at, l.lease_owner, l.lease_expires_at, GREATEST(COALESCE(a.attempt_no, 0) - 1, 0), a.error_code, a.error_text, a.agent_id, a.result, t.failure_payer
    FROM (
        SELECT * FROM task_definition_read d0
         WHERE d0.task_id = p_task_id
         ORDER BY d0.rev DESC, d0.at DESC
         LIMIT 1
    ) d
    JOIN LATERAL (
        SELECT tr.to_state, tr.at, tr.not_before, tr.failure_payer
          FROM task_transition_read tr
         WHERE tr.task_id = p_task_id
         ORDER BY tr.seq DESC
         LIMIT 1
    ) t ON TRUE
    LEFT JOIN LATERAL (
        SELECT ta.attempt_no, ta.started_at, ta.owner, ta.agent_id, ta.result,
               ta.error_code, ta.error_text
          FROM task_attempt_read ta
         WHERE ta.task_id = p_task_id
         ORDER BY ta.attempt_no DESC
         LIMIT 1
    ) a ON TRUE
    LEFT JOIN LATERAL (
        SELECT tl.lease_owner, tl.lease_expires_at
          FROM task_leases tl
         WHERE tl.task_id = p_task_id
           AND t.to_state = 'running'
         ORDER BY tl.seq DESC, tl.at DESC, tl.event_id DESC
         LIMIT 1
    ) l ON TRUE;
$$;


CREATE OR REPLACE VIEW "task_ledger_read" AS
SELECT r.*
  FROM (SELECT DISTINCT "task_id" FROM "task_definition_read") ids
  CROSS JOIN LATERAL "task_ledger_read_row"(ids."task_id") r;

DROP FUNCTION IF EXISTS "task_ledger_cache_row"(TEXT);

COMMIT;
