-- 首字时延：第一段内容到达减第一帧到达。可空：非流式或没内容帧就是「没量到」，
-- 不是 0 毫秒。
-- 表由 store 首启时建：空库重放时这一步什么也不做。
ALTER TABLE IF EXISTS gateway_llm_usage ADD COLUMN IF NOT EXISTS ttft_ms BIGINT;
