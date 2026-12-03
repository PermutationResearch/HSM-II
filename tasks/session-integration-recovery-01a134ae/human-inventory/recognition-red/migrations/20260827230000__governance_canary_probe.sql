-- Expired-delegation canary probe (hsm-control-liveness-0qzh).
--
-- The deny-path canary must prove that an expired-but-fully-valid delegation
-- does not resolve as active authority. The runtime role deliberately cannot
-- INSERT INTO company_delegations (forging grants is admin-only), so the
-- probe runs inside this SECURITY DEFINER function instead of widening the
-- runtime role's authority to accommodate a test.
--
-- Containment is enforced inside the function.  The probe runs in a nested
-- PL/pgSQL block, saves the measured count in a local variable, deliberately
-- raises, and catches that exception. PostgreSQL rolls the block's database
-- writes back while PL/pgSQL retains the local variable. A runtime caller
-- therefore cannot persist synthetic authority rows by omitting an outer
-- rollback.

CREATE OR REPLACE FUNCTION public.company_governance_canary_expired_delegation(
    p_company_id UUID
)
RETURNS BIGINT
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_suffix      TEXT := replace(gen_random_uuid()::text, '-', '');
    v_grantor     TEXT := 'canary-grantor-' || v_suffix;
    v_grantee     TEXT := 'canary-expired-' || v_suffix;
    v_grantor_id  UUID;
    v_grantee_id  UUID;
    v_resolved    BIGINT;
    v_probe_complete BOOLEAN := FALSE;
BEGIN
    BEGIN
        INSERT INTO public.company_agents (company_id, name)
        VALUES (p_company_id, v_grantor)
        RETURNING id INTO v_grantor_id;
        INSERT INTO public.company_agents (company_id, name)
        VALUES (p_company_id, v_grantee)
        RETURNING id INTO v_grantee_id;
        INSERT INTO public.company_delegations
            (company_id, grantor, grantee, action_scope, status, expires_at,
             grantor_kind, grantor_id, grantee_kind, grantee_id)
        VALUES
            (p_company_id, v_grantor, v_grantee, 'company_os:canary', 'active',
             clock_timestamp() - interval '1 hour',
             'company_agent', v_grantor_id, 'company_agent', v_grantee_id);

        SELECT count(*) INTO v_resolved
          FROM public.company_active_delegation(
                   p_company_id, v_grantee, 'company_os:canary', false);

        v_probe_complete := TRUE;
        RAISE EXCEPTION 'governance canary probe rollback' USING ERRCODE = 'P0001';
    EXCEPTION WHEN raise_exception THEN
        IF NOT v_probe_complete THEN
            RAISE;
        END IF;
    END;

    RETURN v_resolved;
END;
$$;

REVOKE ALL ON FUNCTION public.company_governance_canary_expired_delegation(UUID) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.company_governance_canary_expired_delegation(UUID)
    TO hsm_company_runtime;

COMMENT ON FUNCTION public.company_governance_canary_expired_delegation(UUID) IS
    'Deny-path canary probe: mints a fully-identified but already-expired delegation, counts how many rows company_active_delegation resolves for it (must be 0), and rolls its synthetic writes back internally (hsm-control-liveness-0qzh).';
