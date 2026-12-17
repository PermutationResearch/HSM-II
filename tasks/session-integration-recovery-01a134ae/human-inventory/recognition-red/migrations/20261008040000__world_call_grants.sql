-- Standing authority is separate from immutable definition decisions.
CREATE TABLE public.company_world_call_grants (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    agent_id UUID NOT NULL,
    name TEXT NOT NULL,
    snapshot JSONB NOT NULL CHECK (jsonb_typeof(snapshot) = 'object'),
    key_prefix TEXT NOT NULL CHECK (length(key_prefix) BETWEEN 1 AND 512),
    expires_at TIMESTAMPTZ NOT NULL,
    remaining_calls BIGINT NOT NULL CHECK (remaining_calls BETWEEN 0 AND 100000),
    remaining_writes BIGINT NOT NULL CHECK (remaining_writes BETWEEN 0 AND 1000000),
    issued_by TEXT NOT NULL,
    issued_by_membership_id UUID NOT NULL,
    issued_governance JSONB NOT NULL,
    revoked_by TEXT,
    revoked_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    FOREIGN KEY (company_id, agent_id) REFERENCES public.company_agents(company_id,id),
    UNIQUE(company_id,id)
);
CREATE INDEX company_world_call_grants_active_idx ON public.company_world_call_grants(company_id,agent_id,name) WHERE revoked_at IS NULL;
CREATE TRIGGER company_human_only_decider BEFORE INSERT OR UPDATE ON public.company_world_call_grants
    FOR EACH ROW EXECUTE FUNCTION public.company_forbid_model_driven_decider('issued_by');
CREATE TRIGGER company_human_only_revoker BEFORE INSERT OR UPDATE ON public.company_world_call_grants
    FOR EACH ROW EXECUTE FUNCTION public.company_forbid_model_driven_decider('revoked_by');
ALTER TABLE public.company_world_call_grants ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_world_call_grants FORCE ROW LEVEL SECURITY;
CREATE POLICY company_world_call_grants_tenant_isolation ON public.company_world_call_grants
    USING (company_id = public.app_current_company_id()) WITH CHECK (company_id = public.app_current_company_id());
ALTER TABLE public.company_world_events DROP CONSTRAINT company_world_events_kind_check;
ALTER TABLE public.company_world_events ADD CONSTRAINT company_world_events_kind_check CHECK (kind IN (
    'requested','proposed','accepted','rejected','rolled_back','retired','called','call_failed','undone'));
REVOKE ALL ON public.company_world_call_grants FROM PUBLIC;
DO $$ BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT,INSERT,UPDATE ON public.company_world_call_grants TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON public.company_world_call_grants TO hsm_company_readonly;
    END IF;
END $$;

-- Authority cannot be extended in place; a new human decision is required.
CREATE FUNCTION public.company_world_call_grants_guard() RETURNS trigger
LANGUAGE plpgsql SECURITY INVOKER SET search_path=pg_catalog,public AS $$
BEGIN
    IF NEW.company_id IS DISTINCT FROM OLD.company_id OR NEW.id IS DISTINCT FROM OLD.id
       OR NEW.agent_id IS DISTINCT FROM OLD.agent_id OR NEW.name IS DISTINCT FROM OLD.name
       OR NEW.snapshot IS DISTINCT FROM OLD.snapshot OR NEW.key_prefix IS DISTINCT FROM OLD.key_prefix
       OR NEW.expires_at IS DISTINCT FROM OLD.expires_at OR NEW.issued_by IS DISTINCT FROM OLD.issued_by
       OR NEW.issued_by_membership_id IS DISTINCT FROM OLD.issued_by_membership_id
       OR NEW.issued_governance IS DISTINCT FROM OLD.issued_governance
       OR NEW.created_at IS DISTINCT FROM OLD.created_at
       OR NEW.remaining_calls > OLD.remaining_calls OR NEW.remaining_writes > OLD.remaining_writes
       OR (OLD.revoked_at IS NOT NULL AND (NEW.revoked_at IS DISTINCT FROM OLD.revoked_at OR NEW.revoked_by IS DISTINCT FROM OLD.revoked_by)) THEN
       RAISE EXCEPTION 'world grant authority cannot be extended or reactivated' USING ERRCODE='check_violation';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER company_world_call_grants_guard BEFORE UPDATE ON public.company_world_call_grants
    FOR EACH ROW EXECUTE FUNCTION public.company_world_call_grants_guard();
