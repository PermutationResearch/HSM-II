-- Bind human membership and device grants to authenticated transactions.
-- The runtime role may read the authority projection, but cannot write the
-- membership, device grant, request decision, or invitation rows directly.

CREATE FUNCTION public.company_human_admin_actor(
    p_company_id UUID, p_token_hash TEXT
) RETURNS TABLE(kind TEXT, actor_id UUID, actor TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF p_token_hash IS NULL OR p_token_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'owner or admin credential required' USING ERRCODE='42501';
    END IF;
    RETURN QUERY
    SELECT 'company_agent'::TEXT, agent.id, agent.name
      FROM public.company_principal_tokens token
      JOIN public.company_agents agent
        ON agent.company_id=token.company_id AND agent.id=token.principal_id
     WHERE token.company_id=p_company_id AND token.token_hash=p_token_hash
       AND token.principal_kind='company_agent' AND token.status='active'
       AND (token.expires_at IS NULL OR token.expires_at>clock_timestamp())
       AND agent.status='active' AND lower(agent.role) IN ('owner','admin')
       AND agent.adapter_type IS NULL
     FOR UPDATE OF token,agent;
    RETURN QUERY
    SELECT 'human_membership'::TEXT, membership.id,
           'human-membership:'||membership.id::TEXT
      FROM public.company_principal_tokens token
      JOIN public.company_human_memberships membership
        ON membership.company_id=token.company_id AND membership.id=token.principal_id
      JOIN public.human_identities identity
        ON identity.id=membership.human_identity_id AND identity.status='active'
      JOIN public.company_device_authorizations grant_row
        ON grant_row.id=token.device_authorization_id
       AND grant_row.company_id=token.company_id
       AND grant_row.membership_id=membership.id
      JOIN public.human_devices device
        ON device.id=grant_row.device_id
       AND device.human_identity_id=identity.id AND device.status='active'
     WHERE token.company_id=p_company_id AND token.token_hash=p_token_hash
       AND token.principal_kind='human_membership' AND token.status='active'
       AND (token.expires_at IS NULL OR token.expires_at>clock_timestamp())
       AND membership.status='active' AND membership.role IN ('owner','admin')
       AND token.authorization_version=membership.authorization_version
       AND grant_row.status='active'
       AND (grant_row.expires_at IS NULL OR grant_row.expires_at>clock_timestamp())
     FOR UPDATE OF token,membership,identity,grant_row,device;
END $$;

-- The invitation code can outlive its creator's credential, so acceptance
-- checks the current registry identity before installing reserved authority.
CREATE FUNCTION public.company_human_actor_is_owner(
    p_company_id UUID, p_kind TEXT, p_actor_id UUID
) RETURNS BOOLEAN
LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
    SELECT EXISTS (
        SELECT 1 FROM public.company_agents agent
         WHERE p_kind='company_agent' AND agent.company_id=p_company_id
           AND agent.id=p_actor_id AND agent.status='active'
           AND lower(agent.role)='owner' AND agent.adapter_type IS NULL
         FOR UPDATE OF agent
    ) OR EXISTS (
        SELECT 1 FROM public.company_human_memberships membership
        JOIN public.human_identities human
          ON human.id=membership.human_identity_id AND human.status='active'
         WHERE p_kind='human_membership' AND membership.company_id=p_company_id
           AND membership.id=p_actor_id AND membership.status='active'
           AND membership.role='owner'
         FOR UPDATE OF membership,human
    );
$$;

-- The legacy privileged role setter accepts an actor UUID. Only this wrapper
-- is callable by the runtime lane; it binds that UUID to the active bearer.
CREATE FUNCTION public.company_agent_role_set_authenticated(
    p_company_id UUID, p_actor_id UUID, p_agent_id UUID,
    p_new_role TEXT, p_actor_token_hash TEXT
) RETURNS TEXT
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE v_actor_name TEXT;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF p_actor_token_hash IS NULL
       OR p_actor_token_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'privileged role actor credential mismatch'
            USING ERRCODE='42501';
    END IF;
    SELECT actor.name INTO v_actor_name
      FROM public.company_principal_tokens token
      JOIN public.company_agents actor
        ON actor.company_id=token.company_id
       AND actor.id=token.principal_id
     WHERE token.company_id=p_company_id
       AND token.principal_kind='company_agent'
       AND token.principal_id=p_actor_id
       AND token.token_hash=p_actor_token_hash
       AND token.status='active'
       AND (token.expires_at IS NULL OR token.expires_at>clock_timestamp())
       AND actor.status='active' AND actor.adapter_type IS NULL
       AND actor.name=token.principal
     FOR UPDATE OF token,actor;
    IF v_actor_name IS NULL THEN
        RAISE EXCEPTION 'privileged role actor credential mismatch'
            USING ERRCODE='42501';
    END IF;
    PERFORM set_config('hsm.agent_event_actor',v_actor_name,TRUE);
    RETURN public.company_agent_role_set(
        p_company_id,p_actor_id,p_agent_id,p_new_role
    );
END $$;

CREATE FUNCTION public.company_human_owner_device_adopt(
    p_company_id UUID, p_human_id UUID, p_device_id UUID, p_actor_hash TEXT
) RETURNS TABLE(membership_id UUID, authorization_id UUID)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
#variable_conflict use_column
DECLARE v_actor_id UUID; v_actor TEXT;
BEGIN
    SELECT a.actor_id,a.actor INTO v_actor_id,v_actor
      FROM public.company_human_admin_actor(p_company_id,p_actor_hash) a
     WHERE a.kind='company_agent'
       AND EXISTS (
           SELECT 1 FROM public.company_agents owner
           WHERE owner.company_id=p_company_id AND owner.id=a.actor_id
             AND lower(owner.role)='owner'
       );
    IF v_actor_id IS NULL THEN
        RAISE EXCEPTION 'human owner device adoption requires an adapter-less owner'
            USING ERRCODE='42501';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.human_devices d
        JOIN public.human_identities h ON h.id=d.human_identity_id
        WHERE d.id=p_device_id AND d.human_identity_id=p_human_id
          AND d.status='active' AND h.status='active'
        FOR UPDATE OF d,h
    ) THEN
        RAISE EXCEPTION 'active device identity required' USING ERRCODE='42501';
    END IF;
    INSERT INTO public.company_human_memberships(
        company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id
    ) VALUES (p_company_id,p_human_id,'owner','company_agent',v_actor_id)
    ON CONFLICT(company_id,human_identity_id) DO UPDATE
       SET status='active',role='owner',
           authorization_version=company_human_memberships.authorization_version+1,
           approved_by_principal_kind='company_agent',
           approved_by_principal_id=EXCLUDED.approved_by_principal_id,
           approved_at=clock_timestamp(),revoked_at=NULL,revocation_reason=NULL,
           updated_at=clock_timestamp()
    RETURNING id INTO membership_id;
    INSERT INTO public.company_device_authorizations(
        company_id,membership_id,device_id,approved_by_principal_kind,
        approved_by_principal_id,approval_source
    ) VALUES (p_company_id,membership_id,p_device_id,'company_agent',v_actor_id,'owner_recovery')
    ON CONFLICT(membership_id,device_id) DO UPDATE
       SET status='active',
           authorization_version=company_device_authorizations.authorization_version+1,
           approved_by_principal_kind='company_agent',
           approved_by_principal_id=EXCLUDED.approved_by_principal_id,
           approval_source='owner_recovery',approved_at=clock_timestamp(),
           revoked_at=NULL,revocation_reason=NULL
    RETURNING id INTO authorization_id;
    INSERT INTO public.governance_events(
        company_id,actor,action,subject_type,subject_id,payload,origin
    ) VALUES (
        p_company_id,v_actor,'human_owner_device_adopted','device_authorization',
        authorization_id::TEXT,
        jsonb_build_object('membership_id',membership_id,'device_id',p_device_id,
                           'source','owner_recovery'),'system'
    );
    RETURN NEXT;
