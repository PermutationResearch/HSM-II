-- A verified email link is a one-time host credential, not a browser session.
-- The email token and the polling secret are independent 256-bit values. Only
-- their hashes enter this table. Every valid email receives the same pending
-- intent and delivery path. A verified identity is created only after the
-- one-time link is redeemed; legacy name-only identities are not merged by name.
CREATE TABLE public.company_email_signin_intents (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    email_digest TEXT NOT NULL CHECK (email_digest ~ '^[0-9a-f]{64}$'),
    normalized_email TEXT NOT NULL CHECK (normalized_email=lower(btrim(normalized_email))),
    identity_id UUID REFERENCES public.human_identities(id) ON DELETE SET NULL,
    created_identity BOOLEAN NOT NULL DEFAULT FALSE,
    email_token_hash TEXT NOT NULL UNIQUE CHECK (email_token_hash ~ '^[0-9a-f]{64}$'),
    client_secret_hash TEXT NOT NULL UNIQUE CHECK (client_secret_hash ~ '^[0-9a-f]{64}$'),
    state TEXT NOT NULL DEFAULT 'pending'
        CHECK (state IN ('pending','verified','completed','cancelled')),
    delivery_state TEXT NOT NULL
        CHECK (delivery_state IN ('prepared','submitted','failed')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    expires_at TIMESTAMPTZ NOT NULL,
    submitted_at TIMESTAMPTZ,
    verified_at TIMESTAMPTZ,
    completed_at TIMESTAMPTZ,
    verify_refusal_recorded_at TIMESTAMPTZ,
    completion_refusal_recorded_at TIMESTAMPTZ,
    device_id UUID REFERENCES public.human_devices(id) ON DELETE SET NULL,
    CHECK ((verified_at IS NOT NULL) = (state IN ('verified','completed'))),
    CHECK ((completed_at IS NOT NULL) = (state='completed')),
    CHECK ((submitted_at IS NOT NULL) = (delivery_state='submitted')),
    CHECK (state <> 'completed' OR delivery_state='submitted'),
    CHECK (state <> 'verified' OR delivery_state='submitted')
);
-- A BFF cookie carries the raw secret; PostgreSQL holds only its hash. A
-- device UUID by itself grants nothing, and validation rechecks live identity.
CREATE TABLE public.human_device_sessions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    human_identity_id UUID NOT NULL REFERENCES public.human_identities(id) ON DELETE CASCADE,
    device_id UUID NOT NULL REFERENCES public.human_devices(id) ON DELETE CASCADE,
    secret_hash TEXT NOT NULL UNIQUE CHECK (secret_hash ~ '^[0-9a-f]{64}$'),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    expires_at TIMESTAMPTZ NOT NULL,
    revoked_at TIMESTAMPTZ,
    CHECK (expires_at>created_at)
);
-- Email ownership authorizes a fresh device for already-active memberships.
-- It never reactivates a revoked device authorization.
ALTER TABLE public.company_device_authorizations
    DROP CONSTRAINT company_device_authorizations_approval_source_check;
ALTER TABLE public.company_device_authorizations
    ADD CONSTRAINT company_device_authorizations_approval_source_check
    CHECK (approval_source IN ('owner_approval','invitation','owner_recovery','email_signin'));

CREATE INDEX human_device_sessions_device_idx
    ON public.human_device_sessions(device_id,expires_at);

CREATE INDEX company_email_signin_expiry_idx
    ON public.company_email_signin_intents(expires_at);
CREATE INDEX company_email_signin_capacity_idx
    ON public.company_email_signin_intents(email_digest,expires_at)
    WHERE state IN ('pending','verified');

