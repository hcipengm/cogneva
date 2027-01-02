-- Migration: 191_task_design_docs_canonical
-- restore-replay: true
-- Task.design_docs is the only location for design document references. Old
-- task.defined payloads could carry a second copy under task.input.design_docs;
-- the task read views never looked there, which is how a task ended up with
-- empty design_docs while the input still described the documents.
--
-- Fold both arrays into the first-class field as a lossless union (deduplicated
-- by the JSON document identity and sorted by reference identity), then remove
-- the input copy. The migration is idempotent: once no input copy remains, the
-- UPDATE matches no rows.

BEGIN;

SELECT pg_advisory_xact_lock(hashtext('cogneva_migration_191_task_design_docs'));

DO $$
BEGIN
    IF EXISTS (
        SELECT 1
          FROM cogneva_event
         WHERE kind IN ('task_defined', 'task.defined')
           AND jsonb_typeof(attributes::jsonb -> 'task') = 'object'
           AND jsonb_typeof(attributes::jsonb -> 'task' -> 'input') = 'object'
           AND (attributes::jsonb -> 'task' -> 'input') ? 'design_docs'
           AND jsonb_typeof(attributes::jsonb -> 'task' -> 'input' -> 'design_docs') <> 'array'
    ) THEN
        RAISE EXCEPTION 'task.defined carries a non-array input.design_docs; refusing a lossy rewrite';
    END IF;
END $$;

WITH normalized AS (
    SELECT
        e.event_id,
        COALESCE(
            (
                SELECT jsonb_agg(
                           doc ORDER BY
                           doc ->> 'doc_path',
                           doc ->> 'source_rev',
                           doc ->> 'sha256',
                           doc::text
                       )
                  FROM (
                        SELECT DISTINCT doc
                          FROM jsonb_array_elements(
                               CASE
                                   WHEN jsonb_typeof(e.attributes::jsonb -> 'task' -> 'design_docs') = 'array'
                                   THEN e.attributes::jsonb -> 'task' -> 'design_docs'
                                   ELSE '[]'::jsonb
                               END
                               ||
                               CASE
                                   WHEN jsonb_typeof(e.attributes::jsonb -> 'task' -> 'input' -> 'design_docs') = 'array'
                                   THEN e.attributes::jsonb -> 'task' -> 'input' -> 'design_docs'
                                   ELSE '[]'::jsonb
                               END
                          ) AS elements(doc)
                       ) AS deduped
            ),
            '[]'::jsonb
        ) AS docs
      FROM cogneva_event e
     WHERE e.kind IN ('task_defined', 'task.defined')
       AND jsonb_typeof(e.attributes::jsonb -> 'task') = 'object'
       AND jsonb_typeof(e.attributes::jsonb -> 'task' -> 'input') = 'object'
       AND (e.attributes::jsonb -> 'task' -> 'input') ? 'design_docs'
)
UPDATE cogneva_event e
   SET attributes = jsonb_set(
           CASE
               WHEN jsonb_array_length(n.docs) = 0
               THEN e.attributes::jsonb #- '{task,design_docs}'
               ELSE jsonb_set(e.attributes::jsonb, '{task,design_docs}', n.docs, true)
           END,
           '{task,input}',
           (e.attributes::jsonb -> 'task' -> 'input') - 'design_docs',
           true
       )::text
  FROM normalized n
 WHERE e.event_id = n.event_id;

COMMIT;