END $$;

CREATE FUNCTION public.company_human_invitation_create(
    p_company_id UUID, p_code_hash TEXT, p_target_id UUID, p_email TEXT,
    p_role TEXT, p_hours BIGINT, p_actor_hash TEXT
) RETURNS UUID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE v_actor RECORD; v_id UUID;
BEGIN
    SELECT * INTO v_actor
      FROM public.company_human_admin_actor(p_company_id,p_actor_hash);
    IF NOT FOUND THEN
        RAISE EXCEPTION 'owner or admin credential required' USING ERRCODE='42501';
    END IF;
    IF p_code_hash IS NULL OR p_code_hash !~ '^[0-9a-f]{64}$'
       OR p_role IS NULL OR p_role NOT IN ('admin','member','viewer')
       OR p_hours IS NULL OR p_hours NOT BETWEEN 1 AND 720
       OR (p_target_id IS NULL AND p_email IS NULL) THEN
        RAISE EXCEPTION 'invalid invitation' USING ERRCODE='22023';
    END IF;
    IF p_role='admin' AND NOT public.company_human_actor_is_owner(
        p_company_id,v_actor.kind,v_actor.actor_id
    ) THEN
        RAISE EXCEPTION 'granting admin membership requires an active human owner'
            USING ERRCODE='42501';
    END IF;
    INSERT INTO public.company_membership_invitations(
        company_id,invite_code_hash,target_human_identity_id,target_normalized_email,
        proposed_role,created_by_principal_kind,created_by_principal_id,expires_at
    ) VALUES (
        p_company_id,p_code_hash,p_target_id,p_email,p_role,
        v_actor.kind,v_actor.actor_id,clock_timestamp()+(p_hours*interval '1 hour')
    ) RETURNING id INTO v_id;
    INSERT INTO public.governance_events(
        company_id,actor,action,subject_type,subject_id,payload,origin
    ) VALUES (
        p_company_id,v_actor.actor,'human_membership_invitation_created',
        'membership_invitation',v_id::TEXT,
        jsonb_build_object('proposed_role',p_role,'expires_in_hours',p_hours),'external'
    );
    RETURN v_id;
