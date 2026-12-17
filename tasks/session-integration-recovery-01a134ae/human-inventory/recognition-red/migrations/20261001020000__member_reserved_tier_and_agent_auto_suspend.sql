-- Member-reserved authority and model-backed agent auto-suspension.
--
-- Two rules adapted from the agent-operated-company governance policy
-- (General-Legal/agent-operated-company, AI Governance Policy sections 6
-- and 10):
--
-- 1. Member-reserved actions. Promoting a principal to owner or admin is an
--    expansion of authority that only an active human owner may make. The one
--    exception is succession: while the company has no active human owner, an
--    active human admin may promote a human (adapter-less) agent to owner, so
--    oversight can be restored without a root-transport recovery.
--
-- 2. Auto-suspension. A model-backed agent holds no authority to act while the
--    company has no active human owner, or while an unlifted malfunction flag
--    names it. Suspension is derived on read, never stored as agent status, so
--    it cannot go stale; this migration adds only the flag ledger.

-- Active human owner: an active owner agent row with no model adapter, or an
-- active owner human membership. SECURITY DEFINER so every runtime role gets
-- the same answer whatever its grants on the membership table.
CREATE FUNCTION public.company_has_active_human_owner(p_company_id uuid)
 RETURNS boolean
 LANGUAGE sql
 STABLE
 SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'public'
AS $function$
    SELECT EXISTS (
               SELECT 1 FROM public.company_agents a
                WHERE a.company_id = p_company_id
                  AND a.status = 'active'
                  AND lower(a.role) = 'owner'
                  AND a.adapter_type IS NULL)
        OR EXISTS (
               SELECT 1 FROM public.company_human_memberships m
                WHERE m.company_id = p_company_id
                  AND m.status = 'active'
                  AND m.role = 'owner')
$function$;

CREATE TABLE public.company_agent_malfunction_flags (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    agent_id UUID NOT NULL,
    reason TEXT NOT NULL CHECK (char_length(btrim(reason)) BETWEEN 1 AND 2000),
    flagged_by TEXT NOT NULL CHECK (btrim(flagged_by) <> ''),
    flagged_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    lifted_by TEXT,
    lift_reason TEXT,
    lifted_at TIMESTAMPTZ,
    CHECK ((lifted_at IS NULL) = (lifted_by IS NULL)),
    CHECK ((lifted_at IS NULL) = (lift_reason IS NULL)),
    CHECK (lift_reason IS NULL OR char_length(btrim(lift_reason)) BETWEEN 1 AND 2000),
    FOREIGN KEY (company_id, agent_id)
        REFERENCES public.company_agents(company_id, id) ON DELETE CASCADE
);

-- At most one open flag per agent; history stays as lifted rows.
CREATE UNIQUE INDEX company_agent_malfunction_flags_one_open
    ON public.company_agent_malfunction_flags(company_id, agent_id)
    WHERE lifted_at IS NULL;

-- A flag is evidence. The only permitted change is lifting an open flag once;
-- nothing that identifies the flag or its raising may be rewritten.
CREATE FUNCTION public.company_agent_malfunction_flags_guard()
 RETURNS trigger
 LANGUAGE plpgsql
 SET search_path TO 'pg_catalog', 'public'
AS $function$
BEGIN
    IF OLD.lifted_at IS NOT NULL THEN
        RAISE EXCEPTION 'malfunction flag % is already lifted', OLD.id
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.agent_id IS DISTINCT FROM OLD.agent_id
       OR NEW.reason IS DISTINCT FROM OLD.reason
       OR NEW.flagged_by IS DISTINCT FROM OLD.flagged_by
       OR NEW.flagged_at IS DISTINCT FROM OLD.flagged_at THEN
        RAISE EXCEPTION 'malfunction flag % may only be lifted, not rewritten', OLD.id
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$function$;

CREATE TRIGGER company_agent_malfunction_flags_guard
    BEFORE UPDATE ON public.company_agent_malfunction_flags
    FOR EACH ROW EXECUTE FUNCTION public.company_agent_malfunction_flags_guard();

ALTER TABLE public.company_agent_malfunction_flags ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_agent_malfunction_flags FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_agent_malfunction_flags
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

REVOKE ALL ON public.company_agent_malfunction_flags FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_has_active_human_owner(uuid) FROM PUBLIC;
DO $$ BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        -- No DELETE: flags are removed only with their agent (FK cascade).
        GRANT SELECT, INSERT, UPDATE ON public.company_agent_malfunction_flags
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_has_active_human_owner(uuid)
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_agent_malfunction_flags TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION public.company_has_active_human_owner(uuid)
            TO hsm_company_readonly;
    END IF;
END $$;

-- Rewritten from 20260930010000 with CREATE OR REPLACE (owner and grants
-- kept); only the member-reserved block is new.
CREATE OR REPLACE FUNCTION public.company_agent_role_set(p_company_id uuid, p_actor_id uuid, p_agent_id uuid, p_new_role text)
 RETURNS text
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'public'
AS $function$
DECLARE
    updated TEXT;
BEGIN
    IF lower(coalesce(p_new_role, '')) NOT IN ('owner', 'admin') THEN
        RAISE EXCEPTION 'company_agent_role_set handles privileged roles only'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.company_agents a
         WHERE a.id = p_actor_id
           AND a.company_id = p_company_id
           AND a.status = 'active'
           AND lower(a.role) IN ('owner', 'admin')
           AND a.adapter_type IS NULL
    ) THEN
        RAISE EXCEPTION
            'company_agent_role_set: active owner/admin principal required'
            USING ERRCODE = 'insufficient_privilege';
    END IF;

    -- Member-reserved: only an active human owner may grant owner or admin.
    -- Succession: with no active human owner, an admin may install a human
    -- (adapter-less) agent as owner and nothing else.
    IF NOT EXISTS (
        SELECT 1 FROM public.company_agents a
         WHERE a.id = p_actor_id
           AND a.company_id = p_company_id
           AND lower(a.role) = 'owner'
    ) AND NOT (
        lower(p_new_role) = 'owner'
        AND NOT public.company_has_active_human_owner(p_company_id)
        AND EXISTS (
            SELECT 1 FROM public.company_agents t
             WHERE t.id = p_agent_id
               AND t.company_id = p_company_id
               AND t.adapter_type IS NULL)
    ) THEN
        RAISE EXCEPTION
            'company_agent_role_set: granting % is member-reserved; an active human owner is required',
            lower(p_new_role)
            USING ERRCODE = 'insufficient_privilege';
    END IF;

    UPDATE public.company_agents
       SET role = p_new_role, updated_at = now()
     WHERE company_id = p_company_id AND id = p_agent_id
    RETURNING role INTO updated;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'company_agent_role_set: unknown agent %', p_agent_id
            USING ERRCODE = 'no_data_found';
    END IF;
    RETURN updated;
END
$function$;
