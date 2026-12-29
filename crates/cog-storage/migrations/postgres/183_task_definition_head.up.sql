-- 183: Keep the latest definition row per task as a one-row-per-task head
-- table, maintained by the same event stream. The ledger fold otherwise scans
-- every historical task_defined revision (200k rows) before applying a
-- workspace/task filter; on the live 37GB event stream one read took 7s and the
-- scheduler/lease heartbeat starved. The event stream remains the source of
-- truth; the head is a derived projection updated on each insert and rebuilt
-- once here.

BEGIN;

CREATE TABLE IF NOT EXISTS "task_definition_head" AS
SELECT DISTINCT ON ("task_id") *
  FROM "task_definition_read"
 ORDER BY "task_id", "rev" DESC, "at" DESC;

ALTER TABLE "task_definition_head"
    ADD PRIMARY KEY ("task_id");

CREATE OR REPLACE FUNCTION "task_definition_head_sync"()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    WITH latest AS (
        SELECT * FROM "task_definition_read"
         WHERE "task_id" = NEW."task_id"
         ORDER BY "rev" DESC, "at" DESC
         LIMIT 1
    )
    INSERT INTO "task_definition_head" SELECT * FROM latest
    ON CONFLICT ("task_id") DO UPDATE SET
        "rev" = EXCLUDED."rev",
        "at" = EXCLUDED."at",
        "workspace_id" = EXCLUDED."workspace_id",
        "kind" = EXCLUDED."kind",
        "input" = EXCLUDED."input",
        "design_docs" = EXCLUDED."design_docs",
        "created_at" = EXCLUDED."created_at",
        "priority" = EXCLUDED."priority",
        "max_retries" = EXCLUDED."max_retries",
        "declared_duration_seconds" = EXCLUDED."declared_duration_seconds",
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
        "terminal" = EXCLUDED."terminal",
        "now" = EXCLUDED."now",
        "gap" = EXCLUDED."gap"
    WHERE EXCLUDED."rev" > "task_definition_head"."rev"
       OR (EXCLUDED."rev" = "task_definition_head"."rev"
           AND EXCLUDED."at" >= "task_definition_head"."at");
    RETURN NULL;
END;
$$;

DROP TRIGGER IF EXISTS "cogneva_event_task_definition_head_sync" ON "cogneva_event";
CREATE TRIGGER "cogneva_event_task_definition_head_sync"
    AFTER INSERT ON "cogneva_event"
    FOR EACH ROW
    WHEN (NEW."task_id" IS NOT NULL
          AND NEW."kind" = ANY (ARRAY['task_defined', 'task.defined']))
    EXECUTE FUNCTION "task_definition_head_sync"();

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
FROM "task_definition_head" d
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

COMMIT;