END $$;

CREATE FUNCTION public.company_human_invitation_accept(
    p_code TEXT, p_human_id UUID, p_device_id UUID
) RETURNS TABLE(company_id UUID, membership_id UUID, authorization_id UUID, accepted BOOLEAN)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
#variable_conflict use_column
DECLARE v_invitation RECORD;
BEGIN
    IF p_code IS NULL OR length(btrim(p_code)) NOT BETWEEN 32 AND 512 THEN
        RAISE EXCEPTION 'invalid or expired invitation' USING ERRCODE='42501';
    END IF;
    SELECT invitation.* INTO v_invitation
      FROM public.company_membership_invitations invitation
      JOIN public.human_identities human ON human.id=p_human_id
      JOIN public.human_devices device
        ON device.id=p_device_id AND device.human_identity_id=human.id
     WHERE invitation.invite_code_hash=
           encode(sha256(convert_to(btrim(p_code),'UTF8')),'hex')
       AND invitation.status='pending' AND invitation.expires_at>clock_timestamp()
       AND human.status='active' AND device.status='active'
       AND (invitation.target_human_identity_id IS NULL
            OR invitation.target_human_identity_id=human.id)
       AND (invitation.target_normalized_email IS NULL
            OR (invitation.target_normalized_email=human.normalized_email
                AND human.email_verified_at IS NOT NULL))
     FOR UPDATE OF invitation,human,device;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'invalid or expired invitation' USING ERRCODE='42501';
    END IF;
    company_id := v_invitation.company_id;
    IF public.app_current_company_id() IS NOT NULL
       AND public.app_current_company_id() IS DISTINCT FROM company_id THEN
        RAISE EXCEPTION 'tenant context mismatch' USING ERRCODE='42501';
    END IF;
    IF public.app_current_company_id() IS NULL THEN
        PERFORM public.company_set_tenant_context(company_id);
    END IF;
    IF EXISTS (
        SELECT 1 FROM public.company_human_memberships existing
         WHERE existing.company_id=company_id
           AND existing.human_identity_id=p_human_id
           AND existing.status='active'
           AND (existing.role='owner'
                OR (existing.role='admin' AND v_invitation.proposed_role<>'admin'))
    ) OR (v_invitation.proposed_role='admin'
       AND NOT public.company_human_actor_is_owner(
           company_id,v_invitation.created_by_principal_kind,
           v_invitation.created_by_principal_id
       )) THEN
        INSERT INTO public.governance_events(
            company_id,actor,action,subject_type,subject_id,payload,origin
        ) VALUES (
            company_id,'human-device:'||p_device_id::TEXT,
            'human_membership_invitation_refused','membership_invitation',
            v_invitation.id::TEXT,
            jsonb_build_object('reason_code','member_reserved_owner_required',
                               'human_identity_id',p_human_id,
                               'device_id',p_device_id),'system'
        );
        accepted := FALSE;
        RETURN NEXT;
        RETURN;
    END IF;
    INSERT INTO public.company_human_memberships(
        company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id
    ) VALUES (
        company_id,p_human_id,v_invitation.proposed_role,
        v_invitation.created_by_principal_kind,v_invitation.created_by_principal_id
    ) ON CONFLICT(company_id,human_identity_id) DO UPDATE
       SET status='active',role=EXCLUDED.role,
           authorization_version=company_human_memberships.authorization_version+1,
           approved_by_principal_kind=EXCLUDED.approved_by_principal_kind,
           approved_by_principal_id=EXCLUDED.approved_by_principal_id,
           approved_at=clock_timestamp(),revoked_at=NULL,revocation_reason=NULL,
           updated_at=clock_timestamp()
       WHERE company_human_memberships.status<>'active'
          OR (company_human_memberships.role<>'owner'
              AND (company_human_memberships.role<>'admin'
                   OR v_invitation.proposed_role='admin'))
    RETURNING id INTO membership_id;
    IF membership_id IS NULL THEN
        INSERT INTO public.governance_events(
            company_id,actor,action,subject_type,subject_id,payload,origin
        ) VALUES (
            company_id,'human-device:'||p_device_id::TEXT,
            'human_membership_invitation_refused','membership_invitation',
            v_invitation.id::TEXT,
            jsonb_build_object('reason_code','member_reserved_owner_required',
                               'human_identity_id',p_human_id,
                               'device_id',p_device_id),'system'
        );
        accepted := FALSE;
        RETURN NEXT;
        RETURN;
    END IF;
    INSERT INTO public.company_device_authorizations(
        company_id,membership_id,device_id,approved_by_principal_kind,
        approved_by_principal_id,approval_source
    ) VALUES (
        company_id,membership_id,p_device_id,
        v_invitation.created_by_principal_kind,v_invitation.created_by_principal_id,'invitation'
    ) ON CONFLICT(membership_id,device_id) DO UPDATE
       SET status='active',
           authorization_version=company_device_authorizations.authorization_version+1,
           approved_by_principal_kind=EXCLUDED.approved_by_principal_kind,
           approved_by_principal_id=EXCLUDED.approved_by_principal_id,
           approval_source='invitation',approved_at=clock_timestamp(),
           revoked_at=NULL,revocation_reason=NULL
    RETURNING id INTO authorization_id;
    UPDATE public.company_membership_invitations
       SET status='accepted',accepted_by_human_identity_id=p_human_id,
           accepted_device_id=p_device_id,accepted_at=clock_timestamp()
     WHERE id=v_invitation.id;
    INSERT INTO public.governance_events(
        company_id,actor,action,subject_type,subject_id,payload,origin
    ) VALUES (
        company_id,'human-membership:'||membership_id::TEXT,
        'human_membership_invitation_accepted','device_authorization',
        authorization_id::TEXT,
        jsonb_build_object('membership_id',membership_id,'device_id',p_device_id),'system'
    );
    accepted := TRUE;
    RETURN NEXT;
