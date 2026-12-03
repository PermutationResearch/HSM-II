-- A person's Console credential is a `human_membership` principal token minted
-- by `human-access/principal-exchange`: unique hash, active, 15-minute expiry,
-- bound to one device authorization and the membership's authorization
-- version. `company_authenticate_principal_token` accepts it, but the
-- company-discovery function the generic mutation admission calls first
-- returned only `company_agent` and `agent_binding` rows. Every browser
-- mutation (create a CRM account, decide an approval) therefore found zero
-- candidates and failed 401 "invalid, expired, revoked, inactive, or ambiguous
-- principal token" before authentication ever ran.
--
-- Discovery now returns a human membership token under exactly the predicate
-- authentication applies: active human identity and membership, an active
-- unexpired device authorization for that membership, and a matching
-- authorization version. The principal is the stable `human-membership:<id>`
-- name authentication stamps. What a person may then do is decided by the
-- admission gates in Rust (viewers never mutate; generic mutations need an
-- owner or admin membership), not here.
--
-- CREATE OR REPLACE keeps the signature, owner, grants and comment.

CREATE OR REPLACE FUNCTION public.company_find_active_principal_token(
    p_token_hash TEXT
) RETURNS TABLE(
    company_id UUID,
    token_id UUID,
    principal TEXT,
    principal_kind TEXT,
    principal_id UUID
)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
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
      LEFT JOIN public.human_identities AS identity
        ON identity.id = membership.human_identity_id
       AND identity.status = 'active'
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
                AND identity.id IS NOT NULL
                AND device_authorization.id IS NOT NULL
                AND token.authorization_version = membership.authorization_version))
     ORDER BY token.company_id, token.id
     LIMIT 2;
END
$$;
