-- Migration: 161_fold_task_design_docs_into_task_defined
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

INSERT INTO task_design_docs (task_id, rev, ordinal, doc_path, source_rev, sha256)
SELECT d.task_id, d.rev, (doc.ordinality - 1)::int,
       doc->>'doc_path', doc->>'source_rev', doc->>'sha256'
  FROM task_defined d,
       LATERAL jsonb_array_elements(d.design_docs) WITH ORDINALITY AS doc
ON CONFLICT DO NOTHING;
