-- N127: the event stream is the only source of truth for tasks. Older task
-- projection rows predate the task event writers or were richer than the old
-- payloads (transition detail/not_before, attempt lifecycle). Move every such
-- fact into cogneva_event before the six physical projection tables are
-- dropped, preserving the original timestamps and the original kind spellings
-- where the event stream already used them. The migration is idempotent: a
-- fact is inserted only when no matching event exists.

-- Some databases never materialized the design_docs side table even though the
-- migration version was recorded; create the empty shape so the backfill below
-- can always join it before the table is dropped.
CREATE TABLE IF NOT EXISTS task_design_docs (
    task_id    TEXT    NOT NULL,
    rev        BIGINT  NOT NULL,
    ordinal    INTEGER NOT NULL,
    doc_path   TEXT    NOT NULL,
    source_rev TEXT    NOT NULL,
    sha256     TEXT    NOT NULL,
    PRIMARY KEY (task_id, rev, ordinal)
);

-- One deployment already folded design_docs into task_defined as a jsonb
-- column; older ones kept a side table. Make both shapes available before the
-- backfill and prefer an existing column value over the side table.
ALTER TABLE task_defined
    ADD COLUMN IF NOT EXISTS design_docs JSONB NOT NULL DEFAULT '[]'::jsonb;
-- 不同部署上这一列可能是 text 或 jsonb；统一成 jsonb 再与侧表合并。
-- 先摘掉旧默认值：text 的 DEFAULT '[]' 不能被 PostgreSQL 自动转成 jsonb。
ALTER TABLE task_defined
    ALTER COLUMN design_docs DROP DEFAULT;
ALTER TABLE task_defined
    ALTER COLUMN design_docs TYPE JSONB
    USING COALESCE(NULLIF(design_docs::text, ''), '[]')::jsonb;
ALTER TABLE task_defined
    ALTER COLUMN design_docs SET DEFAULT '[]'::jsonb;

DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid
         WHERE c.relnamespace = current_schema()::regnamespace
           AND c.relname = 'task_defined'
           AND t.tgname = 'task_defined_is_append_only'
           AND NOT t.tgisinternal
    ) THEN
        EXECUTE 'ALTER TABLE task_defined DISABLE TRIGGER task_defined_is_append_only';
    END IF;
END $$;

UPDATE task_defined d
   SET design_docs = COALESCE((
       SELECT jsonb_agg(jsonb_build_object(
                  'doc_path', dd.doc_path,
                  'source_rev', dd.source_rev,
                  'sha256', dd.sha256)
              ORDER BY dd.ordinal)
         FROM task_design_docs dd
        WHERE dd.task_id = d.task_id AND dd.rev = d.rev
   ), '[]'::jsonb)
 WHERE d.design_docs = '[]'::jsonb
   AND EXISTS (
       SELECT 1 FROM task_design_docs dd
        WHERE dd.task_id = d.task_id AND dd.rev = d.rev
   );

DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid
         WHERE c.relnamespace = current_schema()::regnamespace
           AND c.relname = 'task_defined'
           AND t.tgname = 'task_defined_is_append_only'
           AND NOT t.tgisinternal
    ) THEN
        EXECUTE 'ALTER TABLE task_defined ENABLE TRIGGER task_defined_is_append_only';
    END IF;
END $$;

-- Legacy definition events carried no workspace cell at all while the old
-- projection table knew it. Repair the envelope column only; payload bytes stay
-- untouched, and the read view can take the envelope workspace directly.
UPDATE cogneva_event e
   SET workspace = d.workspace_id
  FROM task_defined d
 WHERE e.kind IN ('task_defined', 'task.defined')
   AND e.task_id = d.task_id
   AND COALESCE(e.task_rev, 1) = d.rev
   AND NULLIF(e.workspace, '') IS NULL;

