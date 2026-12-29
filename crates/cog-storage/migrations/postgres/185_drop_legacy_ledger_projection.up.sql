-- 185: Remove the transitional ledger projection once every rolling replica
-- reads the event stream inline. The head table and trigger were an earlier
-- materialized attempt; the ledger now folds `cogneva_event` directly.
--
-- A rolling update starts the new replica while old replicas are still
-- querying these legacy views; taking AccessExclusive locks then waits behind
-- those old readers and blocks the new pod's startup, so the rollout can never
-- make progress. Skip the cleanup while another client session is active; the
-- new code does not read these objects, and the drop can run on a quiet
-- database (or a fresh install) without blocking a rollout.

BEGIN;

DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM pg_stat_activity
        WHERE datname = current_database()
          AND pid <> pg_backend_pid()
          AND backend_type = 'client backend'
          AND state IS DISTINCT FROM 'idle'
    ) THEN
        RAISE NOTICE '185: other database sessions are active; deferring legacy ledger cleanup';
        RETURN;
    END IF;

    EXECUTE 'DROP TRIGGER IF EXISTS "cogneva_event_task_definition_head_sync" ON "cogneva_event"';
    EXECUTE 'DROP FUNCTION IF EXISTS "task_definition_head_sync"()';
    EXECUTE 'DROP VIEW IF EXISTS "task_ledger_fold_v2"';
    EXECUTE 'DROP VIEW IF EXISTS "task_ledger_cache"';
    EXECUTE 'DROP VIEW IF EXISTS "task_ledger_fold"';
    EXECUTE 'DROP TABLE IF EXISTS "task_definition_head"';
END
$$;

COMMIT;
