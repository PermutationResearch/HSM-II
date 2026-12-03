-- OAuth token refresh columns + canonical user identity table
--
-- connector_accounts.token_expires_at / refresh_token / token_refresh_status
-- give the background refresh worker explicit fields to act on instead of
-- parsing opaque auth_state JSONB.
--
-- user_identities is the canonical cross-platform identity map:
-- (company_id, provider, provider_user_id) → internal_user_id (UUID).
-- Every inbound event from Slack / GitHub / email resolves to this UUID
-- before touching any company-OS table so the same human is never split
-- across multiple user_id values.

-- ─── 1. OAuth token refresh columns ─────────────────────────────────────────

ALTER TABLE connector_accounts
    ADD COLUMN IF NOT EXISTS token_expires_at        TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS refresh_token           TEXT,
    ADD COLUMN IF NOT EXISTS access_token_hint       TEXT,  -- first 8 chars only, for debugging
    -- 'ok' | 'refreshing' | 'failed' | 'needs_reconsent'
    ADD COLUMN IF NOT EXISTS token_refresh_status    TEXT NOT NULL DEFAULT 'ok',
    ADD COLUMN IF NOT EXISTS token_last_refreshed_at TIMESTAMPTZ;

CREATE INDEX IF NOT EXISTS idx_connector_accounts_token_expires
    ON connector_accounts (company_id, token_expires_at)
    WHERE token_expires_at IS NOT NULL
      AND token_refresh_status NOT IN ('needs_reconsent', 'failed');

-- ─── 2. Canonical user identity map ──────────────────────────────────────────

CREATE TABLE IF NOT EXISTS user_identities (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    -- synthetic internal user ID — stable across provider changes / renames
    internal_user_id    UUID NOT NULL DEFAULT gen_random_uuid(),
    -- provider slug: 'slack', 'github', 'google', 'email', 'linear', etc.
    provider            TEXT NOT NULL,
    -- the ID this provider uses for this person (Slack member_id, GitHub login, email address, …)
    provider_user_id    TEXT NOT NULL,
    -- human-readable display name from the provider (best-effort, can update)
    display_name        TEXT,
    email               TEXT,
    avatar_url          TEXT,
    metadata            JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (company_id, provider, provider_user_id)
);

CREATE INDEX IF NOT EXISTS idx_user_identities_company_provider
    ON user_identities (company_id, provider, provider_user_id);

CREATE INDEX IF NOT EXISTS idx_user_identities_internal
    ON user_identities (company_id, internal_user_id);

CREATE INDEX IF NOT EXISTS idx_user_identities_email
    ON user_identities (company_id, email)
    WHERE email IS NOT NULL;
