DROP TRIGGER IF EXISTS "cogneva_event_task_ledger_cache_sync" ON "cogneva_event";
DROP FUNCTION IF EXISTS "task_ledger_cache_sync"();
DROP FUNCTION IF EXISTS "task_ledger_cache_recompute"(TEXT);
DROP FUNCTION IF EXISTS "rebuild_task_ledger_cache"();
DROP FUNCTION IF EXISTS "task_ledger_cache_row"(TEXT);
DROP TABLE IF EXISTS task_ledger_cache;
