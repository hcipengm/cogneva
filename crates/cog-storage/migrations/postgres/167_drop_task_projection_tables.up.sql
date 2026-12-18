-- N127: Task physical projection tables retire. Reads use the event-stream
-- *_read views; the event stream is the only source of truth.
--
-- Each DROP runs in its own transaction: dropping six tables in one
-- transaction takes locks on a second table while an old process still holds
-- an AccessShare lock on the first, which PostgreSQL aborts as a deadlock
-- during a rolling deployment. One table per transaction acquires one lock at
-- a time, so the old reader either finishes or waits; the remaining drops are
-- retried idempotently after a partial failure.

BEGIN;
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
COMMIT;

BEGIN;
CREATE TABLE IF NOT EXISTS task_projection_migration_audit (
    migration    TEXT NOT NULL,
    source_table TEXT NOT NULL,
    column_name  TEXT NOT NULL,
    checked_rows BIGINT NOT NULL,
    diff_rows    BIGINT NOT NULL,
    disposition  TEXT NOT NULL,
    recorded_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (migration, source_table, column_name)
);

DO $audit$
BEGIN
IF to_regclass('public.task_defined') IS NOT NULL THEN
EXECUTE $stmt$
WITH v AS MATERIALIZED (SELECT * FROM task_definition_read), a AS (
    SELECT count(*) AS checked, count(*) FILTER (WHERE v.task_id IS NULL) AS "missing_rows", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.rev IS DISTINCT FROM d.rev) AS "rev", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.at IS DISTINCT FROM d.at) AS "at", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.workspace_id IS DISTINCT FROM d.workspace_id) AS "workspace_id", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.kind IS DISTINCT FROM d.kind) AS "kind", count(*) FILTER (WHERE v.task_id IS NOT NULL AND nullif(v.input,'')::jsonb IS DISTINCT FROM nullif(d.input,'')::jsonb) AS "input", count(*) FILTER (WHERE v.task_id IS NOT NULL AND coalesce(nullif(v.design_docs,'')::jsonb,'[]'::jsonb) IS DISTINCT FROM coalesce(d.design_docs,'[]'::jsonb)) AS "design_docs", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.created_at IS DISTINCT FROM d.created_at) AS "created_at", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.priority IS DISTINCT FROM d.priority) AS "priority", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.max_retries IS DISTINCT FROM d.max_retries) AS "max_retries", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.declared_duration_seconds IS DISTINCT FROM d.declared_duration_seconds) AS "declared_duration_seconds", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.is_executable IS DISTINCT FROM d.is_executable) AS "is_executable", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.blocked_by IS DISTINCT FROM d.blocked_by) AS "blocked_by", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.agent_id IS DISTINCT FROM d.agent_id) AS "agent_id", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.goal_id IS DISTINCT FROM d.goal_id) AS "goal_id", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.parent_task_id IS DISTINCT FROM d.parent_task_id) AS "parent_task_id", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.sink_task_id IS DISTINCT FROM d.sink_task_id) AS "sink_task_id", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.face_id IS DISTINCT FROM d.face_id) AS "face_id", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.venue IS DISTINCT FROM d.venue) AS "venue", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.owner_unit IS DISTINCT FROM d.owner_unit) AS "owner_unit", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.bound_by_handover_id IS DISTINCT FROM d.bound_by_handover_id) AS "bound_by_handover_id", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.submitted_by IS DISTINCT FROM d.submitted_by) AS "submitted_by", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.planner_verified IS DISTINCT FROM d.planner_verified) AS "planner_verified", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.planner_version IS DISTINCT FROM d.planner_version) AS "planner_version", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.planner_note IS DISTINCT FROM d.planner_note) AS "planner_note", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.planner_source IS DISTINCT FROM (CASE WHEN d.planner_source IN ('UserProvided','user_provided') THEN 'user_provided' WHEN d.planner_source IN ('Optimized','optimized') THEN 'optimized' WHEN d.planner_source IN ('Decomposed','decomposed') THEN 'decomposed' ELSE d.planner_source END)) AS "planner_source", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.planner_confidence IS DISTINCT FROM d.planner_confidence) AS "planner_confidence", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.planner_at IS DISTINCT FROM d.planner_at) AS "planner_at", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.terminal IS DISTINCT FROM d.terminal) AS "terminal", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.now IS DISTINCT FROM d.now) AS "now", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.gap IS DISTINCT FROM d.gap) AS "gap"
      FROM public.task_defined d
      LEFT JOIN v ON v.task_id=d.task_id AND v.rev=d.rev
)
INSERT INTO task_projection_migration_audit
    (migration, source_table, column_name, checked_rows, diff_rows, disposition)
