-- N127: Task physical projection tables retire. Reads use the event-stream
-- *_read views; the event stream is the only source of truth.
DROP TABLE IF EXISTS task_attempt;
DROP TABLE IF EXISTS task_change_identity;
DROP TABLE IF EXISTS task_design_docs;
DROP TABLE IF EXISTS task_current;
DROP TABLE IF EXISTS task_transition;
DROP TABLE IF EXISTS task_defined;
DROP FUNCTION IF EXISTS task_defined_source_row_has_one_owner();
