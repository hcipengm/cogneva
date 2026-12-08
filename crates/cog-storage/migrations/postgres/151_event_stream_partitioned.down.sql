-- 回到单表：把在线分区并回一张平表，唯一索引回到流上，身份表退役。
CREATE TABLE cogneva_event_flat (
    LIKE cogneva_event INCLUDING DEFAULTS INCLUDING GENERATED
        INCLUDING IDENTITY INCLUDING STORAGE
);

DO $$
DECLARE
    cols TEXT;
BEGIN
    SELECT string_agg(quote_ident(column_name), ', ' ORDER BY ordinal_position)
      INTO cols
      FROM information_schema.columns
     WHERE table_name = 'cogneva_event' AND is_generated = 'NEVER';
    EXECUTE format('INSERT INTO cogneva_event_flat (%s) SELECT %s FROM cogneva_event',
                   cols, cols);
END $$;

DROP TABLE cogneva_event;

ALTER TABLE cogneva_event_flat RENAME TO cogneva_event;

SELECT setval(pg_get_serial_sequence('cogneva_event', 'seq'),
              (SELECT max(seq) FROM cogneva_event));

CREATE UNIQUE INDEX cogneva_event_pkey ON cogneva_event (event_id);
CREATE UNIQUE INDEX idx_cogneva_event_idem ON cogneva_event (writer, idempotency_key);
CREATE UNIQUE INDEX idx_cogneva_event_seq ON cogneva_event (seq);
CREATE INDEX idx_cogneva_event_at ON cogneva_event (at);
CREATE INDEX idx_cogneva_event_llm_call_at ON cogneva_event (at) WHERE kind = 'llm_call';
CREATE INDEX idx_cogneva_event_agent_at ON cogneva_event (agent_id, at);
CREATE INDEX idx_cogneva_event_task_at ON cogneva_event (task_id, at) WHERE task_id IS NOT NULL;
CREATE INDEX idx_cogneva_event_session ON cogneva_event (session) WHERE session IS NOT NULL;
CREATE INDEX idx_cogneva_event_kind ON cogneva_event (kind, event_id);
CREATE INDEX idx_cogneva_event_redacted_sha256 ON cogneva_event (redacted_sha256);
CREATE INDEX idx_cogneva_event_llm_session ON cogneva_event (llm_session);
CREATE INDEX idx_cogneva_event_refused_scope ON cogneva_event (refused_scope);

DROP TABLE IF EXISTS cogneva_event_identity;
