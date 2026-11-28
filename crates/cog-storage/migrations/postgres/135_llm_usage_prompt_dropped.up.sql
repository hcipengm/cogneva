-- 这一份提示在装配时被挤掉了多少条更早的消息；null 是「没量到/没裁」。
-- 同上：store 建的表，空库重放时这一步什么也不做。
ALTER TABLE IF EXISTS gateway_llm_usage ADD COLUMN IF NOT EXISTS prompt_dropped BIGINT;
