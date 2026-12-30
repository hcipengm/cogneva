-- 189: The full-graph DAG snapshot is gone. Task state lives in the event
-- stream and its projections; this retired document table has no reader.

BEGIN;

DROP TABLE IF EXISTS "cog_dag_state";

COMMIT;
