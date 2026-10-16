-- Restore agent-app sessions to refresh-token rotation.
--
-- 20261007150000 let company_cli_refresh_token_rotate_authenticated rotate a
-- refresh credential for an agent-app session (adapter_type 'agent-app') as
-- well as a CLI session. 20261012010000 redefined the function to carry the
-- refresh credential's client_kind forward, but from the earlier CLI-only
-- body, so its `SELECT ... INTO STRICT` found no agent-app session and every
-- consented agent app's refresh failed with "query returned no rows".
--
-- This is the 20261012010000 body with the agent-app adapter admitted again.
-- The session binding, purpose check, client_kind carry-forward and rotation
-- are unchanged.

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
       AND agent.adapter_type IN ('companyos-cli','agent-app') AND agent.role='worker';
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
