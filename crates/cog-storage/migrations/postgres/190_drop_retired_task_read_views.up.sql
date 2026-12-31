-- 190: Retire the old task read-model residue.
--
-- `task_leases` and `task_attempt_read` were standalone views over the
-- event stream for the old lease/attempt layer; the remaining readers fold
-- the same events inline from cogneva_event. The owner designation columns
-- (`owner_unit`, `bound_by_handover_id`) left task_definition_read with the
-- delete of owner designation, so the view stops projecting them. The
-- one-shot 167 audit table is dropped as well.
--
-- Existing replicas still query the old view shapes during a rolling deploy;
-- the whole cleanup runs in one transaction and is a no-op once the schema
-- already has the new shape.

BEGIN;
SET LOCAL lock_timeout = '60s';

DROP TABLE IF EXISTS task_projection_migration_audit;

ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS attr_attempt_no TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'attempt_no') STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS attr_started_at TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'started_at') STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS attr_ended_at TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'ended_at') STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS attr_agent_id TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'agent_id') STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS attr_result TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'result') STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS attr_error_code TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'error_code') STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS attr_error_text TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'error_text') STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS attr_owner TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'owner') STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS attr_role TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'role') STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS attr_person TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'person') STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS attr_outcome TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'outcome') STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS attr_expires_at TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'expires_at') STORED;

DO $mig$
BEGIN
    IF to_regclass('task_definition_read') IS NOT NULL
       AND to_regclass('task_attempt_read') IS NULL
       AND to_regclass('task_leases') IS NULL
       AND NOT EXISTS (
           SELECT 1 FROM information_schema.columns
            WHERE table_schema = current_schema()
              AND table_name = 'task_definition_read'
              AND column_name IN ('owner_unit', 'bound_by_handover_id')
       ) THEN
        RETURN;
    END IF;

    EXECUTE 'DROP VIEW IF EXISTS task_ledger_cache';
    EXECUTE 'DROP VIEW IF EXISTS task_ledger_fold_v2';
    EXECUTE 'DROP VIEW IF EXISTS task_ledger_fold';
    EXECUTE 'DROP VIEW IF EXISTS task_ledger_read';
    EXECUTE 'DROP FUNCTION IF EXISTS task_ledger_read_row(TEXT)';
    EXECUTE 'DROP FUNCTION IF EXISTS task_ledger_fold_row(TEXT)';
    EXECUTE 'DROP VIEW IF EXISTS task_current_read';
    EXECUTE 'DROP VIEW IF EXISTS task_change_identity_read';
    EXECUTE 'DROP VIEW IF EXISTS task_design_docs_read';
    EXECUTE 'DROP VIEW IF EXISTS task_transition_read';
    EXECUTE 'DROP VIEW IF EXISTS task_definition_keys';
    EXECUTE 'DROP VIEW IF EXISTS task_definition_read';
    EXECUTE 'DROP VIEW IF EXISTS task_attempt_read';
    EXECUTE 'DROP VIEW IF EXISTS task_leases';

    EXECUTE $view$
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
$view$;

    EXECUTE $view$
CREATE OR REPLACE VIEW task_definition_keys AS
SELECT
    e.task_id AS task_id,
    COALESCE(e.task_rev, 1) AS rev,
    e.at AS at,
    NULLIF(e.workspace, '') AS workspace_id,
    CASE
        WHEN jsonb_typeof(e.attributes::jsonb->'task'->'task_type') = 'object'
        THEN NULLIF(e.attributes::jsonb->'task'->'task_type'->>'custom', '')
        ELSE e.attributes::jsonb->'task'->>'task_type'
    END AS kind,
    NULLIF(e.attributes::jsonb->'task'->>'venue', '') AS venue,
    NULLIF(e.attributes::jsonb->'task'->>'face_id', '') AS face_id
FROM cogneva_event e
WHERE e.kind IN ('task_defined', 'task.defined')
  AND e.task_id IS NOT NULL;
$view$;

    EXECUTE $view$
CREATE OR REPLACE VIEW task_design_docs_read AS
SELECT
    d.task_id,
    d.rev,
    (x.ordinality - 1)::integer AS ordinal,
    x.value->>'doc_path' AS doc_path,
    x.value->>'source_rev' AS source_rev,
    x.value->>'sha256' AS sha256
FROM task_definition_read d
CROSS JOIN LATERAL jsonb_array_elements(
    CASE
        WHEN jsonb_typeof(NULLIF(d.design_docs, '')::jsonb) = 'array'
        THEN NULLIF(d.design_docs, '')::jsonb
        ELSE '[]'::jsonb
    END
) WITH ORDINALITY AS x(value, ordinality)
WHERE x.value IS NOT NULL;
$view$;

    EXECUTE $view$
