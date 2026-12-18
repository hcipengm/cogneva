-- The event envelope's task_id is the only task id. Historical llm_call and
-- intent_triaged rows carried task_id in the payload before the envelope
-- carried it; repair those envelope cells once from the compatibility
-- generated column, then remove that duplicate source.
UPDATE cogneva_event
SET task_id = payload_task_id
WHERE task_id IS NULL
  AND payload_task_id IS NOT NULL;

DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM cogneva_event
         WHERE task_id IS NULL AND payload_task_id IS NOT NULL
    ) THEN
        RAISE EXCEPTION 'task_id backfill from payload_task_id left unassigned rows';
    END IF;
END $$;

ALTER TABLE cogneva_event DROP COLUMN IF EXISTS payload_task_id;
