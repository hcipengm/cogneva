-- 188: Finish the legacy ledger projection cleanup that 185 deferred.
--
-- 185 recorded itself applied after skipping DROP on a busy database, so the
-- old views and the head table survive until a later migration actually drops
-- them. All replicas now run the inline fold and do not read these objects.
-- Acquiring the event-table lock with a bounded wait inside a retry loop keeps
-- the DDL from piling up behind a long reader: a failed attempt rolls back
-- cleanly and releases the queue before trying again.

BEGIN;

SET LOCAL lock_timeout = '5s';

DO $mig$
BEGIN
    LOOP
        BEGIN
            EXECUTE 'DROP TRIGGER IF EXISTS "cogneva_event_task_definition_head_sync" ON "cogneva_event"';
            EXECUTE 'DROP FUNCTION IF EXISTS "task_definition_head_sync"()';
            EXECUTE 'DROP VIEW IF EXISTS "task_ledger_fold_v2"';
            EXECUTE 'DROP VIEW IF EXISTS "task_ledger_cache"';
            EXECUTE 'DROP VIEW IF EXISTS "task_ledger_fold"';
            EXECUTE 'DROP TABLE IF EXISTS "task_definition_head"';
            EXIT;
        EXCEPTION
            WHEN lock_not_available THEN
                -- fixed: retry cadence while an old reader drains; each failed
                -- attempt has already released its lock wait.
                PERFORM pg_sleep(0.1);
        END;
    END LOOP;
END
$mig$;

COMMIT;