CREATE FUNCTION public.company_email_signin_start(
    p_email TEXT,p_email_digest TEXT,p_email_token_hash TEXT,p_client_secret_hash TEXT
) RETURNS TABLE(request_id UUID, expires_at TEXT, should_send BOOLEAN)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE v_id UUID; v_expires TIMESTAMPTZ; v_now TIMESTAMPTZ := clock_timestamp();
BEGIN
    IF p_email IS NULL OR length(p_email)>254
       OR p_email <> lower(btrim(p_email))
       OR p_email !~ '^[^[:space:]@]+@[^[:space:]@]+\.[^[:space:]@]+$'
       OR p_email_digest IS DISTINCT FROM
          encode(sha256(convert_to(p_email,'UTF8')),'hex')
       OR p_email_token_hash IS NULL OR p_email_token_hash !~ '^[0-9a-f]{64}$'
       OR p_client_secret_hash IS NULL OR p_client_secret_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'invalid email sign-in request' USING ERRCODE='22023';
    END IF;
    PERFORM pg_advisory_xact_lock(hashtext('hsm.email_signin_capacity'));
    DELETE FROM public.company_email_signin_intents
     WHERE id IN (
        SELECT id FROM public.company_email_signin_intents
         WHERE expires_at < v_now-interval '1 day'
         ORDER BY expires_at LIMIT 100
     );
    IF (SELECT count(*) FROM (
        SELECT 1 FROM public.company_email_signin_intents
         WHERE expires_at>v_now AND state IN ('pending','verified') LIMIT 10001
    ) active) >= 10000 THEN
        RAISE EXCEPTION 'email sign-in capacity reached' USING ERRCODE='54000';
    END IF;
    IF (SELECT count(*) FROM (
        SELECT 1 FROM public.company_email_signin_intents
         WHERE email_digest=p_email_digest AND expires_at>v_now
           AND state IN ('pending','verified') LIMIT 4
    ) same_email) >= 3 THEN
        RAISE EXCEPTION 'email sign-in address capacity reached' USING ERRCODE='54000';
    END IF;
    v_expires := v_now+interval '10 minutes';
    INSERT INTO public.company_email_signin_intents(
        email_digest,normalized_email,email_token_hash,client_secret_hash,
        delivery_state,created_at,expires_at
    ) VALUES (
        p_email_digest,p_email,p_email_token_hash,p_client_secret_hash,
        'prepared',v_now,v_expires
    ) RETURNING id INTO v_id;
    INSERT INTO public.human_access_events(
        action,reason_code,subject_type,subject_id
    ) VALUES (
        'email_signin_started','request_received','email_signin_intent',v_id::TEXT
    );
    RETURN QUERY SELECT v_id,v_expires::TEXT,TRUE;
END $$;

CREATE FUNCTION public.company_email_signin_delivery_set(
    p_id UUID,p_client_secret_hash TEXT,p_submitted BOOLEAN
) RETURNS BOOLEAN
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE v_id UUID;
BEGIN
    UPDATE public.company_email_signin_intents
       SET delivery_state=CASE WHEN p_submitted THEN 'submitted' ELSE 'failed' END,
           submitted_at=CASE WHEN p_submitted THEN clock_timestamp() ELSE NULL END,
           state='pending'
     WHERE id=p_id AND client_secret_hash=p_client_secret_hash
       AND delivery_state='prepared' AND state='pending'
       AND expires_at>clock_timestamp()
     RETURNING id INTO v_id;
    IF v_id IS NULL THEN RETURN FALSE; END IF;
    INSERT INTO public.human_access_events(
        action,reason_code,subject_type,subject_id
    ) VALUES (
        CASE WHEN p_submitted THEN 'email_signin_link_submitted'
             ELSE 'email_signin_delivery_failed' END,
        CASE WHEN p_submitted THEN 'provider_accepted'
             ELSE 'provider_submission_failed' END,
        'email_signin_intent',p_id::TEXT
    );
    RETURN TRUE;
END $$;

CREATE FUNCTION public.company_email_signin_verify(p_email_token_hash TEXT)
RETURNS BOOLEAN
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE v_id UUID; v_identity UUID; v_email TEXT; v_digest TEXT;
        v_identity_status TEXT; v_created BOOLEAN := FALSE;
