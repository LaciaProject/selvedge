-- Cached per-account HTTPS readiness for Kubernetes workers.dev Ingresses (RFC 0004).
CREATE TABLE account_workers_tls (
    account_id  TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    host        TEXT NOT NULL,
    status      TEXT NOT NULL,
    message     TEXT,
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