-- Definitions missing from the stream. The full Task JSON is reconstructed
-- from the old row; the event stream remains the only place a definition
-- revision is stored after this migration.
WITH source AS (
    SELECT d.*,
           COALESCE(d.design_docs, '[]'::jsonb) AS design_docs_json
      FROM task_defined d
),
missing AS (
    SELECT s.*,
           UPPER(SUBSTR(MD5('legacy-def|' || s.task_id || '|' || s.rev), 1, 26)) AS slot
      FROM source s
     WHERE NOT EXISTS (
           SELECT 1 FROM cogneva_event e
            WHERE e.kind IN ('task_defined', 'task.defined')
              AND e.task_id = s.task_id
              AND COALESCE(e.task_rev, 1) = s.rev
     )
),
payload AS (
    SELECT m.*,
           jsonb_build_object(
               'rev', m.rev,
               'workspace_id', m.workspace_id,
               'task', jsonb_build_object(
                   'id', m.task_id,
                   'task_type', m.kind,
                   'input', CASE WHEN NULLIF(m.input, '') IS NULL
                                 THEN 'null'::jsonb ELSE m.input::jsonb END,
                   'terminal', COALESCE(m.terminal, ''),
                   'now', COALESCE(m.now, ''),
                   'gap', COALESCE(m.gap, ''),
                   'design_docs', m.design_docs_json,
                   'blocked_by', COALESCE(to_jsonb(m.blocked_by), '[]'::jsonb),
                   'priority', m.priority,
                   'max_retries', m.max_retries,
                   'created_at', to_jsonb(m.created_at),
                   'declared_duration_seconds', m.declared_duration_seconds,
                   'is_executable', m.is_executable,
                   'agent_id', m.agent_id,
                   'event_id', m.event_id,
                   'parent_task_id', m.parent_task_id,
                   'sink_task_id', m.sink_task_id,
                   'face_id', m.face_id,
                   'venue', m.venue,
                   'owner_unit', m.owner_unit,
                   'bound_by_handover_id', m.bound_by_handover_id,
                   'submitted_by', m.submitted_by,
                   'workspace_id', m.workspace_id,
                   'action_planner_meta', CASE
                       WHEN m.planner_verified IS NULL
                        AND m.planner_version IS NULL
                        AND m.planner_note IS NULL
                        AND m.planner_source IS NULL
                        AND m.planner_confidence IS NULL
                        AND m.planner_at IS NULL
                       THEN NULL
                       ELSE jsonb_build_object(
                           'verified', COALESCE(m.planner_verified, FALSE),
                           'version', m.planner_version,
                           'note', m.planner_note,
                           'source', m.planner_source,
                           'confidence', m.planner_confidence,
                           'timestamp', to_jsonb(m.planner_at))
                   END
               )
           ) AS attrs
      FROM missing m
),
slots AS (
    INSERT INTO cogneva_event_identity (event_id, writer, idempotency_key, at)
    SELECT p.slot, 'legacy-task-table-backfill',
           'legacy-defined:' || p.task_id || ':' || p.rev, p.at
      FROM payload p
    ON CONFLICT DO NOTHING
    RETURNING event_id
)
INSERT INTO cogneva_event
    (event_id, at, kind, step, payload_version, agent_id, task_id, causation_id,
     idempotency_key, workspace, writer, attributes)
SELECT p.slot, p.at, 'task.defined', 'defined', 1,
       COALESCE(NULLIF(p.submitted_by, ''), 'storage'),
       p.task_id,
       CASE WHEN NULLIF(p.input, '') IS NULL THEN NULL
            ELSE NULLIF(p.input::jsonb ->> 'intent_id', '') END,
       'legacy-defined:' || p.task_id || ':' || p.rev,
       p.workspace_id,
       'legacy-task-table-backfill',
       p.attrs::text
  FROM payload p
  JOIN slots s ON s.event_id = p.slot;

