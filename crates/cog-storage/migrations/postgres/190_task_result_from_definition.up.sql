-- 190: Task result and failure reason come from task.defined and task.transitioned,
-- not from deleted attempt rows.
BEGIN;

CREATE OR REPLACE VIEW task_definition_read AS
SELECT
    e.task_id AS task_id,
    COALESCE(e.task_rev, 1) AS rev,
    e.at,
    NULLIF(e.workspace, '') AS workspace_id,
    CASE
        WHEN jsonb_typeof(a.body->'task'->'task_type') = 'object'
        THEN NULLIF(a.body->'task'->'task_type'->>'custom', '')
        ELSE a.body->'task'->>'task_type'
    END AS kind,
    (a.body->'task'->'input')::text AS input,
    COALESCE(a.body->'task'->'design_docs', '[]'::jsonb)::text AS design_docs,
    COALESCE(
        NULLIF(a.body->'task'->>'created_at', '')::timestamptz,
        e.at
    ) AS created_at,
    COALESCE((a.body->'task'->>'priority')::integer, 0) AS priority,
    COALESCE((a.body->'task'->>'max_retries')::integer, 0) AS max_retries,
    COALESCE(
        (a.body->'task'->>'declared_duration_seconds')::bigint,
        0
    ) AS declared_duration_seconds,
    CASE
        WHEN jsonb_typeof(a.body->'task'->'blocked_by') = 'array'
        THEN ARRAY(
            SELECT jsonb_array_elements_text(a.body->'task'->'blocked_by')
        )
        ELSE '{}'::text[]
    END AS blocked_by,
    NULLIF(a.body->'task'->>'agent_id', '') AS agent_id,
    NULLIF(a.body->'task'->>'event_id', '') AS event_id,
    NULLIF(a.body->'task'->>'parent_task_id', '') AS parent_task_id,
    NULLIF(a.body->'task'->>'sink_task_id', '') AS sink_task_id,
    NULLIF(a.body->'task'->>'face_id', '') AS face_id,
    NULLIF(a.body->'task'->>'venue', '') AS venue,
    NULLIF(a.body->'task'->>'owner_unit', '') AS owner_unit,
    NULLIF(a.body->'task'->>'bound_by_handover_id', '') AS bound_by_handover_id,
    NULLIF(a.body->'task'->>'submitted_by', '') AS submitted_by,
    COALESCE(
        NULLIF(a.body->'task'->'action_planner_meta'->>'verified', '')::boolean,
        NULLIF(a.body->'task'->>'planner_verified', '')::boolean
    ) AS planner_verified,
    COALESCE(
        NULLIF(a.body->'task'->'action_planner_meta'->>'version', ''),
        NULLIF(a.body->'task'->>'planner_version', '')
    ) AS planner_version,
    COALESCE(
        NULLIF(a.body->'task'->'action_planner_meta'->>'note', ''),
        NULLIF(a.body->'task'->>'planner_note', '')
    ) AS planner_note,
    CASE
        WHEN COALESCE(
                 NULLIF(a.body->'task'->'action_planner_meta'->>'source', ''),
                 NULLIF(a.body->'task'->>'planner_source', '')
             ) IN ('UserProvided', 'user_provided') THEN 'user_provided'
        WHEN COALESCE(
                 NULLIF(a.body->'task'->'action_planner_meta'->>'source', ''),
                 NULLIF(a.body->'task'->>'planner_source', '')
             ) IN ('Optimized', 'optimized') THEN 'optimized'
        WHEN COALESCE(
                 NULLIF(a.body->'task'->'action_planner_meta'->>'source', ''),
                 NULLIF(a.body->'task'->>'planner_source', '')
             ) IN ('Decomposed', 'decomposed') THEN 'decomposed'
        ELSE COALESCE(
                 NULLIF(a.body->'task'->'action_planner_meta'->>'source', ''),
                 NULLIF(a.body->'task'->>'planner_source', '')
             )
    END AS planner_source,
    COALESCE(
        NULLIF(a.body->'task'->'action_planner_meta'->>'confidence', '')::double precision,
        NULLIF(a.body->'task'->>'planner_confidence', '')::double precision
    ) AS planner_confidence,
    COALESCE(
        NULLIF(a.body->'task'->'action_planner_meta'->>'timestamp', '')::timestamptz,
        NULLIF(a.body->'task'->>'planner_at', '')::timestamptz
    ) AS planner_at,
    COALESCE(
        NULLIF(a.body->'task'->>'terminal', ''),
        CASE
            WHEN jsonb_typeof(a.body->'task'->'acceptance') = 'array'
            THEN array_to_string(
                ARRAY(
                    SELECT jsonb_array_elements_text(
                        a.body->'task'->'acceptance'
                    )
                ),
                E'\n'
            )
            ELSE ''
        END
    ) AS terminal,
    COALESCE(a.body->'task'->>'now', '') AS now,
    COALESCE(a.body->'task'->>'gap', '') AS gap,
    NULLIF(a.body->'task'->>'result', '') AS result,
    NULLIF(a.body->'task'->>'error', '') AS error
