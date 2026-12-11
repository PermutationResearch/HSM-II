-- Explicit rollback of ONLY migration 20261013010000; NEVER executed by preparation.
-- Stop the runtime before a separately reviewed rollback. Prefer a forward repair.
-- Refuses if newer migrations, changed definitions/ACL/owners, or any active
-- human_desktop_agent assignment delegation exists. It does not revoke grants,
-- modify people/devices/workers/tokens/tasks, or remove other migration records.
\set ON_ERROR_STOP on
BEGIN;
SET LOCAL ROLE hsm_company_migration_owner;
SET LOCAL lock_timeout='5s';
SET LOCAL statement_timeout='120s';
-- Prevent an RLS-hidden zero from making the delegation safety guard pass.
-- If this owner cannot inspect all rows, Postgres refuses instead of hiding them.
SET LOCAL row_security=off;
SELECT pg_advisory_xact_lock(2568978472073976946);
LOCK TABLE public._sqlx_migrations IN ACCESS EXCLUSIVE MODE;
LOCK TABLE public.company_delegations IN ACCESS EXCLUSIVE MODE;
DO $rollback_guard$
BEGIN
 IF current_user <> 'hsm_company_migration_owner'
    OR EXISTS(SELECT 1 FROM public._sqlx_migrations WHERE NOT success)
    OR (SELECT max(version) FROM public._sqlx_migrations WHERE success) IS DISTINCT FROM 20261013010000
    OR (SELECT encode(checksum,'hex') FROM public._sqlx_migrations WHERE version=20261013010000 AND success) IS DISTINCT FROM '04bf2488944be01a08357095e32dea2855ed0a4bd27ef57e2a9d86577c8cadf6e8e5e12a9d23874f625ad6f243c40665'
    OR (SELECT encode(checksum,'hex') FROM public._sqlx_migrations WHERE version=20261006210000 AND success) IS DISTINCT FROM '54f01692cc0d2ab4c1cdddf196850f589f6c7664fbc0a7bee490b90f6e9c2ed127c064e6645c883e935d6af4fd3a2266'
    OR (SELECT md5(pg_get_constraintdef(oid)) FROM pg_constraint WHERE conrelid='public.company_delegations'::regclass AND conname='company_delegations_active_identity_chk') IS DISTINCT FROM '875cba7ffce55453cd691c23773259cc'
    OR md5(pg_get_functiondef(to_regprocedure('public.company_human_desktop_delegation_root_is_live(uuid,uuid)'))) IS DISTINCT FROM '42569eee1c3bdd2ab4e66ffd442f3c93'
    OR (SELECT proacl::text FROM pg_proc WHERE oid=to_regprocedure('public.company_human_desktop_delegation_root_is_live(uuid,uuid)')) IS DISTINCT FROM '{hsm_company_migration_owner=X/hsm_company_migration_owner,hsm_company_runtime=X/hsm_company_migration_owner}'
    OR (SELECT pg_get_userbyid(proowner) FROM pg_proc WHERE oid=to_regprocedure('public.company_human_desktop_delegation_root_is_live(uuid,uuid)')) IS DISTINCT FROM 'hsm_company_migration_owner'
    OR obj_description(to_regprocedure('public.company_human_desktop_delegation_root_is_live(uuid,uuid)'),'pg_proc') IS DISTINCT FROM NULL
    OR md5(pg_get_functiondef(to_regprocedure('public.company_human_desktop_agent_token_issue(uuid,uuid,text,bigint)'))) IS DISTINCT FROM '1b0f5a5aba6e1e4a410a84164adbe7c0'
    OR (SELECT proacl::text FROM pg_proc WHERE oid=to_regprocedure('public.company_human_desktop_agent_token_issue(uuid,uuid,text,bigint)')) IS DISTINCT FROM '{hsm_company_migration_owner=X/hsm_company_migration_owner,hsm_company_runtime=X/hsm_company_migration_owner}'
    OR (SELECT pg_get_userbyid(proowner) FROM pg_proc WHERE oid=to_regprocedure('public.company_human_desktop_agent_token_issue(uuid,uuid,text,bigint)')) IS DISTINCT FROM 'hsm_company_migration_owner'
    OR obj_description(to_regprocedure('public.company_human_desktop_agent_token_issue(uuid,uuid,text,bigint)'),'pg_proc') IS DISTINCT FROM 'Sole writer of human-rooted desktop delegations: for a device-authorized owner/admin human membership, finds or creates the device authorization''s zeron-desktop-* worker, keeps one live company_os:tasks and one live company_os:assignments delegation, and issues a hashed access token of at most 60 minutes. Never lapses CLI sessions.'
    OR md5(pg_get_functiondef(to_regprocedure('public.company_desktop_agent_assignment_root_is_live(uuid,uuid)'))) IS DISTINCT FROM 'b36ba892e9cc06fba895368223fbe5c6'
    OR (SELECT proacl::text FROM pg_proc WHERE oid=to_regprocedure('public.company_desktop_agent_assignment_root_is_live(uuid,uuid)')) IS DISTINCT FROM '{hsm_company_migration_owner=X/hsm_company_migration_owner,hsm_company_runtime=X/hsm_company_migration_owner}'
    OR (SELECT pg_get_userbyid(proowner) FROM pg_proc WHERE oid=to_regprocedure('public.company_desktop_agent_assignment_root_is_live(uuid,uuid)')) IS DISTINCT FROM 'hsm_company_migration_owner'
    OR obj_description(to_regprocedure('public.company_desktop_agent_assignment_root_is_live(uuid,uuid)'),'pg_proc') IS DISTINCT FROM NULL
 THEN RAISE EXCEPTION 'rollback baseline differs from the reviewed target migration';
 END IF;
 IF EXISTS(SELECT 1 FROM public.company_delegations WHERE status='active' AND action_scope='company_os:assignments' AND metadata->>'grant_source'='human_desktop_agent')
 THEN RAISE EXCEPTION 'rollback refused: active desktop assignment authority exists; no authority was revoked';
 END IF;
