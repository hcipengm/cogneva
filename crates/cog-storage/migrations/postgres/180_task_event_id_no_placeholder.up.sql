-- Migration: 180_task_event_id_no_placeholder
-- The task identity is `event_id` only (no goal_id), and there is no
-- non-executable placeholder flag: every task row is real work.
--
-- Existing deployments carry the old spellings in the event payload, the chat
-- turn column, the read views and the ledger cache. Rewrite those in place so
-- the database speaks the same three ids the code does: event_id, agent_id,
-- task_id. Fresh installs already satisfy every branch below; each branch is
-- idempotent.

BEGIN;

SELECT pg_advisory_xact_lock(hashtext('cogneva_migration_180'));

DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM information_schema.columns
         WHERE table_schema = 'public'
           AND table_name = 'chat_turns'
           AND column_name = 'goal_id'
    ) AND NOT EXISTS (
        SELECT 1 FROM information_schema.columns
         WHERE table_schema = 'public'
           AND table_name = 'chat_turns'
           AND column_name = 'event_id'
    ) THEN
        ALTER TABLE chat_turns RENAME COLUMN goal_id TO event_id;
    END IF;
END $$;

UPDATE cogneva_event
SET attributes = jsonb_set(
        attributes::jsonb,
        '{task}',
        (attributes::jsonb -> 'task'::text) - 'goal_id'::text
        || jsonb_build_object(
            'event_id',
            (attributes::jsonb -> 'task'::text) ->> 'goal_id'::text
        )
    )::text
WHERE kind IN ('task_defined', 'task.defined')
  AND jsonb_typeof(attributes::jsonb -> 'task'::text) = 'object'
  AND (attributes::jsonb -> 'task'::text) ? 'goal_id'::text;

DO $$
BEGIN
    IF to_regclass('public.task_defined') IS NOT NULL THEN
        IF EXISTS (
            SELECT 1 FROM information_schema.columns
             WHERE table_schema = 'public'
               AND table_name = 'task_defined'
               AND column_name = 'goal_id'
        ) THEN
            EXECUTE 'ALTER TABLE task_defined RENAME COLUMN goal_id TO event_id';
        END IF;
        IF EXISTS (
            SELECT 1 FROM information_schema.columns
             WHERE table_schema = 'public'
               AND table_name = 'task_defined'
               AND column_name = 'is_executable'
        ) THEN
            EXECUTE 'ALTER TABLE task_defined DROP COLUMN is_executable';
        END IF;
    END IF;
END $$;

DROP VIEW IF EXISTS task_leases;
DROP VIEW IF EXISTS task_definition_keys;
DROP VIEW IF EXISTS task_current_read;
DROP VIEW IF EXISTS task_change_identity_read;
DROP VIEW IF EXISTS task_design_docs_read;
DROP VIEW IF EXISTS task_attempt_read;
DROP VIEW IF EXISTS task_transition_read;
DROP VIEW IF EXISTS task_definition_read CASCADE;

-- Task read models over the event stream. The event stream is the only source
-- of truth: no Task physical projection table is written or kept. Old kind
-- spellings remain readable during the compatibility window; new writes use
-- task.*.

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
    COALESCE(a.body->'task'->>'gap', '') AS gap
FROM cogneva_event e
CROSS JOIN LATERAL (SELECT e.attributes::jsonb AS body OFFSET 0) a
WHERE e.kind IN ('task_defined', 'task.defined')
  AND e.task_id IS NOT NULL;

-- Index staging helpers for the ledger fold. They expose only the envelope
-- keys and the few filter cells the ledger query needs before it fetches the
-- winning definition rows from task_definition_read; keeping the payload casts
-- here lets the Rust query join the partial indexes without casting text.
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

CREATE OR REPLACE VIEW task_leases AS
SELECT
    e.task_id AS task_id,
    e.seq AS seq,
    e.at AS at,
    e.event_id AS event_id,
    NULLIF(e.attributes::jsonb->>'owner', '') AS lease_owner,
    NULLIF(e.attributes::jsonb->>'expires_at', '')::timestamptz AS lease_expires_at
FROM cogneva_event e
WHERE e.kind IN ('task', 'task.leased')
  AND e.step = 'leased'
  AND e.task_id IS NOT NULL;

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

