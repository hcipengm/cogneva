DROP INDEX IF EXISTS idx_cogneva_event_refused_scope;
DROP INDEX IF EXISTS idx_cogneva_event_llm_session;
DROP INDEX IF EXISTS idx_cogneva_event_redacted_sha256;
ALTER TABLE cogneva_event
    DROP COLUMN IF EXISTS redacted_sha256,
    DROP COLUMN IF EXISTS llm_session,
    DROP COLUMN IF EXISTS refused_scope,
    DROP COLUMN IF EXISTS refusal_kind,
    DROP COLUMN IF EXISTS usage_outcome,
    DROP COLUMN IF EXISTS usage_origin,
    DROP COLUMN IF EXISTS pressure_triggered,
    DROP COLUMN IF EXISTS pressure_unread,
    DROP COLUMN IF EXISTS task_rev,
    DROP COLUMN IF EXISTS prompt_manifest,
    DROP COLUMN IF EXISTS attr_input_tokens,
    DROP COLUMN IF EXISTS attr_output_tokens,
    DROP COLUMN IF EXISTS attr_cost_micros;