SELECT '167', 'task_defined', x.col, a.checked, x.diff,
       CASE WHEN x.diff = 0 THEN 'match'
            WHEN x.col = 'missing_rows' THEN 'missing'
            ELSE 'accepted_projection_drift' END
  FROM a
  CROSS JOIN LATERAL (VALUES ('missing_rows', a."missing_rows"), ('rev', a."rev"), ('at', a."at"), ('workspace_id', a."workspace_id"), ('kind', a."kind"), ('input', a."input"), ('design_docs', a."design_docs"), ('created_at', a."created_at"), ('priority', a."priority"), ('max_retries', a."max_retries"), ('declared_duration_seconds', a."declared_duration_seconds"), ('is_executable', a."is_executable"), ('blocked_by', a."blocked_by"), ('agent_id', a."agent_id"), ('goal_id', a."goal_id"), ('parent_task_id', a."parent_task_id"), ('sink_task_id', a."sink_task_id"), ('face_id', a."face_id"), ('venue', a."venue"), ('owner_unit', a."owner_unit"), ('bound_by_handover_id', a."bound_by_handover_id"), ('submitted_by', a."submitted_by"), ('planner_verified', a."planner_verified"), ('planner_version', a."planner_version"), ('planner_note', a."planner_note"), ('planner_source', a."planner_source"), ('planner_confidence', a."planner_confidence"), ('planner_at', a."planner_at"), ('terminal', a."terminal"), ('now', a."now"), ('gap', a."gap")) AS x(col, diff)
ON CONFLICT (migration, source_table, column_name) DO UPDATE SET
    checked_rows = EXCLUDED.checked_rows, diff_rows = EXCLUDED.diff_rows,
    disposition = EXCLUDED.disposition, recorded_at = NOW();
$stmt$;
END IF;
END
$audit$;

DO $audit$
BEGIN
IF to_regclass('public.task_transition') IS NOT NULL THEN
EXECUTE $stmt$
WITH v AS MATERIALIZED (SELECT * FROM task_transition_read), a AS (
    SELECT count(*) AS checked, count(*) FILTER (WHERE v.task_id IS NULL) AS "missing_rows", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.at IS DISTINCT FROM d.at) AS "at", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.from_state IS DISTINCT FROM d.from_state) AS "from_state", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.to_state IS DISTINCT FROM d.to_state) AS "to_state", count(*) FILTER (WHERE v.task_id IS NOT NULL AND coalesce(v.actor,'') IS DISTINCT FROM coalesce(d.actor,'')) AS "actor", count(*) FILTER (WHERE v.task_id IS NOT NULL AND coalesce(v.cause,'') IS DISTINCT FROM coalesce(d.cause,'')) AS "cause", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.detail IS DISTINCT FROM d.detail) AS "detail", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.not_before IS DISTINCT FROM d.not_before) AS "not_before"
      FROM public.task_transition d
      LEFT JOIN v ON v.task_id=d.task_id AND v.seq=d.seq
)
INSERT INTO task_projection_migration_audit
    (migration, source_table, column_name, checked_rows, diff_rows, disposition)
SELECT '167', 'task_transition', x.col, a.checked, x.diff,
       CASE WHEN x.diff = 0 THEN 'match'
            WHEN x.col = 'missing_rows' THEN 'missing'
            ELSE 'accepted_projection_drift' END
  FROM a
  CROSS JOIN LATERAL (VALUES ('missing_rows', a."missing_rows"), ('at', a."at"), ('from_state', a."from_state"), ('to_state', a."to_state"), ('actor', a."actor"), ('cause', a."cause"), ('detail', a."detail"), ('not_before', a."not_before")) AS x(col, diff)
ON CONFLICT (migration, source_table, column_name) DO UPDATE SET
    checked_rows = EXCLUDED.checked_rows, diff_rows = EXCLUDED.diff_rows,
    disposition = EXCLUDED.disposition, recorded_at = NOW();
$stmt$;
END IF;
END
$audit$;


INSERT INTO task_projection_migration_audit
    (migration, source_table, column_name, checked_rows, diff_rows, disposition)
SELECT '167', 'task_transition', 'failure_payer', count(*),
       count(*) FILTER (WHERE failure_payer IS NOT NULL), 'only_in_event_stream'
  FROM task_transition_read
