-- Tenant quotas, gateway rate limiting and account suspension (RFC 0006).
ALTER TABLE accounts
    ADD COLUMN suspended BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN suspended_reason TEXT,
    ADD COLUMN suspended_at TIMESTAMPTZ;

CREATE TABLE account_quotas (
    account_id          TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    max_scripts         INTEGER,
    max_kv_namespaces   INTEGER,
    max_d1_databases    INTEGER,
    max_r2_buckets      INTEGER,
    max_queues          INTEGER,
    max_access_apps     INTEGER,
    requests_per_minute INTEGER,
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now()
);
