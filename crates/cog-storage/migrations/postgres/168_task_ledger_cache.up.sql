-- N127: One rebuildable materialized cache for the wide task ledger read.
--
-- The read views are the source of truth, but folding every task's whole
-- history for the ledger's wide list read measured 3.16 s against the retired
-- projection's 371 ms baseline on the live snapshot. This table is the one
-- cache the terminal design permits: it is derived only from the event-stream
-- views, records `rebuilt_from = 'cogneva_event'` and a per-task event-sequence
-- watermark, and is rebuilt by `rebuild_task_ledger_cache()`. Inserts into the
-- event stream refresh just that task's row; the consistency test compares every
-- cached row with `task_ledger_cache_row(task_id)`.

CREATE TABLE IF NOT EXISTS task_ledger_cache (
    "workspace_id" TEXT, "task_id" TEXT, "kind" TEXT, "input" TEXT, "terminal" TEXT, "now" TEXT, "gap" TEXT, "design_docs" TEXT, "created_at" TIMESTAMPTZ, "priority" INTEGER, "max_retries" INTEGER, "declared_duration_seconds" BIGINT, "is_executable" BOOLEAN, "blocked_by" TEXT[], "agent_id" TEXT, "event_id" TEXT, "parent_task_id" TEXT, "sink_task_id" TEXT, "face_id" TEXT, "venue" TEXT, "owner_unit" TEXT, "bound_by_handover_id" TEXT, "submitted_by" TEXT, "planner_verified" BOOLEAN, "planner_version" TEXT, "planner_note" TEXT, "planner_source" TEXT, "planner_confidence" DOUBLE PRECISION, "planner_at" TIMESTAMPTZ, "to_state" TEXT, "state_at" TIMESTAMPTZ, "not_before" TIMESTAMPTZ, "started_at" TIMESTAMPTZ, "lease_owner" TEXT, "lease_expires_at" TIMESTAMPTZ, "retry_count" INTEGER, "error_code" TEXT, "error_text" TEXT, "attempt_agent" TEXT, "attempt_result" TEXT, "failure_payer" TEXT,
    "rebuilt_from" TEXT NOT NULL DEFAULT 'cogneva_event',
    "watermark_seq" BIGINT NOT NULL DEFAULT 0,
    "rebuilt_at" TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY ("task_id")
);

CREATE INDEX IF NOT EXISTS "idx_task_ledger_cache_workspace"
    ON task_ledger_cache ("workspace_id");
CREATE INDEX IF NOT EXISTS "idx_task_ledger_cache_workspace_state"
    ON task_ledger_cache ("workspace_id", "to_state");
CREATE INDEX IF NOT EXISTS "idx_task_ledger_cache_workspace_kind"
    ON task_ledger_cache ("workspace_id", "kind");
CREATE INDEX IF NOT EXISTS "idx_task_ledger_cache_workspace_venue"
    ON task_ledger_cache ("workspace_id", "venue")
    WHERE "venue" IS NOT NULL AND btrim("venue") <> '';

CREATE OR REPLACE FUNCTION "task_ledger_cache_row"(p_task_id TEXT)
RETURNS TABLE ("workspace_id" TEXT, "task_id" TEXT, "kind" TEXT, "input" TEXT, "terminal" TEXT, "now" TEXT, "gap" TEXT, "design_docs" TEXT, "created_at" TIMESTAMPTZ, "priority" INTEGER, "max_retries" INTEGER, "declared_duration_seconds" BIGINT, "is_executable" BOOLEAN, "blocked_by" TEXT[], "agent_id" TEXT, "event_id" TEXT, "parent_task_id" TEXT, "sink_task_id" TEXT, "face_id" TEXT, "venue" TEXT, "owner_unit" TEXT, "bound_by_handover_id" TEXT, "submitted_by" TEXT, "planner_verified" BOOLEAN, "planner_version" TEXT, "planner_note" TEXT, "planner_source" TEXT, "planner_confidence" DOUBLE PRECISION, "planner_at" TIMESTAMPTZ, "to_state" TEXT, "state_at" TIMESTAMPTZ, "not_before" TIMESTAMPTZ, "started_at" TIMESTAMPTZ, "lease_owner" TEXT, "lease_expires_at" TIMESTAMPTZ, "retry_count" INTEGER, "error_code" TEXT, "error_text" TEXT, "attempt_agent" TEXT, "attempt_result" TEXT, "failure_payer" TEXT)
LANGUAGE sql STABLE AS $$
    SELECT
    d."workspace_id", d."task_id", d."kind", d."input", d."terminal", d."now", d."gap", d."design_docs", d."created_at", d."priority", d."max_retries", d."declared_duration_seconds", d."is_executable", d."blocked_by", d."agent_id", d."event_id", d."parent_task_id", d."sink_task_id", d."face_id", d."venue", d."owner_unit", d."bound_by_handover_id", d."submitted_by", d."planner_verified", d."planner_version", d."planner_note", d."planner_source", d."planner_confidence", d."planner_at",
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

CREATE OR REPLACE FUNCTION "task_ledger_cache_recompute"(p_task_id TEXT)
RETURNS VOID
LANGUAGE plpgsql AS $$
DECLARE
    wm BIGINT;
