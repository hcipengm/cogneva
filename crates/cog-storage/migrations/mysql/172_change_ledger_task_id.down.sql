-- Migration: 172_change_ledger_task_id (down)
ALTER TABLE change_ledger DROP INDEX idx_change_ledger_task_id, DROP COLUMN task_id;