CREATE OR REPLACE VIEW task_transition_read AS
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
    p->>'from' AS from_state,
    p->>'to' AS to_state,
    p->>'actor' AS actor,
    p->>'cause' AS cause,
    p->>'detail' AS detail,
    NULLIF(p->>'not_before', '')::timestamptz AS not_before,
    NULLIF(p->>'failure_payer', '') AS failure_payer
FROM dedup;
$view$;

    EXECUTE $view$
CREATE OR REPLACE VIEW task_change_identity_read AS
SELECT
    d.task_id,
    d.rev,
    (x.ordinality - 1)::integer AS ordinal,
    COALESCE(x.value->>'kind', '') AS kind,
    COALESCE(x.value->>'scope', '') AS scope,
    COALESCE(x.value->>'literal', '') AS literal
FROM task_definition_read d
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
$view$;

    EXECUTE $view$
CREATE OR REPLACE VIEW task_current_read AS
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
    FROM task_transition_read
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
$view$;

    EXECUTE $view$
CREATE OR REPLACE FUNCTION task_ledger_fold_row(p_task_id TEXT)
RETURNS TABLE (
    workspace_id TEXT, task_id TEXT, kind TEXT, input TEXT, terminal TEXT,
    now TEXT, gap TEXT, design_docs TEXT, created_at TIMESTAMPTZ,
    priority INTEGER, max_retries INTEGER, declared_duration_seconds BIGINT,
    blocked_by TEXT[], agent_id TEXT, event_id TEXT, parent_task_id TEXT,
    sink_task_id TEXT, face_id TEXT, venue TEXT, submitted_by TEXT,
    planner_verified BOOLEAN, planner_version TEXT, planner_note TEXT,
    planner_source TEXT, planner_confidence DOUBLE PRECISION,
    planner_at TIMESTAMPTZ, to_state TEXT, state_at TIMESTAMPTZ,
    not_before TIMESTAMPTZ, started_at TIMESTAMPTZ, lease_owner TEXT,
    lease_expires_at TIMESTAMPTZ, retry_count INTEGER, error_code TEXT,
    error_text TEXT, attempt_agent TEXT, attempt_result TEXT,
    failure_payer TEXT
)
LANGUAGE sql STABLE AS $fn$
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
attempt_facts AS (
    SELECT (attributes::jsonb ->> 'attempt_no')::integer AS attempt_no,
           seq AS event_seq, event_id, attributes::jsonb AS p
      FROM cogneva_event
     WHERE kind = 'task.attempted' AND task_id = p_task_id
),
attempts AS (
    SELECT DISTINCT ON (attempt_no)
           attempt_no,
           (array_agg((p->>'started_at')::timestamptz ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(p->>'started_at', '') IS NOT NULL))[1] AS started_at,
           (array_agg(p->>'agent_id' ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(p->>'agent_id', '') IS NOT NULL))[1] AS agent_id,
           (array_agg(p->>'result' ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(p->>'result', '') IS NOT NULL))[1] AS result,
           (array_agg(p->>'error_code' ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(p->>'error_code', '') IS NOT NULL))[1] AS error_code,
           (array_agg(p->>'error_text' ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(p->>'error_text', '') IS NOT NULL))[1] AS error_text
      FROM attempt_facts
     WHERE attempt_no IS NOT NULL
     GROUP BY attempt_no
     ORDER BY attempt_no DESC
     LIMIT 1
)
SELECT
    d."workspace_id", d."task_id", d."kind", d."input", d."terminal", d."now", d."gap",
    d."design_docs", d."created_at", d."priority", d."max_retries", d."declared_duration_seconds",
    d."blocked_by", d."agent_id", d."event_id", d."parent_task_id", d."sink_task_id", d."face_id",
    d."venue", d."submitted_by", d."planner_verified",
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
LEFT JOIN attempts a ON TRUE
LEFT JOIN LATERAL (
    SELECT NULLIF(e.attributes::jsonb->>'owner', '') AS lease_owner,
           NULLIF(e.attributes::jsonb->>'expires_at', '')::timestamptz AS lease_expires_at
      FROM cogneva_event e
     WHERE e.task_id = dh.task_id
       AND e.kind IN ('task', 'task.leased')
       AND e.step = 'leased'
       AND t."to_state" = 'running'
     ORDER BY e.seq DESC, e.at DESC, e.event_id DESC
     LIMIT 1
) l ON TRUE
$fn$;
$view$;
END
$mig$;

COMMIT;
