-- Workers Observability upgrade (RFC 0013):
--   1. Per-version wrangler `observability` configuration.
--   2. Per-account daily persisted log event quota (`max_log_events_per_day`).
--   3. Daily range-partitioned `worker_invocation_logs` and `worker_trace_spans`
--      with O(1) `DROP TABLE` retention maintenance helpers (100M+ scale ready).
--   4. Automatic exception clustering (`worker_issues`).
--   5. OpenTelemetry (OTLP) Destinations (`observability_destinations`).
--   6. Query Builder saved queries (`observability_saved_queries`).

ALTER TABLE script_versions
    ADD COLUMN IF NOT EXISTS observability JSONB NOT NULL DEFAULT '{"enabled":false}'::jsonb;

ALTER TABLE account_quotas
    ADD COLUMN IF NOT EXISTS max_log_events_per_day INTEGER;

-- Reusable helper to pre-create UTC daily partitions for high-volume telemetry tables.
CREATE OR REPLACE FUNCTION selvedge_ensure_daily_partitions(
    parent_table TEXT,
    days_back INT,
    days_ahead INT
) RETURNS VOID AS $$
DECLARE
    d DATE;
    part_name TEXT;
    start_ts TIMESTAMPTZ;
    end_ts TIMESTAMPTZ;
BEGIN
    FOR d IN SELECT generate_series(
        (now() AT TIME ZONE 'UTC')::date - days_back,
        (now() AT TIME ZONE 'UTC')::date + days_ahead,
        interval '1 day'
    )::date LOOP
        part_name := format('%s_y%s', parent_table, to_char(d, 'YYYYMMDD'));
        start_ts := (d::timestamp AT TIME ZONE 'UTC');
        end_ts := ((d + 1)::timestamp AT TIME ZONE 'UTC');
        BEGIN
            EXECUTE format(
                'CREATE TABLE IF NOT EXISTS %I PARTITION OF %I FOR VALUES FROM (%L) TO (%L)',
                part_name, parent_table, start_ts, end_ts
            );
        EXCEPTION
            WHEN duplicate_table OR check_violation THEN
                NULL;
        END;
    END LOOP;
END;
$$ LANGUAGE plpgsql;

-- Reusable helper to drop expired UTC daily partitions in O(1) without VACUUM bloat.
CREATE OR REPLACE FUNCTION selvedge_drop_expired_daily_partitions(
    parent_table TEXT,
    retention_days INT
) RETURNS INT AS $$
DECLARE
    cutoff DATE := (now() AT TIME ZONE 'UTC')::date - retention_days;
    rec RECORD;
    part_date DATE;
    dropped INT := 0;
    prefix TEXT := parent_table || '_y';
    default_part TEXT := parent_table || '_default';
BEGIN
    FOR rec IN
        SELECT c.relname
        FROM pg_inherits i
        JOIN pg_class p ON p.oid = i.inhparent
        JOIN pg_class c ON c.oid = i.inhrelid
        WHERE p.relname = parent_table
    LOOP
        IF rec.relname LIKE prefix || '%' AND length(rec.relname) = length(prefix) + 8 THEN
            BEGIN
                part_date := to_date(substring(rec.relname FROM length(prefix) + 1 FOR 8), 'YYYYMMDD');
                IF part_date < cutoff THEN
                    EXECUTE format('DROP TABLE IF EXISTS %I', rec.relname);
                    dropped := dropped + 1;
                END IF;
            EXCEPTION
                WHEN others THEN
                    NULL;
            END;
        END IF;
    END LOOP;
    IF to_regclass(format('%I', default_part)) IS NOT NULL THEN
        EXECUTE format(
            'DELETE FROM %I WHERE occurred_at < now() - make_interval(days => $1)',
            default_part
        ) USING retention_days;
    END IF;
    RETURN dropped;
END;
$$ LANGUAGE plpgsql;

