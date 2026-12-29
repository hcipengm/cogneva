-- 184: Index the two event-stream heads so the ledger folds them by task_id
-- without scanning every historical task definition and transition. The
-- event stream remains the only source; the query folds it inline under the
-- canonical `task_ledger_fold` name.

BEGIN;
CREATE INDEX IF NOT EXISTS "idx_cogneva_event_task_defined_head"
    ON "cogneva_event" USING btree (
        "task_id", COALESCE("task_rev", 1::bigint) DESC, "at" DESC
    ) INCLUDE ("event_id")
    WHERE "task_id" IS NOT NULL AND "kind" IN ('task_defined', 'task.defined');

CREATE INDEX IF NOT EXISTS "idx_cogneva_event_task_transition_head"
    ON "cogneva_event" USING btree (
        "task_id",
        COALESCE(
            NULLIF(("attributes"::jsonb ->> 'seq'), '')::bigint,
            NULLIF(substring("idempotency_key", '([0-9]+)$'), '')::bigint,
            "seq"
        ) DESC,
        "seq" DESC
    ) INCLUDE ("event_id")
    WHERE "task_id" IS NOT NULL AND "kind" IN ('task_transition', 'task.transitioned');
COMMIT;
