-- N127 follow-up: drop any legacy task projection tables that still exist.
--
-- 167 dropped the six projection tables, but a live database rolled late can
-- still carry residue with zero rows. The read path is the event stream through
-- the *_read views; no production query reads or writes these names. Dropping
-- them again is idempotent and leaves fresh installs unchanged.

BEGIN;
DROP TABLE IF EXISTS task_defined;
DROP TABLE IF EXISTS task_current;
DROP TABLE IF EXISTS task_transition;
DROP TABLE IF EXISTS task_attempt;
DROP TABLE IF EXISTS task_change_identity;
DROP TABLE IF EXISTS task_design_docs;
DROP FUNCTION IF EXISTS task_ledger_history_is_append_only();
COMMIT;
