-- Current-value projection for gauge series, written in the same transaction
-- as their samples. Reading the newest row per gauge from the append-only log
-- was the dominant database cost on every scrape.
CREATE TABLE IF NOT EXISTS cog_metric_gauge_latest (
    name TEXT NOT NULL,
    labels TEXT NOT NULL DEFAULT '{}',
    upstream TEXT,
    value DOUBLE PRECISION NOT NULL,
    timestamp TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (name, labels)
);

-- One-time backfill: only runs when the projection is empty (fresh table).
-- Some migration chains (restore drills, legacy fixtures) never create the
-- sample log; the projection still exists there and stays empty.
DO $$
BEGIN
    IF to_regclass('cog_metrics_samples') IS NOT NULL THEN
        INSERT INTO cog_metric_gauge_latest (name, labels, upstream, value, timestamp)
        SELECT q.name, q.labels, q.labels::jsonb ->> 'upstream', q.value, q.timestamp
        FROM (
            WITH RECURSIVE series(name, labels) AS (
                (SELECT s.name, s.labels
                   FROM cog_metrics_samples s
                  WHERE s.metric_type = 'gauge'
                  ORDER BY s.name, s.labels
                  LIMIT 1)
                UNION ALL
                SELECT
                    (SELECT s.name FROM cog_metrics_samples s
                      WHERE s.metric_type = 'gauge'
                        AND (s.name, s.labels) > (series.name, series.labels)
                      ORDER BY s.name, s.labels LIMIT 1),
                    (SELECT s.labels FROM cog_metrics_samples s
                      WHERE s.metric_type = 'gauge'
                        AND (s.name, s.labels) > (series.name, series.labels)
                      ORDER BY s.name, s.labels LIMIT 1)
                FROM series WHERE series.labels IS NOT NULL
            )
            SELECT series.name, series.labels, latest.value, latest.timestamp
            FROM series
            CROSS JOIN LATERAL (
                SELECT s.value, s.timestamp
                FROM cog_metrics_samples s
                WHERE s.metric_type = 'gauge'
                  AND s.name = series.name
                  AND s.labels = series.labels
                ORDER BY s.timestamp DESC
                LIMIT 1
            ) latest
            WHERE series.labels IS NOT NULL
        ) q
        WHERE NOT EXISTS (SELECT 1 FROM cog_metric_gauge_latest)
        ON CONFLICT (name, labels) DO NOTHING;
    END IF;
END $$;

-- The broad kind-series index was a stopgap for enumerating the log; the
-- projection makes it dead weight on every sample insert.
DROP INDEX IF EXISTS idx_cog_metrics_kind_series_latest;
