-- Device-issued CRM email capture workers.
--
-- Capture (services/crm-email-capture) is headless: it reads the synced
-- mailbox and writes `email-capture` deal suggestions through the governed
-- external-records route, which needs a company agent holding
-- `company_os:tasks`. It used to need a principal token that a person issued
-- in Governance and pasted into a file. People never handle keys, so capture
-- now enrolls the way the Zeron desktop does (20261006210000): the Console's
-- device key on this Mac signs `human-access/crm-capture-agent-exchange`, and
-- a device-authorized owner/admin becomes the root grantor of a
-- non-redelegable `company_os:tasks` delegation to that device
-- authorization's own `crm-email-capture-*` worker (role worker, adapter_type
-- crm-email-capture), separate from any desktop worker.
--
-- Enforcement is the desktop agent's, applied to a second worker family:
--   * the CHECK accepts grant_source human_crm_capture_agent for the tasks
--     scope only;
--   * company_human_crm_capture_agent_token_issue is its only writer: one
--     worker per device authorization, one live delegation, an access token of
--     at most 60 minutes, no refresh credential (renewal is another
--     device-signed exchange);
--   * company_human_desktop_delegation_root_is_live, which the scope resolver
--     already consults, now accepts a capture root whose worker and grant
--     source belong to the same family, re-checking the human chain at
--     resolution time;
--   * company_human_desktop_agents_lapse, which every lapse trigger already
--     calls, now also revokes capture workers' delegations and tokens and
--     deactivates them.

-- 1. Stored shape: 20261007150000's constraint plus the capture alternative.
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
                            coalesce(metadata->>'grant_source','')='human_crm_capture_agent'
                            AND coalesce(action_scope,'')='company_os:tasks'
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

-- 2. Live authority: one predicate for both device worker families.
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
           AND (
               (worker.adapter_type='zeron-desktop'
                AND worker.name ~ '^zeron-desktop-[0-9a-f]{20}$'
                AND delegation.metadata->>'grant_source'='human_desktop_agent')
               OR (worker.adapter_type='crm-email-capture'
                AND worker.name ~ '^crm-email-capture-[0-9a-f]{20}$'
                AND delegation.metadata->>'grant_source'='human_crm_capture_agent')
           )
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
           AND (
               (delegation.metadata->>'grant_source'='human_desktop_agent'
                AND worker.adapter_type='zeron-desktop'
                AND delegation.action_scope IN ('company_os:tasks','company_os:assignments'))
               OR (delegation.metadata->>'grant_source'='human_crm_capture_agent'
                AND worker.adapter_type='crm-email-capture'
                AND delegation.action_scope='company_os:tasks')
           )
           AND delegation.grantor='human-membership:'||membership.id::text
           AND delegation.grantee=worker.name
    )
$$;


-- 3. Lapse cascade for both device worker families.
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
       AND worker.role='worker'
       AND ((worker.adapter_type='zeron-desktop' AND worker.name ~ '^zeron-desktop-[0-9a-f]{20}$')
            OR (worker.adapter_type='crm-email-capture' AND worker.name ~ '^crm-email-capture-[0-9a-f]{20}$'))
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
       AND agent.adapter_type IN ('zeron-desktop','crm-email-capture');
    GET DIAGNOSTICS deactivated = ROW_COUNT;
    RETURN deactivated;
END
$$;


-- 4. The capture worker issuer.
CREATE OR REPLACE FUNCTION public.company_human_crm_capture_agent_token_issue(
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
        RAISE EXCEPTION 'invalid capture agent token hash' USING ERRCODE='22023';
    END IF;
    IF p_expires_minutes IS NULL OR p_expires_minutes < 1 OR p_expires_minutes > 60 THEN
        RAISE EXCEPTION 'capture agent token lifetime must be 1..60 minutes'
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
       AND agent.adapter_type='crm-email-capture'
       AND agent.role='worker'
       AND agent.status='active'
       AND agent.adapter_config->>'granted_by'=grantor_name
       AND agent.adapter_config->>'device_authorization_id'=p_device_authorization_id::text
     ORDER BY agent.created_at, agent.id
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        worker_name := 'crm-email-capture-'||substr(md5(gen_random_uuid()::text),1,20);
        INSERT INTO public.company_agents(
            company_id,name,role,title,capabilities,adapter_type,adapter_config,status
        ) VALUES (
            p_company_id,worker_name,'worker','CRM email capture','crm_email_capture',
            'crm-email-capture',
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
       AND delegation.metadata->>'grant_source'='human_crm_capture_agent'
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
                'grant_source','human_crm_capture_agent',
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


REVOKE ALL ON FUNCTION public.company_human_desktop_delegation_root_is_live(UUID,UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_human_desktop_agents_lapse(UUID,UUID,UUID,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_human_crm_capture_agent_token_issue(UUID,UUID,TEXT,BIGINT) FROM PUBLIC;

COMMENT ON FUNCTION public.company_human_crm_capture_agent_token_issue(UUID,UUID,TEXT,BIGINT) IS
    'Sole writer of human-rooted CRM capture delegations: for a device-authorized owner/admin human membership, finds or creates the device authorization''s crm-email-capture-* worker, keeps one live company_os:tasks delegation, and issues a hashed access token of at most 60 minutes.';
COMMENT ON FUNCTION public.company_human_desktop_delegation_root_is_live(UUID,UUID) IS
    'True while a human-rooted device worker delegation (zeron-desktop-* with grant_source human_desktop_agent, or crm-email-capture-* with human_crm_capture_agent) still has a live owner/admin membership, identity, device, and device authorization.';

DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_human_crm_capture_agent_token_issue(UUID,UUID,TEXT,BIGINT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_human_desktop_delegation_root_is_live(UUID,UUID)
            TO hsm_company_runtime;
    END IF;
END
$do$;
