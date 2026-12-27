-- PGE 阶段不再有索引表：阶段身份是 llm_call 自身的 stage 属性，续跑按它直接查。
-- 实测（2026-12-27 现网事件量 622k 条 llm_call）：不建索引逐行转 jsonb 查一遍
-- 要 18.2 秒，所以给这个表达式一个部分索引；两张旧的阶段副本表删掉。
DROP TABLE IF EXISTS pge_stage_call;
DROP TABLE IF EXISTS pge_stage_product;
-- 旧用量回填留下的三列生成列在生产代码里没有任何读者或写者（旧回填删除后它们
-- 一直空着）；信封列门要求每个列有人用，没人用的就删掉。
ALTER TABLE cogneva_event
    DROP COLUMN IF EXISTS attr_input_tokens,
    DROP COLUMN IF EXISTS attr_output_tokens,
    DROP COLUMN IF EXISTS attr_cost_micros;
CREATE INDEX IF NOT EXISTS idx_cogneva_event_llm_stage
    ON cogneva_event ((NULLIF(attributes, '')::jsonb ->> 'stage'))
    WHERE kind = 'llm_call';
