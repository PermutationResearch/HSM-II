-- Beads outbox worker enrollment (hsm-r1bi).
--
-- The headless Beads outbox worker used to authenticate with the company's
-- bootstrap owner principal token, copied into a dotenv file. Nothing refreshed
-- it, so a revoked or expired token stopped Beads settlement silently.
--
-- This migration gives the worker its own identity:
--   * the host-held executor credential opens an enrollment request (the Rust
--     handler verifies it; this routine records a hashed one-time poll secret
--     and a short user code);
--   * a device-authorized owner/admin approves the request, which creates one
--     `beads-outbox-worker-*` agent (role worker, adapter_type
--     beads-outbox-worker) with NO delegations, so every guarded mutation
--     route refuses it, and deactivates any earlier outbox worker;
--   * the worker redeems the approval once for a short-lived access token and
--     a refresh token, both stored only as hashes. The refresh token is
--     registered in company_cli_refresh_credentials, which every bearer
--     authenticator already excludes;
--   * refresh is single-use rotation and keeps the enrollment's fixed refresh
--     expiry. Redeem and refresh both re-check that the approving membership is
--     still an active owner/admin with an active identity.
-- Revocation reuses existing mechanisms: deactivating the worker agent or
-- revoking its tokens stops refresh.

CREATE TABLE public.company_outbox_worker_enrollments (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    user_code TEXT NOT NULL,
    poll_secret_hash TEXT NOT NULL UNIQUE,
    host_label TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    requested_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    expires_at TIMESTAMPTZ NOT NULL,
    approved_by_membership_id UUID,
    approved_at TIMESTAMPTZ,
    agent_id UUID,
    redeemed_at TIMESTAMPTZ,
    CONSTRAINT company_outbox_worker_enrollments_code_chk
        CHECK (user_code ~ '^[A-HJ-NP-Z2-9]{4}-[A-HJ-NP-Z2-9]{4}$'),
    CONSTRAINT company_outbox_worker_enrollments_secret_chk
        CHECK (poll_secret_hash ~ '^[0-9a-f]{64}$'),
    CONSTRAINT company_outbox_worker_enrollments_label_chk
        CHECK (char_length(host_label) BETWEEN 1 AND 128 AND host_label !~ '[[:cntrl:]]'),
    CONSTRAINT company_outbox_worker_enrollments_status_chk
        CHECK (status IN ('pending','approved','redeemed','expired','superseded')),
    CONSTRAINT company_outbox_worker_enrollments_approval_chk
        CHECK (
            status NOT IN ('approved','redeemed')
            OR (approved_by_membership_id IS NOT NULL
                AND approved_at IS NOT NULL
                AND agent_id IS NOT NULL)
        ),
    CONSTRAINT company_outbox_worker_enrollments_redeem_chk
        CHECK (status <> 'redeemed' OR redeemed_at IS NOT NULL)
);

CREATE INDEX company_outbox_worker_enrollments_pending_idx
    ON public.company_outbox_worker_enrollments(company_id, requested_at DESC)
    WHERE status='pending';

ALTER TABLE public.company_outbox_worker_enrollments ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_outbox_worker_enrollments FORCE ROW LEVEL SECURITY;
CREATE POLICY company_outbox_worker_enrollments_tenant
    ON public.company_outbox_worker_enrollments
    USING (company_id=public.app_current_company_id())
    WITH CHECK (company_id=public.app_current_company_id());
REVOKE ALL ON public.company_outbox_worker_enrollments FROM PUBLIC;

-- An approver's standing, re-checked whenever the worker obtains credentials.
CREATE FUNCTION public.company_outbox_worker_approver_is_live(
    p_company_id UUID,
    p_membership_id UUID
) RETURNS BOOLEAN
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT EXISTS (
        SELECT 1
          FROM public.company_human_memberships membership
          JOIN public.human_identities identity
            ON identity.id=membership.human_identity_id AND identity.status='active'
         WHERE membership.company_id=p_company_id
           AND membership.id=p_membership_id
           AND membership.status='active'
           AND membership.role IN ('owner','admin')
    )
