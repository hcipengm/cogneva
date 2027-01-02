-- Migration: 194_restore_data_repairs
-- restore-replay: true
-- Two data/schema repairs that a package written before this version still
-- needs when it is restored into the current schema.

BEGIN;

-- schema_entries.name stores whole error messages and has no length bound.
-- idx_schema_entries_name_lower is a btree over LOWER(name): it cannot serve
-- the `%query%` ILIKE search and rejects valid rows whose name exceeds the
-- btree tuple limit. The store DDL no longer creates it.
DROP INDEX IF EXISTS idx_schema_entries_name_lower;

-- change_ledger.task_id is the task-projection row identity (`kind = 'task'`).
-- Declaration rows used to carry the derived task id too and collided with the
-- task's own projection row under idx_change_ledger_task_id. A declaration row
-- is still linked to its task through the task input and its task row.
UPDATE change_ledger
   SET task_id = NULL
 WHERE kind <> 'task'
   AND task_id IS NOT NULL;

COMMIT;
