-- RFC 0010: R2 bucket CORS rules & Selvedge Access authentication logs.

ALTER TABLE r2_buckets
    ADD COLUMN IF NOT EXISTS cors JSONB NOT NULL DEFAULT '[]'::jsonb;

CREATE TABLE IF NOT EXISTS access_auth_logs (
    id               TEXT        PRIMARY KEY,
    account_id       TEXT        NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    app_id           TEXT,
    app_name         TEXT        NOT NULL DEFAULT '',
    domain           TEXT        NOT NULL DEFAULT '',
    event_type       TEXT        NOT NULL,
    outcome          TEXT        NOT NULL,
    user_email       TEXT,
    idp_id           TEXT,
    service_token_id TEXT,
    policy_name      TEXT,
    client_ip        TEXT,
    country          TEXT,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS access_auth_logs_account_time_idx
    ON access_auth_logs (account_id, created_at DESC);
