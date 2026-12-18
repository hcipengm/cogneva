-- Migration: 160_source_row_has_one_owner
DROP TRIGGER IF EXISTS task_defined_source_row_has_one_owner ON task_defined;
DROP FUNCTION IF EXISTS task_defined_source_row_has_one_owner();
