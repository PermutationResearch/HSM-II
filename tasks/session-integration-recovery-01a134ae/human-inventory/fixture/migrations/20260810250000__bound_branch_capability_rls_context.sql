-- The bound-branch capability bridge is SECURITY DEFINER-owned by the VCS
-- ledger role. Its tenant-scoped SELECTs still evaluate RLS policies, whose
-- predicate calls app_current_company_id(). Granting this narrow helper is
-- required for the owner to evaluate the existing policy without granting
-- direct table access or bypassing RLS.

REVOKE ALL ON FUNCTION public.app_current_company_id() FROM hsm_vcs_ledger_owner;
GRANT EXECUTE ON FUNCTION public.app_current_company_id() TO hsm_vcs_ledger_owner;
