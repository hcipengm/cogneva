-- 182: A set-based task ledger view over the event-stream views.
--
-- 181 built task_ledger_read as `ids CROSS JOIN LATERAL task_ledger_read_row(id)`.
-- Every read evaluated the row function for every task in the database before a
-- filter could apply: on the live snapshot a single-task read took 3-7 s, and
-- the scheduler/publisher loops starved behind it. The new view keeps the same
-- columns and folds each task only when it is actually asked for, so
-- workspace/task predicates reach the event-stream indexes.
--
-- The new view gets a new name instead of replacing task_ledger_read: binaries
-- built between 181 and 182 are still running during a rolling deploy and call
-- the function-backed view; replacing it takes an AccessExclusive lock on a
-- relation those replicas query continuously. Both views fold the same event
-- stream; the old view is a compatibility read alias and is dropped once no
-- pre-182 image can be live.
--
-- task_ledger_cache is also a NON-MATERIALIZED read alias for binaries that
-- predate the physical cache table's deletion. A failed rollout restores the
-- old image; pointing that name at the same event-stream view keeps one source
-- of truth (no table, no trigger, no rebuild function) and makes the migration
-- rollback-safe. Old readers select only task columns, so the cache metadata
-- columns are constants rather than a second stored state.

BEGIN;

SET LOCAL lock_timeout = '5s';

CREATE OR REPLACE VIEW "task_ledger_fold" AS
SELECT
    d."workspace_id",
    d."task_id",
    d."kind",
    d."input",
    d."terminal",
    d."now",
    d."gap",
    d."design_docs",
    d."created_at",
    d."priority",
    d."max_retries",
    d."declared_duration_seconds",
    d."blocked_by",
    d."agent_id",
    d."event_id",
    d."parent_task_id",
    d."sink_task_id",
    d."face_id",
    d."venue",
    d."owner_unit",
    d."bound_by_handover_id",
    d."submitted_by",
    d."planner_verified",
    d."planner_version",
    d."planner_note",
    d."planner_source",
    d."planner_confidence",
    d."planner_at",
    t."to_state",
    t."at" AS "state_at",
    t."not_before",
    a."started_at",
    l."lease_owner",
    l."lease_expires_at",
    GREATEST(COALESCE(a."attempt_no", 0) - 1, 0) AS "retry_count",
    a."error_code",
    a."error_text",
    a."agent_id" AS "attempt_agent",
    a."result" AS "attempt_result",
    t."failure_payer"
FROM (
    SELECT DISTINCT ON ("task_id") *
      FROM "task_definition_read"
     ORDER BY "task_id", "rev" DESC, "at" DESC
) d
JOIN LATERAL (
    SELECT tr."to_state", tr."at", tr."not_before", tr."failure_payer"
      FROM "task_transition_read" tr
     WHERE tr."task_id" = d."task_id"
     ORDER BY tr."seq" DESC
     LIMIT 1
) t ON TRUE
LEFT JOIN LATERAL (
    SELECT ta."attempt_no", ta."started_at", ta."agent_id", ta."result",
           ta."error_code", ta."error_text"
      FROM "task_attempt_read" ta
     WHERE ta."task_id" = d."task_id"
     ORDER BY ta."attempt_no" DESC
     LIMIT 1
) a ON TRUE
LEFT JOIN LATERAL (
    SELECT tl."lease_owner", tl."lease_expires_at"
      FROM "task_leases" tl
     WHERE tl."task_id" = d."task_id"
       AND t."to_state" = 'running'
     ORDER BY tl."seq" DESC, tl."at" DESC, tl."event_id" DESC
     LIMIT 1
) l ON TRUE;

CREATE OR REPLACE VIEW "task_ledger_cache" AS
SELECT
    "workspace_id",
    "task_id",
    "kind",
    "input",
    "terminal",
    "now",
    "gap",
    "design_docs",
    "created_at",
    "priority",
    "max_retries",
    "declared_duration_seconds",
    "blocked_by",
    "agent_id",
    "event_id",
    "parent_task_id",
    "sink_task_id",
    "face_id",
    "venue",
    "owner_unit",
    "bound_by_handover_id",
    "submitted_by",
    "planner_verified",
    "planner_version",
    "planner_note",
    "planner_source",
    "planner_confidence",
    "planner_at",
    "to_state",
    "state_at",
    "not_before",
    "started_at",
    "lease_owner",
    "lease_expires_at",
    "retry_count",
    "error_code",
    "error_text",
    "attempt_agent",
    "attempt_result",
    "failure_payer",
    'cogneva_event'::text AS "rebuilt_from",
    0::bigint AS "watermark_seq",
    now() AS "rebuilt_at"
FROM "task_ledger_fold";

COMMIT;
