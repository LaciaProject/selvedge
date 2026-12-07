-- RFC 0011: Open-Source Cloud Readiness Phase 2
-- 1. Gateway Edge Rules (WAF, route rate limits, redirects, header transforms)
-- 2. Distributed Edge Cache Purge epoch & prefix invalidations
-- 3. Logpush jobs (HTTP NDJSON & R2 archive)
-- 4. Alert Webhooks, Alert Rules & Delivery History

CREATE TABLE IF NOT EXISTS edge_rules (
    id          text PRIMARY KEY,
    account_id  text NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name        text NOT NULL,
    phase       text NOT NULL,
    priority    integer NOT NULL DEFAULT 100,
    enabled     boolean NOT NULL DEFAULT true,
    match_json  jsonb NOT NULL DEFAULT '{}'::jsonb,
    action_json jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS edge_rules_account_idx
    ON edge_rules (account_id, enabled, priority, created_at);

CREATE TABLE IF NOT EXISTS edge_cache_purges (
    account_id      text PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    purge_epoch     bigint NOT NULL DEFAULT 0,
    prefix_entries  jsonb NOT NULL DEFAULT '[]'::jsonb,
    last_purged_at  timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS logpush_jobs (
    id                text PRIMARY KEY,
    account_id        text NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name              text NOT NULL,
    dataset           text NOT NULL,
    destination_type  text NOT NULL,
    destination_conf  jsonb NOT NULL DEFAULT '{}'::jsonb,
    secret_ciphertext bytea,
    sample_rate       double precision NOT NULL DEFAULT 1.0,
    enabled           boolean NOT NULL DEFAULT true,
    total_pushed      bigint NOT NULL DEFAULT 0,
    last_pushed_at    timestamptz,
    last_error        text,
    created_at        timestamptz NOT NULL DEFAULT now(),
    updated_at        timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS logpush_jobs_account_idx
    ON logpush_jobs (account_id, dataset, enabled);

CREATE TABLE IF NOT EXISTS alert_webhooks (
    id                text PRIMARY KEY,
    account_id        text NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name              text NOT NULL,
    url               text NOT NULL,
    secret_ciphertext bytea,
    created_at        timestamptz NOT NULL DEFAULT now(),
    updated_at        timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS alert_webhooks_account_idx
    ON alert_webhooks (account_id, created_at);

CREATE TABLE IF NOT EXISTS alert_rules (
    id                text PRIMARY KEY,
    account_id        text NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name              text NOT NULL,
    metric            text NOT NULL,
    threshold         double precision NOT NULL,
    window_minutes    integer NOT NULL DEFAULT 5,
    cooldown_minutes  integer NOT NULL DEFAULT 15,
    script_name       text,
    webhook_id        text NOT NULL REFERENCES alert_webhooks(id) ON DELETE CASCADE,
    enabled           boolean NOT NULL DEFAULT true,
    last_triggered_at timestamptz,
    created_at        timestamptz NOT NULL DEFAULT now(),
    updated_at        timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS alert_rules_account_idx
    ON alert_rules (account_id, enabled);

CREATE TABLE IF NOT EXISTS alert_deliveries (
    id             text PRIMARY KEY,
    account_id     text NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    rule_id        text REFERENCES alert_rules(id) ON DELETE SET NULL,
    rule_name      text NOT NULL,
    webhook_id     text REFERENCES alert_webhooks(id) ON DELETE SET NULL,
    webhook_name   text NOT NULL,
    metric         text NOT NULL,
    observed_value double precision NOT NULL,
    threshold      double precision NOT NULL,
    status_code    integer,
    ok             boolean NOT NULL,
    error          text,
    created_at     timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS alert_deliveries_account_time_idx
    ON alert_deliveries (account_id, created_at DESC);
