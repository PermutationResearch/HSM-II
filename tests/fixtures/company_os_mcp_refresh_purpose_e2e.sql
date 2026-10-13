-- Server-owned MCP credential purpose survives a refresh rotation while the
-- parent CLI credential stays active. This fixture exercises the migration's
-- SECURITY DEFINER boundary on a disposable schema.
BEGIN;
DO $$
DECLARE
    company UUID;
    owner_id UUID;
    session_id UUID;
    parent_id UUID;
    child_id UUID;
    rotated_id UUID;
    parent_status TEXT;
    child_kind TEXT;
BEGIN
    INSERT INTO public.companies(slug,display_name)
    VALUES ('mcp-refresh-purpose-fixture','MCP purpose fixture') RETURNING id INTO company;
    PERFORM public.company_set_tenant_context(company);
    INSERT INTO public.company_agents(company_id,name,role,status)
    VALUES (company,'fixture-grantor','worker','active') RETURNING id INTO owner_id;
    INSERT INTO public.company_agents(company_id,name,role,status,adapter_type,adapter_config)
    VALUES (company,'companyos-cli-metrics','worker','active','companyos-cli',
            '{"ephemeral_session":true}'::jsonb) RETURNING id INTO session_id;
    INSERT INTO public.company_delegations
        (company_id,grantor,grantee,action_scope,expires_at,
         grantor_kind,grantor_id,grantee_kind,grantee_id)
    VALUES (company,'fixture-grantor','companyos-cli-metrics','company_os:tasks',
            now()+interval '90 days','company_agent',owner_id,'company_agent',session_id);
    INSERT INTO public.company_principal_tokens
        (company_id,principal,token_hash,status,expires_at,created_by,principal_kind,principal_id)
    VALUES (company,'companyos-cli-metrics',repeat('a',64),'active',
            now()+interval '90 days','fixture-grantor','company_agent',session_id)
    RETURNING id INTO parent_id;
    INSERT INTO public.company_cli_refresh_credentials(token_id,company_id)
    VALUES (parent_id,company);
    IF public.company_cli_mcp_refresh_identity(company,repeat('a',64)) IS NOT NULL THEN
        RAISE EXCEPTION 'shared CLI credential was misclassified as MCP';
    END IF;
    SELECT id INTO child_id FROM public.company_cli_mcp_refresh_token_issue_authenticated(
        company,'companyos-cli-metrics',repeat('a',64),repeat('b',64));
    IF public.company_cli_mcp_refresh_identity(company,repeat('b',64)) IS DISTINCT FROM child_id THEN
        RAISE EXCEPTION 'server-issued MCP credential has no bound purpose';
    END IF;
    SELECT id INTO rotated_id FROM public.company_cli_refresh_token_rotate_authenticated(
        company,child_id,repeat('c',64),'companyos-cli-metrics',repeat('b',64));
    SELECT client_kind INTO child_kind FROM public.company_cli_refresh_credentials
     WHERE token_id=rotated_id;
    SELECT status INTO parent_status FROM public.company_principal_tokens WHERE id=parent_id;
    IF child_kind <> 'company_os_mcp_client'
       OR public.company_cli_mcp_refresh_identity(company,repeat('c',64)) IS DISTINCT FROM rotated_id
       OR parent_status <> 'active' THEN
        RAISE EXCEPTION 'MCP rotation lost purpose or revoked the CLI sibling';
    END IF;
END
$$;
ROLLBACK;
SELECT json_build_object('fixture','company_os_mcp_refresh_purpose_e2e','status','passed') AS proof;
