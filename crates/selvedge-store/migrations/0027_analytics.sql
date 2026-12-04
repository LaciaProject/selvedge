-- Per-account, per-worker hourly traffic, status and latency analytics (RFC 0008).

CREATE TABLE IF NOT EXISTS worker_analytics_hourly (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    script_name TEXT NOT NULL,
    bucket_hour TIMESTAMPTZ NOT NULL,
    requests BIGINT NOT NULL DEFAULT 0,
    status_2xx BIGINT NOT NULL DEFAULT 0,
    status_3xx BIGINT NOT NULL DEFAULT 0,
    status_4xx BIGINT NOT NULL DEFAULT 0,
    status_5xx BIGINT NOT NULL DEFAULT 0,
    rate_limited BIGINT NOT NULL DEFAULT 0,
    access_denied BIGINT NOT NULL DEFAULT 0,
    total_duration_ms BIGINT NOT NULL DEFAULT 0,
    max_duration_ms BIGINT NOT NULL DEFAULT 0,
    PRIMARY KEY (account_id, script_name, bucket_hour)
);

CREATE INDEX IF NOT EXISTS idx_worker_analytics_account_hour
    ON worker_analytics_hourly (account_id, bucket_hour DESC);
