-- 193: Which tasks name a task in their latest blocked_by revision.
--
-- The task read folds are views over cogneva_event. blocked_by is an array in
-- the definition payload, so asking the view for dependents re-expanded every
-- historical definition event: 200k rows took ~16 seconds even when no task
-- depended on the root, and cancellation held its transaction open for that
-- whole scan. Promote the array to a generated TEXT[] column (matching the
-- read fold's blocked_by type, with no JSON column in the schema) and index
-- that column; the latest-definition lookup per candidate still uses the
-- existing (task_id, rev DESC) index.
--
-- The containment lookup is over historical definitions only to find
-- candidates. The caller then reads each candidate's latest definition and
-- tests blocked_by there, so a dependency removed by a newer revision is not
-- mistaken for a live edge.

BEGIN;

CREATE OR REPLACE FUNCTION task_blocked_by_array(payload JSONB)
RETURNS TEXT[]
LANGUAGE sql IMMUTABLE PARALLEL SAFE
AS $$
    SELECT CASE
        WHEN jsonb_typeof(payload -> 'task' -> 'blocked_by') = 'array'
        THEN ARRAY(
            SELECT jsonb_array_elements_text(payload -> 'task' -> 'blocked_by')
        )
        ELSE '{}'::text[]
    END
$$;

ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS task_blocked_by TEXT[]
    GENERATED ALWAYS AS (task_blocked_by_array(attributes::jsonb)) STORED;

CREATE INDEX IF NOT EXISTS idx_cogneva_event_task_blocked_by
    ON cogneva_event USING gin (task_blocked_by)
    WHERE kind IN ('task_defined', 'task.defined')
      AND task_id IS NOT NULL
      AND cardinality(task_blocked_by) > 0;

COMMIT;
