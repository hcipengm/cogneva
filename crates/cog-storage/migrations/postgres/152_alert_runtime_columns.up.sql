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
