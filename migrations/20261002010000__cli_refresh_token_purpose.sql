-- Separate CLI refresh authority from bearer authority. This append-only registry
-- deliberately has no cascading foreign key: purpose survives token projection
-- reconstruction and deletion, and cannot be erased to turn a refresh into access.
CREATE TABLE public.company_cli_refresh_credentials (
    token_id UUID PRIMARY KEY,
    company_id UUID NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX company_cli_refresh_credentials_company_idx
    ON public.company_cli_refresh_credentials(company_id);
ALTER TABLE public.company_cli_refresh_credentials ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_cli_refresh_credentials FORCE ROW LEVEL SECURITY;
CREATE POLICY company_cli_refresh_credentials_tenant ON public.company_cli_refresh_credentials
    USING (company_id=public.app_current_company_id())
    WITH CHECK (company_id=public.app_current_company_id());
CREATE FUNCTION public.company_cli_refresh_purpose_immutable()
RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'CLI refresh credential purpose is immutable' USING ERRCODE='23514';
END
$$;
CREATE TRIGGER company_cli_refresh_purpose_immutable
    BEFORE UPDATE OR DELETE ON public.company_cli_refresh_credentials
    FOR EACH ROW EXECUTE FUNCTION public.company_cli_refresh_purpose_immutable();
REVOKE ALL ON public.company_cli_refresh_credentials FROM PUBLIC;
REVOKE ALL ON public.company_cli_refresh_credentials
    FROM hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,hsm_company_readonly;
REVOKE ALL ON FUNCTION public.company_cli_refresh_purpose_immutable() FROM PUBLIC;

-- Legacy CLI credentials have no reliable purpose evidence. Retire every one,
-- preserving historical denial through replay, and require a fresh device login.
DO $$
DECLARE tenant UUID;
BEGIN
    FOR tenant IN SELECT DISTINCT token.company_id
        FROM public.company_principal_tokens token
        JOIN public.company_agents agent ON agent.company_id=token.company_id
          AND agent.id=token.principal_id AND token.principal_kind='company_agent'
        WHERE agent.adapter_type='companyos-cli' OR agent.name LIKE 'companyos-cli-%'
    LOOP
        PERFORM public.company_set_tenant_context(tenant);
        INSERT INTO public.company_cli_refresh_credentials(token_id,company_id)
        SELECT token.id,token.company_id FROM public.company_principal_tokens token
          JOIN public.company_agents agent ON agent.company_id=token.company_id
            AND agent.id=token.principal_id AND token.principal_kind='company_agent'
         WHERE token.company_id=tenant
           AND (agent.adapter_type='companyos-cli' OR agent.name LIKE 'companyos-cli-%');
        UPDATE public.company_principal_tokens token
           SET status='revoked',revoked_at=clock_timestamp(),revoked_by='migration',
               revocation_reason='cli_token_purpose_upgrade_requires_login'
         WHERE token.company_id=tenant AND token.status='active'
           AND EXISTS (SELECT 1 FROM public.company_cli_refresh_credentials purpose
                        WHERE purpose.token_id=token.id);
    END LOOP;
END
$$;

-- Keep the lock order shared with refresh and logout: session rows precede
-- token rows. Without this, replacing a human CLI grant can deadlock with a
-- refresh that already holds one of the same token rows.
CREATE OR REPLACE FUNCTION public.company_human_cli_sessions_lapse(
    p_company_id UUID,
    p_membership_id UUID,
    p_device_authorization_id UUID,
    p_reason TEXT
) RETURNS INTEGER
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    workers UUID[];
    deactivated INTEGER;
BEGIN
    SELECT array_agg(DISTINCT delegation.grantee_id ORDER BY delegation.grantee_id)
      INTO workers
      FROM public.company_delegations delegation
      JOIN public.company_agents worker
        ON worker.company_id=delegation.company_id
       AND worker.id=delegation.grantee_id
       AND worker.adapter_type='companyos-cli'
       AND worker.role='worker'
       AND worker.name ~ '^companyos-cli-[0-9a-f]{20}$'
     WHERE delegation.company_id=p_company_id
       AND delegation.grantor_kind='human_membership'
       AND delegation.grantor_id=p_membership_id
       AND delegation.grantee_kind='company_agent'
       AND delegation.metadata->>'grant_source'='human_cli_session'
       AND (p_device_authorization_id IS NULL
            OR delegation.metadata->>'device_authorization_id'=p_device_authorization_id::text);
    IF workers IS NULL THEN
        RETURN 0;
    END IF;

    PERFORM agent.id
      FROM public.company_agents agent
     WHERE agent.company_id=p_company_id AND agent.id=ANY(workers)
     ORDER BY agent.id
     FOR UPDATE;

    PERFORM set_config('hsm.agent_event_actor', 'human-membership:'||p_membership_id::text, TRUE);
    UPDATE public.company_delegations delegation
       SET status='revoked', revoked_at=clock_timestamp(),
           revoked_by='human-membership:'||p_membership_id::text, revocation_reason=p_reason
     WHERE delegation.company_id=p_company_id
       AND delegation.status='active'
       AND delegation.grantee_kind='company_agent'
       AND delegation.grantee_id=ANY(workers);
    UPDATE public.company_principal_tokens token
       SET status='revoked', revoked_at=clock_timestamp(),
           revoked_by='human-membership:'||p_membership_id::text, revocation_reason=p_reason
     WHERE token.company_id=p_company_id
       AND token.status='active'
       AND token.principal_kind='company_agent'
       AND token.principal_id=ANY(workers);
    UPDATE public.company_agents agent
       SET status='inactive', updated_at=clock_timestamp()
     WHERE agent.company_id=p_company_id
       AND agent.id=ANY(workers)
       AND agent.status='active'
       AND agent.adapter_type='companyos-cli';
    GET DIAGNOSTICS deactivated = ROW_COUNT;
    RETURN deactivated;
END
$$;
CREATE OR REPLACE FUNCTION public.company_human_cli_session_issue(
    p_company_id UUID,
    p_device_authorization_id UUID,
    p_agent_name TEXT,
    p_idempotency_key UUID,
    p_access_token_hash TEXT,
    p_refresh_token_hash TEXT
) RETURNS TABLE(
    grantor TEXT,
    membership_id UUID,
    membership_role TEXT,
    agent_id UUID,
    scopes TEXT[],
    delegation_ids UUID[],
    access_token_id UUID,
    access_expires_at TEXT,
    refresh_token_id UUID,
    refresh_expires_at TEXT,
    company_slug TEXT,
    replaced_sessions INTEGER,
    replayed BOOLEAN
)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    access_hours CONSTANT BIGINT := 1;
    grant_hours CONSTANT BIGINT := 2160;
    cli_scopes CONSTANT TEXT[] := ARRAY['company_os:tasks','company_os:memory','company_os:customers','company_os:connectors','company_os:tools','company_os:workspace_files','company_os:validation'];
    authorized_membership_id UUID;
    authorized_role TEXT;
    authorization_expires_at TIMESTAMPTZ;
    grant_expires_at TIMESTAMPTZ;
    grantor_name TEXT;
    prior_authorization TEXT;
    is_replay BOOLEAN := FALSE;
    replaced INTEGER;
    new_agent_id UUID;
    new_delegation_ids UUID[] := ARRAY[]::UUID[];
    new_delegation_id UUID;
    scope TEXT;
    new_access_id UUID;
    new_access_expires TEXT;
    new_refresh_id UUID;
    new_refresh_expires TEXT;
    slug TEXT;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF p_access_token_hash IS NULL OR p_access_token_hash !~ '^[0-9a-f]{64}$'
       OR p_refresh_token_hash IS NULL OR p_refresh_token_hash !~ '^[0-9a-f]{64}$'
       OR p_access_token_hash = p_refresh_token_hash THEN
        RAISE EXCEPTION 'invalid CLI credential hash' USING ERRCODE='22023';
    END IF;
    IF p_agent_name IS NULL OR p_agent_name !~ '^companyos-cli-[0-9a-f]{20}$' THEN
        RAISE EXCEPTION 'invalid CLI session principal name' USING ERRCODE='22023';
    END IF;
    IF p_idempotency_key IS NULL THEN
        RAISE EXCEPTION 'an idempotency key is required' USING ERRCODE='22023';
    END IF;
    -- Taken before any row lock so a duplicate in-flight request fails fast
    -- instead of queueing behind the first.
    IF NOT pg_try_advisory_xact_lock(
        hashtext('hsm.human_cli_grant:'||p_company_id::text),
        hashtext(p_idempotency_key::text)
    ) THEN
        RAISE EXCEPTION 'a CLI grant with this idempotency key is in progress'
            USING ERRCODE='55P03';
    END IF;

    SELECT membership.id, membership.role, device_auth.expires_at
      INTO authorized_membership_id, authorized_role, authorization_expires_at
      FROM public.company_device_authorizations device_auth
      JOIN public.company_human_memberships membership
        ON membership.id=device_auth.membership_id
       AND membership.company_id=device_auth.company_id
      JOIN public.human_devices device
        ON device.id=device_auth.device_id
       AND device.human_identity_id=membership.human_identity_id
      JOIN public.human_identities identity ON identity.id=membership.human_identity_id
     WHERE device_auth.id=p_device_authorization_id
       AND device_auth.company_id=p_company_id
       AND device_auth.status='active'
       AND (device_auth.expires_at IS NULL OR device_auth.expires_at>clock_timestamp())
       AND membership.status='active' AND membership.role IN ('owner','admin')
       AND device.status='active' AND identity.status='active'
     FOR UPDATE OF device_auth, membership;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'an active owner/admin human membership device authorization is required'
            USING ERRCODE='42501';
    END IF;
    grantor_name := 'human-membership:'||authorized_membership_id::text;

    SELECT agent.adapter_config->>'device_authorization_id'
      INTO prior_authorization
      FROM public.company_agents agent
     WHERE agent.company_id=p_company_id
       AND agent.adapter_type='companyos-cli'
       AND agent.adapter_config->>'granted_by'=grantor_name
       AND agent.adapter_config->>'idempotency_key'=p_idempotency_key::text
     ORDER BY agent.created_at
     LIMIT 1;
    IF FOUND THEN
        IF prior_authorization IS DISTINCT FROM p_device_authorization_id::text THEN
            RAISE EXCEPTION 'this idempotency key was used from a different device authorization'
                USING ERRCODE='HC409';
        END IF;
        is_replay := TRUE;
    END IF;

    -- LEAST ignores NULL: an open-ended device authorization keeps the default.
    grant_expires_at := LEAST(
        clock_timestamp()+make_interval(hours=>grant_hours::int), authorization_expires_at);

    SELECT company.slug INTO STRICT slug FROM public.companies company WHERE company.id=p_company_id;

    -- Decision #2: at most one live CLI session per person per company.
    replaced := public.company_human_cli_sessions_lapse(
        p_company_id, authorized_membership_id, NULL, 'cli_session_replaced');

    PERFORM set_config('hsm.agent_event_actor', grantor_name, TRUE);
    INSERT INTO public.company_agents(
        company_id,name,role,title,capabilities,adapter_type,adapter_config,status
    ) VALUES (
        p_company_id,p_agent_name,'worker','Company OS CLI session','companyos_cli',
        'companyos-cli',
        jsonb_build_object(
            'ephemeral_session',true,
            'granted_by',grantor_name,
            'device_authorization_id',p_device_authorization_id::text,
            'idempotency_key',p_idempotency_key::text
        ),
        'active'
    ) RETURNING public.company_agents.id INTO new_agent_id;

    FOREACH scope IN ARRAY cli_scopes LOOP
        INSERT INTO public.company_delegations(
            company_id,grantor,grantee,action_scope,expires_at,metadata,
            grantor_kind,grantor_id,grantee_kind,grantee_id,
            parent_delegation_id,depth,redelegable
        ) VALUES (
            p_company_id,grantor_name,p_agent_name,scope,grant_expires_at,
            jsonb_build_object(
                'created_by',grantor_name,
                'grant_source','human_cli_session',
                'device_authorization_id',p_device_authorization_id::text
            ),
            'human_membership',authorized_membership_id,'company_agent',new_agent_id,
            NULL,0,false
        ) RETURNING public.company_delegations.id INTO new_delegation_id;
        new_delegation_ids := new_delegation_ids || new_delegation_id;
    END LOOP;

    INSERT INTO public.company_principal_tokens(
        company_id,principal,token_hash,status,expires_at,created_by,principal_kind,principal_id
    ) VALUES (
        p_company_id,p_agent_name,p_access_token_hash,'active',
        LEAST(clock_timestamp()+(access_hours*interval '1 hour'), authorization_expires_at),
        grantor_name,'company_agent',new_agent_id
    ) RETURNING public.company_principal_tokens.id, public.company_principal_tokens.expires_at::text
      INTO new_access_id, new_access_expires;
    INSERT INTO public.company_principal_tokens(
        company_id,principal,token_hash,status,expires_at,created_by,principal_kind,principal_id
    ) VALUES (
        p_company_id,p_agent_name,p_refresh_token_hash,'active',
        grant_expires_at,grantor_name,'company_agent',new_agent_id
    ) RETURNING public.company_principal_tokens.id, public.company_principal_tokens.expires_at::text
      INTO new_refresh_id, new_refresh_expires;

    INSERT INTO public.company_cli_refresh_credentials(token_id,company_id)
    VALUES(new_refresh_id,p_company_id);

    RETURN QUERY SELECT grantor_name, authorized_membership_id, authorized_role, new_agent_id,
        cli_scopes, new_delegation_ids, new_access_id, new_access_expires, new_refresh_id,
        new_refresh_expires, slug, replaced, is_replay;
END
$$;

CREATE OR REPLACE FUNCTION public.company_authenticate_principal_token(
    p_company_id UUID,
    p_token_hash TEXT,
    p_stamp_usage BOOLEAN
) RETURNS TABLE(token_id UUID, principal TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE bound_company_id UUID; matched BIGINT;
BEGIN
    bound_company_id := public.app_current_company_id();
    IF bound_company_id IS NOT NULL AND bound_company_id IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501', MESSAGE='tenant context mismatch';
    END IF;
    IF p_token_hash IS NULL OR p_token_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION USING ERRCODE='22023', MESSAGE='invalid principal token hash';
    END IF;
    IF p_stamp_usage AND bound_company_id IS NULL THEN
        PERFORM public.company_set_tenant_context(p_company_id);
    END IF;
    IF p_stamp_usage THEN
        RETURN QUERY
        WITH identity AS (
            SELECT a.id,'company_agent'::text kind,a.name current_name
              FROM public.company_agents a WHERE a.company_id=p_company_id AND a.status='active'
            UNION ALL
            SELECT b.id,'agent_binding'::text,b.label
              FROM public.agent_bindings b WHERE b.company_id=p_company_id AND b.status='active'
            UNION ALL
            SELECT m.id,'human_membership'::text,'human-membership:'||m.id::text
             FROM public.company_human_memberships m
              JOIN public.human_identities h ON h.id=m.human_identity_id AND h.status='active'
             WHERE m.company_id=p_company_id AND m.status='active'
        ), eligible AS (
            SELECT t.id,identity.current_name
              FROM public.company_principal_tokens t
              JOIN identity ON t.principal_id=identity.id AND t.principal_kind=identity.kind
              LEFT JOIN public.company_human_memberships membership
                ON membership.id=t.principal_id AND t.principal_kind='human_membership'
              LEFT JOIN public.company_device_authorizations da
                ON da.id=t.device_authorization_id AND da.company_id=t.company_id
               AND da.membership_id=t.principal_id AND da.status='active'
               AND (da.expires_at IS NULL OR da.expires_at>clock_timestamp())
             WHERE t.company_id=p_company_id AND t.token_hash=p_token_hash
               AND NOT EXISTS (SELECT 1 FROM public.company_cli_refresh_credentials purpose WHERE purpose.token_id=t.id)
               AND t.status='active' AND (t.expires_at IS NULL OR t.expires_at>clock_timestamp())
               AND (t.principal_kind<>'human_membership' OR (
                    da.id IS NOT NULL AND t.authorization_version=membership.authorization_version
               ))
        )
        UPDATE public.company_principal_tokens t
           SET last_used_at=clock_timestamp(),principal=eligible.current_name
          FROM eligible
         WHERE t.id=eligible.id
        RETURNING t.id,t.principal;
        GET DIAGNOSTICS matched=ROW_COUNT;
    ELSE
        RETURN QUERY
        SELECT t.id,t.principal
          FROM public.company_principal_tokens t
          LEFT JOIN public.company_agents a ON a.company_id=t.company_id AND a.id=t.principal_id
             AND a.status='active' AND t.principal_kind='company_agent'
          LEFT JOIN public.agent_bindings b ON b.company_id=t.company_id AND b.id=t.principal_id
             AND b.status='active' AND t.principal_kind='agent_binding'
          LEFT JOIN public.company_human_memberships m ON m.company_id=t.company_id AND m.id=t.principal_id
             AND m.status='active' AND t.principal_kind='human_membership'
          LEFT JOIN public.human_identities h ON h.id=m.human_identity_id AND h.status='active'
          LEFT JOIN public.company_device_authorizations da ON da.id=t.device_authorization_id
             AND da.company_id=t.company_id AND da.membership_id=m.id AND da.status='active'
             AND (da.expires_at IS NULL OR da.expires_at>clock_timestamp())
         WHERE t.company_id=p_company_id AND t.token_hash=p_token_hash AND NOT EXISTS (SELECT 1 FROM public.company_cli_refresh_credentials purpose WHERE purpose.token_id=t.id)
               AND t.status='active'
           AND (t.expires_at IS NULL OR t.expires_at>clock_timestamp())
           AND ((t.principal_kind='company_agent' AND a.id IS NOT NULL)
             OR (t.principal_kind='agent_binding' AND b.id IS NOT NULL)
             OR (t.principal_kind='human_membership' AND h.id IS NOT NULL AND da.id IS NOT NULL
                 AND t.authorization_version=m.authorization_version));
        GET DIAGNOSTICS matched=ROW_COUNT;
    END IF;
    IF matched=1 AND bound_company_id IS NULL AND NOT p_stamp_usage THEN
        PERFORM public.company_set_tenant_context(p_company_id);
    END IF;
END
$$;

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
     WHERE token.token_hash = p_token_hash
       AND NOT EXISTS (SELECT 1 FROM public.company_cli_refresh_credentials purpose WHERE purpose.token_id=token.id)
       AND token.status = 'active'
       AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
       AND (bound_company_id IS NULL OR token.company_id = bound_company_id)
       AND ((token.principal_kind = 'company_agent' AND agent.id IS NOT NULL)
            OR (token.principal_kind = 'agent_binding' AND binding.id IS NOT NULL))
     ORDER BY token.company_id, token.id
     LIMIT 2;
END
$$;

CREATE OR REPLACE FUNCTION public.company_authority_bind_actor(
    p_company_id UUID,
    p_actor TEXT,
    p_token_hash TEXT
) RETURNS UUID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    resolved_id UUID;
    resolved_actor TEXT;
    secret UUID;
    xid TEXT;
BEGIN
    IF NOT (
        pg_has_role(session_user, 'hsm_company_runtime', 'MEMBER')
        OR pg_has_role(session_user, 'hsm_company_migration_owner', 'MEMBER')
        OR EXISTS (
            SELECT 1 FROM pg_catalog.pg_roles
             WHERE rolname = session_user AND rolsuper
        )
    ) THEN
        RAISE EXCEPTION 'runtime capability required to bind authority caller'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF public.app_current_company_id() IS NULL THEN
        PERFORM public.company_set_tenant_context(p_company_id);
    END IF;
    IF p_actor IS NULL OR btrim(p_actor) = ''
       OR p_token_hash IS NULL
       OR p_token_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'a valid principal credential is required for authority mutation'
            USING ERRCODE = 'insufficient_privilege';
    END IF;

    -- The token hash is compared only inside this SECURITY DEFINER routine.
    -- The display name comes from the immutable registry id, so a stale or
    -- caller-supplied label cannot become the event author.
    SELECT token.principal_id,
           CASE token.principal_kind
               WHEN 'company_agent' THEN agent.name
               WHEN 'agent_binding' THEN binding.label
           END
      INTO resolved_id, resolved_actor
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
     WHERE token.company_id = p_company_id
       AND token.token_hash = p_token_hash
       AND NOT EXISTS (SELECT 1 FROM public.company_cli_refresh_credentials purpose WHERE purpose.token_id=token.id)
       AND token.status = 'active'
       AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
       AND (
           (token.principal_kind = 'company_agent' AND agent.name = p_actor)
           OR (token.principal_kind = 'agent_binding' AND binding.label = p_actor)
       )
     LIMIT 1;
    IF resolved_id IS NULL OR resolved_actor IS NULL THEN
        RAISE EXCEPTION 'authority caller credential does not authenticate the supplied actor'
            USING ERRCODE = 'insufficient_privilege';
    END IF;

    SELECT signing_secret INTO STRICT secret
      FROM public.company_tenant_context_guard
     WHERE singleton;
    xid := pg_current_xact_id()::TEXT;
    -- The GUCs are caller-readable/writable, so the event trigger also checks
    -- this owner-only marker.  It binds tenant, credential, immutable identity,
    -- transaction and backend exactly like the signed tenant context.
    PERFORM set_config('hsm.authority_bound_token_hash', p_token_hash, TRUE);
    PERFORM set_config('hsm.authority_bound_actor', resolved_actor, TRUE);
    PERFORM set_config(
        'hsm.authority_bound_signature',
        encode(sha256(convert_to(
            secret::TEXT || E'\x1f' || p_company_id::TEXT || E'\x1f' ||
            p_token_hash || E'\x1f' || resolved_id::TEXT || E'\x1f' ||
            xid || E'\x1f' || pg_backend_pid()::TEXT,
            'UTF8'
        )), 'hex'),
        TRUE
    );
    RETURN resolved_id;
END
$$;

CREATE OR REPLACE FUNCTION public.company_cli_bind_refresh_actor(
    p_company_id UUID,
    p_actor TEXT,
    p_token_hash TEXT
) RETURNS UUID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    resolved_id UUID;
    resolved_actor TEXT;
    secret UUID;
    xid TEXT;
BEGIN
    IF NOT (
        pg_has_role(session_user, 'hsm_company_runtime', 'MEMBER')
        OR pg_has_role(session_user, 'hsm_company_migration_owner', 'MEMBER')
        OR EXISTS (
            SELECT 1 FROM pg_catalog.pg_roles
             WHERE rolname = session_user AND rolsuper
        )
    ) THEN
        RAISE EXCEPTION 'runtime capability required to bind authority caller'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF public.app_current_company_id() IS NULL THEN
        PERFORM public.company_set_tenant_context(p_company_id);
    END IF;
    IF p_actor IS NULL OR btrim(p_actor) = ''
       OR p_token_hash IS NULL
       OR p_token_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'a valid principal credential is required for authority mutation'
            USING ERRCODE = 'insufficient_privilege';
    END IF;

    -- Serialize refresh/logout on the worker before revalidating the token.
    PERFORM 1 FROM public.company_agents agent
     WHERE agent.company_id=p_company_id AND agent.name=p_actor
       AND agent.adapter_type='companyos-cli' AND agent.role='worker'
       AND agent.status='active' FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'active isolated CLI session required' USING ERRCODE='42501';
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.company_delegations delegation
        WHERE delegation.company_id=p_company_id AND delegation.grantee=p_actor
          AND delegation.grantee_kind='company_agent' AND delegation.status='active'
          AND delegation.expires_at>clock_timestamp()
          AND (delegation.grantor_kind<>'human_membership'
               OR public.company_human_cli_delegation_root_is_live(p_company_id,delegation.id))) THEN
        RAISE EXCEPTION 'CLI session has no live delegated authority' USING ERRCODE='42501';
    END IF;

    -- The token hash is compared only inside this SECURITY DEFINER routine.
    -- The display name comes from the immutable registry id, so a stale or
    -- caller-supplied label cannot become the event author.
    SELECT token.principal_id,
           CASE token.principal_kind
               WHEN 'company_agent' THEN agent.name
               WHEN 'agent_binding' THEN binding.label
           END
      INTO resolved_id, resolved_actor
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
     WHERE token.company_id = p_company_id
       AND token.token_hash = p_token_hash
       AND EXISTS (SELECT 1 FROM public.company_cli_refresh_credentials purpose
                    WHERE purpose.token_id=token.id AND purpose.company_id=p_company_id)
       AND agent.adapter_type='companyos-cli' AND agent.role='worker'
       AND token.status = 'active'
       AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
       AND (
           (token.principal_kind = 'company_agent' AND agent.name = p_actor)
           OR (token.principal_kind = 'agent_binding' AND binding.label = p_actor)
       )
     LIMIT 1 FOR UPDATE OF token;
    IF resolved_id IS NULL OR resolved_actor IS NULL THEN
        RAISE EXCEPTION 'authority caller credential does not authenticate the supplied actor'
            USING ERRCODE = 'insufficient_privilege';
    END IF;

    SELECT signing_secret INTO STRICT secret
      FROM public.company_tenant_context_guard
     WHERE singleton;
    xid := pg_current_xact_id()::TEXT;
    -- The GUCs are caller-readable/writable, so the event trigger also checks
    -- this owner-only marker.  It binds tenant, credential, immutable identity,
    -- transaction and backend exactly like the signed tenant context.
    PERFORM set_config('hsm.authority_bound_token_hash', p_token_hash, TRUE);
    PERFORM set_config('hsm.authority_bound_actor', resolved_actor, TRUE);
    PERFORM set_config(
        'hsm.authority_bound_signature',
        encode(sha256(convert_to(
            secret::TEXT || E'\x1f' || p_company_id::TEXT || E'\x1f' ||
            p_token_hash || E'\x1f' || resolved_id::TEXT || E'\x1f' ||
            xid || E'\x1f' || pg_backend_pid()::TEXT,
            'UTF8'
        )), 'hex'),
        TRUE
    );
    RETURN resolved_id;
END
$$;

CREATE OR REPLACE FUNCTION public.company_cli_authenticate_refresh_token(
    p_company_id UUID,
    p_token_hash TEXT,
    p_stamp_usage BOOLEAN DEFAULT FALSE
) RETURNS TABLE(token_id UUID, principal TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    bound_company_id UUID := public.app_current_company_id();
    matched BIGINT;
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
        RAISE EXCEPTION 'runtime capability required to authenticate CLI refresh credentials'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF bound_company_id IS NOT NULL AND bound_company_id IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'tenant context mismatch' USING ERRCODE = '42501';
    END IF;
    IF p_token_hash IS NULL OR p_token_hash !~ '^[0-9a-f]{64}$' THEN
        RETURN;
    END IF;
    IF p_stamp_usage AND bound_company_id IS NULL THEN
        PERFORM public.company_set_tenant_context(p_company_id);
    END IF;

    IF p_stamp_usage THEN
        RETURN QUERY
        UPDATE public.company_principal_tokens token
           SET last_used_at = clock_timestamp(), principal = agent.name
          FROM public.company_cli_refresh_credentials purpose,
               public.company_agents agent
         WHERE token.company_id = p_company_id
           AND token.token_hash = p_token_hash
           AND token.id = purpose.token_id
           AND purpose.company_id = p_company_id
           AND agent.company_id = token.company_id
           AND agent.id = token.principal_id
           AND token.principal_kind = 'company_agent'
           AND agent.adapter_type = 'companyos-cli'
           AND agent.role = 'worker'
           AND agent.name LIKE 'companyos-cli-%'
           AND agent.status = 'active'
           AND token.status = 'active'
           AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
        RETURNING token.id, token.principal;
        GET DIAGNOSTICS matched = ROW_COUNT;
    ELSE
        RETURN QUERY
        SELECT token.id, agent.name
          FROM public.company_principal_tokens token
          JOIN public.company_cli_refresh_credentials purpose
            ON purpose.token_id = token.id AND purpose.company_id = token.company_id
          JOIN public.company_agents agent
            ON agent.company_id = token.company_id AND agent.id = token.principal_id
         WHERE token.company_id = p_company_id
           AND token.token_hash = p_token_hash
           AND token.principal_kind = 'company_agent'
           AND agent.adapter_type = 'companyos-cli'
           AND agent.role = 'worker'
           AND agent.name LIKE 'companyos-cli-%'
           AND agent.status = 'active'
           AND token.status = 'active'
           AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp());
        GET DIAGNOSTICS matched = ROW_COUNT;
    END IF;

    IF matched = 1 AND bound_company_id IS NULL AND NOT p_stamp_usage THEN
        PERFORM public.company_set_tenant_context(p_company_id);
    END IF;
END
$$;

CREATE OR REPLACE FUNCTION public.company_cli_access_token_issue_authenticated(
    p_company_id UUID,
    p_actor TEXT,
    p_token_hash TEXT,
    p_caller_refresh_hash TEXT
) RETURNS TABLE(id UUID, expires_at TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    session_id UUID;
    session_name TEXT;
BEGIN
    session_id := public.company_cli_bind_refresh_actor(
        p_company_id, p_actor, p_caller_refresh_hash
    );
    SELECT agent.name INTO STRICT session_name
      FROM public.company_agents agent
     WHERE agent.company_id = p_company_id AND agent.id = session_id
       AND agent.adapter_type = 'companyos-cli' AND agent.role = 'worker';
    IF p_token_hash IS NULL OR p_token_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'invalid CLI access credential hash' USING ERRCODE = '22023';
    END IF;
    RETURN QUERY
    SELECT * FROM public.company_principal_token_issue_legacy_v18(
        p_company_id, session_name, p_token_hash, 1,
        session_name, 'company_agent', session_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_cli_refresh_token_rotate_authenticated(
    p_company_id UUID,
    p_token_id UUID,
    p_new_token_hash TEXT,
    p_actor TEXT,
    p_caller_refresh_hash TEXT
) RETURNS TABLE(id UUID, expires_at TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    session_id UUID;
    session_name TEXT;
    new_id UUID;
    new_expires_at TEXT;
BEGIN
    session_id := public.company_cli_bind_refresh_actor(
        p_company_id, p_actor, p_caller_refresh_hash
    );
    SELECT agent.name INTO STRICT session_name
      FROM public.company_agents agent
     WHERE agent.company_id = p_company_id AND agent.id = session_id
       AND agent.adapter_type = 'companyos-cli' AND agent.role = 'worker';
    IF p_new_token_hash IS NULL OR p_new_token_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'invalid CLI refresh credential hash' USING ERRCODE = '22023';
    END IF;
    PERFORM 1
      FROM public.company_principal_tokens token
      JOIN public.company_cli_refresh_credentials purpose
        ON purpose.token_id = token.id AND purpose.company_id = token.company_id
     WHERE token.company_id = p_company_id
       AND token.id = p_token_id
       AND token.principal_kind = 'company_agent'
       AND token.principal_id = session_id
       AND token.status = 'active'
       AND (token.expires_at IS NULL OR token.expires_at > clock_timestamp())
     FOR UPDATE OF token;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'active CLI refresh credential not found for this session'
            USING ERRCODE = '42501';
    END IF;
    SELECT rotated.id, rotated.expires_at INTO new_id, new_expires_at
      FROM public.company_principal_token_rotate_legacy_v18(
          p_company_id, p_token_id, p_new_token_hash, session_name
      ) AS rotated;
    INSERT INTO public.company_cli_refresh_credentials(token_id, company_id)
    VALUES (new_id, p_company_id);
    RETURN QUERY SELECT new_id, new_expires_at;
END
$$;

CREATE OR REPLACE FUNCTION public.company_cli_session_token_revoke_authenticated(
    p_company_id UUID,
    p_token_id UUID,
    p_reason TEXT,
    p_actor TEXT,
    p_caller_refresh_hash TEXT
) RETURNS BIGINT
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    session_id UUID;
    session_name TEXT;
BEGIN
    session_id := public.company_cli_bind_refresh_actor(
        p_company_id, p_actor, p_caller_refresh_hash
    );
    SELECT agent.name INTO STRICT session_name
      FROM public.company_agents agent
     WHERE agent.company_id = p_company_id AND agent.id = session_id
       AND agent.adapter_type = 'companyos-cli' AND agent.role = 'worker';
    IF p_reason NOT IN ('cli_access_replaced', 'cli_logout') THEN
        RAISE EXCEPTION 'unsupported CLI session revocation reason' USING ERRCODE = '22023';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.company_principal_tokens token
         WHERE token.company_id = p_company_id AND token.id = p_token_id
           AND token.principal_kind = 'company_agent'
           AND token.principal_id = session_id
    ) THEN
        RAISE EXCEPTION 'CLI token does not belong to the authenticated session'
            USING ERRCODE = '42501';
    END IF;
    RETURN public.company_principal_token_revoke_legacy_v18(
        p_company_id, p_token_id, session_name, p_reason
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_cli_bind_refresh_actor(UUID, TEXT, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_cli_bind_refresh_actor(UUID, TEXT, TEXT)
    FROM hsm_company_runtime;
REVOKE ALL ON FUNCTION public.company_cli_authenticate_refresh_token(UUID, TEXT, BOOLEAN) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_cli_access_token_issue_authenticated(UUID, TEXT, TEXT, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_cli_refresh_token_rotate_authenticated(UUID, UUID, TEXT, TEXT, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_cli_session_token_revoke_authenticated(UUID, UUID, TEXT, TEXT, TEXT) FROM PUBLIC;

DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_cli_authenticate_refresh_token(UUID, TEXT, BOOLEAN)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_cli_access_token_issue_authenticated(UUID, TEXT, TEXT, TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_cli_refresh_token_rotate_authenticated(UUID, UUID, TEXT, TEXT, TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_cli_session_token_revoke_authenticated(UUID, UUID, TEXT, TEXT, TEXT)
            TO hsm_company_runtime;
    END IF;
END
$do$;

CREATE OR REPLACE FUNCTION public.company_principal_token_rotate_authenticated(
    p_company_id UUID,
    p_token_id UUID,
    p_new_token_hash TEXT,
    p_actor TEXT,
    p_caller_token_hash TEXT
) RETURNS TABLE(id UUID, expires_at TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_authority_bind_actor(
        p_company_id, p_actor, p_caller_token_hash
    );
    IF EXISTS (SELECT 1 FROM public.company_cli_refresh_credentials purpose
               WHERE purpose.token_id=p_token_id) THEN
        RAISE EXCEPTION 'CLI refresh credentials require the CLI lifecycle' USING ERRCODE='42501';
    END IF;
    RETURN QUERY
    SELECT * FROM public.company_principal_token_rotate_legacy_v18(
        p_company_id, p_token_id, p_new_token_hash, p_actor
    );
END
$$;
