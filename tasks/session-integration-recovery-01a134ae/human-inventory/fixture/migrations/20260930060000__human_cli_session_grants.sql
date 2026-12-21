-- Human-owned Company OS CLI sessions.
--
-- 20260930050000 states that human identities never become grantors or
-- admins. This migration keeps that rule except for one named case:
--
--   humans are never grantors EXCEPT a device-authorized owner/admin
--   human_membership may be the root grantor of a non-redelegable delegation
--   whose grantee is a `companyos-cli-*` worker (role worker, adapter_type
--   companyos-cli) created in the same transaction by
--   company_human_cli_session_issue, for one of the seven Company OS CLI
--   scopes.
--
-- Enforcement is layered:
--   * the CHECK limits the stored shape of a human-rooted active delegation;
--   * company_human_cli_session_issue is the only writer that produces one.
--     It always grants exactly the seven CLI scopes, revokes the membership's
--     previous CLI session for the company in the same transaction (so at most
--     one is live), and is idempotent per (membership, idempotency key)
--     (runtime roles hold SELECT only on company_delegations, and the general
--     company_delegation_grant* routines still refuse non-agent grantors);
--   * company_active_delegation_legacy_v18 honours a human root only while
--     company_human_cli_delegation_root_is_live re-checks the whole human chain
--     (membership role, identity, device, and the issuing device
--     authorization) and the CLI worker identity at resolution time.
--   * every expiry (delegations, access, refresh) is clamped to the issuing
--     device authorization's expires_at, and an explicit lapse (membership
--     status/role, device authorization, device, or identity leaving the
--     live state) revokes the session's delegations and tokens and
--     deactivates the CLI worker, so its credentials stop authenticating.
-- Humans still cannot grant to any other principal, act as general admins,
-- administer tokens, or become arbitrary root grantors.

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
                    AND coalesce(action_scope,'') IN ('company_os:tasks','company_os:memory','company_os:customers','company_os:connectors','company_os:tools','company_os:workspace_files','company_os:validation')
                    AND coalesce(metadata->>'grant_source','')='human_cli_session'
                )
            )
        )
    );

-- Live authority predicate for a human-rooted CLI delegation. Shared by the
-- scope resolver and the delegation list so both agree on `effective`.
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
    )
$$;

REVOKE ALL ON FUNCTION public.company_human_cli_delegation_root_is_live(UUID,UUID) FROM PUBLIC;

-- Lapse cascade. When a human authority record behind a CLI session leaves
-- the live state, revoke that session's human-rooted delegations and tokens
-- and deactivate the CLI worker. p_device_authorization_id NULL means every
-- session granted by the membership. Returns the number of workers deactivated.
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
    SELECT array_agg(DISTINCT delegation.grantee_id) INTO workers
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

REVOKE ALL ON FUNCTION public.company_human_cli_sessions_lapse(UUID,UUID,UUID,TEXT) FROM PUBLIC;

-- The only writer of a human-rooted delegation. In one transaction it
-- revokes the membership's previous CLI session for this company, creates the
-- isolated CLI worker, grants exactly the seven CLI scopes, and issues the
-- show-once access and refresh credentials (hashes only). The caller has
-- already verified the device-signed request; this routine re-verifies the
-- device authorization and owner/admin membership under row locks.
--
-- Idempotency: the key lives on the worker (adapter_config.idempotency_key).
-- A concurrent request with the same key fails fast with 55P03 (in progress).
-- A completed key replayed from the same device authorization re-issues: the
-- prior session is revoked and fresh credentials are returned (only hashes
-- are stored, so the originals cannot be returned). A key already used from a
-- different device authorization raises HC409.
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

    RETURN QUERY SELECT grantor_name, authorized_membership_id, authorized_role, new_agent_id,
        cli_scopes, new_delegation_ids, new_access_id, new_access_expires, new_refresh_id,
        new_refresh_expires, slug, replaced, is_replay;
END
$$;

REVOKE ALL ON FUNCTION public.company_human_cli_session_issue(UUID,UUID,TEXT,UUID,TEXT,TEXT) FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_active_delegation_legacy_v18(
    p_company_id uuid,p_actor text,p_scope text,p_lock boolean
) RETURNS TABLE(id uuid,grantor text,action_scope text,expires_at text)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    leaf public.company_delegations%ROWTYPE;
    chain UUID[];
