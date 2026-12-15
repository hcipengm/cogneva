-- Migration: 136_retire_reason_declarer_retired (down)
UPDATE change_ledger
   SET state = 'pending',
       retire_reason = NULL,
       retired_at = NULL
 WHERE retire_reason = 'declarer_retired';

ALTER TABLE change_ledger
    MODIFY COLUMN retire_reason
        ENUM('superseded', 'fixture', 'out_of_scope', 'surface_moved', 'answered_elsewhere') NULL;

DELETE FROM change_ledger_retired WHERE reason = 'declarer_retired';

ALTER TABLE change_ledger_retired
    MODIFY COLUMN reason
        ENUM('superseded', 'fixture', 'out_of_scope', 'surface_moved', 'answered_elsewhere') NOT NULL;
