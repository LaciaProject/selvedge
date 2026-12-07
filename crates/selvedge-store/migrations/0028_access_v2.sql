-- Selvedge Access v2: reusable policies, access groups, tenant-managed OAuth/OIDC IdPs,
-- and multi-domain self-hosted applications aligned with Cloudflare Access (RFC 0009).

ALTER TABLE access_apps
    ADD COLUMN IF NOT EXISTS app_type TEXT NOT NULL DEFAULT 'self_hosted',
    ADD COLUMN IF NOT EXISTS self_hosted_domains JSONB NOT NULL DEFAULT '[]'::jsonb,
    ADD COLUMN IF NOT EXISTS allowed_idps JSONB NOT NULL DEFAULT '[]'::jsonb,
    ADD COLUMN IF NOT EXISTS auto_redirect_to_identity BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS http_only_cookie_attribute BOOLEAN NOT NULL DEFAULT TRUE,
    ADD COLUMN IF NOT EXISTS same_site_cookie_attribute TEXT NOT NULL DEFAULT 'lax',
    ADD COLUMN IF NOT EXISTS app_launcher_visible BOOLEAN NOT NULL DEFAULT TRUE;

ALTER TABLE access_policies
    ADD COLUMN IF NOT EXISTS account_id TEXT REFERENCES accounts(id) ON DELETE CASCADE,
    ADD COLUMN IF NOT EXISTS session_duration INTEGER;

UPDATE access_policies p
SET account_id = a.account_id
FROM access_apps a
WHERE p.app_id = a.id AND p.account_id IS NULL;

ALTER TABLE access_policies
    ALTER COLUMN account_id SET NOT NULL,
    ALTER COLUMN app_id DROP NOT NULL;

CREATE INDEX IF NOT EXISTS access_policies_account_idx
    ON access_policies (account_id, created_at DESC);

CREATE TABLE IF NOT EXISTS access_app_policies (
    app_id     TEXT NOT NULL REFERENCES access_apps(id) ON DELETE CASCADE,
    policy_id  TEXT NOT NULL REFERENCES access_policies(id) ON DELETE CASCADE,
    precedence INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (app_id, policy_id)
);

CREATE INDEX IF NOT EXISTS access_app_policies_app_idx
    ON access_app_policies (app_id, precedence);

CREATE INDEX IF NOT EXISTS access_app_policies_policy_idx
    ON access_app_policies (policy_id);

INSERT INTO access_app_policies (app_id, policy_id, precedence)
SELECT app_id, id, precedence
FROM access_policies
WHERE app_id IS NOT NULL
ON CONFLICT (app_id, policy_id) DO NOTHING;

-- Detach legacy app_id FK so deleting an app never deletes a reusable policy.
ALTER TABLE access_policies DROP CONSTRAINT IF EXISTS access_policies_app_id_fkey;
UPDATE access_policies SET app_id = NULL WHERE app_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS access_groups (
    id         TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    include    JSONB NOT NULL DEFAULT '[]'::jsonb,
    exclude    JSONB NOT NULL DEFAULT '[]'::jsonb,
    require    JSONB NOT NULL DEFAULT '[]'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS access_groups_account_idx
    ON access_groups (account_id, created_at DESC);

CREATE TABLE IF NOT EXISTS access_identity_providers (
    id                   TEXT PRIMARY KEY,
    account_id           TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name                 TEXT NOT NULL,
    provider_type        TEXT NOT NULL,
    client_id            TEXT NOT NULL,
    client_secret_sealed BYTEA,
    config               JSONB NOT NULL DEFAULT '{}'::jsonb,
    enabled              BOOLEAN NOT NULL DEFAULT TRUE,
    created_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS access_idps_account_idx
    ON access_identity_providers (account_id, created_at DESC);
