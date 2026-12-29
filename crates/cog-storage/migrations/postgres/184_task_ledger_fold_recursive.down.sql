BEGIN;

DROP VIEW IF EXISTS "task_ledger_fold_v2";
DROP INDEX IF EXISTS "idx_cogneva_event_task_defined_head";
DROP INDEX IF EXISTS "idx_cogneva_event_task_transition_head";

COMMIT;
