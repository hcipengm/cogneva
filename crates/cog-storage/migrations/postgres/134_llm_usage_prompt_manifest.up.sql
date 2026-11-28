-- 提示清单：这一次发出去的每段 sha256（JSON 数组）。留底过期之后，靠它回到当时的提示。
-- `gateway_llm_usage` 由 store 首启时建；空库重放到这里时它还不存在，这条语句
-- 只给已经在跑的库补列。
ALTER TABLE IF EXISTS gateway_llm_usage ADD COLUMN IF NOT EXISTS prompt_manifest TEXT;
