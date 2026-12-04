-- Selvedge Access: Zero-Trust application access control (RFC 0005).
CREATE TABLE access_signing_keys (
    kid          TEXT PRIMARY KEY,
    pkcs8_sealed BYTEA NOT NULL,
    public_key   BYTEA NOT NULL,
    active       BOOLEAN NOT NULL DEFAULT TRUE,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE access_apps (
    id               TEXT PRIMARY KEY,
    account_id       TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name             TEXT NOT NULL,
    domain           TEXT NOT NULL,
    aud              TEXT NOT NULL UNIQUE,
    session_duration INTEGER NOT NULL DEFAULT 86400,
    enabled          BOOLEAN NOT NULL DEFAULT TRUE,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX access_apps_account_idx ON access_apps(account_id);

CREATE TABLE access_policies (
    id         TEXT PRIMARY KEY,
    app_id     TEXT NOT NULL REFERENCES access_apps(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    decision   TEXT NOT NULL,
    precedence INTEGER NOT NULL DEFAULT 1,
    include    JSONB NOT NULL DEFAULT '[]'::jsonb,
    exclude    JSONB NOT NULL DEFAULT '[]'::jsonb,
    require    JSONB NOT NULL DEFAULT '[]'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX access_policies_app_idx ON access_policies(app_id, precedence);

CREATE TABLE access_service_tokens (
    id           TEXT PRIMARY KEY,
    account_id   TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    client_id    TEXT NOT NULL UNIQUE,
    secret_hash  BYTEA NOT NULL,
    expires_at   TIMESTAMPTZ,
    last_seen_at TIMESTAMPTZ,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX access_service_tokens_account_idx ON access_service_tokens(account_id);
