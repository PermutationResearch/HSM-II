-- OpenAPI HTTP sources are enabled only after the execution path stopped
-- resolving caller-selected process environment variables and began persisting
-- redacted audit artifacts from birth.
ALTER TABLE company_tool_sources
    DROP CONSTRAINT IF EXISTS company_tool_sources_kind_chk;
ALTER TABLE company_tool_sources
    ADD CONSTRAINT company_tool_sources_kind_chk
    CHECK (kind IN ('openapi', 'openapi_http', 'graphql', 'mcp', 'custom'));

ALTER TABLE company_tool_executions
    ADD COLUMN IF NOT EXISTS resume_claimed_by TEXT,
    ADD COLUMN IF NOT EXISTS resume_lease_expires_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS resume_claim_generation BIGINT NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS encrypted_args TEXT;

CREATE INDEX IF NOT EXISTS idx_company_tool_execution_resume_lease
    ON company_tool_executions(resume_lease_expires_at)
    WHERE status = 'running' AND resume_token IS NOT NULL;

-- A resume capability is one-shot. NULL remains allowed for ordinary calls.
-- Legacy rows stored plaintext capabilities and cannot be safely upgraded
-- without returning a replacement secret to their original holder. Fail them
-- closed so no old bearer remains replayable after this migration.
UPDATE company_tool_executions
SET status = 'error',
    error = COALESCE(error, 'resume capability invalidated by security migration'),
    resume_token = NULL,
    encrypted_args = NULL,
    updated_at = NOW()
WHERE resume_token IS NOT NULL;

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_tool_execution_resume_token
    ON company_tool_executions(resume_token)
    WHERE resume_token IS NOT NULL;

-- Historical hints contained credential prefixes. Presence is sufficient.
UPDATE connector_accounts
SET access_token_hint = 'configured'
WHERE access_token_hint IS NOT NULL AND access_token_hint <> '';

ALTER TABLE connector_accounts
    ADD COLUMN IF NOT EXISTS token_refresh_generation BIGINT NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS token_refresh_claim UUID;

-- Mark only the legacy source whose catalog rows prove it came from the native
-- seeder. A user-created name collision remains untrusted and blocks seeding.
UPDATE company_tool_sources s
SET config = jsonb_set(s.config, '{system_owned}', 'true'::jsonb, true)
WHERE s.kind='custom' AND s.name='hsm_native'
  AND EXISTS (SELECT 1 FROM company_tool_catalog t
              WHERE t.source_id=s.id AND t.meta->>'ingested_via'='seed_builtin');

-- Existing plaintext connector secrets cannot be encrypted in SQL because the
-- application-owned AES key is intentionally unavailable to migrations. PUT
-- now rewraps legacy rows atomically on touch; deployments must call the
-- authenticated owner/admin POST .../credentials/rewrap operation for
-- untouched rows before declaring strict at-rest enforcement complete.
