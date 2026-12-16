-- Migration: 159_doc_sync_projections
-- Rebuildable projections of the doc_sync event stream. The event stream stays
-- the only source of truth; rebuild_doc_sync_projections() deletes and rewrites
-- all rows from the stream in one transaction.
CREATE TABLE IF NOT EXISTS doc_projection (
    doc_path TEXT PRIMARY KEY,
    source_rev TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    wiki_path TEXT NOT NULL,
    projected_at TIMESTAMPTZ NOT NULL,
    first_event_id TEXT NOT NULL,
    watermark_event_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS doc_revision (
    doc_path TEXT NOT NULL,
    source_rev TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    wiki_path TEXT NOT NULL,
    projected_at TIMESTAMPTZ NOT NULL,
    first_event_id TEXT NOT NULL,
    PRIMARY KEY (doc_path, source_rev, sha256)
);
CREATE TABLE IF NOT EXISTS doc_writeback (
    doc_path TEXT NOT NULL,
    base_rev TEXT NOT NULL,
    base_sha256 TEXT NOT NULL,
    proposed_sha256 TEXT NOT NULL,
    object_ref TEXT NOT NULL,
    author TEXT NOT NULL,
    state TEXT NOT NULL,
    at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (doc_path, base_rev, base_sha256, proposed_sha256)
);
CREATE TABLE IF NOT EXISTS doc_conflict (
    doc_path TEXT NOT NULL,
    base_rev TEXT NOT NULL,
    base_sha256 TEXT NOT NULL,
    repo_rev TEXT NOT NULL,
    repo_sha256 TEXT,
    wiki_sha256 TEXT,
    reason TEXT NOT NULL,
    at TIMESTAMPTZ NOT NULL,
    resolved_by TEXT,
    PRIMARY KEY (doc_path, base_rev, base_sha256, repo_rev, at)
);
CREATE TABLE IF NOT EXISTS doc_sync_watermark (
    singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (singleton),
    last_event_id TEXT,
    rebuilt_at TIMESTAMPTZ NOT NULL
);