BEGIN
    SELECT delegation.* INTO leaf
      FROM public.company_delegations delegation
     WHERE delegation.company_id=p_company_id
       AND delegation.action_scope IN (p_scope,'*')
       AND delegation.status='active'
       AND delegation.expires_at>clock_timestamp()
       AND (
         (delegation.grantee_kind='company_agent' AND EXISTS (
            SELECT 1 FROM public.company_agents agent
             WHERE agent.company_id=p_company_id AND agent.id=delegation.grantee_id
               AND agent.name=p_actor AND agent.status='active'))
         OR (delegation.grantee_kind='agent_binding' AND EXISTS (
            SELECT 1 FROM public.agent_bindings binding
             WHERE binding.company_id=p_company_id AND binding.id=delegation.grantee_id
               AND binding.label=p_actor AND binding.status='active'))
         OR (delegation.grantee_kind='human_membership'
             AND delegation.action_scope='company_os:tools'
             AND p_scope='company_os:tools'
             AND EXISTS (
                SELECT 1 FROM public.company_human_memberships membership
                  JOIN public.human_identities identity
                    ON identity.id=membership.human_identity_id AND identity.status='active'
                  JOIN public.company_device_authorizations device_auth
                    ON device_auth.company_id=membership.company_id
                   AND device_auth.membership_id=membership.id
                   AND device_auth.status='active'
                   AND (device_auth.expires_at IS NULL OR device_auth.expires_at>clock_timestamp())
                  JOIN public.human_devices device
                    ON device.id=device_auth.device_id
                   AND device.human_identity_id=membership.human_identity_id
                   AND device.status='active'
                 WHERE membership.company_id=p_company_id
                   AND membership.id=delegation.grantee_id
                   AND membership.status='active'
                   AND membership.role IN ('owner','admin','member')
                   AND 'human-membership:'||membership.id::text=p_actor
             ))
       )
     ORDER BY delegation.created_at DESC
     LIMIT 1;
    IF NOT FOUND THEN RETURN; END IF;

    WITH RECURSIVE up(id,parent_id,hops) AS (
        SELECT delegation.id,delegation.parent_delegation_id,0
          FROM public.company_delegations delegation WHERE delegation.id=leaf.id
        UNION ALL
        SELECT parent.id,parent.parent_delegation_id,up.hops+1
          FROM up JOIN public.company_delegations parent ON parent.id=up.parent_id
         WHERE up.hops<8
    ) SELECT array_agg(up.id) INTO chain FROM up;

    IF p_lock THEN
        PERFORM 1 FROM public.company_delegations delegation
         WHERE delegation.id=ANY(chain) FOR SHARE;
    END IF;
    IF EXISTS (
        SELECT 1 FROM public.company_delegations delegation
         WHERE delegation.id=ANY(chain)
           AND (delegation.status<>'active' OR delegation.expires_at IS NULL
                OR delegation.expires_at<=clock_timestamp())
    ) THEN RETURN; END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.company_delegations root
          JOIN public.company_agents grantor
            ON grantor.company_id=p_company_id AND grantor.id=root.grantor_id
         WHERE root.id=ANY(chain) AND root.parent_delegation_id IS NULL
           AND root.grantor_kind='company_agent'
           AND grantor.status='active' AND lower(grantor.role) IN ('owner','admin')
           AND grantor.adapter_type IS NULL
    ) AND NOT EXISTS (
        -- The single human-rooted exception: a live owner/admin human CLI
        -- session grant. It is non-redelegable, so the chain is the leaf.
        SELECT 1 FROM public.company_delegations root
         WHERE root.id=ANY(chain) AND root.parent_delegation_id IS NULL
           AND public.company_human_cli_delegation_root_is_live(p_company_id, root.id)
    ) THEN RETURN; END IF;

    RETURN QUERY SELECT leaf.id,leaf.grantor,leaf.action_scope,leaf.expires_at::text;
END
$$;




CREATE OR REPLACE FUNCTION public.company_device_authorization_cli_lapse()
RETURNS TRIGGER
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_human_cli_sessions_lapse(
        NEW.company_id, NEW.membership_id, NEW.id, 'device_authorization_lapsed');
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
    END LOOP;
    RETURN NULL;
END
$$;

REVOKE ALL ON FUNCTION public.company_device_authorization_cli_lapse() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_human_membership_cli_lapse() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.human_device_cli_lapse() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.human_identity_cli_lapse() FROM PUBLIC;

DROP TRIGGER IF EXISTS company_device_authorizations_cli_lapse ON public.company_device_authorizations;
CREATE TRIGGER company_device_authorizations_cli_lapse
    AFTER UPDATE OF status, expires_at ON public.company_device_authorizations
    FOR EACH ROW
    WHEN (OLD.status='active' AND (
        NEW.status<>'active'
        OR (NEW.expires_at IS NOT NULL AND NEW.expires_at<=clock_timestamp())))
    EXECUTE FUNCTION public.company_device_authorization_cli_lapse();

DROP TRIGGER IF EXISTS company_human_memberships_cli_lapse ON public.company_human_memberships;
CREATE TRIGGER company_human_memberships_cli_lapse
    AFTER UPDATE OF status, role ON public.company_human_memberships
    FOR EACH ROW
    WHEN (OLD.status='active' AND OLD.role IN ('owner','admin') AND (
        NEW.status<>'active' OR NEW.role NOT IN ('owner','admin')))
    EXECUTE FUNCTION public.company_human_membership_cli_lapse();

DROP TRIGGER IF EXISTS human_devices_cli_lapse ON public.human_devices;
CREATE TRIGGER human_devices_cli_lapse
    AFTER UPDATE OF status ON public.human_devices
    FOR EACH ROW
    WHEN (OLD.status='active' AND NEW.status<>'active')
    EXECUTE FUNCTION public.human_device_cli_lapse();

DROP TRIGGER IF EXISTS human_identities_cli_lapse ON public.human_identities;
CREATE TRIGGER human_identities_cli_lapse
    AFTER UPDATE OF status ON public.human_identities
    FOR EACH ROW
    WHEN (OLD.status='active' AND NEW.status<>'active')
    EXECUTE FUNCTION public.human_identity_cli_lapse();

COMMENT ON FUNCTION public.company_active_delegation_legacy_v18(UUID,TEXT,TEXT,BOOLEAN) IS
    'Resolves scoped grants for registered agents, bindings, and device-authorized human memberships. Roots must be an active owner/admin human-backed company agent, except a live owner/admin human CLI session root (company_human_cli_delegation_root_is_live).';
COMMENT ON FUNCTION public.company_human_cli_session_issue(UUID,UUID,TEXT,UUID,TEXT,TEXT) IS
    'Sole writer of human-rooted delegations: for a device-authorized owner/admin human membership, revokes its previous CLI session for the company, then creates one companyos-cli-* worker, the seven CLI-scope delegations, and hashed access/refresh credentials. Idempotent per (membership, idempotency key).';

DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_human_cli_session_issue(UUID,UUID,TEXT,UUID,TEXT,TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_human_cli_delegation_root_is_live(UUID,UUID)
            TO hsm_company_runtime;
    END IF;
END
$do$;
