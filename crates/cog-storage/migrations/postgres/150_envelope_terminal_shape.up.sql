-- N107：信封收敛到终态 13 列（event_id／at／kind／step／payload_version／
-- agent_id／task_id／causation_id／idempotency_key／session／workspace／writer／attributes）。
-- 旧的主体列、工作单元列、尝试／批号／结局列与那套自造的 scope 词都退役；主体只有
-- 人（agent_id）与活（task_id），其余身份是内容（在 attributes 里）。
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS agent_id TEXT,
    ADD COLUMN IF NOT EXISTS task_id  TEXT,
    ADD COLUMN IF NOT EXISTS session  TEXT,
    ADD COLUMN IF NOT EXISTS workspace TEXT;

-- 回填：agent_id 取 actor；task_id 取旧主体为 task 的那些行（其余是内容身份，留在载荷里）；
-- session 取 session_id；workspace 取载荷里的 workspace_id（定义事实与员工注册带的那一格）。
-- 这几句把旧列的值搬进新列；在**已经到终态**的库上重放这一份时，旧列已经被这份
-- 迁移自己删掉了，搬的源不存在。按列在不在分开跑：终态库里这一整段没有对象可搬。
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM information_schema.columns
                WHERE table_name = 'cogneva_event' AND column_name = 'actor') THEN
        UPDATE cogneva_event SET agent_id = actor WHERE agent_id IS NULL;
    END IF;
    IF EXISTS (SELECT 1 FROM information_schema.columns
                WHERE table_name = 'cogneva_event' AND column_name = 'subject_id') THEN
        UPDATE cogneva_event
           SET task_id = subject_id
         WHERE task_id IS NULL AND subject_kind = 'task';
    END IF;
    IF EXISTS (SELECT 1 FROM information_schema.columns
                WHERE table_name = 'cogneva_event' AND column_name = 'session_id') THEN
        UPDATE cogneva_event SET session = session_id WHERE session IS NULL;
    END IF;
    UPDATE cogneva_event SET agent_id = 'unknown' WHERE agent_id IS NULL OR agent_id = '';
END $$;
UPDATE cogneva_event
   SET workspace = NULLIF(attributes::jsonb ->> 'workspace_id', '')
 WHERE workspace IS NULL
   AND attributes <> ''
   AND (attributes::jsonb ->> 'workspace_id') IS NOT NULL;

ALTER TABLE cogneva_event ALTER COLUMN agent_id SET NOT NULL;

-- 内容身份里被查询点名的那几格，走生成列（按 `a_payload_field_becomes_a_column_not_a_query`
-- 的判据：被筛的字段要有列，筛选才能走索引、也不会与载荷漂开）。
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS artifact_id_text TEXT
        GENERATED ALWAYS AS (NULLIF(attributes::jsonb ->> 'artifact_id', '')) STORED,
    ADD COLUMN IF NOT EXISTS change_kind_text TEXT
        GENERATED ALWAYS AS (NULLIF(attributes::jsonb ->> 'kind', '')) STORED,
    ADD COLUMN IF NOT EXISTS change_scope_text TEXT
        GENERATED ALWAYS AS (NULLIF(attributes::jsonb ->> 'change_scope', '')) STORED,
    ADD COLUMN IF NOT EXISTS change_literal_text TEXT
        GENERATED ALWAYS AS (NULLIF(attributes::jsonb ->> 'literal', '')) STORED,
    ADD COLUMN IF NOT EXISTS key_id_text TEXT
        GENERATED ALWAYS AS (NULLIF(attributes::jsonb ->> 'key_id', '')) STORED,
    ADD COLUMN IF NOT EXISTS change_id_text TEXT
        GENERATED ALWAYS AS (NULLIF(attributes::jsonb ->> 'change_id', '')) STORED;

-- `task_id` 已进信封列；从载荷抽它的那一列（`task_id_text`）不再有源可抽。
ALTER TABLE cogneva_event DROP COLUMN IF EXISTS task_id_text;

-- 旧列退役；依赖它们的索引随列一起删。
ALTER TABLE cogneva_event
    DROP COLUMN IF EXISTS subject_kind,
    DROP COLUMN IF EXISTS subject_id,
    DROP COLUMN IF EXISTS unit_of_work,
    DROP COLUMN IF EXISTS attempt,
    DROP COLUMN IF EXISTS batch_id,
    DROP COLUMN IF EXISTS outcome,
    DROP COLUMN IF EXISTS actor,
    DROP COLUMN IF EXISTS scope,
    DROP COLUMN IF EXISTS session_id;

-- 按新列读的回补索引：按人与活取历史，按会话取一段。
CREATE INDEX IF NOT EXISTS idx_cogneva_event_agent_at ON cogneva_event(agent_id, at);
CREATE INDEX IF NOT EXISTS idx_cogneva_event_task_at
    ON cogneva_event(task_id, at) WHERE task_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_cogneva_event_session
    ON cogneva_event(session) WHERE session IS NOT NULL;
