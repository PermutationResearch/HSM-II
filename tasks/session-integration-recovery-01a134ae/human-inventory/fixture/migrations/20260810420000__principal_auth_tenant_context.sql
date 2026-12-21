-- Principal authentication may stamp last_used_at.  Since authority event
-- sourcing now records that update, the signed tenant context must exist
-- before the UPDATE trigger runs (not only after the function returns rows).
-- Keep this as a forward migration: the original ledger-role migration is
-- already applied in operator databases and SQLx checks its checksum.

CREATE OR REPLACE FUNCTION public.company_authenticate_principal_token(
    p_company_id UUID,
    p_token_hash TEXT,
    p_stamp_usage BOOLEAN
) RETURNS TABLE(token_id UUID, principal TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    bound_company_id UUID;
    matched BIGINT;
BEGIN
    bound_company_id := public.app_current_company_id();
    IF bound_company_id IS NOT NULL AND bound_company_id IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE = '42501', MESSAGE = 'tenant context mismatch';
    END IF;
    IF p_token_hash IS NULL OR p_token_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION USING ERRCODE = '22023', MESSAGE = 'invalid principal token hash';
    END IF;
    IF p_stamp_usage AND NOT (
        pg_has_role(session_user, 'hsm_company_runtime', 'MEMBER')
        OR pg_has_role(session_user, 'hsm_company_migration_owner', 'MEMBER')
        OR EXISTS (
            SELECT 1 FROM pg_catalog.pg_roles
             WHERE rolname = session_user AND rolsuper
        )
    ) THEN
        RAISE EXCEPTION USING ERRCODE = '42501',
            MESSAGE = 'runtime capability required to stamp principal token use';
    END IF;

    -- The stamped branch performs authority-ledger DML.  Bind the signed
    -- context before that DML so the append-only transition trigger sees the
    -- same tenant proof as the caller's read path.  A service lane is already
    -- allowed to select any tenant context; token validity remains the
    -- separate capability check below.
    IF p_stamp_usage AND bound_company_id IS NULL THEN
        PERFORM public.company_set_tenant_context(p_company_id);
    END IF;

    IF p_stamp_usage THEN
        RETURN QUERY
        WITH identity AS (
            SELECT agent.id, 'company_agent'::TEXT AS principal_kind,
                   agent.name AS current_name
              FROM public.company_agents agent
             WHERE agent.company_id = p_company_id AND agent.status = 'active'
            UNION ALL
            SELECT binding.id, 'agent_binding'::TEXT, binding.label
              FROM public.agent_bindings binding
             WHERE binding.company_id = p_company_id AND binding.status = 'active'
        )
        UPDATE public.company_principal_tokens token
           SET last_used_at = clock_timestamp(), principal = identity.current_name
          FROM identity
         WHERE token.company_id = p_company_id
           AND token.token_hash = p_token_hash
           AND token.status = 'active'
           AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
           AND token.principal_id = identity.id
           AND token.principal_kind = identity.principal_kind
        RETURNING token.id, token.principal;
        GET DIAGNOSTICS matched = ROW_COUNT;
    ELSE
        RETURN QUERY
        WITH identity AS (
            SELECT agent.id, 'company_agent'::TEXT AS principal_kind,
                   agent.name AS current_name
              FROM public.company_agents agent
             WHERE agent.company_id = p_company_id AND agent.status = 'active'
            UNION ALL
            SELECT binding.id, 'agent_binding'::TEXT, binding.label
              FROM public.agent_bindings binding
             WHERE binding.company_id = p_company_id AND binding.status = 'active'
        )
        SELECT token.id, identity.current_name
          FROM public.company_principal_tokens token
          JOIN identity
            ON identity.id = token.principal_id
           AND identity.principal_kind = token.principal_kind
         WHERE token.company_id = p_company_id
           AND token.token_hash = p_token_hash
           AND token.status = 'active'
           AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp());
        GET DIAGNOSTICS matched = ROW_COUNT;
    END IF;

    IF matched = 1 AND bound_company_id IS NULL AND NOT p_stamp_usage THEN
        PERFORM public.company_set_tenant_context(p_company_id);
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_authenticate_principal_token(UUID, TEXT, BOOLEAN)
    IS 'Authenticate a principal token; bind signed tenant context before stamped authority-ledger updates.';
