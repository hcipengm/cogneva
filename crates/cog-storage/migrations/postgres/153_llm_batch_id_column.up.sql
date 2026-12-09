-- `batch_id` 是 llm_call 的查询面：读侧按它把同一批调用加起来算花费。迁移 150
-- 收敛信封时删掉了这一列（它不在 48 列信封里），但载荷里一直带着它；两条读语句
-- 于是退回 `attributes::jsonb ->> 'batch_id'`，全表解析、没有索引，也绕开了
-- 「按载荷键筛就升列」那条门。这里把它按生成列加回来：写入口照旧只写载荷，列由
-- 库维护，读侧按列筛。
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS llm_batch_id TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'batch_id') STORED;

CREATE INDEX IF NOT EXISTS idx_cogneva_event_llm_batch_id
    ON cogneva_event (llm_batch_id)
    WHERE kind = 'llm_call';
