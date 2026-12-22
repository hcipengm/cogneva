-- Migration: 172_change_ledger_task_id
ALTER TABLE change_ledger
    ADD COLUMN IF NOT EXISTS task_id VARCHAR(191);
CREATE UNIQUE INDEX IF NOT EXISTS idx_change_ledger_task_id
    ON change_ledger(task_id)
    WHERE task_id IS NOT NULL;