ON CONFLICT (migration, source_table, column_name) DO UPDATE SET
    checked_rows = EXCLUDED.checked_rows, diff_rows = EXCLUDED.diff_rows,
    disposition = EXCLUDED.disposition, recorded_at = NOW();

DO $audit$
BEGIN
IF to_regclass('public.task_attempt') IS NOT NULL THEN
EXECUTE $stmt$
WITH v AS MATERIALIZED (SELECT * FROM task_attempt_read), a AS (
    SELECT count(*) AS checked, count(*) FILTER (WHERE v.task_id IS NULL) AS "missing_rows", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.started_at IS DISTINCT FROM d.started_at) AS "started_at", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.ended_at IS DISTINCT FROM d.ended_at) AS "ended_at", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.owner IS DISTINCT FROM d.owner) AS "owner", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.agent_id IS DISTINCT FROM d.agent_id) AS "agent_id", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.outcome IS DISTINCT FROM d.outcome) AS "outcome", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.error_code IS DISTINCT FROM d.error_code) AS "error_code", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.error_text IS DISTINCT FROM d.error_text) AS "error_text", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.result IS DISTINCT FROM d.result) AS "result", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.role IS DISTINCT FROM d.role) AS "role", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.person IS DISTINCT FROM d.person) AS "person"
      FROM public.task_attempt d
      LEFT JOIN v ON v.task_id=d.task_id AND v.attempt_no=d.attempt_no
)
INSERT INTO task_projection_migration_audit
    (migration, source_table, column_name, checked_rows, diff_rows, disposition)
SELECT '167', 'task_attempt', x.col, a.checked, x.diff,
       CASE WHEN x.diff = 0 THEN 'match'
            WHEN x.col = 'missing_rows' THEN 'missing'
            ELSE 'accepted_projection_drift' END
  FROM a
  CROSS JOIN LATERAL (VALUES ('missing_rows', a."missing_rows"), ('started_at', a."started_at"), ('ended_at', a."ended_at"), ('owner', a."owner"), ('agent_id', a."agent_id"), ('outcome', a."outcome"), ('error_code', a."error_code"), ('error_text', a."error_text"), ('result', a."result"), ('role', a."role"), ('person', a."person")) AS x(col, diff)
ON CONFLICT (migration, source_table, column_name) DO UPDATE SET
    checked_rows = EXCLUDED.checked_rows, diff_rows = EXCLUDED.diff_rows,
    disposition = EXCLUDED.disposition, recorded_at = NOW();
$stmt$;
END IF;
END
$audit$;

DO $audit$
BEGIN
IF to_regclass('public.task_current') IS NOT NULL THEN
EXECUTE $stmt$
WITH v AS MATERIALIZED (SELECT * FROM task_current_read), a AS (
    SELECT count(*) AS checked, count(*) FILTER (WHERE v.task_id IS NULL) AS "missing_rows", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.workspace_id IS DISTINCT FROM d.workspace_id) AS "workspace_id", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.state IS DISTINCT FROM d.state) AS "state", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.as_of_seq IS DISTINCT FROM d.as_of_seq) AS "as_of_seq", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.def_rev IS DISTINCT FROM d.def_rev) AS "def_rev", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.updated_at IS DISTINCT FROM d.updated_at) AS "updated_at", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.attempt_no IS DISTINCT FROM d.attempt_no) AS "attempt_no", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.started_at IS DISTINCT FROM d.started_at) AS "started_at", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.lease_owner IS DISTINCT FROM d.lease_owner) AS "lease_owner", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.lease_expires_at IS DISTINCT FROM d.lease_expires_at) AS "lease_expires_at", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.retry_not_before IS DISTINCT FROM d.retry_not_before) AS "retry_not_before", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.retry_count IS DISTINCT FROM d.retry_count) AS "retry_count", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.error_code IS DISTINCT FROM d.error_code) AS "error_code", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.error_text IS DISTINCT FROM d.error_text) AS "error_text"
      FROM public.task_current d
      LEFT JOIN v ON v.task_id=d.task_id
)
INSERT INTO task_projection_migration_audit
    (migration, source_table, column_name, checked_rows, diff_rows, disposition)
