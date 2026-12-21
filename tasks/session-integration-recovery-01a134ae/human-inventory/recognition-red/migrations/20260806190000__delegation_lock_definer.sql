-- Restore the delegation check's locking read (bead hsm-7pr8, slice-1 fallout).
--
-- The fourth instance of the same trap. Slice 1 revoked the runtime role's
-- UPDATE on company_delegations; PostgreSQL requires UPDATE or DELETE privilege
-- for a locking clause, so `SELECT ... FOR SHARE OF d` in the delegation check
-- started failing with `permission denied for table company_delegations`.
--
-- This one is the widest of the four: work_package_governance's delegation
-- lookup runs on essentially every governed mutation that asks for the locked
-- variant. It surfaced as a 500 from the scenario-lab economics path and was
-- masked as "Internal database error" — the real cause was only visible in the
-- PostgreSQL log, because db_err() logs the underlying error via tracing and
-- the test binary has no subscriber.
--
-- The lock matters: it pins the delegation row so it cannot be revoked between
-- the authorization decision and the mutation that decision permits. Only the
-- locking branch moves here; the non-locking branch is a plain SELECT and works
-- unchanged. Predicate copied verbatim.

CREATE OR REPLACE FUNCTION public.company_active_delegation_lock(
    p_company_id UUID,
    p_actor      TEXT,
    p_scope      TEXT
)
RETURNS TABLE (
    id           UUID,
    grantor      TEXT,
    action_scope TEXT,
    expires_at   TEXT
)
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    RETURN QUERY
    SELECT d.id, d.grantor, d.action_scope, d.expires_at::text
      FROM public.company_delegations d
     WHERE d.company_id = p_company_id
       AND d.action_scope IN (p_scope, '*')
       AND d.status = 'active'
       AND d.expires_at > clock_timestamp()
       AND (
         (d.grantor_kind = 'company_agent' AND EXISTS (
            SELECT 1 FROM public.company_agents a
             WHERE a.company_id = p_company_id AND a.id = d.grantor_id
               AND a.status = 'active' AND lower(a.role) IN ('owner','admin')))
       )
       AND (
         (d.grantee_kind = 'company_agent' AND EXISTS (
            SELECT 1 FROM public.company_agents a
             WHERE a.company_id = p_company_id AND a.id = d.grantee_id
               AND a.name = p_actor AND a.status = 'active'))
         OR (d.grantee_kind = 'agent_binding' AND EXISTS (
            SELECT 1 FROM public.agent_bindings b
             WHERE b.company_id = p_company_id AND b.id = d.grantee_id
               AND b.label = p_actor AND b.status = 'active'))
       )
     ORDER BY d.created_at DESC
     LIMIT 1
     FOR SHARE OF d;
END
$$;

COMMENT ON FUNCTION public.company_active_delegation_lock(UUID, TEXT, TEXT) IS
    'Locked active-delegation lookup. SECURITY DEFINER because SELECT ... FOR SHARE needs UPDATE privilege, which hsm-7pr8 slice 1 revoked from the runtime role. Reads and locks only.';

REVOKE ALL ON FUNCTION public.company_active_delegation_lock(UUID, TEXT, TEXT) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_active_delegation_lock(UUID, TEXT, TEXT) TO hsm_company_runtime;
    END IF;
END
$$;
