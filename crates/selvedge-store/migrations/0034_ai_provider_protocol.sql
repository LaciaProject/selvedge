-- RFC 0014: Per-provider API protocol, display name & discovered/configured models list.
ALTER TABLE ai_provider_keys
    ADD COLUMN IF NOT EXISTS display_name TEXT,
    ADD COLUMN IF NOT EXISTS api_protocol TEXT NOT NULL DEFAULT 'openai-chat',
    ADD COLUMN IF NOT EXISTS models_json  JSONB NOT NULL DEFAULT '[]'::jsonb;

ALTER TABLE ai_platform_providers
    ADD COLUMN IF NOT EXISTS api_protocol TEXT NOT NULL DEFAULT 'openai-chat',
    ADD COLUMN IF NOT EXISTS models_json  JSONB NOT NULL DEFAULT '[]'::jsonb;
