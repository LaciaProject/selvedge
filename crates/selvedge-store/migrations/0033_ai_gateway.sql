-- Selvedge AI Gateway (RFC 0014):
--   1. AI Gateway instances, BYOK encrypted keys, Platform Wholesale shared providers.
--   2. Micro-dollar account Credits & immutable ledger (batched settlement ready for 100M+ scale).
--   3. Global & per-account model pricing table (seeded with common LLM prices).
--   4. Dynamic Routing declarative DAG routes.
--   5. Daily range-partitioned `ai_gateway_logs` with O(1) DROP TABLE retention & UUIDv7 pruning.
--   6. Hourly aggregated analytics (`ai_analytics_hourly`) & saved Datasets (`ai_datasets`).

-- 1. AI Gateway instance configuration
CREATE TABLE ai_gateways (
    id                   TEXT NOT NULL,
    account_id           TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    auth_required        BOOLEAN NOT NULL DEFAULT TRUE,
    byok_only            BOOLEAN NOT NULL DEFAULT FALSE,
    collect_logs         BOOLEAN NOT NULL DEFAULT TRUE,
    log_retention_days   INTEGER NOT NULL DEFAULT 7,
    cache_enabled        BOOLEAN NOT NULL DEFAULT FALSE,
    cache_ttl_secs       INTEGER NOT NULL DEFAULT 300,
    rate_limit_rpm       INTEGER NOT NULL DEFAULT 0,
    rate_limit_tpm       INTEGER NOT NULL DEFAULT 0,
    rate_limit_technique TEXT NOT NULL DEFAULT 'sliding',
    guardrails_json      JSONB NOT NULL DEFAULT '{}'::jsonb,
    otlp_destinations    JSONB NOT NULL DEFAULT '[]'::jsonb,
    created_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (account_id, id)
);

-- 2. Account / Gateway BYOK stored keys (aligned with {gateway_id}_{provider}_{alias})
CREATE TABLE ai_provider_keys (
    id            TEXT PRIMARY KEY,
    account_id    TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    gateway_id    TEXT NOT NULL,
    provider      TEXT NOT NULL,
    alias         TEXT NOT NULL DEFAULT 'default',
    base_url      TEXT,
    secret_enc    BYTEA NOT NULL,
    extra_headers JSONB NOT NULL DEFAULT '{}'::jsonb,
    enabled       BOOLEAN NOT NULL DEFAULT TRUE,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (account_id, gateway_id, provider, alias),
    FOREIGN KEY (account_id, gateway_id) REFERENCES ai_gateways(account_id, id) ON DELETE CASCADE
);

