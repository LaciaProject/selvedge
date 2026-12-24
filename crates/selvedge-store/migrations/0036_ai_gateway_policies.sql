-- AI Gateway x Selvedge Access integration + AI Gateway Policies (Beta)
-- for identity-aware model access control and per-window spend caps.

ALTER TABLE ai_gateways
    ADD COLUMN IF NOT EXISTS access_mode   TEXT NOT NULL DEFAULT 'disabled',
    ADD COLUMN IF NOT EXISTS access_app_id TEXT;

CREATE TABLE IF NOT EXISTS ai_gateway_policies (
    id                 TEXT PRIMARY KEY,
    account_id         TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    gateway_id         TEXT NOT NULL,
    name               TEXT NOT NULL,
    priority           INT NOT NULL DEFAULT 100,
    action             TEXT NOT NULL DEFAULT 'allow',
    enabled            BOOLEAN NOT NULL DEFAULT TRUE,
    identities_json    JSONB NOT NULL DEFAULT '[]'::jsonb,
    models_json        JSONB NOT NULL DEFAULT '["*"]'::jsonb,
    spend_limit_micros BIGINT,
    spend_window       TEXT NOT NULL DEFAULT 'daily',
    spend_scope        TEXT NOT NULL DEFAULT 'per_identity',
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (account_id, gateway_id) REFERENCES ai_gateways(account_id, id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_ai_gateway_policies_gw
    ON ai_gateway_policies (account_id, gateway_id, priority ASC, created_at ASC);

CREATE TABLE IF NOT EXISTS ai_policy_spend (
    policy_id     TEXT NOT NULL REFERENCES ai_gateway_policies(id) ON DELETE CASCADE,
    bucket        TEXT NOT NULL,
    identity_key  TEXT NOT NULL,
    spent_micros  BIGINT NOT NULL DEFAULT 0,
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (policy_id, bucket, identity_key)
);
