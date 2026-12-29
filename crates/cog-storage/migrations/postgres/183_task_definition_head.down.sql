BEGIN;

DROP TRIGGER IF EXISTS "cogneva_event_task_definition_head_sync" ON "cogneva_event";
DROP FUNCTION IF EXISTS "task_definition_head_sync"();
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

DROP TABLE IF EXISTS "task_definition_head";

COMMIT;
