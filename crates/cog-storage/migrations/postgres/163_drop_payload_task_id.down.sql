-- The envelope task_id repair above is not reversed: task_id is the fact's
-- canonical task id. Restore only the removed compatibility generated column.
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS payload_task_id TEXT
        GENERATED ALWAYS AS (NULLIF(attributes::jsonb ->> 'task_id', '')) STORED;
