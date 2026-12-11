-- Scoped consent & delegation for authored work packages.
-- A delegation is an explicit, expiring grant: grantor authorizes grantee to
-- perform one action scope (e.g. work_packages:daemon). Handlers do not block
-- unscoped bearer access (backward compatible) but stamp every receipt with
-- whether the action ran under a delegation or an unscoped token.

CREATE TABLE IF NOT EXISTS company_delegations (
    id            UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id    UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    grantor       TEXT NOT NULL,
    grantee       TEXT NOT NULL,
    action_scope  TEXT NOT NULL,
    status        TEXT NOT NULL DEFAULT 'active',
    expires_at    TIMESTAMPTZ,
    metadata      JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_delegations_status_chk
        CHECK (status IN ('active', 'revoked', 'expired'))
);

CREATE INDEX IF NOT EXISTS idx_company_delegations_lookup
    ON company_delegations(company_id, grantee, action_scope, status);
