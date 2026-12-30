-- 191: The attempt and lease read views belong to the deleted dispatch layer.
BEGIN;
DROP VIEW IF EXISTS "task_ledger_read";
DROP VIEW IF EXISTS "task_attempt_read";
DROP VIEW IF EXISTS "task_leases";
COMMIT;
