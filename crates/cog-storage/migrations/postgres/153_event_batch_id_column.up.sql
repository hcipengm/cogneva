-- 批号是被筛的载荷字段：规则是「被查询的字段要有列」，筛选才走索引，也不会与
-- 载荷字节漂开（迁移 143/150 同一形状）。`batch_id` 只存在于 LLM 调用的载荷里，
-- 旧列在信封收敛（150）时退役；读它的两处（按批求和的用量读、按批取调用的流读）
-- 因此改成读这一列。
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS batch_id_text TEXT
        GENERATED ALWAYS AS (NULLIF(attributes::jsonb ->> 'batch_id', '')) STORED;

CREATE INDEX IF NOT EXISTS idx_cogneva_event_batch_id
    ON cogneva_event(batch_id_text) WHERE batch_id_text IS NOT NULL;
