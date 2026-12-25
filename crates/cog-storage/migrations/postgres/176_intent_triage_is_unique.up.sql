-- One arrival, one triage fact. `cogneva_event` is partitioned, so the global
-- uniqueness key cannot live on the fact table; this table is the claim slot
-- every writer goes through before appending `intent_triaged`.
CREATE TABLE IF NOT EXISTS cogneva_intent_triage (
    arrival_event_id TEXT PRIMARY KEY,
    triage_event_id TEXT NOT NULL,
    at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- Seed existing facts so a replay of an old arrival cannot add a second one.
INSERT INTO cogneva_intent_triage (arrival_event_id, triage_event_id, at)
SELECT DISTINCT ON (causation_id) causation_id, event_id, at
  FROM cogneva_event
 WHERE kind = 'intent_triaged'
   AND causation_id IS NOT NULL
 ORDER BY causation_id, at ASC, event_id ASC
ON CONFLICT (arrival_event_id) DO NOTHING;
