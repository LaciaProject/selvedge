-- RFC 0012: Unbound Durable Objects / ctx.exports metadata and Access RS256 signing keys.
ALTER TABLE script_versions
    ADD COLUMN IF NOT EXISTS do_classes JSONB NOT NULL DEFAULT '[]'::jsonb,
    ADD COLUMN IF NOT EXISTS exports JSONB NOT NULL DEFAULT '{}'::jsonb;

ALTER TABLE access_signing_keys
    ADD COLUMN IF NOT EXISTS alg TEXT NOT NULL DEFAULT 'EdDSA';

