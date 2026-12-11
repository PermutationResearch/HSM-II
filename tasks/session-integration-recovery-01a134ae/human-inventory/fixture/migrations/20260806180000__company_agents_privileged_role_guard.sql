-- Stop the runtime role minting or promoting owner/admin agents
-- (bead hsm-7pr8, slice 4 — the last of the four authority-defining tables).
--
-- WHAT THE AUTHORITY ACTUALLY IS. Of eleven columns on company_agents only
-- `role` carries authority: an agent whose role is owner/admin can grant
-- delegations, change work-package policy, and approve its own work. The other
-- columns are ordinary product data (capabilities, adapter_config, budget,
-- briefing, sort_order). So the control belongs on privileged role VALUES, not
-- on the table.
--
-- WHY NOT A TABLE-WIDE REVOKE, which is what slices 1 and 2 did. Measured
-- before writing this: EIGHT sites take a locking read of company_agents —
--   SQL (SECURITY INVOKER):
--     company_flywheel_selection_decisions_validate_agent_identity
--     spend_events_validate_company_agent_identity
--   Rust:
--     agents.rs (x4), external_adapter.rs, work_package_governance.rs
-- PostgreSQL requires UPDATE privilege for `FOR SHARE`/`FOR UPDATE`, so a
-- table-wide revoke would have broken all eight exactly as slice 2 broke the
-- token lane (see 20260806140000 and 20260806170000). Verified that a
-- COLUMN-level grant still satisfies a locking read: as hsm_company_runtime,
-- `SELECT ... FOR SHARE` on `companies` succeeds even though its table-wide
-- UPDATE is revoked, because it retains UPDATE on ten columns. That is why
-- the `companies` slice was safe, and it is the property this slice relies on.
--
-- THE GUARD. A trigger, because a grant cannot restrict INSERTED VALUES: column
-- privileges say which columns may be written, never which values. Creating an
-- agent with role='owner' is the same escalation as promoting one, and only a
-- trigger sees both.
--
-- The exemption is `current_user = the table's owner`, which is precisely the
-- set of callers that arrived through a SECURITY DEFINER routine. It is derived
-- from the catalog rather than hard-coding a role name, so it keeps working if
-- the schema is ever reowned.

CREATE OR REPLACE FUNCTION public.company_agents_guard_privileged_role()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    table_owner NAME;
BEGIN
    -- Only privileged roles are constrained; ordinary role management
    -- (worker, reviewer, ...) stays available to the runtime.
    IF lower(coalesce(NEW.role, '')) NOT IN ('owner', 'admin') THEN
        RETURN NEW;
    END IF;

    -- An UPDATE that leaves `role` untouched is not an escalation, so editing
    -- an existing owner's briefing or budget stays permitted.
    IF TG_OP = 'UPDATE' AND NEW.role IS NOT DISTINCT FROM OLD.role THEN
        RETURN NEW;
    END IF;

    SELECT pg_get_userbyid(relowner) INTO table_owner
      FROM pg_class WHERE oid = TG_RELID;

    IF current_user = table_owner THEN
        -- Reached through a SECURITY DEFINER routine, which has already
        -- checked the acting principal's standing.
        RETURN NEW;
    END IF;

    RAISE EXCEPTION
        'privileged company_agents role `%` may only be set through a definer routine, not by %',
        NEW.role, current_user
        USING ERRCODE = 'insufficient_privilege';
END
$$;

COMMENT ON FUNCTION public.company_agents_guard_privileged_role() IS
    'Refuses INSERT or UPDATE that sets company_agents.role to owner/admin unless the caller arrived through a SECURITY DEFINER routine. Grants cannot restrict inserted values, so this has to be a trigger.';

DROP TRIGGER IF EXISTS company_agents_privileged_role_guard_trg ON public.company_agents;
CREATE TRIGGER company_agents_privileged_role_guard_trg
    BEFORE INSERT OR UPDATE ON public.company_agents
    FOR EACH ROW EXECUTE FUNCTION public.company_agents_guard_privileged_role();

-- ── The definer routines the guard leaves as the only way through ───────────

-- Promote or demote an existing agent. The acting principal must itself be an
-- active owner/admin, re-checked here so the rule survives a caller that
-- reaches the database by another route.
CREATE OR REPLACE FUNCTION public.company_agent_role_set(
    p_company_id UUID,
    p_actor_id   UUID,
    p_agent_id   UUID,
    p_new_role   TEXT
)
RETURNS TEXT
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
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
    ) THEN
        RAISE EXCEPTION
            'company_agent_role_set: active owner/admin principal required'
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
$$;

-- Company-creation bootstrap. Seeds the first owner and ONLY the first: once a
-- company has an active owner this refuses, so a replayed or forged bootstrap
-- cannot mint a second one.
CREATE OR REPLACE FUNCTION public.company_agent_seed_owner(
    p_company_id UUID,
    p_name       TEXT
)
RETURNS UUID
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    seeded UUID;
BEGIN
    IF EXISTS (
        SELECT 1 FROM public.company_agents a
         WHERE a.company_id = p_company_id
           AND a.status = 'active'
           AND lower(a.role) = 'owner'
    ) THEN
        RAISE EXCEPTION
            'company_agent_seed_owner: this company already has an active owner'
            USING ERRCODE = 'unique_violation';
    END IF;

    INSERT INTO public.company_agents (company_id, name, role, title, status)
    VALUES (p_company_id, p_name, 'owner', 'Company owner', 'active')
    RETURNING id INTO seeded;
    RETURN seeded;
END
$$;

REVOKE ALL ON FUNCTION public.company_agent_role_set(UUID, UUID, UUID, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_seed_owner(UUID, TEXT) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_agent_role_set(UUID, UUID, UUID, TEXT) TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_agent_seed_owner(UUID, TEXT) TO hsm_company_runtime;
    END IF;
END
$$;
