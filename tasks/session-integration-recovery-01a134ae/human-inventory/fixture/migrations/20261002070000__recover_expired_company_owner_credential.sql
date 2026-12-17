-- A live human membership credential must not strand an expired company owner.
-- The transport-only recovery route is admitted only after every usable
-- company-agent owner/admin credential has expired or been revoked. Keep the
-- owner self-issue checks and tenant assertion from the hardened wrappers.

CREATE OR REPLACE FUNCTION public.company_principal_token_issue(
    p_company_id UUID,
    p_principal TEXT,
    p_token_hash TEXT,
    p_expires_hours BIGINT,
    p_created_by TEXT,
    p_principal_kind TEXT,
    p_principal_id UUID
) RETURNS TABLE(id UUID, expires_at TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF pg_has_role(session_user, 'hsm_company_runtime', 'MEMBER')
       AND NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER')
       AND NOT pg_has_role(session_user, 'hsm_company_migration_owner', 'MEMBER') THEN
        IF EXISTS (
            SELECT 1
              FROM public.company_principal_tokens AS token
              JOIN public.company_agents AS agent
                ON agent.company_id = token.company_id
               AND agent.id = token.principal_id
             WHERE token.company_id = p_company_id
               AND token.principal_kind = 'company_agent'
               AND token.status = 'active'
               AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
               AND agent.status = 'active'
               AND lower(agent.role) IN ('owner', 'admin')
               AND agent.adapter_type IS NULL
        ) THEN
            RAISE EXCEPTION 'runtime authority issuance requires an authenticated caller context'
                USING ERRCODE = 'insufficient_privilege';
        END IF;
        IF p_principal_kind IS DISTINCT FROM 'company_agent'
           OR NOT EXISTS (
               SELECT 1 FROM public.company_agents AS owner
                WHERE owner.company_id = p_company_id
                  AND owner.id = p_principal_id
                  AND owner.name = p_principal
                  AND owner.name = p_created_by
                  AND owner.status = 'active'
                  AND lower(owner.role) IN ('owner', 'admin')
                  AND owner.adapter_type IS NULL
           ) THEN
            RAISE EXCEPTION 'runtime recovery may only self-issue the first owner credential'
                USING ERRCODE = 'insufficient_privilege';
        END IF;
    END IF;
    IF NOT public.company_authority_identity_display_matches(
        p_company_id, p_principal_kind, p_principal_id, p_principal
    ) THEN
        RAISE EXCEPTION 'principal display does not match the active registry identity'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN QUERY
    SELECT * FROM public.company_principal_token_issue_legacy_v18(
        p_company_id, p_principal, p_token_hash, p_expires_hours,
        p_created_by, p_principal_kind, p_principal_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_delegation_bootstrap_seed(
    p_company_id UUID,
    p_owner TEXT,
    p_owner_id UUID,
    p_scopes TEXT[],
    p_metadata JSONB
) RETURNS BIGINT
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF pg_has_role(session_user, 'hsm_company_runtime', 'MEMBER')
       AND NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER')
       AND NOT pg_has_role(session_user, 'hsm_company_migration_owner', 'MEMBER')
       AND EXISTS (
           SELECT 1
             FROM public.company_principal_tokens AS token
             JOIN public.company_agents AS agent
               ON agent.company_id = token.company_id
              AND agent.id = token.principal_id
            WHERE token.company_id = p_company_id
              AND token.principal_kind = 'company_agent'
              AND token.status = 'active'
              AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
              AND agent.status = 'active'
              AND lower(agent.role) IN ('owner', 'admin')
              AND agent.adapter_type IS NULL
       ) THEN
        RAISE EXCEPTION 'runtime delegation bootstrap is only available before first credential issuance'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN public.company_delegation_bootstrap_seed_legacy_v18(
        p_company_id, p_owner, p_owner_id, p_scopes, p_metadata
    );
END
$$;
