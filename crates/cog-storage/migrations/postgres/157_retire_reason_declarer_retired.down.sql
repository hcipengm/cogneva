-- Migration: 157_retire_reason_declarer_retired (down)
ALTER TABLE change_ledger
    DROP CONSTRAINT IF EXISTS change_ledger_retire_reason_check;

UPDATE change_ledger
   SET state = 'pending',
       retire_reason = NULL,
       retired_at = NULL
 WHERE retire_reason = 'declarer_retired';

ALTER TABLE change_ledger
    ADD CONSTRAINT change_ledger_retire_reason_check
    CHECK (retire_reason IS NULL
           OR retire_reason IN ('superseded', 'fixture', 'out_of_scope', 'surface_moved',
                                'answered_elsewhere'));

ALTER TABLE change_ledger_retired
    DROP CONSTRAINT IF EXISTS change_ledger_retired_intake_reason_check;

DELETE FROM change_ledger_retired WHERE reason = 'declarer_retired';

ALTER TABLE change_ledger_retired
    ADD CONSTRAINT change_ledger_retired_intake_reason_check
    CHECK (reason IN ('superseded', 'fixture', 'out_of_scope', 'surface_moved',
                      'answered_elsewhere'));
