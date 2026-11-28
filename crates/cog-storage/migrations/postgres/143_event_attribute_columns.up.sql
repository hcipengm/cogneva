-- 被按键读的属性升成生成列：查询不再解析文本，列与载荷不会漂移，筛行自带索引。
--
-- 事件表由迁移建（117/119/129/130），所以这里是一次迁移拥有的形状变更，不是
-- 去改一张 store 首启才建的表。`GENERATED ALWAYS ... STORED` 在加列时就把存量
-- 算好；此后写者照旧只写 `attributes`，列由库维护。
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS redacted_sha256 TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'sha256') STORED;
CREATE INDEX IF NOT EXISTS idx_cogneva_event_redacted_sha256
    ON cogneva_event (redacted_sha256);

ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS llm_session TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'session') STORED;
CREATE INDEX IF NOT EXISTS idx_cogneva_event_llm_session
    ON cogneva_event (llm_session);

ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS refused_scope TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'refused_scope') STORED;
CREATE INDEX IF NOT EXISTS idx_cogneva_event_refused_scope
    ON cogneva_event (refused_scope);

ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS refusal_kind TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'refusal_kind') STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS usage_outcome TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'usage_outcome') STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS usage_origin TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'origin') STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS pressure_triggered TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'triggered') STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS pressure_unread TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'unread') STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS task_rev BIGINT
        GENERATED ALWAYS AS (((NULLIF(attributes, '')::jsonb) ->> 'rev')::BIGINT) STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS prompt_manifest TEXT
        GENERATED ALWAYS AS ((NULLIF(attributes, '')::jsonb) ->> 'prompt_manifest') STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS attr_input_tokens BIGINT
        GENERATED ALWAYS AS (((NULLIF(attributes, '')::jsonb) ->> 'input_tokens')::BIGINT) STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS attr_output_tokens BIGINT
        GENERATED ALWAYS AS (((NULLIF(attributes, '')::jsonb) ->> 'output_tokens')::BIGINT) STORED;
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS attr_cost_micros BIGINT
        GENERATED ALWAYS AS (((NULLIF(attributes, '')::jsonb) ->> 'cost_micros')::BIGINT) STORED;
