-- Migration: 159_doc_sync_projections
DROP TABLE IF EXISTS doc_sync_watermark;
DROP TABLE IF EXISTS doc_conflict;
DROP TABLE IF EXISTS doc_writeback;
DROP TABLE IF EXISTS doc_revision;
DROP TABLE IF EXISTS doc_projection;
