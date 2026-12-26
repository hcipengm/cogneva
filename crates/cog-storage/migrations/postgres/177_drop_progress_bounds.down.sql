CREATE TABLE IF NOT EXISTS progress_bounds (
    job_class            TEXT PRIMARY KEY,
    longest_gap_seconds  DOUBLE PRECISION NOT NULL CHECK (longest_gap_seconds > 0),
    samples              BIGINT NOT NULL CHECK (samples >= 0),
    observed_at          TIMESTAMPTZ NOT NULL
);
