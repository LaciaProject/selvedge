-- Selvedge Access v3: Cloudflare One-style user/device session tracking &
-- instant revocation, plus managed AI Gateway Access applications.

ALTER TABLE access_apps
    ADD COLUMN IF NOT EXISTS managed_resource_id TEXT;

CREATE INDEX IF NOT EXISTS access_apps_managed_idx
    ON access_apps (account_id, app_type, managed_resource_id)
    WHERE managed_resource_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS access_sessions (
    id             TEXT PRIMARY KEY,
    account_id     TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    app_id         TEXT NOT NULL REFERENCES access_apps(id) ON DELETE CASCADE,
    app_name       TEXT NOT NULL DEFAULT '',
    app_domain     TEXT NOT NULL DEFAULT '',
    user_email     TEXT NOT NULL,
    user_name      TEXT,
    user_sub       TEXT NOT NULL,
    idp_id         TEXT,
    idp_name       TEXT,
    client_ip      TEXT,
    country        TEXT,
    user_agent     TEXT,
    device_os      TEXT NOT NULL DEFAULT 'Unknown',
    device_browser TEXT NOT NULL DEFAULT 'Unknown',
    device_type    TEXT NOT NULL DEFAULT 'unknown',
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_seen_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at     TIMESTAMPTZ NOT NULL,
    revoked_at     TIMESTAMPTZ,
    revoked_by     TEXT
);

CREATE INDEX IF NOT EXISTS access_sessions_account_email_idx
    ON access_sessions (account_id, user_email, created_at DESC);

CREATE INDEX IF NOT EXISTS access_sessions_active_revoked_idx
    ON access_sessions (revoked_at, expires_at)
    WHERE revoked_at IS NOT NULL;

CREATE INDEX IF NOT EXISTS access_sessions_app_idx
    ON access_sessions (app_id, created_at DESC);
