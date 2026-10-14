-- Role-scoped connector session defaults + trigger delivery audit trail.

CREATE TABLE IF NOT EXISTS company_connector_session_templates (
    company_id           UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    role_key             TEXT NOT NULL,
    label                TEXT,
    linked_accounts      JSONB NOT NULL DEFAULT '[]'::jsonb,
    preferred_connectors JSONB NOT NULL DEFAULT '[]'::jsonb,
    allowed_toolkits     JSONB NOT NULL DEFAULT '[]'::jsonb,
    context_meta         JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, role_key)
);

CREATE INDEX IF NOT EXISTS idx_connector_session_templates_company
    ON company_connector_session_templates(company_id, role_key);

CREATE TABLE IF NOT EXISTS company_trigger_delivery_log (
    id               UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id       UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    subscription_id  UUID NOT NULL REFERENCES company_trigger_subscriptions(id) ON DELETE CASCADE,
    outcome            TEXT NOT NULL,
    detail             JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (outcome IN ('success', 'error', 'skipped'))
);

CREATE INDEX IF NOT EXISTS idx_trigger_delivery_log_company_created
    ON company_trigger_delivery_log(company_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_trigger_delivery_log_subscription
    ON company_trigger_delivery_log(subscription_id, created_at DESC);