FROM cogneva_event e
CROSS JOIN LATERAL (SELECT e.attributes::jsonb AS body OFFSET 0) a
WHERE e.kind IN ('task_defined', 'task.defined')
  AND e.task_id IS NOT NULL;;

CREATE OR REPLACE VIEW "task_transition_latest" AS
SELECT task_id,
       COALESCE(NULLIF(attributes::jsonb ->> 'seq', '')::bigint,
                NULLIF(substring(idempotency_key, '([0-9]+)$'), '')::bigint,
                seq) AS task_seq,
       at,
       seq AS event_seq,
       event_id,
       attributes::jsonb ->> 'to' AS to_state,
       NULLIF(attributes::jsonb ->> 'not_before', '')::timestamptz AS not_before,
       NULLIF(attributes::jsonb ->> 'failure_payer', '') AS failure_payer,
       NULLIF(attributes::jsonb ->> 'detail', '') AS detail
  FROM cogneva_event
 WHERE kind IN ('task_transition', 'task.transitioned') AND task_id IS NOT NULL;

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
tr_heads AS (
    SELECT task_id, to_state, at, detail, failure_payer
      FROM task_transition_read
     WHERE task_id = p_task_id
     ORDER BY seq DESC
     LIMIT 1
)
SELECT
    d."workspace_id", d."task_id", d."kind", d."input", d."terminal", d."now", d."gap",
    d."design_docs", d."created_at", d."priority", d."max_retries", d."declared_duration_seconds",
    d."blocked_by", d."agent_id", d."event_id", d."parent_task_id", d."sink_task_id", d."face_id",
    d."venue", d."owner_unit", d."bound_by_handover_id", d."submitted_by", d."planner_verified",
    d."planner_version", d."planner_note", d."planner_source", d."planner_confidence", d."planner_at",
    t."to_state", t."at" AS "state_at", NULL::timestamptz AS "not_before",
    NULL::timestamptz AS "started_at", NULL::text AS "lease_owner", NULL::timestamptz AS "lease_expires_at",
    0 AS "retry_count",
    NULL::text AS "error_code",
    CASE WHEN t."to_state" IN ('failed','cancelled') THEN t."detail" ELSE NULL END AS "error_text",
    NULL::text AS "attempt_agent",
    d."result" AS "attempt_result", t."failure_payer"
FROM def_heads dh
JOIN LATERAL (
    SELECT * FROM task_definition_read d0
     WHERE d0.task_id = dh.task_id AND d0.rev = dh.rev AND d0.at = dh.at
     LIMIT 1
) d ON TRUE
JOIN tr_heads t ON t.task_id = dh.task_id
$$;

COMMIT;