-- Persisted Workers Invocation Logs (daily range-partitioned).
CREATE TABLE worker_invocation_logs (
    id              TEXT NOT NULL,
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    script_name     TEXT NOT NULL,
    version_id      TEXT,
    trace_id        TEXT,
    span_id         TEXT,
    event_type      TEXT NOT NULL,
    outcome         TEXT NOT NULL,
    method          TEXT,
    host            TEXT,
    path            TEXT,
    status          SMALLINT,
    duration_ms     INTEGER NOT NULL DEFAULT 0,
    cold_start      BOOLEAN NOT NULL DEFAULT FALSE,
    has_exception   BOOLEAN NOT NULL DEFAULT FALSE,
    max_log_level   TEXT,
    request_meta    JSONB NOT NULL DEFAULT '{}'::jsonb,
    logs_json       JSONB NOT NULL DEFAULT '[]'::jsonb,
    exceptions_json JSONB NOT NULL DEFAULT '[]'::jsonb,
    truncated       BOOLEAN NOT NULL DEFAULT FALSE,
    occurred_at     TIMESTAMPTZ NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (id, occurred_at)
) PARTITION BY RANGE (occurred_at);

CREATE INDEX idx_wil_account_time ON worker_invocation_logs (account_id, occurred_at DESC);
CREATE INDEX idx_wil_account_script_time ON worker_invocation_logs (account_id, script_name, occurred_at DESC);
CREATE INDEX idx_wil_trace ON worker_invocation_logs (account_id, trace_id) WHERE trace_id IS NOT NULL;
CREATE INDEX idx_wil_exceptions ON worker_invocation_logs (account_id, occurred_at DESC) WHERE has_exception = TRUE;

CREATE TABLE worker_invocation_logs_default PARTITION OF worker_invocation_logs DEFAULT;
SELECT selvedge_ensure_daily_partitions('worker_invocation_logs', 7, 7);

-- Distributed Trace Spans (daily range-partitioned).
CREATE TABLE worker_trace_spans (
    trace_id        TEXT NOT NULL,
    span_id         TEXT NOT NULL,
    parent_span_id  TEXT,
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    script_name     TEXT NOT NULL,
    service_name    TEXT NOT NULL,
    operation       TEXT NOT NULL,
    status_code     TEXT NOT NULL DEFAULT 'ok',
    start_time_us   BIGINT NOT NULL,
    duration_us     BIGINT NOT NULL,
    attributes      JSONB NOT NULL DEFAULT '{}'::jsonb,
    occurred_at     TIMESTAMPTZ NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (trace_id, span_id, occurred_at)
) PARTITION BY RANGE (occurred_at);

CREATE INDEX idx_wts_account_time ON worker_trace_spans (account_id, occurred_at DESC);
CREATE INDEX idx_wts_trace ON worker_trace_spans (account_id, trace_id);

CREATE TABLE worker_trace_spans_default PARTITION OF worker_trace_spans DEFAULT;
SELECT selvedge_ensure_daily_partitions('worker_trace_spans', 7, 7);

-- Automatic exception clustering (Issues).
CREATE TABLE worker_issues (
    id                 TEXT PRIMARY KEY,
    account_id         TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    script_name        TEXT NOT NULL,
    fingerprint        TEXT NOT NULL,
    exception_name     TEXT NOT NULL,
    message_sample     TEXT NOT NULL,
    stack_sample       TEXT,
    status             TEXT NOT NULL DEFAULT 'open',
    occurrences        BIGINT NOT NULL DEFAULT 1,
    first_seen_at      TIMESTAMPTZ NOT NULL,
    last_seen_at       TIMESTAMPTZ NOT NULL,
    last_invocation_id TEXT,
    UNIQUE (account_id, script_name, fingerprint)
);
CREATE INDEX idx_wi_account_last ON worker_issues (account_id, status, last_seen_at DESC);

-- OpenTelemetry (OTLP) Destinations (shared with RFC 0014 AI Gateway).
CREATE TABLE observability_destinations (
    id              TEXT PRIMARY KEY,
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    slug            TEXT NOT NULL,
    kind            TEXT NOT NULL DEFAULT 'otlp',
    signals         JSONB NOT NULL DEFAULT '["logs","traces"]'::jsonb,
    endpoint        TEXT NOT NULL,
    protocol        TEXT NOT NULL DEFAULT 'http/json',
    headers_enc     BYTEA,
    enabled         BOOLEAN NOT NULL DEFAULT TRUE,
    delivered_count BIGINT NOT NULL DEFAULT 0,
    failed_count    BIGINT NOT NULL DEFAULT 0,
    last_error      TEXT,
    last_success_at TIMESTAMPTZ,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (account_id, slug)
);

-- Saved Query Builder queries.
CREATE TABLE observability_saved_queries (
    id          TEXT PRIMARY KEY,
    account_id  TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    query_json  JSONB NOT NULL,
    created_by  TEXT,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX idx_osq_account ON observability_saved_queries (account_id, created_at DESC);
