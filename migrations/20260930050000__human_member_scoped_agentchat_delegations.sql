-- Let an owner/admin delegate AgentChat's bounded tools scope to a verified
-- human membership. Human grants are root-only, non-redelegable, and become
-- ineffective when the membership, identity, device, or device authorization
-- is no longer active. Human identities never become grantors or admins.

ALTER TABLE public.company_delegations
    DROP CONSTRAINT IF EXISTS company_delegations_active_identity_chk;
ALTER TABLE public.company_delegations
    ADD CONSTRAINT company_delegations_active_identity_chk CHECK (
        status <> 'active' OR (
            grantor_kind IN ('company_agent','agent_binding') AND grantor_id IS NOT NULL
            AND grantee_id IS NOT NULL
            AND expires_at IS NOT NULL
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
    );

CREATE OR REPLACE FUNCTION public.company_authority_identity_display_matches(
    p_company_id UUID,
    p_identity_kind TEXT,
    p_identity_id UUID,
    p_display TEXT
) RETURNS BOOLEAN
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT CASE p_identity_kind
        WHEN 'company_agent' THEN EXISTS (
            SELECT 1 FROM public.company_agents AS agent
             WHERE agent.company_id=p_company_id AND agent.id=p_identity_id
               AND agent.status='active' AND agent.name=p_display
        )
        WHEN 'agent_binding' THEN EXISTS (
            SELECT 1 FROM public.agent_bindings AS binding
             WHERE binding.company_id=p_company_id AND binding.id=p_identity_id
               AND binding.status='active' AND binding.label=p_display
        )
        WHEN 'human_membership' THEN EXISTS (
            SELECT 1
              FROM public.company_human_memberships membership
              JOIN public.human_identities identity
                ON identity.id=membership.human_identity_id AND identity.status='active'
              JOIN public.company_device_authorizations authorization
                ON authorization.company_id=membership.company_id
               AND authorization.membership_id=membership.id
               AND authorization.status='active'
               AND (authorization.expires_at IS NULL OR authorization.expires_at>clock_timestamp())
              JOIN public.human_devices device
                ON device.id=authorization.device_id
               AND device.human_identity_id=membership.human_identity_id
               AND device.status='active'
             WHERE membership.company_id=p_company_id AND membership.id=p_identity_id
               AND membership.status='active'
               AND membership.role IN ('owner','admin','member')
               AND p_display='human-membership:'||membership.id::text
        )
        ELSE FALSE
    END
$$;

REVOKE ALL ON FUNCTION public.company_authority_identity_display_matches(UUID,TEXT,UUID,TEXT)
    FROM PUBLIC;

-- Preserve the latest AG-3 and bounded-scope protections while admitting a
-- verified human only for a tools root grant. Existing owner/admin and agent
-- behavior is unchanged.
CREATE OR REPLACE FUNCTION public.company_delegation_grant_legacy_v18(
    p_company_id uuid,
    p_grantor text,
    p_grantee text,
    p_scope text,
    p_expires_hours bigint,
    p_metadata jsonb,
    p_grantor_kind text,
    p_grantor_id uuid,
    p_grantee_kind text,
    p_grantee_id uuid,
    p_parent_delegation_id uuid DEFAULT NULL::uuid,
    p_redelegable boolean DEFAULT false
) RETURNS TABLE(id uuid, expires_at text)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    parent public.company_delegations%ROWTYPE;
    new_depth SMALLINT := 0;
BEGIN
    IF p_scope IS NULL OR p_scope='*' THEN
        RAISE EXCEPTION 'company_delegation_grant: global platform authority is never grantable through a tenant delegation'
            USING ERRCODE='insufficient_privilege';
    END IF;
    IF p_expires_hours IS NULL OR p_expires_hours<1 OR p_expires_hours>2160 THEN
        RAISE EXCEPTION 'company_delegation_grant: expires_hours must be between 1 and 2160, got %',
            coalesce(p_expires_hours::text,'<null>') USING ERRCODE='check_violation';
    END IF;

    IF p_parent_delegation_id IS NULL THEN
        IF p_grantor_kind IS DISTINCT FROM 'company_agent' OR NOT EXISTS (
            SELECT 1 FROM public.company_agents agent
             WHERE agent.id=p_grantor_id AND agent.company_id=p_company_id
               AND agent.status='active' AND lower(agent.role) IN ('owner','admin')
               AND agent.adapter_type IS NULL
        ) THEN
            RAISE EXCEPTION 'company_delegation_grant: grantor must be an active owner/admin company agent'
                USING ERRCODE='insufficient_privilege';
        END IF;
    ELSE
        SELECT * INTO parent FROM public.company_delegations delegation
         WHERE delegation.id=p_parent_delegation_id AND delegation.company_id=p_company_id;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'company_delegation_grant: parent delegation % not found in this company',
                p_parent_delegation_id USING ERRCODE='no_data_found';
        END IF;
        IF p_grantor_kind IS DISTINCT FROM parent.grantee_kind
           OR p_grantor_id IS DISTINCT FROM parent.grantee_id THEN
            RAISE EXCEPTION 'company_delegation_grant: only the holder of delegation % may carve a grant out of it',
                p_parent_delegation_id USING ERRCODE='insufficient_privilege';
        END IF;
        IF NOT EXISTS (
            SELECT 1 FROM public.company_agents agent
             WHERE agent.id=p_grantor_id AND agent.company_id=p_company_id AND agent.status='active'
        ) THEN
            RAISE EXCEPTION 'company_delegation_grant: sub-delegating grantor must be an active company agent'
                USING ERRCODE='insufficient_privilege';
        END IF;
        new_depth := (parent.depth+1)::SMALLINT;
    END IF;

    IF p_grantee_kind='human_membership' THEN
        IF p_scope IS DISTINCT FROM 'company_os:tools'
           OR p_parent_delegation_id IS NOT NULL
           OR coalesce(p_redelegable,false) THEN
            RAISE EXCEPTION 'human membership delegation is limited to a non-redelegable root company_os:tools grant'
                USING ERRCODE='insufficient_privilege';
        END IF;
    END IF;

    IF NOT (
        (p_grantee_kind='company_agent' AND EXISTS (
            SELECT 1 FROM public.company_agents grantee
             WHERE grantee.id=p_grantee_id AND grantee.company_id=p_company_id
               AND grantee.status='active'
        ))
        OR (p_grantee_kind='agent_binding' AND EXISTS (
            SELECT 1 FROM public.agent_bindings grantee
             WHERE grantee.id=p_grantee_id AND grantee.company_id=p_company_id
               AND grantee.status='active'
        ))
        OR (p_grantee_kind='human_membership' AND EXISTS (
            SELECT 1 FROM public.company_human_memberships membership
              JOIN public.human_identities identity
                ON identity.id=membership.human_identity_id AND identity.status='active'
              JOIN public.company_device_authorizations authorization
                ON authorization.company_id=membership.company_id
               AND authorization.membership_id=membership.id
               AND authorization.status='active'
               AND (authorization.expires_at IS NULL OR authorization.expires_at>clock_timestamp())
              JOIN public.human_devices device
                ON device.id=authorization.device_id
               AND device.human_identity_id=membership.human_identity_id
               AND device.status='active'
             WHERE membership.id=p_grantee_id AND membership.company_id=p_company_id
               AND membership.status='active'
               AND membership.role IN ('owner','admin','member')
        ))
    ) THEN
        RAISE EXCEPTION 'company_delegation_grant: grantee must resolve to an active authorized registry identity'
            USING ERRCODE='insufficient_privilege';
    END IF;

    IF EXISTS (
        SELECT 1 FROM public.company_delegations delegation
         WHERE delegation.company_id=p_company_id
           AND delegation.grantee_kind=p_grantee_kind
           AND delegation.grantee_id=p_grantee_id
           AND delegation.action_scope=p_scope
           AND delegation.status='active'
           AND delegation.expires_at>now()
    ) THEN
        RAISE EXCEPTION 'company_delegation_grant: an active delegation already covers this grantee and scope'
            USING ERRCODE='unique_violation';
    END IF;

    RETURN QUERY
    INSERT INTO public.company_delegations(
        company_id,grantor,grantee,action_scope,expires_at,metadata,
        grantor_kind,grantor_id,grantee_kind,grantee_id,
        parent_delegation_id,depth,redelegable
    ) VALUES (
        p_company_id,p_grantor,p_grantee,p_scope,
        now()+make_interval(hours=>p_expires_hours::int),p_metadata,
        p_grantor_kind,p_grantor_id,p_grantee_kind,p_grantee_id,
        p_parent_delegation_id,new_depth,coalesce(p_redelegable,false)
    )
    RETURNING public.company_delegations.id,public.company_delegations.expires_at::text;
END
$$;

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
                  JOIN public.company_device_authorizations authorization
                    ON authorization.company_id=membership.company_id
                   AND authorization.membership_id=membership.id
                   AND authorization.status='active'
                   AND (authorization.expires_at IS NULL OR authorization.expires_at>clock_timestamp())
                  JOIN public.human_devices device
                    ON device.id=authorization.device_id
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
    ) THEN RETURN; END IF;

    RETURN QUERY SELECT leaf.id,leaf.grantor,leaf.action_scope,leaf.expires_at::text;
END
$$;

COMMENT ON FUNCTION public.company_active_delegation_legacy_v18(UUID,TEXT,TEXT,BOOLEAN) IS
    'Resolves scoped grants for registered agents, bindings, and device-authorized human memberships; human grants are tools-only and valid only while their entire human authorization chain remains active.';
