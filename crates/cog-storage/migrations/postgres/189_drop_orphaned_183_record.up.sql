-- 189: Delete the orphaned schema_migrations row left by the abandoned 183
-- materialized head-table migration, and drop the retired compatibility view
-- and its row-fold helper now that no reader calls them.
BEGIN;
DROP VIEW IF EXISTS "task_ledger_read";
DROP FUNCTION IF EXISTS "task_ledger_read_row"(TEXT);
DELETE FROM schema_migrations
 WHERE version = 183
   AND name = 'task_definition_head';
COMMIT;
