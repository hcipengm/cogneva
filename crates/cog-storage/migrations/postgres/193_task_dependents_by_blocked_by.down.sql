DROP INDEX IF EXISTS idx_cogneva_event_task_blocked_by;
DROP FUNCTION IF EXISTS task_blocked_by_array(TEXT);
DROP FUNCTION IF EXISTS task_blocked_by_array(JSONB);