-- State transitions: missing rows and rows whose detail/not_before the old
-- event writer dropped. The supplemental event carries the complete row and
-- the view deduplicates by (task_id, seq), keeping the newer event.
WITH candidates AS (
    SELECT t.*,
           UPPER(SUBSTR(MD5('legacy-tr|' || t.task_id || '|' || t.seq), 1, 26)) AS slot,
           COALESCE((
               SELECT d.workspace_id FROM task_defined d
                WHERE d.task_id = t.task_id ORDER BY d.rev DESC LIMIT 1
           ), '') AS workspace_id
      FROM task_transition t
     WHERE NOT EXISTS (
           SELECT 1 FROM cogneva_event e
            WHERE e.kind IN ('task_transition', 'task.transitioned')
              AND e.task_id = t.task_id
              AND COALESCE(
                      NULLIF(e.attributes::jsonb ->> 'seq', '')::bigint,
                      NULLIF(substring(e.idempotency_key from '([0-9]+)$'), '')::bigint
                  ) = t.seq
              AND e.attributes::jsonb ->> 'from' IS NOT DISTINCT FROM t.from_state
              AND e.attributes::jsonb ->> 'to' IS NOT DISTINCT FROM t.to_state
              AND e.attributes::jsonb ->> 'actor' IS NOT DISTINCT FROM t.actor
              AND e.attributes::jsonb ->> 'cause' IS NOT DISTINCT FROM t.cause
              AND e.attributes::jsonb ->> 'detail' IS NOT DISTINCT FROM t.detail
              AND NULLIF(e.attributes::jsonb ->> 'not_before', '')::timestamptz
                  IS NOT DISTINCT FROM t.not_before
     )
),
payload AS (
    SELECT c.*,
           jsonb_build_object(
               'from', c.from_state,
               'to', c.to_state,
               'actor', COALESCE(c.actor, ''),
               'cause', COALESCE(c.cause, ''),
               'seq', c.seq,
               'detail', c.detail,
               'not_before', to_jsonb(c.not_before)
           ) AS attrs
      FROM candidates c
),
slots AS (
    INSERT INTO cogneva_event_identity (event_id, writer, idempotency_key, at)
    SELECT p.slot, 'legacy-task-table-backfill',
           'legacy-transition:' || p.task_id || ':' || p.seq, p.at
      FROM payload p
    ON CONFLICT DO NOTHING
    RETURNING event_id
)
INSERT INTO cogneva_event
    (event_id, at, kind, step, payload_version, agent_id, task_id, causation_id,
     idempotency_key, workspace, writer, attributes)
SELECT p.slot, p.at, 'task.transitioned', p.to_state, 1,
       COALESCE(NULLIF(p.actor, ''), 'storage'),
       p.task_id,
       NULL,
       'legacy-transition:' || p.task_id || ':' || p.seq,
       NULLIF(p.workspace_id, ''),
       'legacy-task-table-backfill',
       p.attrs::text
  FROM payload p
  JOIN slots s ON s.event_id = p.slot;

-- Attempts: the old event writers never emitted attempt facts, so every
-- task_attempt row becomes a task.attempted fact with the row's timestamps.
WITH candidates AS (
    SELECT a.*,
           UPPER(SUBSTR(MD5('legacy-attempt|' || a.task_id || '|' || a.attempt_no), 1, 26)) AS slot,
           COALESCE((
               SELECT d.workspace_id FROM task_defined d
                WHERE d.task_id = a.task_id ORDER BY d.rev DESC LIMIT 1
           ), '') AS workspace_id
      FROM task_attempt a
     WHERE NOT EXISTS (
           SELECT 1 FROM cogneva_event e
            WHERE e.kind = 'task.attempted'
              AND e.task_id = a.task_id
              AND NULLIF(e.attributes::jsonb ->> 'attempt_no', '')::integer = a.attempt_no
     )
),
payload AS (
    SELECT c.*,
           jsonb_build_object(
               'phase', CASE WHEN c.ended_at IS NOT NULL THEN 'ended' ELSE 'started' END,
               'attempt_no', c.attempt_no,
               'started_at', to_jsonb(c.started_at),
               'ended_at', to_jsonb(c.ended_at),
               'owner', c.owner,
               'agent_id', c.agent_id,
               'outcome', c.outcome,
               'error_code', c.error_code,
               'error_text', c.error_text,
               'result', c.result,
               'role', c.role,
               'person', c.person
           ) AS attrs
      FROM candidates c
),
slots AS (
    INSERT INTO cogneva_event_identity (event_id, writer, idempotency_key, at)
    SELECT p.slot, 'legacy-task-table-backfill',
           'legacy-attempt:' || p.task_id || ':' || p.attempt_no,
           COALESCE(p.started_at, p.ended_at, NOW())
      FROM payload p
    ON CONFLICT DO NOTHING
    RETURNING event_id
)
INSERT INTO cogneva_event
    (event_id, at, kind, step, payload_version, agent_id, task_id, causation_id,
     idempotency_key, workspace, writer, attributes)
