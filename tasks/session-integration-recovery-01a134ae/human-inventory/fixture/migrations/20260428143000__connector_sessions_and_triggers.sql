-- Managed integration-platform layer: linked connector accounts, connector sessions,
-- and trigger subscriptions on top of the existing Company OS connector control plane.

ALTER TABLE connector_accounts
    ADD COLUMN IF NOT EXISTS connector_key TEXT,
    ADD COLUMN IF NOT EXISTS user_ref TEXT,
    ADD COLUMN IF NOT EXISTS account_label TEXT,
    ADD COLUMN IF NOT EXISTS credential_provider_key TEXT,
    ADD COLUMN IF NOT EXISTS scopes JSONB NOT NULL DEFAULT '[]'::jsonb,
    ADD COLUMN IF NOT EXISTS auth_state JSONB NOT NULL DEFAULT '{}'::jsonb,
    ADD COLUMN IF NOT EXISTS last_success_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS last_failure_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS last_error TEXT;

CREATE INDEX IF NOT EXISTS idx_connector_accounts_company_connector
    ON connector_accounts(company_id, connector_key, provider);

CREATE INDEX IF NOT EXISTS idx_connector_accounts_company_user
    ON connector_accounts(company_id, user_ref, provider);

CREATE TABLE IF NOT EXISTS company_connector_sessions (
    id                       UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id               UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    session_key              TEXT NOT NULL,
    user_ref                 TEXT,
    thread_id                TEXT,
    linked_accounts          JSONB NOT NULL DEFAULT '[]'::jsonb,
    preferred_connectors     JSONB NOT NULL DEFAULT '[]'::jsonb,
    allowed_toolkits         JSONB NOT NULL DEFAULT '[]'::jsonb,
    context_meta             JSONB NOT NULL DEFAULT '{}'::jsonb,
    status                   TEXT NOT NULL DEFAULT 'active',
    last_active_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at               TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at               TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (status IN ('active','paused','expired','revoked')),
    UNIQUE (company_id, session_key)
);

CREATE INDEX IF NOT EXISTS idx_company_connector_sessions_company_status
    ON company_connector_sessions(company_id, status, last_active_at DESC);

CREATE TABLE IF NOT EXISTS company_trigger_subscriptions (
    id                       UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id               UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    connector_key            TEXT NOT NULL,
    provider_key             TEXT NOT NULL,
    account_ref              TEXT,
    event_type               TEXT NOT NULL,
    trigger_kind             TEXT NOT NULL DEFAULT 'webhook',
    filter_spec              JSONB NOT NULL DEFAULT '{}'::jsonb,
    action_type              TEXT NOT NULL,
    action_payload           JSONB NOT NULL DEFAULT '{}'::jsonb,
    target_session_key       TEXT,
    status                   TEXT NOT NULL DEFAULT 'active',
    last_delivered_at        TIMESTAMPTZ,
    last_error               TEXT,
    created_by               TEXT,
    created_at               TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at               TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (trigger_kind IN ('webhook','poll','schedule','manual')),
    CHECK (status IN ('active','paused','disabled','error'))
);

CREATE INDEX IF NOT EXISTS idx_company_trigger_subscriptions_company_status
    ON company_trigger_subscriptions(company_id, status, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_company_trigger_subscriptions_company_connector
    ON company_trigger_subscriptions(company_id, connector_key, provider_key);
