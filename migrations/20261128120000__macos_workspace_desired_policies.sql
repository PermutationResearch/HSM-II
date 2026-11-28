-- Desired configuration only. These rows neither authorize native execution
-- nor attest that a host has applied a policy. Host admission remains separate.
CREATE TABLE public.company_macos_workspace_policy_revisions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    workspace_id UUID NOT NULL,
    host_id UUID NOT NULL,
    revision_id UUID NOT NULL,
    policy_digest TEXT NOT NULL CHECK (policy_digest ~ '^sha256:[0-9a-f]{64}$'),
    policy JSONB NOT NULL CHECK (jsonb_typeof(policy) = 'object'),
    created_by TEXT NOT NULL CHECK (length(created_by) BETWEEN 1 AND 256 AND btrim(created_by) <> ''),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (company_id, revision_id),
    CHECK ((policy->'scope'->>'company_id') IS NOT DISTINCT FROM company_id::TEXT),
    CHECK ((policy->'scope'->>'workspace_id') IS NOT DISTINCT FROM workspace_id::TEXT),
    CHECK ((policy->'scope'->>'host_id') IS NOT DISTINCT FROM host_id::TEXT),
    CHECK ((policy->>'revision_id') IS NOT DISTINCT FROM revision_id::TEXT)
);

CREATE INDEX company_macos_workspace_policy_latest_idx
    ON public.company_macos_workspace_policy_revisions (company_id, created_at DESC, id DESC);

CREATE FUNCTION public.company_macos_workspace_policy_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    -- Follow the existing ledger erasure contract for company deletion.
    IF TG_OP = 'DELETE' AND (pg_trigger_depth() > 1 OR NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    )) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'Mac workspace desired policy revisions are append-only'
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_macos_workspace_policy_append_only
    BEFORE UPDATE OR DELETE ON public.company_macos_workspace_policy_revisions
    FOR EACH ROW EXECUTE FUNCTION public.company_macos_workspace_policy_forbid_mutation();

ALTER TABLE public.company_macos_workspace_policy_revisions ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_macos_workspace_policy_revisions FORCE ROW LEVEL SECURITY;
CREATE POLICY company_macos_workspace_policy_tenant_isolation
    ON public.company_macos_workspace_policy_revisions
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

REVOKE ALL ON public.company_macos_workspace_policy_revisions FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        REVOKE ALL ON public.company_macos_workspace_policy_revisions FROM hsm_company_runtime;
        GRANT SELECT, INSERT ON public.company_macos_workspace_policy_revisions TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        REVOKE ALL ON public.company_macos_workspace_policy_revisions FROM hsm_company_readonly;
        GRANT SELECT ON public.company_macos_workspace_policy_revisions TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON TABLE public.company_macos_workspace_policy_revisions IS
    'Immutable desired Mac workspace configuration; not an execution grant, applied-policy acknowledgement, or enforcement attestation.';
