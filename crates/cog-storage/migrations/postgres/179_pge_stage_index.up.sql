-- PGE 采纳事实按阶段标记取最新一条；只有多调用或 harvest 阶段会写，量小但查得频繁。
CREATE INDEX IF NOT EXISTS idx_cogneva_event_pge_stage
    ON cogneva_event ((NULLIF(attributes, '')::jsonb ->> 'stage'))
    WHERE kind = 'pge_stage';
