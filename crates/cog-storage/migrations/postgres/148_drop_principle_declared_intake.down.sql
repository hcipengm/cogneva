-- Restore the intake queue as it stood after 073_principle_priority: the
-- declaration columns the fold read, plus the mark it stamped.
CREATE TABLE IF NOT EXISTS principle_ledger_declared (
    slug           VARCHAR(191) NOT NULL,
    source         VARCHAR(512) NOT NULL,
    lead           TEXT,
    carrier_path   TEXT,
    carrier_sha256 VARCHAR(64),
    host_gate      TEXT,
    declared_at    TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    folded_at      TIMESTAMPTZ,
    check_kind     VARCHAR(16),
    where_red      TEXT,
    priority       VARCHAR(16) NOT NULL DEFAULT 'unstated',
    PRIMARY KEY (slug, source)
);
CREATE INDEX IF NOT EXISTS idx_principle_ledger_declared_folded_at
    ON principle_ledger_declared(folded_at);