END $$;

CREATE FUNCTION public.company_human_access_request_decide(
    p_company_id UUID, p_request_id UUID, p_decision TEXT, p_role TEXT,
    p_reason TEXT, p_actor_hash TEXT
) RETURNS UUID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE v_actor RECORD; v_request RECORD; v_membership_id UUID; v_auth_id UUID;
BEGIN
    SELECT * INTO v_actor
      FROM public.company_human_admin_actor(p_company_id,p_actor_hash);
    IF NOT FOUND THEN
        RAISE EXCEPTION 'owner or admin credential required' USING ERRCODE='42501';
    END IF;
    IF p_decision IS NULL OR p_decision NOT IN ('approve','deny')
       OR p_role IS NULL OR p_role NOT IN ('admin','member','viewer') THEN
        RAISE EXCEPTION 'invalid access decision' USING ERRCODE='22023';
    END IF;
    SELECT * INTO v_request
      FROM public.company_access_requests
     WHERE id=p_request_id AND company_id=p_company_id AND status='pending'
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'access request is no longer pending' USING ERRCODE='23514';
    END IF;
    IF p_decision='approve' THEN
        IF (
            p_role='admin'
            OR EXISTS (
                SELECT 1 FROM public.company_human_memberships existing
                 WHERE existing.company_id=p_company_id
                   AND existing.human_identity_id=v_request.human_identity_id
                   AND existing.status='active'
                   AND existing.role IN ('owner','admin')
            )
        ) AND NOT public.company_human_actor_is_owner(
            p_company_id,v_actor.kind,v_actor.actor_id
        ) THEN
            RAISE EXCEPTION 'granting privileged membership requires an active human owner'
                USING ERRCODE='42501';
        END IF;
        IF NOT EXISTS (
            SELECT 1 FROM public.human_devices device
            JOIN public.human_identities human ON human.id=device.human_identity_id
            WHERE device.id=v_request.device_id
              AND device.human_identity_id=v_request.human_identity_id
              AND device.status='active' AND human.status='active'
            FOR UPDATE OF device,human
        ) THEN
            RAISE EXCEPTION 'active device identity required' USING ERRCODE='42501';
        END IF;
        INSERT INTO public.company_human_memberships(
            company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id
        ) VALUES (
            p_company_id,v_request.human_identity_id,p_role,v_actor.kind,v_actor.actor_id
        ) ON CONFLICT(company_id,human_identity_id) DO UPDATE
           SET status='active',role=EXCLUDED.role,
               authorization_version=company_human_memberships.authorization_version+1,
               approved_by_principal_kind=EXCLUDED.approved_by_principal_kind,
               approved_by_principal_id=EXCLUDED.approved_by_principal_id,
               approved_at=clock_timestamp(),revoked_at=NULL,revocation_reason=NULL,
               updated_at=clock_timestamp()
           WHERE company_human_memberships.status<>'active'
              OR company_human_memberships.role NOT IN ('owner','admin')
              OR public.company_human_actor_is_owner(
                  p_company_id,v_actor.kind,v_actor.actor_id
              )
        RETURNING id INTO v_membership_id;
        IF v_membership_id IS NULL THEN
            RAISE EXCEPTION 'granting privileged membership requires an active human owner'
                USING ERRCODE='42501';
        END IF;
        INSERT INTO public.company_device_authorizations(
            company_id,membership_id,device_id,approved_by_principal_kind,
            approved_by_principal_id,approval_source
        ) VALUES (
            p_company_id,v_membership_id,v_request.device_id,
            v_actor.kind,v_actor.actor_id,'owner_approval'
        ) ON CONFLICT(membership_id,device_id) DO UPDATE
           SET status='active',
               authorization_version=company_device_authorizations.authorization_version+1,
               approved_by_principal_kind=EXCLUDED.approved_by_principal_kind,
               approved_by_principal_id=EXCLUDED.approved_by_principal_id,
               approval_source='owner_approval',approved_at=clock_timestamp(),
               revoked_at=NULL,revocation_reason=NULL
        RETURNING id INTO v_auth_id;
    END IF;
    UPDATE public.company_access_requests
       SET status=CASE p_decision WHEN 'approve' THEN 'approved' ELSE 'denied' END,
           decided_by_principal_kind=v_actor.kind,
           decided_by_principal_id=v_actor.actor_id,
           decision_reason=p_reason,decided_at=clock_timestamp()
     WHERE id=p_request_id AND company_id=p_company_id;
    INSERT INTO public.governance_events(
        company_id,actor,action,subject_type,subject_id,payload,origin
    ) VALUES (
        p_company_id,v_actor.actor,'human_access_request_decided',
        'access_request',p_request_id::TEXT,
        jsonb_build_object('decision',p_decision,'role',p_role,
                           'device_authorization_id',v_auth_id),'external'
    );
    RETURN v_auth_id;
