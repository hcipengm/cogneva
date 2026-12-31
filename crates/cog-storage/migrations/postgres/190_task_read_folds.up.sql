-- 190: Add the canonical task read folds over cogneva_event.
--
-- Task facts have one source of truth: cogneva_event. This migration adds the
-- lease-free read surface under new names so a rolling deploy is safe: the
-- previous image still reads the old views, and this image never reads them.
-- The old views are dropped by a later migration only after no image built
-- against them can still be live or rolled back to. Dropping or replacing
-- them here would wait on every old replica's AccessShare lock and stall the
-- new pod's startup -- exactly what migration 190 did before this change.

BEGIN;

CREATE OR REPLACE VIEW "task_definition_fold" AS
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
    COALESCE(a.body->'task'->>'gap', '') AS gap
FROM cogneva_event e
CROSS JOIN LATERAL (SELECT e.attributes::jsonb AS body OFFSET 0) a
WHERE e.kind IN ('task_defined', 'task.defined')
  AND e.task_id IS NOT NULL;

CREATE OR REPLACE VIEW "task_transition_fold" AS
WITH raw AS (
    SELECT
        e.task_id AS task_id,
        e.at,
        e.seq AS event_seq,
        e.event_id,
        e.idempotency_key,
        e.attributes::jsonb AS p
    FROM cogneva_event e
    WHERE e.kind IN ('task_transition', 'task.transitioned')
),
numbered AS (
    SELECT
        task_id,
        at,
        event_seq,
        event_id,
        p,
        COALESCE(
            NULLIF(p->>'seq', '')::bigint,
            NULLIF(substring(idempotency_key from '([0-9]+)$'), '')::bigint,
            event_seq
        ) AS seq
    FROM raw
    WHERE task_id IS NOT NULL
),
dedup AS (
    SELECT DISTINCT ON (task_id, seq) *
    FROM numbered
    ORDER BY task_id, seq, event_seq DESC, event_id DESC
)
SELECT
    task_id,
    seq,
    at,
    event_seq,
    p->>'from' AS from_state,
    p->>'to' AS to_state,
    p->>'actor' AS actor,
    p->>'cause' AS cause,
    p->>'detail' AS detail,
    p->>'result' AS result,
    p->>'error_cause' AS error_cause,
    NULLIF(p->>'failure_payer', '') AS failure_payer
FROM dedup;

CREATE OR REPLACE VIEW "task_transition_head" AS
SELECT task_id,
       COALESCE(NULLIF(attributes::jsonb ->> 'seq', '')::bigint,
                NULLIF(substring(idempotency_key, '([0-9]+)$'), '')::bigint,
                seq) AS task_seq,
       at,
       seq AS event_seq,
       attributes::jsonb ->> 'to' AS to_state,
       attributes::jsonb ->> 'detail' AS detail,
       attributes::jsonb ->> 'result' AS result,
       attributes::jsonb ->> 'error_cause' AS error_cause,
       NULLIF(attributes::jsonb ->> 'failure_payer', '') AS failure_payer
  FROM cogneva_event
 WHERE kind IN ('task_transition', 'task.transitioned') AND task_id IS NOT NULL;

CREATE OR REPLACE VIEW "task_current_fold" AS
WITH latest_def AS (
    SELECT DISTINCT ON (task_id)
           task_id,
           NULLIF(workspace, '') AS workspace_id,
           COALESCE(task_rev, 1) AS def_rev,
           at AS def_at
    FROM cogneva_event
    WHERE kind IN ('task_defined', 'task.defined')
      AND task_id IS NOT NULL
    ORDER BY task_id, COALESCE(task_rev, 1) DESC, at DESC
),
latest_tr AS (
    SELECT DISTINCT ON (task_id)
           task_id,
           to_state AS state,
           seq,
           at
    FROM task_transition_fold
    ORDER BY task_id, seq DESC, at DESC
)
SELECT
    d.workspace_id,
    d.task_id,
    COALESCE(t.state, 'pending') AS state,
    COALESCE(t.seq, 0) AS as_of_seq,
    d.def_rev,
    COALESCE(t.at, d.def_at) AS updated_at
FROM latest_def d
LEFT JOIN latest_tr t ON t.task_id = d.task_id;

CREATE OR REPLACE VIEW "task_change_identity_fold" AS
SELECT
    d.task_id,
    d.rev,
    (x.ordinality - 1)::integer AS ordinal,
    COALESCE(x.value->>'kind', '') AS kind,
    COALESCE(x.value->>'scope', '') AS scope,
    COALESCE(x.value->>'literal', '') AS literal
