-- Device-issued desktop agent principals.
--
-- The Zeron desktop renews a short-lived `human_membership` principal from its
-- device key (`human-access/principal-exchange`). That principal reads and
-- answers human-only decisions, but the mutation guard admits only
-- company_agent / agent_binding principals, so the desktop could not admit a
-- governed provider run (`POST .../agent-runs` -> 401).
--
-- The CLI-grant path is not a substitute: decision #2 of
-- 20260930060000 keeps at most one live CLI session per person per company,
-- so a desktop that enrolled through it would sign the terminal CLI out (and
-- the reverse). This migration adds a second, narrower named exception to
-- "humans are never grantors":
--
--   a device-authorized owner/admin human_membership may be the root grantor
--   of a non-redelegable `company_os:tasks` delegation whose grantee is that
--   device authorization's `zeron-desktop-*` worker (role worker,
--   adapter_type zeron-desktop), created and refreshed only by
--   company_human_desktop_agent_token_issue.
--
-- Enforcement mirrors the CLI grant:
--   * the CHECK limits a human-rooted desktop delegation to the tasks scope;
--   * company_human_desktop_agent_token_issue is its only writer. It finds or
--     creates one worker per device authorization, keeps one live delegation,
--     and issues an access token of at most 60 minutes. It never touches CLI
--     sessions, and it issues no refresh credential: renewal is another
--     device-signed exchange;
--   * company_active_delegation_legacy_v18 honours the root only while
--     company_human_desktop_delegation_root_is_live re-checks the human chain
--     and the worker identity at resolution time;
--   * the existing lapse triggers also revoke the desktop worker's
--     delegations and tokens and deactivate it.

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
                            AND coalesce(action_scope,'')='company_os:tasks'
                        )
                    )
                )
            )
        )
    );

-- Live authority predicate for a human-rooted desktop delegation.
CREATE OR REPLACE FUNCTION public.company_human_desktop_delegation_root_is_live(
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
           AND worker.adapter_type='zeron-desktop'
           AND worker.name ~ '^zeron-desktop-[0-9a-f]{20}$'
           AND worker.adapter_config->>'device_authorization_id'
               =delegation.metadata->>'device_authorization_id'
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
           AND delegation.action_scope='company_os:tasks'
           AND delegation.grantor='human-membership:'||membership.id::text
           AND delegation.grantee=worker.name
           AND delegation.metadata->>'grant_source'='human_desktop_agent'
    )
$$;

REVOKE ALL ON FUNCTION public.company_human_desktop_delegation_root_is_live(UUID,UUID) FROM PUBLIC;

