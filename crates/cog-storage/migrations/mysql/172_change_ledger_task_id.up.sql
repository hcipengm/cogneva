-- Migration: 172_change_ledger_task_id
ALTER TABLE change_ledger
    ADD COLUMN task_id VARCHAR(191) NULL,
    ADD UNIQUE INDEX idx_change_ledger_task_id (task_id);
