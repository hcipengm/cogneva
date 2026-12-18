-- Partial indexes for reading Task read models directly from the event stream
-- instead of materialized task_* tables. Old kind spellings remain readable
-- during the compatibility window; new writes use task.*.
CREATE INDEX IF NOT EXISTS idx_cogneva_event_task_defined_latest
    ON cogneva_event (task_id, task_rev DESC, at DESC)
    WHERE task_id IS NOT NULL AND kind IN ('task_defined', 'task.defined');

CREATE INDEX IF NOT EXISTS idx_cogneva_event_task_defined_workspace
    ON cogneva_event (workspace, task_id, task_rev DESC)
    WHERE task_id IS NOT NULL AND kind IN ('task_defined', 'task.defined');

CREATE INDEX IF NOT EXISTS idx_cogneva_event_task_transition_latest
    ON cogneva_event (task_id, seq DESC, at DESC)
    WHERE task_id IS NOT NULL AND kind IN ('task_transition', 'task.transitioned');

CREATE INDEX IF NOT EXISTS idx_cogneva_event_task_attempt_latest
    ON cogneva_event (task_id, seq DESC, at DESC)
    WHERE task_id IS NOT NULL AND kind = 'task.attempted';

CREATE INDEX IF NOT EXISTS idx_cogneva_event_task_lease_latest
    ON cogneva_event (task_id, seq DESC, at DESC)
    WHERE task_id IS NOT NULL AND kind IN ('task', 'task.leased') AND step = 'leased';

-- Expression indexes matching the view outputs so the read models can use the
-- indexes even though legacy events carry some cells inside attributes.
CREATE INDEX IF NOT EXISTS idx_cogneva_event_task_definition_read_latest
    ON cogneva_event (
        (COALESCE(NULLIF(task_id, ''), NULLIF(attributes::jsonb->'task'->>'id', ''))),
        (COALESCE(NULLIF(attributes::jsonb->>'rev', '')::bigint, task_rev, 1)) DESC,
        at DESC
    )
    WHERE kind IN ('task_defined', 'task.defined');

CREATE INDEX IF NOT EXISTS idx_cogneva_event_task_definition_read_workspace
    ON cogneva_event (
        (COALESCE(NULLIF(workspace, ''), NULLIF(attributes::jsonb->>'workspace_id', ''))),
        (COALESCE(NULLIF(task_id, ''), NULLIF(attributes::jsonb->'task'->>'id', ''))),
        (COALESCE(NULLIF(attributes::jsonb->>'rev', '')::bigint, task_rev, 1)) DESC
    )
    WHERE kind IN ('task_defined', 'task.defined');

CREATE INDEX IF NOT EXISTS idx_cogneva_event_task_transition_read_latest
    ON cogneva_event (
        (COALESCE(NULLIF(task_id, ''), NULLIF(attributes::jsonb->>'task_id', ''))),
        (COALESCE(
            NULLIF(attributes::jsonb->>'seq', '')::bigint,
            NULLIF(substring(idempotency_key from '([0-9]+)$'), '')::bigint,
            seq
        )) DESC,
        seq DESC
    )
    WHERE kind IN ('task_transition', 'task.transitioned');

CREATE INDEX IF NOT EXISTS idx_cogneva_event_task_definition_read_venue
    ON cogneva_event (
        (COALESCE(NULLIF(workspace, ''), NULLIF(attributes::jsonb->>'workspace_id', ''))),
        (NULLIF(attributes::jsonb->'task'->>'venue', ''))
    )
    WHERE kind IN ('task_defined', 'task.defined')
      AND NULLIF(attributes::jsonb->'task'->>'venue', '') IS NOT NULL
      AND btrim(NULLIF(attributes::jsonb->'task'->>'venue', '')) <> '';