-- Lapse cascade for desktop workers. Same shape and lock order as
-- company_human_cli_sessions_lapse: worker rows precede token rows.
-- p_device_authorization_id NULL means every desktop worker the membership
-- granted. Returns the number of workers deactivated.
CREATE OR REPLACE FUNCTION public.company_human_desktop_agents_lapse(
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
    SELECT array_agg(DISTINCT worker.id ORDER BY worker.id)
      INTO workers
      FROM public.company_agents worker
     WHERE worker.company_id=p_company_id
       AND worker.adapter_type='zeron-desktop'
       AND worker.role='worker'
       AND worker.name ~ '^zeron-desktop-[0-9a-f]{20}$'
       AND worker.adapter_config->>'granted_by'='human-membership:'||p_membership_id::text
       AND (p_device_authorization_id IS NULL
            OR worker.adapter_config->>'device_authorization_id'=p_device_authorization_id::text);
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
       AND agent.adapter_type='zeron-desktop';
    GET DIAGNOSTICS deactivated = ROW_COUNT;
    RETURN deactivated;
END
$$;

REVOKE ALL ON FUNCTION public.company_human_desktop_agents_lapse(UUID,UUID,UUID,TEXT) FROM PUBLIC;

-- The only writer of a human-rooted desktop delegation and of a desktop
-- worker's access token. The caller has already verified the device-signed
-- request; this routine re-verifies the device authorization and owner/admin
-- membership under row locks, which also serializes concurrent exchanges from
-- the same device so they share one worker.
CREATE OR REPLACE FUNCTION public.company_human_desktop_agent_token_issue(
    p_company_id UUID,
    p_device_authorization_id UUID,
    p_token_hash TEXT,
    p_expires_minutes BIGINT
) RETURNS TABLE(
    grantor TEXT,
    agent_id UUID,
    principal TEXT,
    delegation_id UUID,
    token_id UUID,
    expires_at TEXT,
    created_agent BOOLEAN
)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    delegation_hours CONSTANT BIGINT := 24;
    authorized_membership_id UUID;
    authorization_expires_at TIMESTAMPTZ;
    token_expires_at TIMESTAMPTZ;
    grantor_name TEXT;
    worker_id UUID;
    worker_name TEXT;
    is_new BOOLEAN := FALSE;
    live_delegation_id UUID;
    new_token_id UUID;
    new_token_expires TEXT;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF p_token_hash IS NULL OR p_token_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'invalid desktop agent token hash' USING ERRCODE='22023';
    END IF;
    IF p_expires_minutes IS NULL OR p_expires_minutes < 1 OR p_expires_minutes > 60 THEN
        RAISE EXCEPTION 'desktop agent token lifetime must be 1..60 minutes'
            USING ERRCODE='22023';
    END IF;

    SELECT membership.id, device_auth.expires_at
      INTO authorized_membership_id, authorization_expires_at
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
    PERFORM set_config('hsm.agent_event_actor', grantor_name, TRUE);

    SELECT agent.id, agent.name INTO worker_id, worker_name
      FROM public.company_agents agent
     WHERE agent.company_id=p_company_id
       AND agent.adapter_type='zeron-desktop'
       AND agent.role='worker'
       AND agent.status='active'
       AND agent.adapter_config->>'granted_by'=grantor_name
       AND agent.adapter_config->>'device_authorization_id'=p_device_authorization_id::text
     ORDER BY agent.created_at, agent.id
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        worker_name := 'zeron-desktop-'||substr(md5(gen_random_uuid()::text),1,20);
        INSERT INTO public.company_agents(
            company_id,name,role,title,capabilities,adapter_type,adapter_config,status
        ) VALUES (
            p_company_id,worker_name,'worker','Zeron desktop','zeron_desktop',
            'zeron-desktop',
            jsonb_build_object(
                'granted_by',grantor_name,
                'device_authorization_id',p_device_authorization_id::text
            ),
            'active'
        ) RETURNING public.company_agents.id INTO worker_id;
        is_new := TRUE;
    END IF;

    token_expires_at := LEAST(
        clock_timestamp()+(p_expires_minutes*interval '1 minute'), authorization_expires_at);

    -- Keep one delegation that outlives the token being issued.
    SELECT delegation.id INTO live_delegation_id
      FROM public.company_delegations delegation
     WHERE delegation.company_id=p_company_id
       AND delegation.grantee_kind='company_agent'
       AND delegation.grantee_id=worker_id
       AND delegation.grantor_kind='human_membership'
       AND delegation.grantor_id=authorized_membership_id
       AND delegation.action_scope='company_os:tasks'
       AND delegation.status='active'
       AND delegation.metadata->>'grant_source'='human_desktop_agent'
       AND delegation.metadata->>'device_authorization_id'=p_device_authorization_id::text
       AND delegation.expires_at>=token_expires_at
     ORDER BY delegation.expires_at DESC, delegation.id
     LIMIT 1;
    IF NOT FOUND THEN
        INSERT INTO public.company_delegations(
            company_id,grantor,grantee,action_scope,expires_at,metadata,
            grantor_kind,grantor_id,grantee_kind,grantee_id,
            parent_delegation_id,depth,redelegable
        ) VALUES (
            p_company_id,grantor_name,worker_name,'company_os:tasks',
            LEAST(clock_timestamp()+make_interval(hours=>delegation_hours::int),
                  authorization_expires_at),
            jsonb_build_object(
                'created_by',grantor_name,
                'grant_source','human_desktop_agent',
                'device_authorization_id',p_device_authorization_id::text
            ),
            'human_membership',authorized_membership_id,'company_agent',worker_id,
            NULL,0,false
        ) RETURNING public.company_delegations.id INTO live_delegation_id;
    END IF;

    INSERT INTO public.company_principal_tokens(
        company_id,principal,token_hash,status,expires_at,created_by,principal_kind,principal_id
    ) VALUES (
        p_company_id,worker_name,p_token_hash,'active',token_expires_at,
        grantor_name,'company_agent',worker_id
    ) RETURNING public.company_principal_tokens.id,
                public.company_principal_tokens.expires_at::text
      INTO new_token_id, new_token_expires;

    RETURN QUERY SELECT grantor_name, worker_id, worker_name, live_delegation_id,
        new_token_id, new_token_expires, is_new;
END
$$;

REVOKE ALL ON FUNCTION public.company_human_desktop_agent_token_issue(UUID,UUID,TEXT,BIGINT) FROM PUBLIC;

-- Resolver: identical to 20260930060000 except the human-rooted exception now
-- also accepts a live desktop root.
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
        -- The two human-rooted exceptions: a live owner/admin human CLI
        -- session grant, or a live owner/admin desktop agent grant. Both are
        -- non-redelegable, so the chain is the leaf.
        SELECT 1 FROM public.company_delegations root
         WHERE root.id=ANY(chain) AND root.parent_delegation_id IS NULL
           AND (public.company_human_cli_delegation_root_is_live(p_company_id, root.id)
                OR public.company_human_desktop_delegation_root_is_live(p_company_id, root.id))
    ) THEN RETURN; END IF;

    RETURN QUERY SELECT leaf.id,leaf.grantor,leaf.action_scope,leaf.expires_at::text;