SELECT p.slot,
       COALESCE(p.started_at, p.ended_at, NOW()),
       'task.attempted',
       CASE WHEN p.ended_at IS NOT NULL THEN 'ended' ELSE 'started' END,
       1,
       COALESCE(NULLIF(p.agent_id, ''), NULLIF(p.owner, ''), 'storage'),
       p.task_id,
       NULL,
       'legacy-attempt:' || p.task_id || ':' || p.attempt_no,
       NULLIF(p.workspace_id, ''),
       'legacy-task-table-backfill',
       p.attrs::text
  FROM payload p
  JOIN slots s ON s.event_id = p.slot;

-- Lease presence is not derivable from transitions, so preserve the active
-- lease cells of the old current projection as task.leased facts as well.
WITH candidates AS (
    SELECT c.*,
           COALESCE(c.lease_expires_at, c.updated_at) AS expires_at,
           UPPER(SUBSTR(MD5('legacy-lease|' || c.task_id || '|' || c.lease_owner
                            || '|' || COALESCE(c.lease_expires_at, c.updated_at)),
                1, 26)) AS slot
      FROM task_current c
     WHERE c.lease_owner IS NOT NULL
       AND NOT EXISTS (
           SELECT 1 FROM cogneva_event e
            WHERE e.kind IN ('task', 'task.leased')
              AND e.step = 'leased'
              AND e.task_id = c.task_id
              AND e.attributes::jsonb ->> 'owner' = c.lease_owner
              AND NULLIF(e.attributes::jsonb ->> 'expires_at', '')::timestamptz
                  IS NOT DISTINCT FROM c.lease_expires_at
       )
),
payload AS (
    SELECT c.*,
           jsonb_build_object(
               'owner', c.lease_owner,
               'expires_at', to_jsonb(c.expires_at)
           ) AS attrs
      FROM candidates c
),
slots AS (
    INSERT INTO cogneva_event_identity (event_id, writer, idempotency_key, at)
    SELECT p.slot, 'legacy-task-table-backfill',
           'legacy-lease:' || p.task_id || ':' || p.lease_owner || ':'
               || extract(epoch from p.expires_at)::text,
           p.updated_at
      FROM payload p
    ON CONFLICT DO NOTHING
    RETURNING event_id
)
INSERT INTO cogneva_event
    (event_id, at, kind, step, payload_version, agent_id, task_id, causation_id,
     idempotency_key, workspace, writer, attributes)
SELECT p.slot, p.updated_at, 'task.leased', 'leased', 1,
       p.lease_owner,
       p.task_id,
       NULL,
       'legacy-lease:' || p.task_id || ':' || p.lease_owner || ':'
           || extract(epoch from p.expires_at)::text,
       p.workspace_id,
       'legacy-task-table-backfill',
       p.attrs::text
  FROM payload p
  JOIN slots s ON s.event_id = p.slot;

-- The six tables are about to be dropped. Refuse to drop them if any row
-- still lacks a fact in the stream; a silent loss here would be unrecoverable.
DO $$
DECLARE
    missing_def bigint;
    missing_tr bigint;
    missing_attempt bigint;
BEGIN
    SELECT count(*) INTO missing_def
      FROM task_defined d
     WHERE NOT EXISTS (
           SELECT 1 FROM cogneva_event e
            WHERE e.kind IN ('task_defined', 'task.defined')
              AND e.task_id = d.task_id
              AND COALESCE(e.task_rev, 1) = d.rev
     );
    SELECT count(*) INTO missing_tr
      FROM task_transition t
     WHERE NOT EXISTS (
           SELECT 1 FROM cogneva_event e
            WHERE e.kind IN ('task_transition', 'task.transitioned')
              AND e.task_id = t.task_id
              AND COALESCE(
                    NULLIF(e.attributes::jsonb ->> 'seq', '')::bigint,
                    NULLIF(substring(e.idempotency_key from '([0-9]+)$'), '')::bigint
                  ) = t.seq
     );
    SELECT count(*) INTO missing_attempt
      FROM task_attempt a
     WHERE NOT EXISTS (
           SELECT 1 FROM cogneva_event e
            WHERE e.kind = 'task.attempted'
              AND e.task_id = a.task_id
              AND NULLIF(e.attributes::jsonb ->> 'attempt_no', '')::integer = a.attempt_no
     );
    IF missing_def > 0 OR missing_tr > 0 OR missing_attempt > 0 THEN
        RAISE EXCEPTION
            'N127 backfill incomplete: missing definitions=%, transitions=%, attempts=%',
            missing_def, missing_tr, missing_attempt;
    END IF;
END $$;
