-- The alert store creates `alerts` at process start, so a database migrated
-- from an empty schema had no table here and these statements failed. Create
-- the same shape first (the store's CREATE is IF NOT EXISTS, so a running
-- database sees a no-op).
CREATE TABLE IF NOT EXISTS alerts (
    id          TEXT PRIMARY KEY,
    rule        TEXT        NOT NULL,
    dedup_key   TEXT        NOT NULL UNIQUE,
    severity    TEXT        NOT NULL,
    state       TEXT        NOT NULL,
    message     TEXT        NOT NULL,
    labels      TEXT        NOT NULL DEFAULT '{}',
    fired_at    TIMESTAMPTZ NOT NULL,
    resolved_at TIMESTAMPTZ,
    updated_at  TIMESTAMPTZ NOT NULL
);

-- The alert store adds these columns at process start with ADD COLUMN IF NOT
-- EXISTS. A fresh schema built only from migrations therefore lacked them, and
-- the backup drill rejected any package whose alerts CSV carried them
-- (measured 2026-12-08: "package for alerts carries columns the current schema
-- no longer has: cogneva_io_face"). Declaring the same columns in a migration
-- makes a freshly migrated database equal to a running one; the runtime DDL
-- becomes a no-op.
ALTER TABLE alerts ADD COLUMN IF NOT EXISTS source TEXT;
ALTER TABLE alerts ADD COLUMN IF NOT EXISTS cogneva_io_face TEXT;
ALTER TABLE alerts ADD COLUMN IF NOT EXISTS last_seen_at TIMESTAMPTZ;
ALTER TABLE alerts ADD COLUMN IF NOT EXISTS acknowledged_at TIMESTAMPTZ;
ALTER TABLE alerts ADD COLUMN IF NOT EXISTS acknowledged_by TEXT;
ALTER TABLE alerts ADD COLUMN IF NOT EXISTS notified_at TIMESTAMPTZ;
ALTER TABLE alerts ADD COLUMN IF NOT EXISTS writer TEXT;
