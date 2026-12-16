-- Migration: 158_task_design_docs
-- The design-document references carried by a task definition revision.
--
-- A task can cite more than one document, and readers ask "which tasks cite
-- this document or revision" by name, so the references are rows rather than
-- an opaque JSON column. The rows are a projection of `task_defined`
-- events: the full reference list travels inside `Task.design_docs` and
-- `insert_definition_row` rewrites these rows whenever a revision is written.
CREATE TABLE IF NOT EXISTS task_design_docs (
    task_id    TEXT    NOT NULL,
    rev        BIGINT  NOT NULL,
    ordinal    INTEGER NOT NULL,
    doc_path   TEXT    NOT NULL,
    source_rev TEXT    NOT NULL,
    sha256     TEXT    NOT NULL,
    PRIMARY KEY (task_id, rev, ordinal)
);
CREATE INDEX IF NOT EXISTS idx_task_design_docs_ref
    ON task_design_docs (doc_path, source_rev, sha256);
