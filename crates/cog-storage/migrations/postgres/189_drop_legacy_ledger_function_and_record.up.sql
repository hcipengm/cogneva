-- 189: Remove the abandoned 181 row-fold helper and the orphaned 183 record.
--
-- 182 replaced the row function with a set-based view and no caller remains;
-- 183's materialized head table migration was deleted from the tree, so its
-- schema_migrations row names a migration that no longer exists. Both are
-- omitted from fresh installs' final shape; this cleans already-migrated DBs.

BEGIN;
DROP FUNCTION IF EXISTS "task_ledger_read_row"(TEXT);
DELETE FROM schema_migrations
 WHERE version = 183
   AND name = 'task_definition_head';
COMMIT;
