-- The alert store adds these columns at process start with ADD COLUMN IF NOT
-- EXISTS. A fresh schema built only from migrations therefore lacked them, and
-- the backup drill rejected any package whose alerts CSV carried them
-- (measured 2026-12-08: "package for alerts carries columns the current schema
-- no longer has: cogneva_io_face"). Declaring the same columns in a migration
-- makes a freshly migrated database equal to a running one; the runtime DDL
-- becomes a no-op.
--
-- The table itself is created by the alert store at process start, not by the
-- migration book: a database that has never run that store has no `alerts`
-- table at all, and an unguarded ALTER would make the whole migration run fail
-- on exactly the fresh databases this migration exists for. A missing table
-- means the store's own DDL will create it with these columns already; present
-- means they are added here and the store's ADD COLUMN IF NOT EXISTS is a no-op.
DO $$
BEGIN
    IF to_regclass('alerts') IS NULL THEN
        RETURN;
    END IF;
    EXECUTE 'ALTER TABLE alerts ADD COLUMN IF NOT EXISTS source TEXT';
    EXECUTE 'ALTER TABLE alerts ADD COLUMN IF NOT EXISTS cogneva_io_face TEXT';
    EXECUTE 'ALTER TABLE alerts ADD COLUMN IF NOT EXISTS last_seen_at TIMESTAMPTZ';
    EXECUTE 'ALTER TABLE alerts ADD COLUMN IF NOT EXISTS acknowledged_at TIMESTAMPTZ';
    EXECUTE 'ALTER TABLE alerts ADD COLUMN IF NOT EXISTS acknowledged_by TEXT';
    EXECUTE 'ALTER TABLE alerts ADD COLUMN IF NOT EXISTS notified_at TIMESTAMPTZ';
    EXECUTE 'ALTER TABLE alerts ADD COLUMN IF NOT EXISTS writer TEXT';
END
$$;