SELECT '167', 'task_current', x.col, a.checked, x.diff,
       CASE WHEN x.diff = 0 THEN 'match'
            WHEN x.col = 'missing_rows' THEN 'missing'
            ELSE 'accepted_projection_drift' END
  FROM a
  CROSS JOIN LATERAL (VALUES ('missing_rows', a."missing_rows"), ('workspace_id', a."workspace_id"), ('state', a."state"), ('as_of_seq', a."as_of_seq"), ('def_rev', a."def_rev"), ('updated_at', a."updated_at"), ('attempt_no', a."attempt_no"), ('started_at', a."started_at"), ('lease_owner', a."lease_owner"), ('lease_expires_at', a."lease_expires_at"), ('retry_not_before', a."retry_not_before"), ('retry_count', a."retry_count"), ('error_code', a."error_code"), ('error_text', a."error_text")) AS x(col, diff)
ON CONFLICT (migration, source_table, column_name) DO UPDATE SET
    checked_rows = EXCLUDED.checked_rows, diff_rows = EXCLUDED.diff_rows,
    disposition = EXCLUDED.disposition, recorded_at = NOW();
$stmt$;
END IF;
END
$audit$;

DO $audit$
BEGIN
IF to_regclass('public.task_change_identity') IS NOT NULL THEN
EXECUTE $stmt$
WITH v AS MATERIALIZED (SELECT * FROM task_change_identity_read), a AS (
    SELECT count(*) AS checked, count(*) FILTER (WHERE v.task_id IS NULL) AS "missing_rows", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.kind IS DISTINCT FROM d.kind) AS "kind", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.scope IS DISTINCT FROM d.scope) AS "scope", count(*) FILTER (WHERE v.task_id IS NOT NULL AND v.literal IS DISTINCT FROM d.literal) AS "literal"
      FROM public.task_change_identity d
      LEFT JOIN v ON v.task_id=d.task_id AND v.rev=d.rev AND v.ordinal=d.ordinal
)
INSERT INTO task_projection_migration_audit
    (migration, source_table, column_name, checked_rows, diff_rows, disposition)
SELECT '167', 'task_change_identity', x.col, a.checked, x.diff,
       CASE WHEN x.diff = 0 THEN 'match'
            WHEN x.col = 'missing_rows' THEN 'missing'
            ELSE 'accepted_projection_drift' END
  FROM a
  CROSS JOIN LATERAL (VALUES ('missing_rows', a."missing_rows"), ('kind', a."kind"), ('scope', a."scope"), ('literal', a."literal")) AS x(col, diff)
ON CONFLICT (migration, source_table, column_name) DO UPDATE SET
    checked_rows = EXCLUDED.checked_rows, diff_rows = EXCLUDED.diff_rows,
    disposition = EXCLUDED.disposition, recorded_at = NOW();
$stmt$;
END IF;
END
$audit$;

DO $$
DECLARE
    missing_rows BIGINT;
    row_total BIGINT;
    view_total BIGINT;
BEGIN
    SELECT COALESCE(SUM(diff_rows), 0) INTO missing_rows
      FROM task_projection_migration_audit
     WHERE migration = '167' AND column_name = 'missing_rows';
    IF missing_rows > 0 THEN
        RAISE EXCEPTION 'N127 full-field audit: % legacy projection rows are absent from the read views', missing_rows;
    END IF;
    IF to_regclass('public.task_defined') IS NOT NULL THEN
        SELECT count(*) INTO row_total FROM public.task_defined;
        SELECT count(*) INTO view_total FROM public.task_definition_read;
        INSERT INTO task_projection_migration_audit
            (migration, source_table, column_name, checked_rows, diff_rows, disposition)
        VALUES ('167', 'task_definition_read', 'extra_event_rows', view_total, GREATEST(view_total - row_total, 0), 'accepted_event_history')
        ON CONFLICT (migration, source_table, column_name)
        DO UPDATE SET checked_rows = EXCLUDED.checked_rows, diff_rows = EXCLUDED.diff_rows, disposition = EXCLUDED.disposition, recorded_at = NOW();
    END IF;
END $$;
COMMIT;

BEGIN;
DROP TABLE IF EXISTS task_attempt;
COMMIT;

BEGIN;
DROP TABLE IF EXISTS task_change_identity;
COMMIT;

BEGIN;
DROP TABLE IF EXISTS task_design_docs;
COMMIT;

BEGIN;
DROP TABLE IF EXISTS task_current;
COMMIT;

BEGIN;
DROP TABLE IF EXISTS task_transition;
COMMIT;

BEGIN;
DROP TABLE IF EXISTS task_defined;
COMMIT;

BEGIN;
DROP FUNCTION IF EXISTS task_defined_source_row_has_one_owner();
COMMIT;
