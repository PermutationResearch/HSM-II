-- Outside-agent ("agent app") sessions: the database layer of OAuth sign-in
-- for third-party agents (plan docs/plans/2026-10-06-external-agent-access.md,
-- bead hsm-external-agent-access-r14t.1.1).
--
-- An agent-app session is the same object as a human CLI session
-- (20260930060000, 20261002010000) with three differences:
--   * the client is an outside OAuth client identified by an https client_id
--     URL (Client ID Metadata Document), not the literal companyos-cli;
--   * the approving owner/admin chooses a non-empty SUBSET of the seven CLI
--     scopes instead of receiving all seven;
--   * the session is bound to one protected resource (the MCP endpoint URL),
--     recorded at consent and returned to the resource server for audience
--     checks.
--
-- Shape: one `agent-app-<20 hex>` worker (role worker, adapter_type agent-app)
-- per (membership, client_id), holding one human-rooted, non-redelegable
-- delegation per chosen scope with grant_source='human_agent_app_grant'.
-- Expiry is clamped to the issuing device authorization, exactly like CLI.
--
-- The CLI shape is unchanged: its CHECK branch, its liveness predicate, its
-- lapse function (still CLI-only, so a CLI re-login never revokes agent apps)
-- and its issue routine are not modified. The lapse triggers now call both
-- lapse functions, and the refresh/access/revoke routines accept either worker
-- shape. Humans still cannot grant to any other principal.

-- 1. Stored shape: main's constraint (CLI and desktop alternatives from
-- 20261006210000, unchanged) plus a separate agent-app alternative.
ALTER TABLE public.company_delegations
    DROP CONSTRAINT IF EXISTS company_delegations_active_identity_chk;
ALTER TABLE public.company_delegations
    ADD CONSTRAINT company_delegations_active_identity_chk CHECK (
        status <> 'active' OR (
            grantor_id IS NOT NULL
            AND grantee_id IS NOT NULL
            AND expires_at IS NOT NULL
            AND (
                (
                    grantor_kind IN ('company_agent','agent_binding')
                    AND (
                        grantee_kind IN ('company_agent','agent_binding')
                        OR (
                            grantee_kind='human_membership'
                            AND grantor_kind='company_agent'
                            AND action_scope='company_os:tools'
                            AND parent_delegation_id IS NULL
                            AND redelegable=false
                        )
                    )
                )
                -- Every comparison is null-safe: a NULL here would make the
                -- whole CHECK pass.
                OR (
                    grantor_kind='human_membership'
                    AND grantee_kind IS NOT DISTINCT FROM 'company_agent'
                    AND parent_delegation_id IS NULL
                    AND depth IS NOT DISTINCT FROM 0
                    AND redelegable IS FALSE
                    AND (
                        (
                            coalesce(metadata->>'grant_source','')='human_cli_session'
                            AND coalesce(action_scope,'') IN ('company_os:tasks','company_os:memory','company_os:customers','company_os:connectors','company_os:tools','company_os:workspace_files','company_os:validation')
                        )
                        OR (
                            coalesce(metadata->>'grant_source','')='human_desktop_agent'
                            AND coalesce(action_scope,'') IN ('company_os:tasks','company_os:assignments')
                        )
                        OR (
                            coalesce(metadata->>'grant_source','')='human_agent_app_grant'
                            AND coalesce(action_scope,'') IN ('company_os:tasks','company_os:memory','company_os:customers','company_os:connectors','company_os:tools','company_os:workspace_files','company_os:validation')
                            AND coalesce(metadata->>'client_id','') ~ '^https://'
                        )
                    )
                )
            )
        )
    );