-- 3. Platform Wholesale shared providers (admin-managed, supports private-network internal LLMs)
CREATE TABLE ai_platform_providers (
    id                    TEXT PRIMARY KEY,
    provider              TEXT NOT NULL UNIQUE,
    display_name          TEXT NOT NULL,
    base_url              TEXT NOT NULL,
    allow_private_network BOOLEAN NOT NULL DEFAULT FALSE,
    secret_enc            BYTEA,
    extra_headers         JSONB NOT NULL DEFAULT '{}'::jsonb,
    default_allowed       BOOLEAN NOT NULL DEFAULT TRUE,
    allowed_accounts      JSONB NOT NULL DEFAULT '[]'::jsonb,
    enabled               BOOLEAN NOT NULL DEFAULT TRUE,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at            TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- 4. Account Wholesale prepaid credits & monthly budget (integer micro-dollars: 1 USD = 1_000_000)
CREATE TABLE ai_account_credits (
    account_id           TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    billing_mode         TEXT NOT NULL DEFAULT 'unlimited',
    balance_micros       BIGINT NOT NULL DEFAULT 0,
    monthly_limit_micros BIGINT NOT NULL DEFAULT 0,
    month_spent_micros   BIGINT NOT NULL DEFAULT 0,
    month_bucket         TEXT NOT NULL DEFAULT '',
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- 5. Immutable Credits ledger (topup | usage | adjustment | refund)
CREATE TABLE ai_credit_ledger (
    id            TEXT PRIMARY KEY,
    account_id    TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    entry_type    TEXT NOT NULL,
    delta_micros  BIGINT NOT NULL,
    balance_after BIGINT NOT NULL,
    reference_id  TEXT,
    note          TEXT,
    created_by    TEXT,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (account_id, reference_id)
);
CREATE INDEX idx_acl_account_time ON ai_credit_ledger (account_id, created_at DESC);

-- 6. Model pricing table (platform default when account_id IS NULL; unit: micro-dollars per 1M tokens)
CREATE TABLE ai_model_prices (
    id                        TEXT PRIMARY KEY,
    account_id                TEXT REFERENCES accounts(id) ON DELETE CASCADE,
    provider                  TEXT NOT NULL,
    model                     TEXT NOT NULL,
    input_per_1m_micros       BIGINT NOT NULL DEFAULT 0,
    output_per_1m_micros      BIGINT NOT NULL DEFAULT 0,
    cache_read_per_1m_micros  BIGINT NOT NULL DEFAULT 0,
    cache_write_per_1m_micros BIGINT NOT NULL DEFAULT 0,
    updated_at                TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX idx_amp_scope_model ON ai_model_prices (COALESCE(account_id, ''), provider, model);

INSERT INTO ai_model_prices (id, account_id, provider, model, input_per_1m_micros, output_per_1m_micros, cache_read_per_1m_micros, cache_write_per_1m_micros) VALUES
    ('default-openai-gpt-4o-mini', NULL, 'openai', 'gpt-4o-mini', 150000, 600000, 75000, 0),
    ('default-openai-gpt-4o', NULL, 'openai', 'gpt-4o', 2500000, 10000000, 1250000, 0),
    ('default-openai-gpt-4.1-mini', NULL, 'openai', 'gpt-4.1-mini', 400000, 1600000, 100000, 0),
    ('default-openai-gpt-4.1', NULL, 'openai', 'gpt-4.1', 2000000, 8000000, 500000, 0),
    ('default-anthropic-claude-sonnet-4-5', NULL, 'anthropic', 'claude-sonnet-4-5', 3000000, 15000000, 300000, 3750000),
    ('default-anthropic-claude-haiku-4-5', NULL, 'anthropic', 'claude-haiku-4-5', 1000000, 5000000, 100000, 1250000),
    ('default-google-gemini-2.5-flash', NULL, 'google-ai-studio', 'gemini-2.5-flash', 150000, 600000, 37500, 0),
    ('default-google-gemini-2.5-pro', NULL, 'google-ai-studio', 'gemini-2.5-pro', 1250000, 10000000, 312500, 0),
    ('default-deepseek-chat', NULL, 'deepseek', 'deepseek-chat', 270000, 1100000, 70000, 0),
    ('default-deepseek-reasoner', NULL, 'deepseek', 'deepseek-reasoner', 550000, 2190000, 140000, 0)
ON CONFLICT DO NOTHING;

-- 7. Dynamic Routing declarative DAG routes
CREATE TABLE ai_dynamic_routes (
    id         TEXT PRIMARY KEY,
    account_id TEXT NOT NULL,
    gateway_id TEXT NOT NULL,
    name       TEXT NOT NULL,
    version    INTEGER NOT NULL DEFAULT 1,
    graph_json JSONB NOT NULL,
    enabled    BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (account_id, gateway_id, name),
    FOREIGN KEY (account_id, gateway_id) REFERENCES ai_gateways(account_id, id) ON DELETE CASCADE
);

-- 8. AI Gateway request logs (daily range-partitioned, UUIDv7 partition pruning, DROP TABLE retention)
CREATE TABLE ai_gateway_logs (
    id                 TEXT NOT NULL,
    account_id         TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    gateway_id         TEXT NOT NULL,
    trace_id           TEXT,
    provider           TEXT NOT NULL,
    model              TEXT,
    route_name         TEXT,
    credential_tier    TEXT NOT NULL,
    step               SMALLINT NOT NULL DEFAULT 0,
    cached             BOOLEAN NOT NULL DEFAULT FALSE,
    status             SMALLINT NOT NULL,
    ttft_ms            INTEGER,
    duration_ms        INTEGER NOT NULL DEFAULT 0,
    input_tokens       INTEGER NOT NULL DEFAULT 0,
    output_tokens      INTEGER NOT NULL DEFAULT 0,
    cache_read_tokens  INTEGER NOT NULL DEFAULT 0,
    cache_write_tokens INTEGER NOT NULL DEFAULT 0,
    usage_estimated    BOOLEAN NOT NULL DEFAULT FALSE,
    cost_micros        BIGINT NOT NULL DEFAULT 0,
    metadata_json      JSONB NOT NULL DEFAULT '{}'::jsonb,
    cf_user_id         TEXT,
    score              SMALLINT,
    guardrail_status   TEXT,
    guardrail_detail   JSONB,
    request_preview    TEXT,
    response_preview   TEXT,
    payload_blob_key   TEXT,
    occurred_at        TIMESTAMPTZ NOT NULL,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (id, occurred_at)
) PARTITION BY RANGE (occurred_at);

CREATE INDEX idx_agl_account_gw_time ON ai_gateway_logs (account_id, gateway_id, occurred_at DESC);
CREATE INDEX idx_agl_user ON ai_gateway_logs (account_id, gateway_id, cf_user_id, occurred_at DESC) WHERE cf_user_id IS NOT NULL;
CREATE INDEX idx_agl_trace ON ai_gateway_logs (account_id, trace_id) WHERE trace_id IS NOT NULL;

CREATE TABLE ai_gateway_logs_default PARTITION OF ai_gateway_logs DEFAULT;
SELECT selvedge_ensure_daily_partitions('ai_gateway_logs', 7, 7);

-- 9. Hourly aggregated AI Gateway analytics (zero-latency dashboard charts at 100M+ scale)
CREATE TABLE ai_analytics_hourly (
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    gateway_id      TEXT NOT NULL,
    hour_bucket     BIGINT NOT NULL,
    provider        TEXT NOT NULL,
    model           TEXT NOT NULL,
    credential_tier TEXT NOT NULL,
    requests        BIGINT NOT NULL DEFAULT 0,
    errors          BIGINT NOT NULL DEFAULT 0,
    cached_requests BIGINT NOT NULL DEFAULT 0,
    input_tokens    BIGINT NOT NULL DEFAULT 0,
    output_tokens   BIGINT NOT NULL DEFAULT 0,
    cost_micros     BIGINT NOT NULL DEFAULT 0,
    ttft_ms_sum     BIGINT NOT NULL DEFAULT 0,
    duration_ms_sum BIGINT NOT NULL DEFAULT 0,
    PRIMARY KEY (account_id, gateway_id, hour_bucket, provider, model, credential_tier)
);

-- 10. Saved Datasets (for evaluation & feedback curation)
CREATE TABLE ai_datasets (
    id          TEXT PRIMARY KEY,
    account_id  TEXT NOT NULL,
    gateway_id  TEXT NOT NULL,
    name        TEXT NOT NULL,
    filter_json JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (account_id, gateway_id, name),
    FOREIGN KEY (account_id, gateway_id) REFERENCES ai_gateways(account_id, id) ON DELETE CASCADE
);
