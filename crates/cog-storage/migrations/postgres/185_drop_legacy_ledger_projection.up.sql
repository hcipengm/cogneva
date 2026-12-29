-- 185: Remove the transitional ledger projection once every rolling replica
-- reads the event stream inline. The head table and trigger were an earlier
-- materialized attempt; the ledger now folds `cogneva_event` directly.

BEGIN;

-- Lock the partitioned parent before touching its trigger: dropping the trigger
-- alone locks partitions first and can deadlock with concurrent event readers.
LOCK TABLE "cogneva_event" IN ACCESS EXCLUSIVE MODE;

DROP TRIGGER IF EXISTS "cogneva_event_task_definition_head_sync" ON "cogneva_event";
DROP FUNCTION IF EXISTS "task_definition_head_sync"();
DROP VIEW IF EXISTS "task_ledger_fold_v2";
DROP VIEW IF EXISTS "task_ledger_cache";
DROP VIEW IF EXISTS "task_ledger_fold";
DROP TABLE IF EXISTS "task_definition_head";

COMMIT;
