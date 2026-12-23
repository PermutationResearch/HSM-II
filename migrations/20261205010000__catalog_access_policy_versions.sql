-- Exact catalog visibility and typed future data access, versioned per principal.
-- The highest revision is authoritative. An empty policy is a revocation.
CREATE TABLE public.company_catalog_access_policy_versions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    principal_id UUID NOT NULL,
    principal_kind TEXT NOT NULL CHECK (principal_kind IN ('human_membership', 'company_agent')),
    version INTEGER NOT NULL CHECK (version > 0),
    policy JSONB NOT NULL CHECK (jsonb_typeof(policy) = 'object'),
    UNIQUE (company_id, principal_kind, principal_id, version)
);

ALTER TABLE public.company_catalog_access_policy_versions ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_catalog_access_policy_versions
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

REVOKE ALL ON public.company_catalog_access_policy_versions FROM PUBLIC;
GRANT SELECT, INSERT ON public.company_catalog_access_policy_versions TO hsm_company_runtime;
