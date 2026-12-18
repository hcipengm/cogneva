-- Migration: 161_fold_task_design_docs_into_task_defined
-- Design-document references are carried by the task definition itself, both in
-- the task_defined event payload and in its projection row. A separate lookup
-- table duplicated that list without a reader that queried by document; fold it
-- back into the definition row and drop the side table.
ALTER TABLE task_defined
    ADD COLUMN IF NOT EXISTS design_docs TEXT NOT NULL DEFAULT '[]';
ALTER TABLE task_defined
    ALTER COLUMN design_docs TYPE TEXT USING design_docs::text;

-- task_defined is append-only for application writers; this one-time
-- projection backfill is the migration's own repair and runs with the update
-- guard lifted for the duration of the transaction.
ALTER TABLE task_defined DISABLE TRIGGER task_defined_is_append_only;
DO $$
BEGIN
    IF to_regclass('task_design_docs') IS NOT NULL THEN
        UPDATE task_defined d
           SET design_docs = COALESCE((
                   SELECT jsonb_agg(jsonb_build_object(
                              'doc_path', dd.doc_path,
                              'source_rev', dd.source_rev,
                              'sha256', dd.sha256)
                          ORDER BY dd.ordinal)
                     FROM task_design_docs dd
                    WHERE dd.task_id = d.task_id AND dd.rev = d.rev
               ), '[]'::jsonb)
         WHERE EXISTS (
                   SELECT 1 FROM task_design_docs dd
                    WHERE dd.task_id = d.task_id AND dd.rev = d.rev);
        DROP TABLE task_design_docs;
    END IF;
END $$;

ALTER TABLE task_defined ENABLE TRIGGER task_defined_is_append_only;
