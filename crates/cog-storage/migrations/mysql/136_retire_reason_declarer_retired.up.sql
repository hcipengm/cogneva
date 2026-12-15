-- Migration: 136_retire_reason_declarer_retired
--
-- See the Postgres migration of the same name for what the reason means and why
-- the rows are retired by identity rather than deleted.
ALTER TABLE change_ledger
    MODIFY COLUMN retire_reason
        ENUM('superseded', 'fixture', 'out_of_scope', 'surface_moved', 'answered_elsewhere',
             'declarer_retired') NULL;

ALTER TABLE change_ledger_retired
    MODIFY COLUMN reason
        ENUM('superseded', 'fixture', 'out_of_scope', 'surface_moved', 'answered_elsewhere',
             'declarer_retired') NOT NULL;
