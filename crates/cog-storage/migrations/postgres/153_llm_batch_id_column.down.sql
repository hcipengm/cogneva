DROP INDEX IF EXISTS idx_cogneva_event_llm_batch_id;
ALTER TABLE cogneva_event DROP COLUMN IF EXISTS llm_batch_id;
