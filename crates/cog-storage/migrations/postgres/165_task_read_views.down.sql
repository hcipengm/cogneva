DROP VIEW IF EXISTS task_leases;
DROP VIEW IF EXISTS task_definition_keys;
DROP VIEW IF EXISTS task_current_read;
DROP VIEW IF EXISTS task_change_identity_read;
DROP VIEW IF EXISTS task_design_docs_read;
DROP VIEW IF EXISTS task_attempt_read;
DROP VIEW IF EXISTS task_transition_read;
DROP VIEW IF EXISTS task_definition_read;
ALTER TABLE cogneva_event DROP CONSTRAINT IF EXISTS cogneva_event_task_transition_state_named;
