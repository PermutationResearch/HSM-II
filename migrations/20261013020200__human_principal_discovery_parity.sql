-- Discover the device-authorized human identities already admitted by
-- company_authenticate_principal_token(..., FALSE). Discovery remains a
-- stable, tenant-bound projection; it grants no scope or mutation authority.
-- Preserve the existing role, expiry, refresh-purpose and ambiguity checks.
-- Tiny role-separated parity fixture: tasks/papercut-remediation-2026-10-13/
-- auth-principal-discovery-postgresql-proof.py. Full migration replay and
-- application HTTP integration remain separate release gates.

CREATE OR REPLACE FUNCTION public.company_find_active_principal_token(p_token_hash text)
 RETURNS TABLE(company_id uuid, token_id uuid, principal text, principal_kind text, principal_id uuid)
 LANGUAGE plpgsql
 STABLE SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'public'
AS $function$
DECLARE
    bound_company_id UUID := public.app_current_company_id();
BEGIN
    IF NOT (
        pg_has_role(session_user, 'hsm_company_runtime', 'MEMBER')
        OR pg_has_role(session_user, 'hsm_company_readonly', 'MEMBER')
        OR pg_has_role(session_user, 'hsm_company_migration_owner', 'MEMBER')
        OR EXISTS (
            SELECT 1 FROM pg_catalog.pg_roles
             WHERE rolname = session_user AND rolsuper
        )
    ) THEN
        RAISE EXCEPTION 'runtime capability required to resolve principal token'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_token_hash IS NULL OR p_token_hash !~ '^[0-9a-f]{64}$' THEN
        RETURN;
    END IF;
    RETURN QUERY
    SELECT token.company_id,
           token.id,
           CASE token.principal_kind
               WHEN 'company_agent' THEN agent.name
               WHEN 'agent_binding' THEN binding.label
               WHEN 'human_membership' THEN 'human-membership:' || membership.id::text
           END,
           token.principal_kind,
           token.principal_id
      FROM public.company_principal_tokens AS token
      LEFT JOIN public.company_agents AS agent
        ON agent.company_id = token.company_id
       AND agent.id = token.principal_id
       AND agent.status = 'active'
       AND token.principal_kind = 'company_agent'
      LEFT JOIN public.agent_bindings AS binding
        ON binding.company_id = token.company_id
       AND binding.id = token.principal_id
       AND binding.status = 'active'
       AND token.principal_kind = 'agent_binding'
      LEFT JOIN public.company_human_memberships AS membership
        ON membership.company_id = token.company_id
       AND membership.id = token.principal_id
       AND membership.status = 'active'
       AND token.principal_kind = 'human_membership'
      LEFT JOIN public.human_identities AS human_identity
        ON human_identity.id = membership.human_identity_id
       AND human_identity.status = 'active'
      LEFT JOIN public.company_device_authorizations AS device_authorization
        ON device_authorization.id = token.device_authorization_id
       AND device_authorization.company_id = token.company_id
       AND device_authorization.membership_id = membership.id
       AND device_authorization.status = 'active'
       AND (device_authorization.expires_at IS NULL
            OR device_authorization.expires_at > clock_timestamp())
     WHERE token.token_hash = p_token_hash
       AND NOT EXISTS (SELECT 1 FROM public.company_cli_refresh_credentials purpose WHERE purpose.token_id=token.id)
       AND token.status = 'active'
       AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
       AND (bound_company_id IS NULL OR token.company_id = bound_company_id)
       AND ((token.principal_kind = 'company_agent' AND agent.id IS NOT NULL)
            OR (token.principal_kind = 'agent_binding' AND binding.id IS NOT NULL)
            OR (token.principal_kind = 'human_membership'
                AND human_identity.id IS NOT NULL
                AND device_authorization.id IS NOT NULL
                AND token.authorization_version = membership.authorization_version))
     ORDER BY token.company_id, token.id
     LIMIT 2;
END
$function$;
