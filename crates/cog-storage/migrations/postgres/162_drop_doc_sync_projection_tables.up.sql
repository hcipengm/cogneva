-- Migration: 162_drop_doc_sync_projection_tables
-- The doc-sync state is folded from the doc_sync event stream on every read;
-- these materialized tables had no reader and were a second place for the
-- same facts to live. Keep the event stream as the only store.
DROP TABLE IF EXISTS doc_projection;
DROP TABLE IF EXISTS doc_revision;
DROP TABLE IF EXISTS doc_writeback;
DROP TABLE IF EXISTS doc_conflict;
DROP TABLE IF EXISTS doc_sync_watermark;