-- 2. Live authority predicate. The name is kept because the scope resolver
-- (company_active_delegation_legacy_v18), the delegation list
-- (work_package_api.rs) and the CLI scope lookup (cli_auth.rs) all call it.
-- The first EXISTS is the CLI predicate from 20260930060000, unchanged; the
-- second accepts a live agent-app grant whose worker is still bound to the
-- same client.
CREATE OR REPLACE FUNCTION public.company_human_cli_delegation_root_is_live(
    p_company_id UUID,
    p_delegation_id UUID
) RETURNS BOOLEAN
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT EXISTS (
        SELECT 1
          FROM public.company_delegations delegation
          JOIN public.company_agents worker
            ON worker.company_id=delegation.company_id
           AND worker.id=delegation.grantee_id
           AND worker.status='active'
           AND worker.role='worker'
           AND worker.adapter_type='companyos-cli'
           AND worker.name ~ '^companyos-cli-[0-9a-f]{20}$'
          JOIN public.company_human_memberships membership
            ON membership.company_id=delegation.company_id
           AND membership.id=delegation.grantor_id
           AND membership.status='active'
           AND membership.role IN ('owner','admin')
          JOIN public.human_identities identity
            ON identity.id=membership.human_identity_id AND identity.status='active'
          JOIN public.company_device_authorizations device_auth
            ON device_auth.company_id=membership.company_id
           AND device_auth.membership_id=membership.id
           AND device_auth.id::text=delegation.metadata->>'device_authorization_id'
           AND device_auth.status='active'
           AND (device_auth.expires_at IS NULL OR device_auth.expires_at>clock_timestamp())
          JOIN public.human_devices device
            ON device.id=device_auth.device_id
           AND device.human_identity_id=membership.human_identity_id
           AND device.status='active'
         WHERE delegation.company_id=p_company_id
           AND delegation.id=p_delegation_id
           AND delegation.grantor_kind='human_membership'
           AND delegation.grantee_kind='company_agent'
           AND delegation.parent_delegation_id IS NULL
           AND delegation.redelegable=false
           AND delegation.action_scope IN ('company_os:tasks','company_os:memory','company_os:customers','company_os:connectors','company_os:tools','company_os:workspace_files','company_os:validation')
           AND delegation.grantor='human-membership:'||membership.id::text
           AND delegation.grantee=worker.name
           AND delegation.metadata->>'grant_source'='human_cli_session'
    ) OR EXISTS (
        SELECT 1
          FROM public.company_delegations delegation
          JOIN public.company_agents worker
            ON worker.company_id=delegation.company_id
           AND worker.id=delegation.grantee_id
           AND worker.status='active'
           AND worker.role='worker'
           AND worker.adapter_type='agent-app'
           AND worker.name ~ '^agent-app-[0-9a-f]{20}$'
           AND worker.adapter_config->>'client_id'=delegation.metadata->>'client_id'
          JOIN public.company_human_memberships membership
            ON membership.company_id=delegation.company_id
           AND membership.id=delegation.grantor_id
           AND membership.status='active'
           AND membership.role IN ('owner','admin')
          JOIN public.human_identities identity
            ON identity.id=membership.human_identity_id AND identity.status='active'
          JOIN public.company_device_authorizations device_auth
            ON device_auth.company_id=membership.company_id
           AND device_auth.membership_id=membership.id
           AND device_auth.id::text=delegation.metadata->>'device_authorization_id'
           AND device_auth.status='active'
           AND (device_auth.expires_at IS NULL OR device_auth.expires_at>clock_timestamp())
          JOIN public.human_devices device
            ON device.id=device_auth.device_id
           AND device.human_identity_id=membership.human_identity_id
           AND device.status='active'
         WHERE delegation.company_id=p_company_id
           AND delegation.id=p_delegation_id
           AND delegation.grantor_kind='human_membership'
           AND delegation.grantee_kind='company_agent'
           AND delegation.parent_delegation_id IS NULL
           AND delegation.redelegable=false
           AND delegation.action_scope IN ('company_os:tasks','company_os:memory','company_os:customers','company_os:connectors','company_os:tools','company_os:workspace_files','company_os:validation')
           AND delegation.grantor='human-membership:'||membership.id::text
           AND delegation.grantee=worker.name
           AND delegation.metadata->>'grant_source'='human_agent_app_grant'
    )
$$;

REVOKE ALL ON FUNCTION public.company_human_cli_delegation_root_is_live(UUID,UUID) FROM PUBLIC;

