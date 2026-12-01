-- 回滚把生成列与它的索引长回来。历史载荷里的旧 `input.intent_id` 没被改写，
-- 所以这一列能按同一条表达式重算出来。
ALTER TABLE task_defined
    ADD COLUMN IF NOT EXISTS intent_id TEXT GENERATED ALWAYS AS (
        (CASE WHEN input ~ '^[[:space:]]*[\[{]' THEN input::jsonb END) ->> 'intent_id'
    ) STORED;

CREATE INDEX IF NOT EXISTS idx_task_defined_intent_id
    ON task_defined(intent_id) WHERE intent_id IS NOT NULL;
