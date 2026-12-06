-- 回退到旧信封：把终态列搬回旧的主语／actor／session_id 等列，再删新列。
-- 这是一次形状回退，不是历史改写：旧行能回的只是这组映射（agent_id→actor、
-- session→session_id、task_id→subject_id 且主语词为 task），其余旧列按空值补。
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS subject_kind TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS subject_id   TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS unit_of_work TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS attempt      INTEGER NOT NULL DEFAULT 1,
    ADD COLUMN IF NOT EXISTS batch_id     TEXT,
    ADD COLUMN IF NOT EXISTS outcome      TEXT NOT NULL DEFAULT 'ok',
    ADD COLUMN IF NOT EXISTS actor        TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS scope        TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS session_id   TEXT;

UPDATE cogneva_event SET actor = agent_id;
UPDATE cogneva_event SET subject_kind = 'task', subject_id = task_id, unit_of_work = task_id
 WHERE task_id IS NOT NULL;
UPDATE cogneva_event SET session_id = session;

DROP INDEX IF EXISTS idx_cogneva_event_agent_at;
DROP INDEX IF EXISTS idx_cogneva_event_task_at;
DROP INDEX IF EXISTS idx_cogneva_event_session;

ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS task_id_text TEXT
        GENERATED ALWAYS AS (NULLIF(attributes::jsonb ->> 'task_id', '')) STORED,
    DROP COLUMN IF EXISTS artifact_id_text,
    DROP COLUMN IF EXISTS change_kind_text,
    DROP COLUMN IF EXISTS change_scope_text,
    DROP COLUMN IF EXISTS change_literal_text,
    DROP COLUMN IF EXISTS key_id_text,
    DROP COLUMN IF EXISTS change_id_text;

ALTER TABLE cogneva_event
    DROP COLUMN IF EXISTS agent_id,
    DROP COLUMN IF EXISTS task_id,
    DROP COLUMN IF EXISTS session,
    DROP COLUMN IF EXISTS workspace;