-- 3. Agent-app lapse. Same lock order as the CLI lapse (session rows before
-- token rows). p_device_authorization_id NULL = every device authorization;
-- p_client_id NULL = every client. Returns the number of workers deactivated.
CREATE OR REPLACE FUNCTION public.company_human_agent_app_sessions_lapse(
    p_company_id UUID,
    p_membership_id UUID,
    p_device_authorization_id UUID,
    p_client_id TEXT,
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
       AND worker.adapter_type='agent-app'
       AND worker.role='worker'
       AND worker.name ~ '^agent-app-[0-9a-f]{20}$'
     WHERE delegation.company_id=p_company_id
       AND delegation.grantor_kind='human_membership'
       AND delegation.grantor_id=p_membership_id
       AND delegation.grantee_kind='company_agent'
       AND delegation.metadata->>'grant_source'='human_agent_app_grant'
       AND (p_device_authorization_id IS NULL
            OR delegation.metadata->>'device_authorization_id'=p_device_authorization_id::text)
       AND (p_client_id IS NULL OR delegation.metadata->>'client_id'=p_client_id);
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
       AND agent.adapter_type='agent-app';
    GET DIAGNOSTICS deactivated = ROW_COUNT;
    RETURN deactivated;
END
$$;

REVOKE ALL ON FUNCTION public.company_human_agent_app_sessions_lapse(UUID,UUID,UUID,TEXT,TEXT) FROM PUBLIC;

-- 4. Lapse triggers: main's four trigger functions (CLI + desktop lapse,
-- 20261006210000) now also lapse agent-app sessions. Trigger definitions
-- are unchanged.
CREATE OR REPLACE FUNCTION public.company_device_authorization_cli_lapse()
RETURNS TRIGGER
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_human_cli_sessions_lapse(
        NEW.company_id, NEW.membership_id, NEW.id, 'device_authorization_lapsed');
    PERFORM public.company_human_desktop_agents_lapse(
        NEW.company_id, NEW.membership_id, NEW.id, 'device_authorization_lapsed');
    PERFORM public.company_human_agent_app_sessions_lapse(
        NEW.company_id, NEW.membership_id, NEW.id, NULL, 'device_authorization_lapsed');
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_human_membership_cli_lapse()
RETURNS TRIGGER
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_human_cli_sessions_lapse(
        NEW.company_id, NEW.id, NULL, 'human_membership_lapsed');
    PERFORM public.company_human_desktop_agents_lapse(
        NEW.company_id, NEW.id, NULL, 'human_membership_lapsed');
    PERFORM public.company_human_agent_app_sessions_lapse(
        NEW.company_id, NEW.id, NULL, NULL, 'human_membership_lapsed');
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.human_device_cli_lapse()
RETURNS TRIGGER
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    authorization_row RECORD;
BEGIN
    FOR authorization_row IN
        SELECT device_auth.company_id, device_auth.membership_id, device_auth.id
          FROM public.company_device_authorizations device_auth
         WHERE device_auth.device_id=NEW.id
    LOOP
        PERFORM public.company_human_cli_sessions_lapse(
            authorization_row.company_id, authorization_row.membership_id,
            authorization_row.id, 'human_device_lapsed');
        PERFORM public.company_human_desktop_agents_lapse(
            authorization_row.company_id, authorization_row.membership_id,
            authorization_row.id, 'human_device_lapsed');
        PERFORM public.company_human_agent_app_sessions_lapse(
            authorization_row.company_id, authorization_row.membership_id,
            authorization_row.id, NULL, 'human_device_lapsed');
    END LOOP;
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.human_identity_cli_lapse()
RETURNS TRIGGER
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    membership_row RECORD;
BEGIN
    FOR membership_row IN
        SELECT membership.company_id, membership.id
          FROM public.company_human_memberships membership
         WHERE membership.human_identity_id=NEW.id
    LOOP
        PERFORM public.company_human_cli_sessions_lapse(
            membership_row.company_id, membership_row.id, NULL, 'human_identity_lapsed');
        PERFORM public.company_human_desktop_agents_lapse(
            membership_row.company_id, membership_row.id, NULL, 'human_identity_lapsed');
        PERFORM public.company_human_agent_app_sessions_lapse(
            membership_row.company_id, membership_row.id, NULL, NULL, 'human_identity_lapsed');
    END LOOP;
    RETURN NULL;
