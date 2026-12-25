-- The all-gauge scrape enumerates series with metric_type as the leading key;
-- the earlier (name, metric_type, labels, timestamp) index could not answer it
-- and every scrape scanned the whole sample log.
CREATE INDEX IF NOT EXISTS idx_cog_metrics_kind_series_latest
    ON cog_metrics_samples(metric_type, name, labels, timestamp DESC)
    INCLUDE (value);
