-- 185: Drop the abandoned task_definition_head materialized table, its sync
-- trigger and function when an earlier 183 migration left them behind. The
-- event stream remains the only source for the task ledger fold.
BEGIN;

DROP TRIGGER IF EXISTS "cogneva_event_task_definition_head_sync" ON "cogneva_event";
DROP FUNCTION IF EXISTS "task_definition_head_sync"();
DROP TABLE IF EXISTS "task_definition_head";

COMMIT;