END
$$;

-- 5. The only writer of an agent-app grant. In one transaction it re-verifies
-- the owner/admin device authorization under row locks, replaces the
-- membership's previous session for the same client, creates the isolated
-- worker, grants exactly the chosen scopes, and issues hashed show-once
-- access and refresh credentials (refresh purpose recorded).
--
-- Idempotency matches the CLI routine: the key lives on the worker. A
-- concurrent duplicate fails fast with 55P03; a completed key replayed from
-- the same device authorization and client re-issues (only hashes are stored);
-- a key reused from another device authorization or for another client
-- raises HC409.
CREATE OR REPLACE FUNCTION public.company_human_agent_app_session_issue(
    p_company_id UUID,
    p_device_authorization_id UUID,
    p_agent_name TEXT,
    p_idempotency_key UUID,
    p_client_id TEXT,
    p_client_name TEXT,
    p_redirect_uri TEXT,
    p_resource TEXT,
    p_scopes TEXT[],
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
    allowed_scopes CONSTANT TEXT[] := ARRAY['company_os:tasks','company_os:memory','company_os:customers','company_os:connectors','company_os:tools','company_os:workspace_files','company_os:validation'];
    loopback CONSTANT TEXT := '^http://(127\.0\.0\.1|localhost|\[::1\])(:[0-9]{1,5})?(/[^#[:space:]]*)?$';
    chosen_scopes TEXT[];
    authorized_membership_id UUID;
    authorized_role TEXT;
    authorization_expires_at TIMESTAMPTZ;
    grant_expires_at TIMESTAMPTZ;
    grantor_name TEXT;
    prior_authorization TEXT;
    prior_client TEXT;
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
        RAISE EXCEPTION 'invalid agent app credential hash' USING ERRCODE='22023';
    END IF;
    IF p_agent_name IS NULL OR p_agent_name !~ '^agent-app-[0-9a-f]{20}$' THEN
        RAISE EXCEPTION 'invalid agent app session principal name' USING ERRCODE='22023';
    END IF;
    IF p_idempotency_key IS NULL THEN
        RAISE EXCEPTION 'an idempotency key is required' USING ERRCODE='22023';
    END IF;
    -- Client ID Metadata Document URL: https, a path, no fragment or userinfo.
    IF p_client_id IS NULL OR length(p_client_id) > 512
       OR p_client_id !~ '^https://[^/@#[:space:]]+/[^#[:space:]]*$' THEN
        RAISE EXCEPTION 'client_id must be an https URL with a path' USING ERRCODE='22023';
    END IF;
    IF p_client_name IS NULL OR btrim(p_client_name) = '' OR length(p_client_name) > 200
       OR p_client_name ~ '[[:cntrl:]]' THEN
        RAISE EXCEPTION 'client_name must be 1-200 printable characters' USING ERRCODE='22023';
    END IF;
    IF p_redirect_uri IS NULL OR length(p_redirect_uri) > 2048
       OR NOT (p_redirect_uri ~ '^https://[^/@#[:space:]]+(/[^#[:space:]]*)?$'
               OR p_redirect_uri ~ loopback) THEN
        RAISE EXCEPTION 'redirect_uri must be https or loopback http without a fragment'
            USING ERRCODE='22023';
    END IF;
    IF p_resource IS NULL OR length(p_resource) > 2048
       OR NOT (p_resource ~ '^https://[^/@#[:space:]]+(/[^#[:space:]]*)?$'
               OR p_resource ~ loopback) THEN
        RAISE EXCEPTION 'resource must be an https or loopback URL without a fragment'
            USING ERRCODE='22023';
    END IF;
    SELECT coalesce(array_agg(DISTINCT btrim(requested) ORDER BY btrim(requested)), ARRAY[]::TEXT[])
      INTO chosen_scopes
      FROM unnest(coalesce(p_scopes, ARRAY[]::TEXT[])) AS requested;
    IF cardinality(chosen_scopes) = 0 OR NOT chosen_scopes <@ allowed_scopes THEN
        RAISE EXCEPTION 'scopes must be a non-empty subset of the agent app scopes'
            USING ERRCODE='22023';
    END IF;
    IF NOT pg_try_advisory_xact_lock(
        hashtext('hsm.human_agent_app_grant:'||p_company_id::text),
        hashtext(p_idempotency_key::text)
    ) THEN
        RAISE EXCEPTION 'an agent app grant with this idempotency key is in progress'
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

    SELECT agent.adapter_config->>'device_authorization_id', agent.adapter_config->>'client_id'
      INTO prior_authorization, prior_client
      FROM public.company_agents agent
     WHERE agent.company_id=p_company_id
       AND agent.adapter_type='agent-app'
       AND agent.adapter_config->>'granted_by'=grantor_name
       AND agent.adapter_config->>'idempotency_key'=p_idempotency_key::text
     ORDER BY agent.created_at
     LIMIT 1;
    IF FOUND THEN
        IF prior_authorization IS DISTINCT FROM p_device_authorization_id::text
           OR prior_client IS DISTINCT FROM p_client_id THEN
            RAISE EXCEPTION 'this idempotency key was used for a different authorization or client'
                USING ERRCODE='HC409';
        END IF;
        is_replay := TRUE;
    END IF;

    grant_expires_at := LEAST(
        clock_timestamp()+make_interval(hours=>grant_hours::int), authorization_expires_at);

    SELECT company.slug INTO STRICT slug FROM public.companies company WHERE company.id=p_company_id;

    -- At most one live session per (membership, client); CLI sessions and
    -- other clients are untouched.
    replaced := public.company_human_agent_app_sessions_lapse(
        p_company_id, authorized_membership_id, NULL, p_client_id, 'agent_app_session_replaced');

    PERFORM set_config('hsm.agent_event_actor', grantor_name, TRUE);
    INSERT INTO public.company_agents(
        company_id,name,role,title,capabilities,adapter_type,adapter_config,status
    ) VALUES (
        p_company_id,p_agent_name,'worker','Outside agent session','agent_app',
        'agent-app',
        jsonb_build_object(
            'ephemeral_session',true,
            'granted_by',grantor_name,
            'device_authorization_id',p_device_authorization_id::text,
            'idempotency_key',p_idempotency_key::text,
            'client_id',p_client_id,
            'client_name',btrim(p_client_name),
            'redirect_uri',p_redirect_uri,
            'resource',p_resource
        ),
        'active'
    ) RETURNING public.company_agents.id INTO new_agent_id;

    FOREACH scope IN ARRAY chosen_scopes LOOP
        INSERT INTO public.company_delegations(
            company_id,grantor,grantee,action_scope,expires_at,metadata,
            grantor_kind,grantor_id,grantee_kind,grantee_id,
            parent_delegation_id,depth,redelegable
        ) VALUES (
            p_company_id,grantor_name,p_agent_name,scope,grant_expires_at,
            jsonb_build_object(
                'created_by',grantor_name,
                'grant_source','human_agent_app_grant',
                'device_authorization_id',p_device_authorization_id::text,
                'client_id',p_client_id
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
        chosen_scopes, new_delegation_ids, new_access_id, new_access_expires, new_refresh_id,
        new_refresh_expires, slug, replaced, is_replay;
END
$$;

REVOKE ALL ON FUNCTION public.company_human_agent_app_session_issue(UUID,UUID,TEXT,UUID,TEXT,TEXT,TEXT,TEXT,TEXT[],TEXT,TEXT) FROM PUBLIC;

-- 6. Host-owned authorization-code exchanges for agent apps. Like
-- host_cli_auth_exchanges: host-scoped (consent precedes the token request),
-- codes stored as SHA-256 digests, credential responses as AES-GCM envelopes
-- written with HSM_COMPANY_CREDENTIALS_KEY. Unlike the CLI table, an OAuth
-- authorization code is single use: exchanged_at is set once and a second
-- presentation is refused by the host (which also revokes the session).
CREATE TABLE public.host_agent_app_auth_exchanges (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    client_id TEXT NOT NULL CHECK (
        length(client_id) <= 512 AND client_id ~ '^https://[^/@#[:space:]]+/[^#[:space:]]*$'),
    redirect_uri TEXT NOT NULL CHECK (length(redirect_uri) <= 2048),
    resource TEXT NOT NULL CHECK (length(resource) <= 2048),
    code_hash TEXT NOT NULL CHECK (code_hash ~ '^[0-9a-f]{64}$'),
    code_challenge TEXT NOT NULL CHECK (code_challenge ~ '^[A-Za-z0-9_-]{43}$'),
    scopes TEXT[] NOT NULL CHECK (
        cardinality(scopes) > 0
        AND scopes <@ ARRAY['company_os:tasks','company_os:memory','company_os:customers','company_os:connectors','company_os:tools','company_os:workspace_files','company_os:validation']::TEXT[]),
    company_id UUID NOT NULL,
    device_authorization_id UUID NOT NULL,
    grant_idempotency_key UUID NOT NULL,
    session_id UUID NOT NULL,
    grant_receipt_id UUID NOT NULL,
    grant_envelope TEXT NOT NULL CHECK (grant_envelope LIKE 'enc:v2:%'),
    exchanged_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    expires_at TIMESTAMPTZ NOT NULL,
    CONSTRAINT host_agent_app_auth_exchanges_ttl_chk CHECK (
        expires_at > created_at AND expires_at <= created_at + INTERVAL '10 minutes'
    )
);
CREATE UNIQUE INDEX host_agent_app_auth_exchanges_code_uq
    ON public.host_agent_app_auth_exchanges(code_hash);
CREATE UNIQUE INDEX host_agent_app_auth_exchanges_grant_request_uq
    ON public.host_agent_app_auth_exchanges(device_authorization_id, grant_idempotency_key);
CREATE INDEX host_agent_app_auth_exchanges_expiry_idx
    ON public.host_agent_app_auth_exchanges(expires_at);
COMMENT ON TABLE public.host_agent_app_auth_exchanges IS
    'Host-owned single-use OAuth authorization codes for outside agent sessions; codes are hashed and credential responses are encrypted.';
REVOKE ALL ON public.host_agent_app_auth_exchanges FROM PUBLIC;

-- OAuth 2.1 §4.1.3: a second presentation of a redeemed authorization code
-- means the code leaked, so the session it minted is revoked. The session's
-- refresh token may already have rotated, so this cannot rely on the refresh-
-- authenticated routines. It acts only on an already-redeemed exchange and
-- only on the one worker that exchange created. Returns workers deactivated.
CREATE OR REPLACE FUNCTION public.company_agent_app_code_replay_revoke(p_exchange_id UUID)
RETURNS INTEGER
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    exchange RECORD;
    worker RECORD;
    deactivated INTEGER;
BEGIN
    SELECT e.company_id, e.session_id, e.exchanged_at, e.client_id INTO exchange
      FROM public.host_agent_app_auth_exchanges e
     WHERE e.id=p_exchange_id
     FOR UPDATE;
    IF NOT FOUND OR exchange.exchanged_at IS NULL THEN
        RAISE EXCEPTION 'only a redeemed authorization code can be revoked as replayed'
            USING ERRCODE='42501';
    END IF;
    SELECT agent.id, agent.adapter_config->>'granted_by' AS granted_by INTO worker
      FROM public.company_agents agent
     WHERE agent.company_id=exchange.company_id
       AND agent.id=exchange.session_id
       AND agent.adapter_type='agent-app'
       AND agent.role='worker'
       AND agent.adapter_config->>'client_id'=exchange.client_id
     FOR UPDATE;
    IF NOT FOUND THEN
        RETURN 0;
    END IF;
    PERFORM set_config('hsm.agent_event_actor', coalesce(worker.granted_by,'agent-app-replay'), TRUE);
    UPDATE public.company_delegations delegation
       SET status='revoked', revoked_at=clock_timestamp(),
           revoked_by='agent-app-code-replay', revocation_reason='agent_app_code_replayed'
     WHERE delegation.company_id=exchange.company_id
       AND delegation.status='active'
       AND delegation.grantee_kind='company_agent'
       AND delegation.grantee_id=worker.id;
    UPDATE public.company_principal_tokens token
       SET status='revoked', revoked_at=clock_timestamp(),
           revoked_by='agent-app-code-replay', revocation_reason='agent_app_code_replayed'
     WHERE token.company_id=exchange.company_id
       AND token.status='active'
       AND token.principal_kind='company_agent'
       AND token.principal_id=worker.id;
    UPDATE public.company_agents agent
       SET status='inactive', updated_at=clock_timestamp()
     WHERE agent.company_id=exchange.company_id
       AND agent.id=worker.id
       AND agent.status='active';
    GET DIAGNOSTICS deactivated = ROW_COUNT;
    RETURN deactivated;
END
$$;

REVOKE ALL ON FUNCTION public.company_agent_app_code_replay_revoke(UUID) FROM PUBLIC;

-- 7. Refresh, access and revoke routines from 20261002010000, copied verbatim
-- except that the worker-shape predicates accept adapter_type agent-app
-- (name agent-app-<20 hex>) as well as companyos-cli. CREATE OR REPLACE keeps
-- their existing grants and revokes.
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
       AND agent.adapter_type IN ('companyos-cli','agent-app') AND agent.role='worker'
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
       AND agent.adapter_type IN ('companyos-cli','agent-app') AND agent.role='worker'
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
           AND ((agent.adapter_type = 'companyos-cli' AND agent.name LIKE 'companyos-cli-%')
                OR (agent.adapter_type = 'agent-app' AND agent.name ~ '^agent-app-[0-9a-f]{20}$'))
           AND agent.role = 'worker'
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
           AND ((agent.adapter_type = 'companyos-cli' AND agent.name LIKE 'companyos-cli-%')
                OR (agent.adapter_type = 'agent-app' AND agent.name ~ '^agent-app-[0-9a-f]{20}$'))
           AND agent.role = 'worker'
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
       AND agent.adapter_type IN ('companyos-cli','agent-app') AND agent.role = 'worker';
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
       AND agent.adapter_type IN ('companyos-cli','agent-app') AND agent.role = 'worker';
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
       AND agent.adapter_type IN ('companyos-cli','agent-app') AND agent.role = 'worker';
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

REVOKE ALL ON public.host_agent_app_auth_exchanges
    FROM hsm_company_executor,hsm_company_reconciler,hsm_company_readonly;

COMMENT ON FUNCTION public.company_human_cli_delegation_root_is_live(UUID,UUID) IS
    'Live-authority predicate for the two human-rooted delegation shapes: a companyos-cli session grant (human_cli_session) or an agent-app grant (human_agent_app_grant), each re-checked against its owner/admin membership, identity, device and issuing device authorization.';
COMMENT ON FUNCTION public.company_human_cli_session_issue(UUID,UUID,TEXT,UUID,TEXT,TEXT) IS
    'Writer of human CLI session grants: for a device-authorized owner/admin human membership, revokes its previous CLI session for the company, then creates one companyos-cli-* worker, the seven CLI-scope delegations, and hashed access/refresh credentials. Idempotent per (membership, idempotency key). The only other writer of human-rooted delegations is company_human_agent_app_session_issue.';
COMMENT ON FUNCTION public.company_human_agent_app_session_issue(UUID,UUID,TEXT,UUID,TEXT,TEXT,TEXT,TEXT,TEXT[],TEXT,TEXT) IS
    'Writer of outside-agent session grants: for a device-authorized owner/admin human membership, replaces its previous session for the same OAuth client, then creates one agent-app-* worker bound to client_id/redirect_uri/resource, one delegation per chosen scope (a non-empty subset of the seven CLI scopes), and hashed access/refresh credentials. Idempotent per (membership, idempotency key).';

DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT,INSERT,UPDATE,DELETE ON public.host_agent_app_auth_exchanges TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_human_agent_app_session_issue(UUID,UUID,TEXT,UUID,TEXT,TEXT,TEXT,TEXT,TEXT[],TEXT,TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_agent_app_code_replay_revoke(UUID)
            TO hsm_company_runtime;
    END IF;
END
$do$;
