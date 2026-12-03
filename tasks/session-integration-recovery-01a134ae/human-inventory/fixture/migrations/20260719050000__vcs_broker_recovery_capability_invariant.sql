-- Defense-in-depth: document and enforce the startup-recovery capability invariant.
--
-- The four recovery functions in 20260717000000 intentionally bypass the normal
-- workspace-mutation capability recheck because:
--   1. They are SECURITY DEFINER owned by hsm_vcs_ledger_owner.
--   2. GRANT EXECUTE is restricted to hsm_vcs_broker only.
--   3. No INSERT path exists — rows must pre-exist under a valid capability.
--   4. The 15-minute capability window has typically expired by crash-recovery time.
--   5. Peer/agent has no direct DB access to call these functions.
--
-- This migration adds an explicit invariant assertion so any future schema change
-- that widens access is caught at migration time.

-- Assert recovery functions are still restricted to broker-only EXECUTE.
DO $$
DECLARE
    v_grantee TEXT;
    v_count BIGINT;
BEGIN
    -- Ensure no non-broker role has EXECUTE on the recovery functions.
    FOR v_grantee IN
        SELECT grantee
          FROM information_schema.role_routine_grants
         WHERE routine_schema = 'public'
           AND routine_name IN (
               'company_vcs_broker_recovery_record_published',
               'company_vcs_broker_recovery_complete',
               'company_vcs_broker_recovery_mark_reconciliation',
               'company_vcs_broker_list_recoverable_publications'
           )
           AND grantee != 'hsm_vcs_broker'
           AND grantee != 'hsm_vcs_ledger_owner'
    LOOP
        RAISE EXCEPTION 'VCS broker recovery invariant violated: role % has EXECUTE on a recovery function', v_grantee;
    END LOOP;
END
$$;

-- Add a comment on the publications table documenting the recovery capability boundary.
COMMENT ON TABLE public.company_vcs_broker_publications IS
    'VCS broker publications. Startup-recovery functions (20260717000000) '
    'bypass capability recheck intentionally: SECURITY DEFINER, broker-only '
    'EXECUTE, no INSERT path, 15-minute capability window. '
    'Invariant enforced by migration 20260719050000.';
