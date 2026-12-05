-- Restore the heartbeat table as the observability store created it: one row
-- per (source, trigger), the moment of the last delivery and the period the
-- producer declared for itself.
CREATE TABLE IF NOT EXISTS principle_producer_pushes (
    source         TEXT NOT NULL,
    trigger        TEXT NOT NULL DEFAULT 'timer'
                   CHECK (trigger IN ('timer', 'manual')),
    pushed_at      TIMESTAMPTZ NOT NULL,
    period_seconds BIGINT NOT NULL,
    PRIMARY KEY (source, trigger)
);
