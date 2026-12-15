-- Migration: 157_retire_reason_declarer_retired
--
-- A sixth retirement reason: the registry that declared this row was itself
-- retired, so the demand has no declarer left to revise it. The rows it carried
-- (`dev_dependency_edge`: a dev-dependency edge onto a crate the public contract
-- says is not shipped) are legal under the public crate contract; they are kept
-- as retired rows by identity rather than deleted, with this reason on them.
ALTER TABLE change_ledger
    DROP CONSTRAINT IF EXISTS change_ledger_retire_reason_check;

ALTER TABLE change_ledger
    ADD CONSTRAINT change_ledger_retire_reason_check
    CHECK (retire_reason IS NULL
           OR retire_reason IN ('superseded', 'fixture', 'out_of_scope', 'surface_moved',
                                'answered_elsewhere', 'declarer_retired'));

ALTER TABLE change_ledger_retired
    DROP CONSTRAINT IF EXISTS change_ledger_retired_intake_reason_check;

ALTER TABLE change_ledger_retired
    ADD CONSTRAINT change_ledger_retired_intake_reason_check
    CHECK (reason IN ('superseded', 'fixture', 'out_of_scope', 'surface_moved',
                      'answered_elsewhere', 'declarer_retired'));
