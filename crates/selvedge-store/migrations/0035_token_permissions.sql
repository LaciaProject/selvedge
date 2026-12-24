-- Fine-grained per-resource API token permissions (Cloudflare-style RBAC matrix).
-- Legacy rows with NULL permissions_json synthesize defaults from `scope`.
ALTER TABLE api_tokens
    ADD COLUMN IF NOT EXISTS permissions_json JSONB;