END
$$;

-- The lapse triggers keep their names and firing conditions; their functions
-- now cascade to desktop workers as well as CLI sessions.
CREATE OR REPLACE FUNCTION public.company_device_authorization_cli_lapse()
RETURNS TRIGGER
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_human_cli_sessions_lapse(
        NEW.company_id, NEW.membership_id, NEW.id, 'device_authorization_lapsed');
    PERFORM public.company_human_desktop_agents_lapse(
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
    PERFORM public.company_human_desktop_agents_lapse(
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
        PERFORM public.company_human_desktop_agents_lapse(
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
        PERFORM public.company_human_desktop_agents_lapse(
            membership_row.company_id, membership_row.id, NULL, 'human_identity_lapsed');
    END LOOP;
    RETURN NULL;
END
$$;

COMMENT ON FUNCTION public.company_active_delegation_legacy_v18(UUID,TEXT,TEXT,BOOLEAN) IS
    'Resolves scoped grants for registered agents, bindings, and device-authorized human memberships. Roots must be an active owner/admin human-backed company agent, except a live owner/admin human CLI session root (company_human_cli_delegation_root_is_live) or desktop agent root (company_human_desktop_delegation_root_is_live).';
COMMENT ON FUNCTION public.company_human_desktop_agent_token_issue(UUID,UUID,TEXT,BIGINT) IS
    'Sole writer of human-rooted desktop delegations: for a device-authorized owner/admin human membership, finds or creates the device authorization''s zeron-desktop-* worker, keeps one live company_os:tasks delegation, and issues a hashed access token of at most 60 minutes. Never lapses CLI sessions.';

DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_human_desktop_agent_token_issue(UUID,UUID,TEXT,BIGINT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_human_desktop_delegation_root_is_live(UUID,UUID)
            TO hsm_company_runtime;
    END IF;
END
$do$;
