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
    COALESCE(
        (a.body->'task'->>'is_executable')::boolean,
        TRUE
    ) AS is_executable,
    CASE
        WHEN jsonb_typeof(a.body->'task'->'blocked_by') = 'array'
        THEN ARRAY(
            SELECT jsonb_array_elements_text(a.body->'task'->'blocked_by')
        )
        ELSE '{}'::text[]
    END AS blocked_by,
    NULLIF(a.body->'task'->>'agent_id', '') AS agent_id,
    NULLIF(a.body->'task'->>'goal_id', '') AS goal_id,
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
    COALESCE((e.attributes::jsonb->'task'->>'is_executable')::boolean, TRUE) AS is_executable,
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
        e.attributes::jsonb AS p,
        e.attributes::jsonb->>'phase' AS phase
    FROM cogneva_event e
    WHERE e.kind = 'task.attempted'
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
),
derived AS (
    SELECT
        t.task_id,
        ROW_NUMBER() OVER (PARTITION BY t.task_id ORDER BY t.seq)::integer AS attempt_no,
        t.at AS started_at,
        LEAD(t.at) OVER (PARTITION BY t.task_id ORDER BY t.seq) AS ended_at,
        LEAD(t.to_state) OVER (PARTITION BY t.task_id ORDER BY t.seq) AS outcome
    FROM task_transition_read t
    WHERE t.to_state = 'running'
      AND NOT EXISTS (
          SELECT 1 FROM cogneva_event f
           WHERE f.kind = 'task.attempted'
             AND f.task_id = t.task_id
      )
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
FROM folded
UNION ALL
SELECT
    task_id,
    attempt_no,
    started_at,
    ended_at,
    NULL::text AS owner,
    NULL::text AS agent_id,
    outcome,
    NULL::text AS error_code,
    NULL::text AS error_text,
    NULL::text AS result,
    NULL::text AS role,
    NULL::text AS person
FROM derived;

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
