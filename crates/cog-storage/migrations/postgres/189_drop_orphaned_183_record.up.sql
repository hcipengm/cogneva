-- 189: Delete the orphaned schema_migrations row left by the abandoned 183
-- materialized head-table migration, whose migration file no longer exists.
-- The legacy task_ledger_read_row function stays: task_ledger_read depends on
-- it and state_backend still reads that view.
BEGIN;
DELETE FROM schema_migrations
 WHERE version = 183
   AND name = 'task_definition_head';
COMMIT;
