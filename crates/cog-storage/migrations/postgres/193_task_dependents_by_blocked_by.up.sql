-- 193: Which tasks name a task in their latest blocked_by revision.
--
-- The task read folds are views over cogneva_event. blocked_by is an array in
-- the definition payload, so asking the view for dependents re-expanded every
-- historical definition event: 200k rows took ~16 seconds even when no task
-- depended on the root, and cancellation held its transaction open for that
-- whole scan. Promote the array to a generated column (the query surface is a
-- column, not a payload cast) and index that column; the latest-definition
-- lookup per candidate still uses the existing (task_id, rev DESC) index.
--
-- The containment lookup is over historical definitions only to find
-- candidates. The caller then reads each candidate's latest definition and
-- tests blocked_by there, so a dependency removed by a newer revision is not
-- mistaken for a live edge.

BEGIN;

ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS task_blocked_by JSONB
    GENERATED ALWAYS AS (attributes::jsonb -> 'task' -> 'blocked_by') STORED;

CREATE INDEX IF NOT EXISTS idx_cogneva_event_task_blocked_by
    ON cogneva_event USING gin (task_blocked_by)
    WHERE kind IN ('task_defined', 'task.defined')
      AND task_id IS NOT NULL
      AND jsonb_typeof(task_blocked_by) = 'array';

COMMIT;