CREATE OR REPLACE VIEW task_attempt_read AS
WITH facts AS (
    SELECT
        e.task_id AS task_id,
        (e.attributes::jsonb->>'attempt_no')::integer AS attempt_no,
        e.at,
        e.seq AS event_seq,
        e.event_id,
        e.attributes::jsonb AS p
    FROM cogneva_event e
    WHERE e.kind = 'task.attempted'
      AND e.task_id IS NOT NULL
),
folded AS (
    SELECT
        task_id,
        attempt_no,
        (
            array_agg((p->>'started_at')::timestamptz ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(p->>'started_at', '') IS NOT NULL)
        )[1] AS started_at,
        (
            array_agg((p->>'ended_at')::timestamptz ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(p->>'ended_at', '') IS NOT NULL)
        )[1] AS ended_at,
        (
            array_agg(p->>'owner' ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(p->>'owner', '') IS NOT NULL)
        )[1] AS owner,
        (
            array_agg(p->>'agent_id' ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(p->>'agent_id', '') IS NOT NULL)
        )[1] AS agent_id,
        (
            array_agg(p->>'outcome' ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(p->>'outcome', '') IS NOT NULL)
        )[1] AS outcome,
        (
            array_agg(p->>'error_code' ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(p->>'error_code', '') IS NOT NULL)
        )[1] AS error_code,
        (
            array_agg(p->>'error_text' ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(p->>'error_text', '') IS NOT NULL)
        )[1] AS error_text,
        (
            array_agg(p->>'result' ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(p->>'result', '') IS NOT NULL)
        )[1] AS result,
        (
            array_agg(p->>'role' ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(p->>'role', '') IS NOT NULL)
        )[1] AS role,
        (
            array_agg(p->>'person' ORDER BY event_seq DESC, event_id DESC)
            FILTER (WHERE NULLIF(p->>'person', '') IS NOT NULL)
        )[1] AS person
    FROM facts
    WHERE task_id IS NOT NULL AND attempt_no IS NOT NULL
    GROUP BY task_id, attempt_no
)
SELECT
    task_id,
    attempt_no,
    started_at,
    ended_at,
    owner,
    agent_id,
    outcome,
    error_code,
    error_text,
    result,
    role,
    person
FROM folded;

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
           at,
           not_before AS retry_not_before
    FROM task_transition_read
    ORDER BY task_id, seq DESC, at DESC
),
latest_attempt AS (
    SELECT DISTINCT ON (task_id)
           task_id,
           attempt_no,
           started_at,
           error_code,
           error_text
    FROM task_attempt_read
    ORDER BY task_id, attempt_no DESC
),
lease_raw AS (
    SELECT
        task_id AS task_id,
        NULLIF(attributes::jsonb->>'owner', '') AS lease_owner,
        NULLIF(attributes::jsonb->>'expires_at', '')::timestamptz AS lease_expires_at,
        seq,
        at,
        event_id
    FROM cogneva_event
    WHERE kind IN ('task', 'task.leased')
      AND step = 'leased'
),
latest_lease AS (
    SELECT DISTINCT ON (task_id)
           task_id,
           lease_owner,
           lease_expires_at
    FROM lease_raw
    WHERE task_id IS NOT NULL
    ORDER BY task_id, seq DESC, at DESC, event_id DESC
)
SELECT
    d.workspace_id,
    d.task_id,
    COALESCE(t.state, 'pending') AS state,
    COALESCE(t.seq, 0) AS as_of_seq,
    d.def_rev,
    COALESCE(t.at, d.def_at) AS updated_at,
    COALESCE(a.attempt_no, 0) AS attempt_no,
    a.started_at AS started_at,
    CASE WHEN COALESCE(t.state, 'pending') = 'running' THEN l.lease_owner ELSE NULL END
        AS lease_owner,
    CASE WHEN COALESCE(t.state, 'pending') = 'running' THEN l.lease_expires_at ELSE NULL END
        AS lease_expires_at,
    t.retry_not_before AS retry_not_before,
    GREATEST(COALESCE(a.attempt_no, 0) - 1, 0) AS retry_count,
    a.error_code AS error_code,
    a.error_text AS error_text
FROM latest_def d
LEFT JOIN latest_tr t ON t.task_id = d.task_id
LEFT JOIN latest_attempt a ON a.task_id = d.task_id
LEFT JOIN latest_lease l ON l.task_id = d.task_id;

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

-- The transition state word is a closed set, as it was on the retired
-- transition table. Keep the invariant on the event stream itself.
DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conname = 'cogneva_event_task_transition_state_named'
           AND connamespace = current_schema()::regnamespace
    ) THEN
        ALTER TABLE cogneva_event
            ADD CONSTRAINT cogneva_event_task_transition_state_named
            CHECK (
                kind NOT IN ('task_transition', 'task.transitioned')
                OR attributes::jsonb ->> 'to' IN
                   ('pending', 'scheduled', 'running', 'completed', 'failed', 'cancelled')
            );
    END IF;
