-- 20260930020000 replaced the SQL body and implicitly reset SECURITY DEFINER.
-- Preserve that migration's exact token/actor, human identity, live role,
-- revocation and model-adapter predicates. Restore only the original execution
-- authority and pinned search path. Tenant isolation remains enforced by the
-- signed transaction context and RLS on the definer's dependency tables.
ALTER FUNCTION public.company_review_live_human_owner_admin(UUID,UUID,TEXT)
    OWNER TO hsm_review_ledger_owner;
ALTER FUNCTION public.company_review_live_human_owner_admin(UUID,UUID,TEXT)
    SECURITY DEFINER SET search_path=pg_catalog,public;
REVOKE ALL ON FUNCTION public.company_review_live_human_owner_admin(UUID,UUID,TEXT)
    FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.company_review_live_human_owner_admin(UUID,UUID,TEXT)
    TO hsm_company_runtime,hsm_review_ledger_owner;
-- Literal read dependencies of this boolean gate; never expose tokens to the
-- runtime caller or grant metadata mutation privileges.
GRANT SELECT ON public.company_review_human_authorities,
    public.company_review_human_authority_revocations,public.company_principal_tokens,
    public.company_agents,public.user_identities,public.company_role_bindings,
    public.company_roles TO hsm_review_ledger_owner;
