-- Migration: 172_change_ledger_task_id (down)
DROP INDEX IF EXISTS idx_change_ledger_task_id;
ALTER TABLE change_ledger DROP COLUMN IF EXISTS task_id;