END $$;

DROP TRIGGER IF EXISTS "cogneva_event_task_ledger_cache_sync" ON "cogneva_event";
DROP FUNCTION IF EXISTS "task_ledger_cache_sync"();
DROP FUNCTION IF EXISTS "task_ledger_cache_recompute"(TEXT);
DROP FUNCTION IF EXISTS "rebuild_task_ledger_cache"();
DROP FUNCTION IF EXISTS "task_ledger_cache_row"(TEXT);
DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM information_schema.columns
         WHERE table_schema = 'public'
           AND table_name = 'task_ledger_cache'
           AND column_name = 'goal_id'
    ) THEN
        IF EXISTS (
            SELECT 1 FROM information_schema.columns
             WHERE table_schema = 'public'
               AND table_name = 'task_ledger_cache'
               AND column_name = 'event_id'
        ) THEN
            ALTER TABLE task_ledger_cache DROP COLUMN goal_id;
        ELSE
            ALTER TABLE task_ledger_cache RENAME COLUMN goal_id TO event_id;
        END IF;
    END IF;
    ALTER TABLE IF EXISTS task_ledger_cache DROP COLUMN IF EXISTS is_executable;
END $$;

CREATE TABLE IF NOT EXISTS task_ledger_cache (
    "workspace_id" TEXT, "task_id" TEXT, "kind" TEXT, "input" TEXT, "terminal" TEXT, "now" TEXT, "gap" TEXT, "design_docs" TEXT, "created_at" TIMESTAMPTZ, "priority" INTEGER, "max_retries" INTEGER, "declared_duration_seconds" BIGINT, "blocked_by" TEXT[], "agent_id" TEXT, "event_id" TEXT, "parent_task_id" TEXT, "sink_task_id" TEXT, "face_id" TEXT, "venue" TEXT, "owner_unit" TEXT, "bound_by_handover_id" TEXT, "submitted_by" TEXT, "planner_verified" BOOLEAN, "planner_version" TEXT, "planner_note" TEXT, "planner_source" TEXT, "planner_confidence" DOUBLE PRECISION, "planner_at" TIMESTAMPTZ, "to_state" TEXT, "state_at" TIMESTAMPTZ, "not_before" TIMESTAMPTZ, "started_at" TIMESTAMPTZ, "lease_owner" TEXT, "lease_expires_at" TIMESTAMPTZ, "retry_count" INTEGER, "error_code" TEXT, "error_text" TEXT, "attempt_agent" TEXT, "attempt_result" TEXT, "failure_payer" TEXT,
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

CREATE OR REPLACE FUNCTION "task_ledger_cache_recompute"(p_task_id TEXT)
RETURNS VOID
LANGUAGE plpgsql AS $$
DECLARE
    wm BIGINT;
BEGIN
    SELECT COALESCE(MAX(e.seq), 0) INTO wm
      FROM cogneva_event e
     WHERE e.task_id = p_task_id;
    INSERT INTO task_ledger_cache ("workspace_id", "task_id", "kind", "input", "terminal", "now", "gap", "design_docs", "created_at", "priority", "max_retries", "declared_duration_seconds", "blocked_by", "agent_id", "event_id", "parent_task_id", "sink_task_id", "face_id", "venue", "owner_unit", "bound_by_handover_id", "submitted_by", "planner_verified", "planner_version", "planner_note", "planner_source", "planner_confidence", "planner_at", "to_state", "state_at", "not_before", "started_at", "lease_owner", "lease_expires_at", "retry_count", "error_code", "error_text", "attempt_agent", "attempt_result", "failure_payer", "rebuilt_from", "watermark_seq", "rebuilt_at")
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
    INSERT INTO task_ledger_cache ("workspace_id", "task_id", "kind", "input", "terminal", "now", "gap", "design_docs", "created_at", "priority", "max_retries", "declared_duration_seconds", "blocked_by", "agent_id", "event_id", "parent_task_id", "sink_task_id", "face_id", "venue", "owner_unit", "bound_by_handover_id", "submitted_by", "planner_verified", "planner_version", "planner_note", "planner_source", "planner_confidence", "planner_at", "to_state", "state_at", "not_before", "started_at", "lease_owner", "lease_expires_at", "retry_count", "error_code", "error_text", "attempt_agent", "attempt_result", "failure_payer", "rebuilt_from", "watermark_seq", "rebuilt_at")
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


COMMIT;