END $$;

REVOKE ALL ON FUNCTION public.company_human_admin_actor(UUID,TEXT),
    public.company_human_actor_is_owner(UUID,TEXT,UUID),
    public.company_agent_role_set_authenticated(UUID,UUID,UUID,TEXT,TEXT),
    public.company_human_owner_device_adopt(UUID,UUID,UUID,TEXT),
    public.company_human_invitation_create(UUID,TEXT,UUID,TEXT,TEXT,BIGINT,TEXT),
    public.company_human_invitation_accept(TEXT,UUID,UUID),
    public.company_human_access_request_decide(UUID,UUID,TEXT,TEXT,TEXT,TEXT)
    FROM PUBLIC;

DO $do$ BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        REVOKE EXECUTE ON FUNCTION public.company_agent_role_set(UUID,UUID,UUID,TEXT)
            FROM hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_agent_role_set_authenticated(UUID,UUID,UUID,TEXT,TEXT)
            TO hsm_company_runtime;
        REVOKE INSERT,UPDATE,DELETE ON public.company_human_memberships,
            public.company_device_authorizations,
            public.company_membership_invitations FROM hsm_company_runtime;
        REVOKE UPDATE,DELETE ON public.company_access_requests FROM hsm_company_runtime;
        REVOKE UPDATE,DELETE ON public.human_identities,public.human_devices
            FROM hsm_company_runtime;
        -- Device proof consumes a nonce and stamps usage. This harmless column
        -- also preserves the runtime's SELECT ... FOR UPDATE locking read.
        GRANT UPDATE(last_used_at) ON public.human_devices TO hsm_company_runtime;
        -- The invitation hash is a bearer verifier, so the runtime role may
        -- inspect only non-secret columns through ordinary SQL.
        REVOKE SELECT ON public.company_membership_invitations FROM hsm_company_runtime;
        GRANT SELECT (
            id,company_id,target_human_identity_id,target_normalized_email,
            proposed_role,status,created_by_principal_kind,created_by_principal_id,
            expires_at,accepted_by_human_identity_id,accepted_device_id,accepted_at,created_at
        ) ON public.company_membership_invitations TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_human_actor_is_owner(UUID,TEXT,UUID),
            public.company_human_owner_device_adopt(UUID,UUID,UUID,TEXT),
            public.company_human_invitation_create(UUID,TEXT,UUID,TEXT,TEXT,BIGINT,TEXT),
            public.company_human_invitation_accept(TEXT,UUID,UUID),
            public.company_human_access_request_decide(UUID,UUID,TEXT,TEXT,TEXT,TEXT)
            TO hsm_company_runtime;
    END IF;
END $do$;
