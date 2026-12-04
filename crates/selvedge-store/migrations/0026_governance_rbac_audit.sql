-- Persistent audit logs, in-account RBAC roles, and scoped/expiring API tokens (RFC 0007).

ALTER TABLE account_members
    ADD COLUMN IF NOT EXISTS role TEXT NOT NULL DEFAULT 'owner';

ALTER TABLE api_tokens
    ADD COLUMN IF NOT EXISTS scope TEXT NOT NULL DEFAULT 'full',
    ADD COLUMN IF NOT EXISTS expires_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS last_used_at TIMESTAMPTZ;

CREATE TABLE IF NOT EXISTS audit_logs (
    id TEXT PRIMARY KEY,
    account_id TEXT,
    actor_type TEXT NOT NULL,
    actor_id TEXT NOT NULL,
    actor_label TEXT,
    method TEXT NOT NULL,
    path TEXT NOT NULL,
    resource TEXT NOT NULL,
    status INT NOT NULL,
    client_ip TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_audit_logs_account_time
    ON audit_logs (account_id, created_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_audit_logs_time
    ON audit_logs (created_at DESC, id DESC);