FROM task_definition_fold d
CROSS JOIN LATERAL jsonb_array_elements(
    CASE
        WHEN jsonb_typeof(NULLIF(d.input, '')::jsonb) = 'object'
         AND (NULLIF(d.input, '')::jsonb ? 'change_identities')
         AND jsonb_typeof(NULLIF(d.input, '')::jsonb->'change_identities') = 'array'
            THEN NULLIF(d.input, '')::jsonb->'change_identities'
        WHEN jsonb_typeof(NULLIF(d.input, '')::jsonb) = 'object'
         AND (NULLIF(d.input, '')::jsonb ? 'change_identity')
         AND jsonb_typeof(NULLIF(d.input, '')::jsonb->'change_identity') = 'object'
            THEN jsonb_build_array(NULLIF(d.input, '')::jsonb->'change_identity')
        ELSE '[]'::jsonb
    END
) WITH ORDINALITY AS x(value, ordinality)
WHERE x.value IS NOT NULL AND coalesce(x.value->>'kind', '') <> '';

CREATE OR REPLACE VIEW "task_design_docs_fold" AS
SELECT
    d.task_id,
    d.rev,
    (x.ordinality - 1)::integer AS ordinal,
    x.value->>'doc_path' AS doc_path,
    x.value->>'source_rev' AS source_rev,
    x.value->>'sha256' AS sha256
FROM task_definition_fold d
CROSS JOIN LATERAL jsonb_array_elements(
    CASE
        WHEN jsonb_typeof(NULLIF(d.design_docs, '')::jsonb) = 'array'
        THEN NULLIF(d.design_docs, '')::jsonb
        ELSE '[]'::jsonb
    END
) WITH ORDINALITY AS x(value, ordinality)
WHERE x.value IS NOT NULL;

CREATE OR REPLACE FUNCTION "task_ledger_row"(p_task_id TEXT)
RETURNS TABLE (
    workspace_id TEXT, task_id TEXT, kind TEXT, input TEXT, terminal TEXT,
    now TEXT, gap TEXT, design_docs TEXT, created_at TIMESTAMPTZ,
    priority INTEGER, declared_duration_seconds BIGINT, blocked_by TEXT[],
    agent_id TEXT, event_id TEXT, parent_task_id TEXT, sink_task_id TEXT,
    face_id TEXT, venue TEXT, submitted_by TEXT, planner_verified BOOLEAN,
    planner_version TEXT, planner_note TEXT, planner_source TEXT,
    planner_confidence DOUBLE PRECISION, planner_at TIMESTAMPTZ,
    to_state TEXT, state_at TIMESTAMPTZ, started_at TIMESTAMPTZ,
    error_text TEXT, result TEXT, error_cause TEXT, failure_payer TEXT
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
tr AS (
    SELECT task_id, to_state, at, detail, result, error_cause, failure_payer
      FROM task_transition_head
     WHERE task_id = p_task_id
     ORDER BY task_seq DESC, event_seq DESC
     LIMIT 1
),
runs AS (
    SELECT at AS started_at
      FROM task_transition_head
     WHERE task_id = p_task_id AND to_state = 'running'
     ORDER BY task_seq DESC, event_seq DESC
     LIMIT 1
)
SELECT
    d."workspace_id", d."task_id", d."kind", d."input", d."terminal", d."now", d."gap",
    d."design_docs", d."created_at", d."priority", d."declared_duration_seconds",
    d."blocked_by", d."agent_id", d."event_id", d."parent_task_id", d."sink_task_id", d."face_id",
    d."venue", d."submitted_by", d."planner_verified", d."planner_version", d."planner_note",
    d."planner_source", d."planner_confidence", d."planner_at",
    COALESCE(t."to_state", 'pending') AS "to_state",
    COALESCE(t."at", d."at") AS "state_at",
    r."started_at",
    CASE WHEN COALESCE(t."to_state", 'pending') IN ('failed', 'cancelled') THEN t."detail" ELSE NULL END AS "error_text",
    t."result", t."error_cause", t."failure_payer"
FROM def_heads dh
JOIN LATERAL (
    SELECT * FROM task_definition_fold d0
     WHERE d0.task_id = dh.task_id AND d0.rev = dh.rev AND d0.at = dh.at
     LIMIT 1
) d ON TRUE
LEFT JOIN tr t ON TRUE
LEFT JOIN runs r ON TRUE
$$;

COMMIT;