END
$rollback_guard$;

CREATE OR REPLACE FUNCTION public.company_human_desktop_delegation_root_is_live(p_company_id uuid, p_delegation_id uuid)
 RETURNS boolean
 LANGUAGE sql
 STABLE SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'public'
AS $function$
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
$function$

COMMENT ON FUNCTION public.company_human_desktop_delegation_root_is_live(uuid,uuid) IS NULL;

CREATE OR REPLACE FUNCTION public.company_human_desktop_agent_token_issue(p_company_id uuid, p_device_authorization_id uuid, p_token_hash text, p_expires_minutes bigint)
 RETURNS TABLE(grantor text, agent_id uuid, principal text, delegation_id uuid, token_id uuid, expires_at text, created_agent boolean)
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'public'
AS $function$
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
$function$

COMMENT ON FUNCTION public.company_human_desktop_agent_token_issue(uuid,uuid,text,bigint) IS 'Sole writer of human-rooted desktop delegations: for a device-authorized owner/admin human membership, finds or creates the device authorization''s zeron-desktop-* worker, keeps one live company_os:tasks delegation, and issues a hashed access token of at most 60 minutes. Never lapses CLI sessions.';

ALTER TABLE public.company_delegations DROP CONSTRAINT company_delegations_active_identity_chk;
ALTER TABLE public.company_delegations ADD CONSTRAINT company_delegations_active_identity_chk CHECK (((status <> 'active'::text) OR ((grantor_id IS NOT NULL) AND (grantee_id IS NOT NULL) AND (expires_at IS NOT NULL) AND (((grantor_kind = ANY (ARRAY['company_agent'::text, 'agent_binding'::text])) AND ((grantee_kind = ANY (ARRAY['company_agent'::text, 'agent_binding'::text])) OR ((grantee_kind = 'human_membership'::text) AND (grantor_kind = 'company_agent'::text) AND (action_scope = 'company_os:tools'::text) AND (parent_delegation_id IS NULL) AND (redelegable = false)))) OR ((grantor_kind = 'human_membership'::text) AND (NOT (grantee_kind IS DISTINCT FROM 'company_agent'::text)) AND (parent_delegation_id IS NULL) AND (NOT (depth IS DISTINCT FROM 0)) AND (redelegable IS FALSE) AND (((COALESCE((metadata ->> 'grant_source'::text), ''::text) = 'human_cli_session'::text) AND (COALESCE(action_scope, ''::text) = ANY (ARRAY['company_os:tasks'::text, 'company_os:memory'::text, 'company_os:customers'::text, 'company_os:connectors'::text, 'company_os:tools'::text, 'company_os:workspace_files'::text, 'company_os:validation'::text]))) OR ((COALESCE((metadata ->> 'grant_source'::text), ''::text) = 'human_desktop_agent'::text) AND (COALESCE(action_scope, ''::text) = 'company_os:tasks'::text))))))));
DROP FUNCTION public.company_desktop_agent_assignment_root_is_live(uuid,uuid) RESTRICT;
DELETE FROM public._sqlx_migrations WHERE version=20261013010000 AND success AND checksum=decode('04bf2488944be01a08357095e32dea2855ed0a4bd27ef57e2a9d86577c8cadf6e8e5e12a9d23874f625ad6f243c40665','hex');
DO $rollback_postcondition$
BEGIN
 IF EXISTS(SELECT 1 FROM public._sqlx_migrations WHERE version=20261013010000)
    OR (SELECT max(version) FROM public._sqlx_migrations WHERE success) IS DISTINCT FROM 20261006210000
    OR to_regprocedure('public.company_desktop_agent_assignment_root_is_live(uuid,uuid)') IS NOT NULL
    OR (SELECT md5(pg_get_constraintdef(oid)) FROM pg_constraint WHERE conrelid='public.company_delegations'::regclass AND conname='company_delegations_active_identity_chk') IS DISTINCT FROM '1c50139d01f12bb399ef46450c367d8e'
    OR md5(pg_get_functiondef(to_regprocedure('public.company_human_desktop_delegation_root_is_live(uuid,uuid)'))) IS DISTINCT FROM '880586066b76830cff2650ce21fcc56b'
    OR (SELECT proacl::text FROM pg_proc WHERE oid=to_regprocedure('public.company_human_desktop_delegation_root_is_live(uuid,uuid)')) IS DISTINCT FROM '{hsm_company_migration_owner=X/hsm_company_migration_owner,hsm_company_runtime=X/hsm_company_migration_owner}'
    OR obj_description(to_regprocedure('public.company_human_desktop_delegation_root_is_live(uuid,uuid)'),'pg_proc') IS DISTINCT FROM NULL
    OR md5(pg_get_functiondef(to_regprocedure('public.company_human_desktop_agent_token_issue(uuid,uuid,text,bigint)'))) IS DISTINCT FROM 'b32d508f5fdac9dc026aaff2a64f64c2'
    OR (SELECT proacl::text FROM pg_proc WHERE oid=to_regprocedure('public.company_human_desktop_agent_token_issue(uuid,uuid,text,bigint)')) IS DISTINCT FROM '{hsm_company_migration_owner=X/hsm_company_migration_owner,hsm_company_runtime=X/hsm_company_migration_owner}'
    OR obj_description(to_regprocedure('public.company_human_desktop_agent_token_issue(uuid,uuid,text,bigint)'),'pg_proc') IS DISTINCT FROM 'Sole writer of human-rooted desktop delegations: for a device-authorized owner/admin human membership, finds or creates the device authorization''s zeron-desktop-* worker, keeps one live company_os:tasks delegation, and issues a hashed access token of at most 60 minutes. Never lapses CLI sessions.'
 THEN RAISE EXCEPTION 'rollback postcondition failed; transaction refused';
 END IF;
END
$rollback_postcondition$;
COMMIT;
