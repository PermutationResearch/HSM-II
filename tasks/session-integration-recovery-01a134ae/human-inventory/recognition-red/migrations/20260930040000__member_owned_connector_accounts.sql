-- A connector OAuth account belongs to the authenticated company membership
-- that linked it. Accounts without an owner row remain explicitly shared with
-- the company for backwards-compatible service and operator credentials.
CREATE UNIQUE INDEX IF NOT EXISTS uq_connector_accounts_company_id_id
    ON public.connector_accounts(company_id,id);

CREATE TABLE public.company_connector_account_owners (
    company_id UUID NOT NULL,
    account_id UUID NOT NULL,
    membership_id UUID NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(company_id,account_id),
    FOREIGN KEY(company_id,account_id)
        REFERENCES public.connector_accounts(company_id,id) ON DELETE CASCADE
);

CREATE TABLE public.company_connector_account_agent_grants (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    account_id UUID NOT NULL,
    agent_id UUID NOT NULL,
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','revoked')),
    revision BIGINT NOT NULL DEFAULT 1 CHECK (revision > 0),
    granted_by_membership_id UUID NOT NULL,
    revoked_by_membership_id UUID,
    granted_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    revoked_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(company_id,account_id,agent_id),
    CHECK ((status='revoked') = (revoked_at IS NOT NULL)),
    FOREIGN KEY(company_id,account_id)
        REFERENCES public.company_connector_account_owners(company_id,account_id) ON DELETE CASCADE,
    FOREIGN KEY(company_id,agent_id)
        REFERENCES public.company_agents(company_id,id) ON DELETE CASCADE
);

CREATE INDEX company_connector_account_agent_grants_active_agent
    ON public.company_connector_account_agent_grants(company_id,agent_id,account_id)
    WHERE status='active';

-- Older native OAuth rows recorded the authenticated principal as user_ref.
-- Treat that value as ownership only for the native flow that wrote it, and
-- retain even revoked memberships as owners so those accounts never become
-- company-shared after membership revocation.
INSERT INTO public.company_connector_account_owners(company_id,account_id,membership_id)
SELECT account.company_id,account.id,membership.id
  FROM public.connector_accounts AS account
  JOIN public.company_human_memberships AS membership
    ON account.user_ref='human-membership:'||membership.id::text
 WHERE account.config_meta->>'connection_source'='native_oauth'
ON CONFLICT(company_id,account_id) DO NOTHING;

-- Remove account labels and identifiers from the global native-tool schema.
-- Tool descriptions add only the accounts visible to the authenticated caller.
UPDATE public.company_tool_catalog
   SET schema=jsonb_set(
       schema,
       '{properties,account_id}',
       (COALESCE(schema #> '{properties,account_id}','{}'::jsonb) - 'oneOf'),
       TRUE),
       updated_at=clock_timestamp()
 WHERE meta->>'connection_source'='native_oauth'
   AND schema #> '{properties,account_id}' IS NOT NULL;

ALTER TABLE public.company_connector_account_owners ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_connector_account_owners FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_connector_account_owners
    USING (company_id=public.app_current_company_id())
    WITH CHECK (company_id=public.app_current_company_id());

ALTER TABLE public.company_connector_account_agent_grants ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_connector_account_agent_grants FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_connector_account_agent_grants
    USING (company_id=public.app_current_company_id())
    WITH CHECK (company_id=public.app_current_company_id());

REVOKE ALL ON public.company_connector_account_owners,
    public.company_connector_account_agent_grants FROM PUBLIC;
DO $$ BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT,INSERT ON public.company_connector_account_owners TO hsm_company_runtime;
        GRANT SELECT,INSERT,UPDATE ON public.company_connector_account_agent_grants TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON public.company_connector_account_owners,
            public.company_connector_account_agent_grants TO hsm_company_readonly;
    END IF;
END $$;