BEGIN
    SELECT COALESCE(MAX(e.seq), 0) INTO wm
      FROM cogneva_event e
     WHERE e.task_id = p_task_id;
    INSERT INTO task_ledger_cache ("workspace_id", "task_id", "kind", "input", "terminal", "now", "gap", "design_docs", "created_at", "priority", "max_retries", "declared_duration_seconds", "is_executable", "blocked_by", "agent_id", "event_id", "parent_task_id", "sink_task_id", "face_id", "venue", "owner_unit", "bound_by_handover_id", "submitted_by", "planner_verified", "planner_version", "planner_note", "planner_source", "planner_confidence", "planner_at", "to_state", "state_at", "not_before", "started_at", "lease_owner", "lease_expires_at", "retry_count", "error_code", "error_text", "attempt_agent", "attempt_result", "failure_payer", "rebuilt_from", "watermark_seq", "rebuilt_at")
    SELECT r.*, 'cogneva_event', wm, NOW()
      FROM "task_ledger_cache_row"(p_task_id) r
    ON CONFLICT ("task_id") DO UPDATE SET
    "workspace_id" = EXCLUDED."workspace_id",
    "kind" = EXCLUDED."kind",
    "input" = EXCLUDED."input",
    "terminal" = EXCLUDED."terminal",
    "now" = EXCLUDED."now",
    "gap" = EXCLUDED."gap",
    "design_docs" = EXCLUDED."design_docs",
    "created_at" = EXCLUDED."created_at",
    "priority" = EXCLUDED."priority",
    "max_retries" = EXCLUDED."max_retries",
    "declared_duration_seconds" = EXCLUDED."declared_duration_seconds",
    "is_executable" = EXCLUDED."is_executable",
    "blocked_by" = EXCLUDED."blocked_by",
    "agent_id" = EXCLUDED."agent_id",
    "event_id" = EXCLUDED."event_id",
    "parent_task_id" = EXCLUDED."parent_task_id",
    "sink_task_id" = EXCLUDED."sink_task_id",
    "face_id" = EXCLUDED."face_id",
    "venue" = EXCLUDED."venue",
    "owner_unit" = EXCLUDED."owner_unit",
    "bound_by_handover_id" = EXCLUDED."bound_by_handover_id",
    "submitted_by" = EXCLUDED."submitted_by",
    "planner_verified" = EXCLUDED."planner_verified",
    "planner_version" = EXCLUDED."planner_version",
    "planner_note" = EXCLUDED."planner_note",
    "planner_source" = EXCLUDED."planner_source",
    "planner_confidence" = EXCLUDED."planner_confidence",
    "planner_at" = EXCLUDED."planner_at",
    "to_state" = EXCLUDED."to_state",
    "state_at" = EXCLUDED."state_at",
    "not_before" = EXCLUDED."not_before",
    "started_at" = EXCLUDED."started_at",
    "lease_owner" = EXCLUDED."lease_owner",
    "lease_expires_at" = EXCLUDED."lease_expires_at",
    "retry_count" = EXCLUDED."retry_count",
    "error_code" = EXCLUDED."error_code",
    "error_text" = EXCLUDED."error_text",
    "attempt_agent" = EXCLUDED."attempt_agent",
    "attempt_result" = EXCLUDED."attempt_result",
    "failure_payer" = EXCLUDED."failure_payer",
    "rebuilt_from" = EXCLUDED."rebuilt_from",
    "watermark_seq" = EXCLUDED."watermark_seq",
    "rebuilt_at" = EXCLUDED."rebuilt_at";
END;
$$;

CREATE OR REPLACE FUNCTION "task_ledger_cache_sync"()
RETURNS TRIGGER
LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.task_id IS NOT NULL AND NEW.kind LIKE 'task%' THEN
        PERFORM "task_ledger_cache_recompute"(NEW.task_id);
    END IF;
    RETURN NEW;
END;
$$;

CREATE OR REPLACE FUNCTION "rebuild_task_ledger_cache"()
RETURNS BIGINT
LANGUAGE plpgsql AS $$
DECLARE
    n BIGINT;
BEGIN
    DELETE FROM task_ledger_cache;
    INSERT INTO task_ledger_cache ("workspace_id", "task_id", "kind", "input", "terminal", "now", "gap", "design_docs", "created_at", "priority", "max_retries", "declared_duration_seconds", "is_executable", "blocked_by", "agent_id", "event_id", "parent_task_id", "sink_task_id", "face_id", "venue", "owner_unit", "bound_by_handover_id", "submitted_by", "planner_verified", "planner_version", "planner_note", "planner_source", "planner_confidence", "planner_at", "to_state", "state_at", "not_before", "started_at", "lease_owner", "lease_expires_at", "retry_count", "error_code", "error_text", "attempt_agent", "attempt_result", "failure_payer", "rebuilt_from", "watermark_seq", "rebuilt_at")
    SELECT r.*, 'cogneva_event'::text,
           COALESCE((SELECT MAX(e.seq) FROM cogneva_event e WHERE e.task_id = ids.task_id), 0),
           NOW()
      FROM (SELECT DISTINCT k.task_id FROM task_definition_keys k) ids
      CROSS JOIN LATERAL "task_ledger_cache_row"(ids.task_id) r;
    GET DIAGNOSTICS n = ROW_COUNT;
    RETURN n;
END;
$$;

-- Serialize against concurrent event writers while the trigger is installed
-- and the initial cache is built.
DROP TRIGGER IF EXISTS "cogneva_event_task_ledger_cache_sync" ON "cogneva_event";
CREATE TRIGGER "cogneva_event_task_ledger_cache_sync"
    AFTER INSERT ON "cogneva_event"
    FOR EACH ROW
    EXECUTE FUNCTION "task_ledger_cache_sync"();

SELECT "rebuild_task_ledger_cache"();
