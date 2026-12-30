-- 188: The checkpoint/snapshot layer is gone. Resume is rebuilt from the
-- canonical event stream (`llm_call` rows), so the retired tables have no
-- reader and must not keep travelling in backups.

BEGIN;

DROP TABLE IF EXISTS "cog_snapshots";
DROP TABLE IF EXISTS "cog_checkpoints";

COMMIT;