BEGIN
    SELECT intent.id,intent.normalized_email,intent.email_digest
      INTO v_id,v_email,v_digest
      FROM public.company_email_signin_intents intent
     WHERE intent.email_token_hash=p_email_token_hash
       AND intent.state='pending' AND intent.delivery_state='submitted'
       AND intent.expires_at>clock_timestamp()
     FOR UPDATE OF intent;
    IF v_id IS NOT NULL THEN
        -- Two links to one address cannot create two verified identities.
        PERFORM pg_advisory_xact_lock(hashtext(v_digest));
        SELECT identity.id,identity.status INTO v_identity,v_identity_status
          FROM public.human_identities identity
         WHERE identity.normalized_email=v_email
           AND identity.email_verified_at IS NOT NULL
         FOR UPDATE OF identity;
        IF v_identity IS NOT NULL AND v_identity_status<>'active' THEN
            UPDATE public.company_email_signin_intents SET state='cancelled'
             WHERE id=v_id;
            INSERT INTO public.human_access_events(
                human_identity_id,action,reason_code,subject_type,subject_id
            ) VALUES (
                v_identity,'email_signin_link_refused','identity_inactive',
                'email_signin_intent',v_id::TEXT
            );
            RETURN FALSE;
        END IF;
        IF v_identity IS NULL THEN
            -- Legacy name-only identities remain separate. An email address
            -- is bound only after this link is redeemed, never by name match.
            INSERT INTO public.human_identities(
                display_name,normalized_email,email_verified_at
            ) VALUES ('New member',v_email,clock_timestamp())
            RETURNING id INTO v_identity;
            v_created := TRUE;
            INSERT INTO public.human_access_events(
                human_identity_id,action,reason_code,subject_type,subject_id
            ) VALUES (
                v_identity,'email_identity_created','verified_email_link',
                'human_identity',v_identity::TEXT
            );
        END IF;
        UPDATE public.company_email_signin_intents
           SET identity_id=v_identity,created_identity=v_created,
               state='verified',verified_at=clock_timestamp()
         WHERE id=v_id;
        INSERT INTO public.human_access_events(
            human_identity_id,action,reason_code,subject_type,subject_id
        ) VALUES (
            v_identity,'email_signin_link_verified','valid_one_time_link',
            'email_signin_intent',v_id::TEXT
        );
        RETURN TRUE;
    END IF;
    -- A known replay/expired link gets one refusal receipt. An arbitrary
    -- unknown token cannot cause unbounded anonymous receipt writes.
    UPDATE public.company_email_signin_intents
       SET verify_refusal_recorded_at=clock_timestamp()
     WHERE email_token_hash=p_email_token_hash
       AND verify_refusal_recorded_at IS NULL
     RETURNING id,identity_id INTO v_id,v_identity;
    IF v_id IS NOT NULL THEN
        INSERT INTO public.human_access_events(
            human_identity_id,action,reason_code,subject_type,subject_id
        ) VALUES (
            v_identity,'email_signin_link_refused','expired_or_replayed',
            'email_signin_intent',v_id::TEXT
        );
    END IF;
    RETURN FALSE;
END $$;

CREATE FUNCTION public.company_email_signin_status(
    p_id UUID,p_client_secret_hash TEXT
) RETURNS TEXT
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE found_state TEXT;
BEGIN
    SELECT CASE WHEN intent.expires_at<=clock_timestamp()
                     OR intent.state IN ('cancelled','completed')
                THEN 'expired' ELSE intent.state END
      INTO found_state
      FROM public.company_email_signin_intents intent
     WHERE intent.id=p_id AND intent.client_secret_hash=p_client_secret_hash;
    RETURN coalesce(found_state,'expired');
END $$;

