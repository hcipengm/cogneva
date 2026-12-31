-- 192: The audit log of the retired task-projection migration has no reader.
-- It was written once while old projection tables were folded into the event
-- stream and is not a source of truth for anything current.

BEGIN;

DROP TABLE IF EXISTS "task_projection_migration_audit";

COMMIT;
