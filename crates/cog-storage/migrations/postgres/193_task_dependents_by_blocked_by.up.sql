-- 193: Which tasks name a task in their latest blocked_by revision.
--
-- The task read folds are views over cogneva_event. blocked_by is an array in
-- the definition payload, so asking the view for dependents re-expanded every
-- historical definition event: 206k rows took ~26 seconds even when no task
-- depended on the root, and cancellation held its transaction open for that
-- whole scan. Index the array itself -- as an expression over the definition
-- payload, not as a stored column -- so the reverse lookup is answered by a
-- GIN index on the few rows that name anyone, while the event stream stays the
-- only copy of the array and no existing row has to be rewritten.
--
-- The containment lookup is over historical definitions only to find
-- candidates. The caller then reads each candidate's latest definition and
-- tests blocked_by there, so a dependency removed by a newer revision is not
-- mistaken for a live edge.
--
-- In particular there is no ALTER TABLE here: adding a stored generated column
-- takes ACCESS EXCLUSIVE on the largest table in the database and rewrites
-- every row, which cannot acquire its lock while the old replicas are reading
-- the ledger and freezes all ledger reads and writes for the whole rewrite.
-- Reads are compatible with an index build, and the partial predicate keeps
-- the JSON cast to definition events only.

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

CREATE INDEX IF NOT EXISTS idx_cogneva_event_task_blocked_by
    ON cogneva_event USING gin (task_blocked_by_array(attributes::jsonb))
    WHERE kind IN ('task_defined', 'task.defined')
      AND task_id IS NOT NULL
      AND cardinality(task_blocked_by_array(attributes::jsonb)) > 0;

COMMIT;
