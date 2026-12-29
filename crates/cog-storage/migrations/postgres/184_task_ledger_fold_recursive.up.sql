-- 184: Fold the task ledger heads recursively over the event-stream indexes.
-- A new view name keeps the old `task_ledger_fold` readable by binaries that
-- are still running during the rolling update; replacing it in place takes an
-- AccessExclusive lock on a view an old replica is reading and stalls startup.
-- No materialized table or trigger is added: the event stream remains the only
-- source.

BEGIN;
-- 184: Fold the task ledger from the event-stream indexes without scanning every
-- historical task_definition row or correlating four subqueries per task. The
-- event stream stays the only source; no materialized cache or trigger is added.


CREATE INDEX IF NOT EXISTS "idx_cogneva_event_task_defined_head"
    ON "cogneva_event" USING btree (
        "task_id", COALESCE("task_rev", 1::bigint) DESC, "at" DESC
    ) INCLUDE ("event_id")
    WHERE "task_id" IS NOT NULL AND "kind" IN ('task_defined', 'task.defined');

CREATE INDEX IF NOT EXISTS "idx_cogneva_event_task_transition_head"
    ON "cogneva_event" USING btree (
        "task_id",
        COALESCE(
            NULLIF(("attributes"::jsonb ->> 'seq'), '')::bigint,
            NULLIF(substring("idempotency_key", '([0-9]+)$'), '')::bigint,
            "seq"
        ) DESC,
        "seq" DESC
    ) INCLUDE ("event_id")
    WHERE "task_id" IS NOT NULL AND "kind" IN ('task_transition', 'task.transitioned');


CREATE OR REPLACE VIEW "task_ledger_fold_v2" AS
WITH RECURSIVE
def_heads(task_id, rev, at) AS (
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
tr_heads(task_id, seq_expr) AS (
    (SELECT task_id,
            COALESCE(NULLIF(attributes::jsonb ->> 'seq', '')::bigint,
                     NULLIF(substring(idempotency_key, '([0-9]+)$'), '')::bigint,
                     seq)
       FROM cogneva_event
      WHERE kind IN ('task_transition', 'task.transitioned') AND task_id IS NOT NULL
      ORDER BY task_id,
               COALESCE(NULLIF(attributes::jsonb ->> 'seq', '')::bigint,
                        NULLIF(substring(idempotency_key, '([0-9]+)$'), '')::bigint,
                        seq) DESC,
               seq DESC
      LIMIT 1)
  UNION ALL
    SELECT n.task_id, n.seq_expr
      FROM tr_heads h
      CROSS JOIN LATERAL (
        SELECT task_id,
               COALESCE(NULLIF(attributes::jsonb ->> 'seq', '')::bigint,
                        NULLIF(substring(idempotency_key, '([0-9]+)$'), '')::bigint,
                        seq) seq_expr
          FROM cogneva_event
         WHERE kind IN ('task_transition', 'task.transitioned')
           AND task_id IS NOT NULL AND task_id > h.task_id
         ORDER BY task_id,
                  COALESCE(NULLIF(attributes::jsonb ->> 'seq', '')::bigint,
                           NULLIF(substring(idempotency_key, '([0-9]+)$'), '')::bigint,
                           seq) DESC,
                  seq DESC
         LIMIT 1
      ) n
     WHERE h.task_id IS NOT NULL
),
attempts AS (
    SELECT DISTINCT ON (task_id)
           task_id, attempt_no, started_at, agent_id, result, error_code, error_text
      FROM task_attempt_read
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
) l ON TRUE;

COMMIT;
