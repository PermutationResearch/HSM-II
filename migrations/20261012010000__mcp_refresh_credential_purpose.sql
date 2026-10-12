-- The pre-existing CLI credential was also used by MCP. Its origin is
-- unknowable, so keep it unattributed. Only a server-issued child credential
-- is classified as an MCP session on refresh and during rotation.
ALTER TABLE public.company_cli_refresh_credentials
    ADD COLUMN client_kind TEXT NOT NULL DEFAULT 'unknown_client'
    CHECK (client_kind IN ('unknown_client', 'company_os_mcp_client'));

CREATE OR REPLACE FUNCTION public.company_cli_mcp_refresh_identity(
    p_company_id UUID, p_token_hash TEXT
) RETURNS UUID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE result UUID;
BEGIN
    IF NOT (pg_has_role(session_user, 'hsm_company_runtime', 'MEMBER')
        OR pg_has_role(session_user, 'hsm_company_migration_owner', 'MEMBER')
        OR EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname=session_user AND rolsuper)) THEN
        RAISE EXCEPTION 'runtime capability required' USING ERRCODE='42501';
    END IF;
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF p_token_hash IS NULL OR p_token_hash !~ '^[0-9a-f]{64}$' THEN RETURN NULL; END IF;
    SELECT token.id INTO result
      FROM public.company_principal_tokens token
      JOIN public.company_cli_refresh_credentials purpose
        ON purpose.token_id=token.id AND purpose.company_id=token.company_id
     WHERE token.company_id=p_company_id AND token.token_hash=p_token_hash
       AND purpose.client_kind='company_os_mcp_client';
    RETURN result;
END
$$;

CREATE OR REPLACE FUNCTION public.company_cli_is_refresh_token(
    p_company_id UUID, p_token_id UUID
) RETURNS BOOLEAN
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    RETURN EXISTS (SELECT 1 FROM public.company_cli_refresh_credentials
                   WHERE company_id=p_company_id AND token_id=p_token_id);
END
$$;

CREATE OR REPLACE FUNCTION public.company_cli_mcp_refresh_token_issue_authenticated(
    p_company_id UUID, p_actor TEXT, p_caller_refresh_hash TEXT, p_new_token_hash TEXT
) RETURNS TABLE(id UUID, expires_at TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE session_id UUID; session_name TEXT; deadline TIMESTAMPTZ; new_id UUID;
BEGIN
    session_id := public.company_cli_bind_refresh_actor(p_company_id,p_actor,p_caller_refresh_hash);
    IF p_new_token_hash IS NULL OR p_new_token_hash !~ '^[0-9a-f]{64}$'
       OR p_new_token_hash=p_caller_refresh_hash THEN
        RAISE EXCEPTION 'invalid MCP refresh credential hash' USING ERRCODE='22023';
    END IF;
    SELECT agent.name, token.expires_at INTO STRICT session_name, deadline
      FROM public.company_principal_tokens token
      JOIN public.company_cli_refresh_credentials purpose
        ON purpose.token_id=token.id AND purpose.company_id=token.company_id
      JOIN public.company_agents agent
        ON agent.company_id=token.company_id AND agent.id=token.principal_id
     WHERE token.company_id=p_company_id AND token.principal_id=session_id
       AND token.token_hash=p_caller_refresh_hash AND token.status='active'
       AND purpose.client_kind='unknown_client';
    IF deadline IS NULL OR deadline<=clock_timestamp() THEN
        RAISE EXCEPTION 'CLI credential has no bounded expiry' USING ERRCODE='42501';
    END IF;
    INSERT INTO public.company_principal_tokens
        (company_id,principal,token_hash,status,expires_at,created_by,principal_kind,principal_id)
    VALUES (p_company_id,session_name,p_new_token_hash,'active',deadline,
            session_name,'company_agent',session_id)
    RETURNING public.company_principal_tokens.id INTO new_id;
    INSERT INTO public.company_cli_refresh_credentials(token_id,company_id,client_kind)
    VALUES (new_id,p_company_id,'company_os_mcp_client');
    RETURN QUERY SELECT new_id, deadline::TEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_cli_refresh_token_rotate_authenticated(
    p_company_id UUID, p_token_id UUID, p_new_token_hash TEXT,
    p_actor TEXT, p_caller_refresh_hash TEXT
) RETURNS TABLE(id UUID, expires_at TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE session_id UUID; session_name TEXT; new_id UUID; new_expires_at TEXT; kind TEXT;
BEGIN
    session_id := public.company_cli_bind_refresh_actor(p_company_id,p_actor,p_caller_refresh_hash);
    SELECT agent.name INTO STRICT session_name
      FROM public.company_agents agent
     WHERE agent.company_id=p_company_id AND agent.id=session_id
       AND agent.adapter_type='companyos-cli' AND agent.role='worker';
    IF p_new_token_hash IS NULL OR p_new_token_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'invalid CLI refresh credential hash' USING ERRCODE='22023';
    END IF;
    SELECT purpose.client_kind INTO kind
      FROM public.company_principal_tokens token
      JOIN public.company_cli_refresh_credentials purpose
        ON purpose.token_id=token.id AND purpose.company_id=token.company_id
     WHERE token.company_id=p_company_id AND token.id=p_token_id
       AND token.principal_kind='company_agent' AND token.principal_id=session_id
       AND token.status='active' AND (token.expires_at IS NULL OR token.expires_at>clock_timestamp())
     FOR UPDATE OF token;
    IF kind IS NULL THEN
        RAISE EXCEPTION 'active CLI refresh credential not found for this session'
            USING ERRCODE='42501';
    END IF;
    SELECT rotated.id,rotated.expires_at INTO new_id,new_expires_at
      FROM public.company_principal_token_rotate_legacy_v18(
          p_company_id,p_token_id,p_new_token_hash,session_name) AS rotated;
    INSERT INTO public.company_cli_refresh_credentials(token_id,company_id,client_kind)
    VALUES (new_id,p_company_id,kind);
    RETURN QUERY SELECT new_id,new_expires_at;
END
$$;

REVOKE ALL ON FUNCTION public.company_cli_mcp_refresh_identity(UUID,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_cli_is_refresh_token(UUID,UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_cli_mcp_refresh_token_issue_authenticated(UUID,TEXT,TEXT,TEXT) FROM PUBLIC;
DO $$ BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_cli_mcp_refresh_identity(UUID,TEXT) TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_cli_is_refresh_token(UUID,UUID) TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_cli_mcp_refresh_token_issue_authenticated(UUID,TEXT,TEXT,TEXT) TO hsm_company_runtime;
    END IF;
END $$;