$$;
REVOKE ALL ON FUNCTION public.company_outbox_worker_approver_is_live(UUID,UUID) FROM PUBLIC;

-- Opened by the Rust executor lane after it has verified the host executor
-- credential. A new request supersedes any request still pending.
CREATE FUNCTION public.company_outbox_worker_enrollment_request(
    p_company_id UUID,
    p_poll_secret_hash TEXT,
    p_user_code TEXT,
    p_host_label TEXT,
    p_ttl_minutes INTEGER
) RETURNS TABLE(enrollment_id UUID, expires_at TEXT, superseded BIGINT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    new_id UUID;
    new_expires TIMESTAMPTZ;
    replaced BIGINT;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF p_ttl_minutes IS NULL OR p_ttl_minutes < 1 OR p_ttl_minutes > 60 THEN
        RAISE EXCEPTION 'outbox worker enrollment lifetime must be 1..60 minutes'
            USING ERRCODE='22023';
    END IF;
    -- One pending request per company: serialize openers on the company row.
    PERFORM 1 FROM public.companies company WHERE company.id=p_company_id FOR UPDATE;
    UPDATE public.company_outbox_worker_enrollments enrollment
       SET status='superseded'
     WHERE enrollment.company_id=p_company_id AND enrollment.status='pending';
    GET DIAGNOSTICS replaced = ROW_COUNT;
    new_expires := clock_timestamp()+make_interval(mins=>p_ttl_minutes);
    INSERT INTO public.company_outbox_worker_enrollments(
        company_id,user_code,poll_secret_hash,host_label,expires_at
    ) VALUES (
        p_company_id,p_user_code,p_poll_secret_hash,btrim(p_host_label),new_expires
    ) RETURNING id INTO new_id;
    RETURN QUERY SELECT new_id, new_expires::text, replaced;
END
$$;
REVOKE ALL ON FUNCTION public.company_outbox_worker_enrollment_request(UUID,TEXT,TEXT,TEXT,INTEGER) FROM PUBLIC;

-- Approval by a device-authorized owner/admin. The caller has verified the
-- device-signed request; this routine re-verifies the device authorization and
-- membership under row locks before creating the worker identity.
CREATE FUNCTION public.company_outbox_worker_enrollment_approve(
    p_company_id UUID,
    p_device_authorization_id UUID,
    p_enrollment_id UUID,
    p_user_code TEXT
) RETURNS TABLE(approver TEXT, agent_id UUID, principal TEXT, replaced_workers BIGINT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    approver_membership_id UUID;
    approver_name TEXT;
    enrollment RECORD;
    prior_workers UUID[];
    worker_id UUID;
    worker_name TEXT;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);

    SELECT membership.id INTO approver_membership_id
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
    approver_name := 'human-membership:'||approver_membership_id::text;

    SELECT * INTO enrollment
      FROM public.company_outbox_worker_enrollments candidate
     WHERE candidate.company_id=p_company_id AND candidate.id=p_enrollment_id
     FOR UPDATE;
    IF NOT FOUND OR enrollment.status<>'pending' THEN
        RAISE EXCEPTION 'outbox worker enrollment is not pending' USING ERRCODE='P0002';
    END IF;
    IF enrollment.expires_at<=clock_timestamp() THEN
        UPDATE public.company_outbox_worker_enrollments
           SET status='expired' WHERE id=enrollment.id;
        RAISE EXCEPTION 'outbox worker enrollment expired' USING ERRCODE='P0002';
    END IF;
    IF enrollment.user_code IS DISTINCT FROM upper(btrim(coalesce(p_user_code,''))) THEN
        RAISE EXCEPTION 'outbox worker enrollment code does not match' USING ERRCODE='22023';
    END IF;

    PERFORM set_config('hsm.agent_event_actor', approver_name, TRUE);

    -- One live worker per company: retire every earlier outbox worker.
    SELECT array_agg(agent.id ORDER BY agent.id) INTO prior_workers
      FROM public.company_agents agent
     WHERE agent.company_id=p_company_id
       AND agent.adapter_type='beads-outbox-worker'
       AND agent.status='active';
    IF prior_workers IS NOT NULL THEN
        PERFORM 1 FROM public.company_agents agent
         WHERE agent.company_id=p_company_id AND agent.id=ANY(prior_workers)
         ORDER BY agent.id FOR UPDATE;
        UPDATE public.company_principal_tokens token
           SET status='revoked', revoked_at=clock_timestamp(),
               revoked_by=approver_name, revocation_reason='outbox_worker_replaced'
         WHERE token.company_id=p_company_id
           AND token.status='active'
           AND token.principal_kind='company_agent'
           AND token.principal_id=ANY(prior_workers);
        UPDATE public.company_agents agent
           SET status='inactive', updated_at=clock_timestamp()
         WHERE agent.company_id=p_company_id AND agent.id=ANY(prior_workers);
    END IF;

    worker_name := 'beads-outbox-worker-'||substr(md5(gen_random_uuid()::text),1,20);
    INSERT INTO public.company_agents(
        company_id,name,role,title,capabilities,adapter_type,adapter_config,status
    ) VALUES (
        p_company_id,worker_name,'worker','Beads outbox worker','beads_outbox',
        'beads-outbox-worker',
        jsonb_build_object(
            'approved_by',approver_name,
            'approved_by_membership_id',approver_membership_id::text,
            'device_authorization_id',p_device_authorization_id::text,
            'enrollment_id',enrollment.id::text,
            'host_label',enrollment.host_label
        ),
        'active'
    ) RETURNING public.company_agents.id INTO worker_id;

    UPDATE public.company_outbox_worker_enrollments
       SET status='approved', approved_by_membership_id=approver_membership_id,
           approved_at=clock_timestamp(), agent_id=worker_id
     WHERE id=enrollment.id;

    RETURN QUERY SELECT approver_name, worker_id, worker_name,
        coalesce(cardinality(prior_workers),0)::BIGINT;
END
$$;
REVOKE ALL ON FUNCTION public.company_outbox_worker_enrollment_approve(UUID,UUID,UUID,TEXT) FROM PUBLIC;

-- Issues one access token and registers one refresh token for a worker. The
-- refresh expiry is the caller's; the access expiry never outlives it.
CREATE FUNCTION public.company_outbox_worker_issue_pair(
    p_company_id UUID,
    p_worker_id UUID,
    p_worker_name TEXT,
    p_issuer TEXT,
    p_access_hash TEXT,
    p_refresh_hash TEXT,
    p_access_minutes INTEGER,
    p_refresh_expires_at TIMESTAMPTZ
) RETURNS TABLE(access_token_id UUID, access_expires_at TEXT, refresh_expires_at TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    access_id UUID;
    access_expires TIMESTAMPTZ;
    refresh_id UUID;
BEGIN
    IF p_access_hash IS NULL OR p_access_hash !~ '^[0-9a-f]{64}$'
       OR p_refresh_hash IS NULL OR p_refresh_hash !~ '^[0-9a-f]{64}$'
       OR p_access_hash=p_refresh_hash THEN
        RAISE EXCEPTION 'invalid outbox worker credential hash' USING ERRCODE='22023';
    END IF;
    IF p_access_minutes IS NULL OR p_access_minutes < 1 OR p_access_minutes > 60 THEN
        RAISE EXCEPTION 'outbox worker access lifetime must be 1..60 minutes'
            USING ERRCODE='22023';
    END IF;
    IF p_refresh_expires_at IS NULL OR p_refresh_expires_at<=clock_timestamp() THEN
        RAISE EXCEPTION 'outbox worker refresh credential has expired' USING ERRCODE='42501';
    END IF;
    access_expires := LEAST(clock_timestamp()+make_interval(mins=>p_access_minutes),
                            p_refresh_expires_at);
    INSERT INTO public.company_principal_tokens(
        company_id,principal,token_hash,status,expires_at,created_by,principal_kind,principal_id
    ) VALUES (
        p_company_id,p_worker_name,p_access_hash,'active',access_expires,
        p_issuer,'company_agent',p_worker_id
    ) RETURNING public.company_principal_tokens.id INTO access_id;
    INSERT INTO public.company_principal_tokens(
        company_id,principal,token_hash,status,expires_at,created_by,principal_kind,principal_id
    ) VALUES (
        p_company_id,p_worker_name,p_refresh_hash,'active',p_refresh_expires_at,
        p_issuer,'company_agent',p_worker_id
    ) RETURNING public.company_principal_tokens.id INTO refresh_id;
    -- Registering the refresh token's purpose removes it from every bearer
    -- authenticator (company_authenticate_principal_token and friends).
    INSERT INTO public.company_cli_refresh_credentials(token_id,company_id)
    VALUES (refresh_id,p_company_id);
    RETURN QUERY SELECT access_id, access_expires::text, p_refresh_expires_at::text;
END
$$;
REVOKE ALL ON FUNCTION public.company_outbox_worker_issue_pair(UUID,UUID,TEXT,TEXT,TEXT,TEXT,INTEGER,TIMESTAMPTZ) FROM PUBLIC;

-- Redeemed once by the worker that holds the poll secret. Returns the
-- enrollment state; credentials are issued only on the approved -> redeemed
-- transition.
CREATE FUNCTION public.company_outbox_worker_enrollment_redeem(
    p_company_id UUID,
    p_poll_secret_hash TEXT,
    p_access_hash TEXT,
    p_refresh_hash TEXT,
    p_access_minutes INTEGER,
    p_refresh_days INTEGER
) RETURNS TABLE(
    status TEXT,
    principal TEXT,
    agent_id UUID,
    access_token_id UUID,
    access_expires_at TEXT,
    refresh_expires_at TEXT
)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    enrollment RECORD;
    worker RECORD;
    issued RECORD;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF p_refresh_days IS NULL OR p_refresh_days < 1 OR p_refresh_days > 90 THEN
        RAISE EXCEPTION 'outbox worker refresh lifetime must be 1..90 days' USING ERRCODE='22023';
    END IF;
    SELECT * INTO enrollment
      FROM public.company_outbox_worker_enrollments candidate
     WHERE candidate.company_id=p_company_id AND candidate.poll_secret_hash=p_poll_secret_hash
     FOR UPDATE;
    IF NOT FOUND THEN
        RETURN QUERY SELECT 'unknown'::text,NULL::text,NULL::uuid,NULL::uuid,NULL::text,NULL::text;
        RETURN;
    END IF;
    IF enrollment.status='pending' AND enrollment.expires_at<=clock_timestamp() THEN
        UPDATE public.company_outbox_worker_enrollments SET status='expired' WHERE id=enrollment.id;
        enrollment.status := 'expired';
    END IF;
    IF enrollment.status<>'approved' THEN
        RETURN QUERY SELECT enrollment.status,NULL::text,NULL::uuid,NULL::uuid,NULL::text,NULL::text;
        RETURN;
    END IF;

    SELECT agent.id, agent.name INTO worker
      FROM public.company_agents agent
     WHERE agent.company_id=p_company_id AND agent.id=enrollment.agent_id
       AND agent.status='active' AND agent.role='worker'
       AND agent.adapter_type='beads-outbox-worker'
     FOR UPDATE;
    IF NOT FOUND
       OR NOT public.company_outbox_worker_approver_is_live(
           p_company_id, enrollment.approved_by_membership_id) THEN
        RAISE EXCEPTION 'approved outbox worker is no longer authorized' USING ERRCODE='42501';
    END IF;

    SELECT * INTO issued FROM public.company_outbox_worker_issue_pair(
        p_company_id, worker.id, worker.name,
        'human-membership:'||enrollment.approved_by_membership_id::text,
        p_access_hash, p_refresh_hash, p_access_minutes,
        clock_timestamp()+make_interval(days=>p_refresh_days));
    UPDATE public.company_outbox_worker_enrollments
       SET status='redeemed', redeemed_at=clock_timestamp()
     WHERE id=enrollment.id;
    -- 'issued' marks this call's redemption; a later call sees 'redeemed'.
    RETURN QUERY SELECT 'issued'::text, worker.name, worker.id, issued.access_token_id,
        issued.access_expires_at, issued.refresh_expires_at;
END
$$;
REVOKE ALL ON FUNCTION public.company_outbox_worker_enrollment_redeem(UUID,TEXT,TEXT,TEXT,INTEGER,INTEGER) FROM PUBLIC;

-- Single-use rotation: the presented refresh token and every live access token
-- of the worker are revoked, and a new pair keeps the original refresh expiry.
CREATE FUNCTION public.company_outbox_worker_refresh(
    p_company_id UUID,
    p_refresh_hash TEXT,
    p_new_access_hash TEXT,
    p_new_refresh_hash TEXT,
    p_access_minutes INTEGER
) RETURNS TABLE(
    principal TEXT,
    agent_id UUID,
    access_token_id UUID,
    access_expires_at TEXT,
    refresh_expires_at TEXT
)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    presented RECORD;
    issued RECORD;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF p_refresh_hash IS NULL OR p_refresh_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'outbox worker refresh credential is not active' USING ERRCODE='42501';
    END IF;
    SELECT token.id AS token_id, token.expires_at, agent.id AS worker_id, agent.name AS worker_name,
           (agent.adapter_config->>'approved_by_membership_id')::uuid AS approver_id
      INTO presented
      FROM public.company_principal_tokens token
      JOIN public.company_cli_refresh_credentials purpose
        ON purpose.token_id=token.id AND purpose.company_id=token.company_id
      JOIN public.company_agents agent
        ON agent.company_id=token.company_id AND agent.id=token.principal_id
     WHERE token.company_id=p_company_id
       AND token.token_hash=p_refresh_hash
       AND token.principal_kind='company_agent'
       AND token.status='active'
       AND token.expires_at>clock_timestamp()
       AND agent.status='active'
       AND agent.role='worker'
       AND agent.adapter_type='beads-outbox-worker'
     FOR UPDATE OF token, agent;
    IF NOT FOUND
       OR NOT public.company_outbox_worker_approver_is_live(p_company_id, presented.approver_id) THEN
        RAISE EXCEPTION 'outbox worker refresh credential is not active' USING ERRCODE='42501';
    END IF;
    UPDATE public.company_principal_tokens token
       SET status='revoked', revoked_at=clock_timestamp(), revoked_by=presented.worker_name,
           revocation_reason=CASE WHEN token.id=presented.token_id
                                  THEN 'outbox_worker_refresh_rotated'
                                  ELSE 'outbox_worker_access_replaced' END
     WHERE token.company_id=p_company_id
       AND token.status='active'
       AND token.principal_kind='company_agent'
       AND token.principal_id=presented.worker_id;
    SELECT * INTO issued FROM public.company_outbox_worker_issue_pair(
        p_company_id, presented.worker_id, presented.worker_name, presented.worker_name,
        p_new_access_hash, p_new_refresh_hash, p_access_minutes, presented.expires_at);
    RETURN QUERY SELECT presented.worker_name, presented.worker_id, issued.access_token_id,
        issued.access_expires_at, issued.refresh_expires_at;
END
$$;
REVOKE ALL ON FUNCTION public.company_outbox_worker_refresh(UUID,TEXT,TEXT,TEXT,INTEGER) FROM PUBLIC;

COMMENT ON TABLE public.company_outbox_worker_enrollments IS
    'Beads outbox worker enrollment requests (hsm-r1bi): opened with the host executor credential, approved by a device-authorized owner/admin, redeemed once for a hashed access/refresh pair.';

DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT ON public.company_outbox_worker_enrollments TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_outbox_worker_enrollment_request(UUID,TEXT,TEXT,TEXT,INTEGER)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_outbox_worker_enrollment_approve(UUID,UUID,UUID,TEXT)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_outbox_worker_enrollment_redeem(UUID,TEXT,TEXT,TEXT,INTEGER,INTEGER)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_outbox_worker_refresh(UUID,TEXT,TEXT,TEXT,INTEGER)
            TO hsm_company_runtime;
    END IF;
END
$do$;
