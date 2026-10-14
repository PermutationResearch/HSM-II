-- Customer personal-agent access: owner-registered OAuth clients, operator-issued
-- customer consent invites, the consent record itself, authorization codes, and
-- the access/refresh tokens an external agent holds on a customer's behalf.
--
-- These credentials are deliberately NOT company principals. They live in their
-- own table with their own prefixes (hsmca_/hsmcr_) and are only accepted by the
-- customer-agent resource routes, so no existing principal, delegation, or
-- mutation gate can ever admit them. Every secret is stored as a SHA-256 digest.

CREATE TABLE public.company_customer_agent_clients (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    client_id TEXT NOT NULL UNIQUE CHECK (client_id ~ '^pa_[0-9a-f]{32}$'),
    display_name TEXT NOT NULL CHECK (length(btrim(display_name)) BETWEEN 1 AND 120),
    redirect_uris TEXT[] NOT NULL CHECK (cardinality(redirect_uris) BETWEEN 1 AND 5),
    allowed_scopes TEXT[] NOT NULL CHECK (
        cardinality(allowed_scopes) >= 1
        AND allowed_scopes <@ ARRAY['customer:requests.read']::TEXT[]
    ),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','revoked')),
    created_by_principal_kind TEXT NOT NULL,
    created_by_principal_id UUID NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    revoked_at TIMESTAMPTZ,
    UNIQUE (company_id, id),
    CHECK ((status = 'revoked') = (revoked_at IS NOT NULL))
);

CREATE TABLE public.company_customer_agent_invites (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    customer_id UUID NOT NULL,
    invite_code_hash TEXT NOT NULL UNIQUE CHECK (invite_code_hash ~ '^[0-9a-f]{64}$'),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','consumed','revoked')),
    created_by_principal_kind TEXT NOT NULL,
    created_by_principal_id UUID NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    expires_at TIMESTAMPTZ NOT NULL,
    consumed_at TIMESTAMPTZ,
    UNIQUE (company_id, id),
    FOREIGN KEY (company_id, customer_id)
        REFERENCES public.company_customers(company_id, id) ON DELETE CASCADE,
    CHECK (expires_at > created_at AND expires_at <= created_at + INTERVAL '72 hours'),
    CHECK ((status = 'consumed') = (consumed_at IS NOT NULL))
);

CREATE TABLE public.company_customer_agent_consents (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    customer_id UUID NOT NULL,
    client_row_id UUID NOT NULL,
    invite_id UUID NOT NULL UNIQUE,
    scopes TEXT[] NOT NULL CHECK (
        cardinality(scopes) >= 1
        AND scopes <@ ARRAY['customer:requests.read']::TEXT[]
    ),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','revoked')),
    granted_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    expires_at TIMESTAMPTZ NOT NULL,
    revoked_at TIMESTAMPTZ,
    revoked_by TEXT,
    revocation_reason TEXT,
    UNIQUE (company_id, id),
    FOREIGN KEY (company_id, customer_id)
        REFERENCES public.company_customers(company_id, id) ON DELETE CASCADE,
    FOREIGN KEY (company_id, client_row_id)
        REFERENCES public.company_customer_agent_clients(company_id, id) ON DELETE CASCADE,
    FOREIGN KEY (company_id, invite_id)
        REFERENCES public.company_customer_agent_invites(company_id, id) ON DELETE CASCADE,
    CHECK (expires_at > granted_at AND expires_at <= granted_at + INTERVAL '90 days'),
    CHECK ((status = 'revoked') = (revoked_at IS NOT NULL AND revoked_by IS NOT NULL))
);

CREATE INDEX idx_company_customer_agent_consents_customer
    ON public.company_customer_agent_consents(company_id, customer_id, status);

CREATE TABLE public.company_customer_agent_codes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    consent_id UUID NOT NULL,
    code_hash TEXT NOT NULL UNIQUE CHECK (code_hash ~ '^[0-9a-f]{64}$'),
    code_challenge TEXT NOT NULL CHECK (code_challenge ~ '^[A-Za-z0-9_-]{43}$'),
    redirect_uri TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    expires_at TIMESTAMPTZ NOT NULL,
    used_at TIMESTAMPTZ,
    FOREIGN KEY (company_id, consent_id)
        REFERENCES public.company_customer_agent_consents(company_id, id) ON DELETE CASCADE,
    CHECK (expires_at > created_at AND expires_at <= created_at + INTERVAL '5 minutes')
);

CREATE TABLE public.company_customer_agent_tokens (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    consent_id UUID NOT NULL,
    token_kind TEXT NOT NULL CHECK (token_kind IN ('access','refresh')),
    token_hash TEXT NOT NULL UNIQUE CHECK (token_hash ~ '^[0-9a-f]{64}$'),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    expires_at TIMESTAMPTZ NOT NULL,
    revoked_at TIMESTAMPTZ,
    FOREIGN KEY (company_id, consent_id)
        REFERENCES public.company_customer_agent_consents(company_id, id) ON DELETE CASCADE,
    CHECK (
        expires_at > created_at
        AND expires_at <= created_at + CASE token_kind
            WHEN 'access' THEN INTERVAL '1 hour'
            ELSE INTERVAL '90 days'
        END
    )
);

CREATE INDEX idx_company_customer_agent_tokens_consent
    ON public.company_customer_agent_tokens(company_id, consent_id)
    WHERE revoked_at IS NULL;

DO $$
DECLARE
    tbl TEXT;
BEGIN
    FOREACH tbl IN ARRAY ARRAY[
        'company_customer_agent_clients',
        'company_customer_agent_invites',
        'company_customer_agent_consents',
        'company_customer_agent_codes',
        'company_customer_agent_tokens'
    ] LOOP
        EXECUTE format('ALTER TABLE public.%I ENABLE ROW LEVEL SECURITY', tbl);
        EXECUTE format('ALTER TABLE public.%I FORCE ROW LEVEL SECURITY', tbl);
        EXECUTE format(
            'CREATE POLICY %I ON public.%I USING (company_id = public.app_current_company_id()) '
            'WITH CHECK (company_id = public.app_current_company_id())',
            tbl || '_tenant_isolation', tbl
        );
        EXECUTE format('REVOKE ALL ON public.%I FROM PUBLIC', tbl);
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
            EXECUTE format('GRANT SELECT, INSERT, UPDATE ON public.%I TO hsm_company_runtime', tbl);
        END IF;
    END LOOP;
    -- Secret digests stay out of the read-only role; only non-secret registry
    -- and consent rows are readable there.
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_customer_agent_clients,
                        public.company_customer_agent_consents
            TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON TABLE public.company_customer_agent_consents IS
    'Customer-granted, expiring, revocable consent for one owner-registered external agent client.';
