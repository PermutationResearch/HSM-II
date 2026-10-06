-- A CLI access token must never be usable at the refresh endpoint. Token
-- hashes remain in the principal-token authority stream; this append-only
-- table records which token IDs were issued as refresh credentials.
CREATE TABLE public.company_cli_refresh_credentials (
    company_id UUID NOT NULL,
    token_id UUID PRIMARY KEY,
    agent_id UUID NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    FOREIGN KEY (company_id,token_id,agent_id)
        REFERENCES public.company_principal_tokens(company_id,id,principal_id)
        ON DELETE CASCADE
);
CREATE INDEX company_cli_refresh_credentials_agent_idx
    ON public.company_cli_refresh_credentials(company_id,agent_id);
ALTER TABLE public.company_cli_refresh_credentials ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_cli_refresh_credentials
    USING (company_id=app_current_company_id())
    WITH CHECK (company_id=app_current_company_id());

-- Historical CLI sessions have an access credential capped at one hour and a
-- refresh credential issued for 90 days. Follow rotated_from so an older
-- refresh token rotated near expiry keeps its class. No token is revoked.
WITH RECURSIVE refresh_chain AS (
    SELECT token.company_id,token.id AS token_id,token.principal_id AS agent_id
      FROM public.company_principal_tokens token
      JOIN public.company_agents agent
        ON agent.company_id=token.company_id AND agent.id=token.principal_id
     WHERE agent.adapter_type='companyos-cli'
       AND agent.name LIKE 'companyos-cli-%'
       AND token.principal_kind='company_agent'
       AND token.rotated_from IS NULL
       AND token.expires_at>token.created_at+interval '2 hours'
    UNION ALL
    SELECT child.company_id,child.id,child.principal_id
      FROM public.company_principal_tokens child
      JOIN refresh_chain parent
        ON child.company_id=parent.company_id
       AND child.rotated_from=parent.token_id
       AND child.principal_id=parent.agent_id
)
INSERT INTO public.company_cli_refresh_credentials(company_id,token_id,agent_id)
SELECT DISTINCT company_id,token_id,agent_id FROM refresh_chain
ON CONFLICT (token_id) DO NOTHING;

CREATE OR REPLACE FUNCTION public.company_cli_refresh_mark_issued(
    p_company_id UUID,p_agent_id UUID,p_access_id UUID,p_refresh_id UUID
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE access_row public.company_principal_tokens%ROWTYPE;
        refresh_row public.company_principal_tokens%ROWTYPE;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    SELECT * INTO access_row FROM public.company_principal_tokens
     WHERE company_id=p_company_id AND id=p_access_id AND principal_id=p_agent_id
       AND status='active' FOR SHARE;
    SELECT * INTO refresh_row FROM public.company_principal_tokens
     WHERE company_id=p_company_id AND id=p_refresh_id AND principal_id=p_agent_id
       AND status='active' FOR SHARE;
    IF access_row.id IS NULL OR refresh_row.id IS NULL
       OR access_row.id=refresh_row.id
       OR access_row.expires_at>access_row.created_at+interval '2 hours'
       OR refresh_row.expires_at<=refresh_row.created_at+interval '2 hours'
       OR NOT EXISTS (SELECT 1 FROM public.company_agents agent
           WHERE agent.company_id=p_company_id AND agent.id=p_agent_id
             AND agent.adapter_type='companyos-cli'
             AND agent.name LIKE 'companyos-cli-%') THEN
        RAISE EXCEPTION 'CLI refresh classification requires an issued access/refresh pair'
            USING ERRCODE='insufficient_privilege';
    END IF;
    INSERT INTO public.company_cli_refresh_credentials(company_id,token_id,agent_id)
    VALUES(p_company_id,p_refresh_id,p_agent_id);
END $$;

CREATE OR REPLACE FUNCTION public.company_cli_refresh_mark_rotated(
    p_company_id UUID,p_old_id UUID,p_new_id UUID
) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    INSERT INTO public.company_cli_refresh_credentials(company_id,token_id,agent_id)
    SELECT old.company_id,new.id,new.principal_id
      FROM public.company_cli_refresh_credentials typed
      JOIN public.company_principal_tokens old
        ON old.company_id=typed.company_id AND old.id=typed.token_id
      JOIN public.company_principal_tokens new
        ON new.company_id=old.company_id AND new.rotated_from=old.id
       AND new.principal_id=old.principal_id
     WHERE typed.company_id=p_company_id AND typed.token_id=p_old_id
       AND new.id=p_new_id AND old.status='revoked' AND new.status='active';
    IF NOT FOUND THEN
        RAISE EXCEPTION 'CLI refresh rotation lineage is invalid'
            USING ERRCODE='insufficient_privilege';
    END IF;
END $$;

REVOKE ALL ON public.company_cli_refresh_credentials FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_cli_refresh_mark_issued(UUID,UUID,UUID,UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_cli_refresh_mark_rotated(UUID,UUID,UUID) FROM PUBLIC;
GRANT SELECT ON public.company_cli_refresh_credentials TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION public.company_cli_refresh_mark_issued(UUID,UUID,UUID,UUID)
    TO hsm_company_human_exchange;
GRANT EXECUTE ON FUNCTION public.company_cli_refresh_mark_rotated(UUID,UUID,UUID)
    TO hsm_company_runtime;