CREATE FUNCTION public.company_email_signin_complete(
    p_id UUID,p_client_secret_hash TEXT,p_display_name TEXT,p_device_name TEXT,
    p_public_key_base64 TEXT,p_key_thumbprint TEXT,p_session_hash TEXT
) RETURNS TABLE(identity_id UUID,identity_display_name TEXT,device_id UUID,device_display_name TEXT,session_expires_at TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE v_identity_id UUID; v_identity_name TEXT; v_device_id UUID; v_session_id UUID;
        v_session_expires TIMESTAMPTZ; v_created_identity BOOLEAN;
        v_membership RECORD; v_authorization_id UUID; v_membership_count INTEGER := 0;
BEGIN
    IF p_display_name IS NULL OR length(btrim(p_display_name)) NOT BETWEEN 1 AND 160
       OR p_device_name IS NULL OR length(btrim(p_device_name)) NOT BETWEEN 1 AND 160
       OR p_public_key_base64 IS NULL
       OR p_public_key_base64 !~ '^[A-Za-z0-9+/]{43}=$'
       OR octet_length(decode(p_public_key_base64,'base64'))<>32
       OR p_key_thumbprint IS DISTINCT FROM
          encode(sha256(decode(p_public_key_base64,'base64')),'hex')
       OR p_session_hash IS NULL OR p_session_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'invalid email sign-in device' USING ERRCODE='22023';
    END IF;
    SELECT intent.identity_id,identity.display_name,intent.created_identity
      INTO v_identity_id,v_identity_name,v_created_identity
      FROM public.company_email_signin_intents intent
      JOIN public.human_identities identity ON identity.id=intent.identity_id
     WHERE intent.id=p_id AND intent.client_secret_hash=p_client_secret_hash
       AND intent.state='verified' AND intent.delivery_state='submitted'
       AND intent.expires_at>clock_timestamp()
       AND identity.status='active' AND identity.email_verified_at IS NOT NULL
     FOR UPDATE OF intent,identity;
    IF v_identity_id IS NULL THEN
        UPDATE public.company_email_signin_intents
           SET completion_refusal_recorded_at=clock_timestamp()
         WHERE id=p_id AND client_secret_hash=p_client_secret_hash
           AND completion_refusal_recorded_at IS NULL
         RETURNING identity_id INTO v_identity_id;
        IF FOUND THEN
            INSERT INTO public.human_access_events(
                human_identity_id,action,reason_code,subject_type,subject_id
            ) VALUES (
                v_identity_id,'email_signin_completion_refused','link_not_verified',
                'email_signin_intent',p_id::TEXT
            );
        END IF;
        RETURN;
    END IF;
    -- The supplied name completes a just-created identity. Existing verified
    -- identities retain their established profile on each subsequent sign-in.
    IF v_created_identity THEN
        UPDATE public.human_identities
           SET display_name=btrim(p_display_name),updated_at=clock_timestamp()
         WHERE id=v_identity_id
         RETURNING display_name INTO v_identity_name;
        INSERT INTO public.human_access_events(
            human_identity_id,action,reason_code,subject_type,subject_id
        ) VALUES (
            v_identity_id,'email_identity_profile_completed','verified_email_link',
            'human_identity',v_identity_id::TEXT
        );
    END IF;
    INSERT INTO public.human_devices(
        human_identity_id,display_name,public_key_base64,key_thumbprint
    ) VALUES (
        v_identity_id,btrim(p_device_name),p_public_key_base64,p_key_thumbprint
    ) RETURNING id INTO v_device_id;
    -- A fresh key creates a fresh device. Existing revoked authorizations are
    -- never updated or revived. Lock each membership while issuing its grant.
    FOR v_membership IN
        SELECT membership.id,membership.company_id
          FROM public.company_human_memberships membership
         WHERE membership.human_identity_id=v_identity_id
           AND membership.status='active'
         ORDER BY membership.id LIMIT 101
         FOR UPDATE OF membership
    LOOP
        v_membership_count := v_membership_count+1;
        IF v_membership_count>100 THEN
            RAISE EXCEPTION 'email sign-in membership capacity reached'
                USING ERRCODE='54000';
        END IF;
        INSERT INTO public.company_device_authorizations(
            company_id,membership_id,device_id,approved_by_principal_kind,
            approved_by_principal_id,approval_source
        ) VALUES (
            v_membership.company_id,v_membership.id,v_device_id,
            'verified_email_identity',v_identity_id,'email_signin'
        ) RETURNING id INTO v_authorization_id;
        INSERT INTO public.governance_events(
            company_id,actor,action,subject_type,subject_id,payload,origin
        ) VALUES (
            v_membership.company_id,'verified-email-identity:'||v_identity_id::TEXT,
            'human_email_signin_device_authorized','device_authorization',
            v_authorization_id::TEXT,
            jsonb_build_object('membership_id',v_membership.id,
                               'device_id',v_device_id,'email_signin_intent_id',p_id),
            'system'
        );
        INSERT INTO public.human_access_events(
            human_identity_id,device_id,company_id,action,reason_code,
            subject_type,subject_id,payload
        ) VALUES (
            v_identity_id,v_device_id,v_membership.company_id,
            'email_signin_device_authorized','verified_email_link',
            'device_authorization',v_authorization_id::TEXT,
            jsonb_build_object('membership_id',v_membership.id,'request_id',p_id)
        );
    END LOOP;
    v_session_expires := clock_timestamp()+interval '7 days';
    INSERT INTO public.human_device_sessions(
        human_identity_id,device_id,secret_hash,expires_at
    ) VALUES (
        v_identity_id,v_device_id,p_session_hash,v_session_expires
    ) RETURNING id INTO v_session_id;
    UPDATE public.company_email_signin_intents
       SET state='completed',completed_at=clock_timestamp(),device_id=v_device_id
     WHERE id=p_id;
    INSERT INTO public.human_access_events(
        human_identity_id,device_id,action,reason_code,subject_type,subject_id,payload
    ) VALUES (
        v_identity_id,v_device_id,'email_signin_device_registered',
        'verified_email_link','human_device',v_device_id::TEXT,
        jsonb_build_object('request_id',p_id,'session_id',v_session_id)
    );
    RETURN QUERY SELECT v_identity_id,v_identity_name,v_device_id,
                        btrim(p_device_name),v_session_expires::TEXT;
END $$;

CREATE FUNCTION public.company_email_signin_session_validate(
    p_device_id UUID,p_secret_hash TEXT
) RETURNS TABLE(identity_id UUID,device_id UUID)
LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
    SELECT session.human_identity_id,session.device_id
      FROM public.human_device_sessions session
      JOIN public.human_devices device
        ON device.id=session.device_id
       AND device.human_identity_id=session.human_identity_id
      JOIN public.human_identities identity ON identity.id=session.human_identity_id
     WHERE session.device_id=p_device_id AND session.secret_hash=p_secret_hash
       AND session.expires_at>clock_timestamp() AND session.revoked_at IS NULL
       AND device.status='active' AND identity.status='active'
       AND identity.email_verified_at IS NOT NULL;
$$;

-- Logout requires possession of the same opaque session secret as validation.
-- An unknown or already-revoked secret changes nothing and creates no receipt.
CREATE FUNCTION public.company_email_signin_session_revoke(
    p_device_id UUID,p_secret_hash TEXT
) RETURNS BOOLEAN
LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,public AS $$
DECLARE v_session_id UUID; v_identity_id UUID;
BEGIN
    UPDATE public.human_device_sessions
       SET revoked_at=clock_timestamp()
     WHERE device_id=p_device_id AND secret_hash=p_secret_hash
       AND revoked_at IS NULL AND expires_at>clock_timestamp()
     RETURNING id,human_identity_id INTO v_session_id,v_identity_id;
    IF v_session_id IS NULL THEN RETURN FALSE; END IF;
    INSERT INTO public.human_access_events(
        human_identity_id,device_id,action,reason_code,subject_type,subject_id
    ) VALUES (
        v_identity_id,p_device_id,'email_signin_session_revoked','user_logout',
        'human_device_session',v_session_id::TEXT
    );
    RETURN TRUE;
END $$;

REVOKE ALL ON public.human_device_sessions FROM PUBLIC,
    hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,
    hsm_company_readonly,hsm_company_human_exchange;
REVOKE ALL ON public.company_email_signin_intents FROM PUBLIC,
    hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,
    hsm_company_readonly,hsm_company_human_exchange;
REVOKE ALL ON FUNCTION public.company_email_signin_start(TEXT,TEXT,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_email_signin_delivery_set(UUID,TEXT,BOOLEAN) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_email_signin_verify(TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_email_signin_status(UUID,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_email_signin_complete(UUID,TEXT,TEXT,TEXT,TEXT,TEXT,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_email_signin_session_validate(UUID,TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_email_signin_session_revoke(UUID,TEXT) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.company_email_signin_start(TEXT,TEXT,TEXT,TEXT)
    TO hsm_company_human_exchange;
GRANT EXECUTE ON FUNCTION public.company_email_signin_delivery_set(UUID,TEXT,BOOLEAN)
    TO hsm_company_human_exchange;
GRANT EXECUTE ON FUNCTION public.company_email_signin_verify(TEXT)
    TO hsm_company_human_exchange;
GRANT EXECUTE ON FUNCTION public.company_email_signin_status(UUID,TEXT)
    TO hsm_company_human_exchange;
GRANT EXECUTE ON FUNCTION public.company_email_signin_complete(UUID,TEXT,TEXT,TEXT,TEXT,TEXT,TEXT)
    TO hsm_company_human_exchange;
GRANT EXECUTE ON FUNCTION public.company_email_signin_session_validate(UUID,TEXT)
    TO hsm_company_human_exchange;
GRANT EXECUTE ON FUNCTION public.company_email_signin_session_revoke(UUID,TEXT)
    TO hsm_company_human_exchange;
