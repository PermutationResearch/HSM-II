-- Human/company membership and device authorization.
--
-- Ordinary Console users authenticate as a person/device, never by copying a
-- company principal bearer.  The tables below are the durable authority;
-- company_principal_tokens remains a short-lived, hash-only transport cache.

CREATE TABLE public.human_identities (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    display_name TEXT NOT NULL,
    normalized_email TEXT,
    email_verified_at TIMESTAMPTZ,
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active','suspended','revoked')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CHECK (btrim(display_name) <> ''),
    CHECK (normalized_email IS NULL OR normalized_email = lower(btrim(normalized_email)))
);

CREATE UNIQUE INDEX human_identities_verified_email_uq
    ON public.human_identities(normalized_email)
    WHERE normalized_email IS NOT NULL AND email_verified_at IS NOT NULL;

CREATE TABLE public.human_devices (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    human_identity_id UUID NOT NULL REFERENCES public.human_identities(id) ON DELETE CASCADE,
    display_name TEXT NOT NULL,
    algorithm TEXT NOT NULL DEFAULT 'ed25519' CHECK (algorithm = 'ed25519'),
    public_key_base64 TEXT NOT NULL,
    key_thumbprint TEXT NOT NULL UNIQUE CHECK (key_thumbprint ~ '^[0-9a-f]{64}$'),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','revoked')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    last_used_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    CHECK (btrim(display_name) <> ''),
    CHECK (public_key_base64 ~ '^[A-Za-z0-9+/]{43}=$')
);

CREATE TABLE public.human_device_request_nonces (
    device_id UUID NOT NULL REFERENCES public.human_devices(id) ON DELETE CASCADE,
    nonce UUID NOT NULL,
    request_digest TEXT NOT NULL CHECK (request_digest ~ '^[0-9a-f]{64}$'),
    issued_at TIMESTAMPTZ NOT NULL,
    consumed_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (device_id, nonce),
    CHECK (issued_at <= consumed_at + interval '5 minutes')
);

CREATE TABLE public.company_human_memberships (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    human_identity_id UUID NOT NULL REFERENCES public.human_identities(id) ON DELETE CASCADE,
    role TEXT NOT NULL DEFAULT 'member' CHECK (role IN ('owner','admin','member','viewer')),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','suspended','revoked')),
    authorization_version BIGINT NOT NULL DEFAULT 1 CHECK (authorization_version > 0),
    approved_by_principal_kind TEXT NOT NULL,
    approved_by_principal_id UUID NOT NULL,
    approved_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    revoked_at TIMESTAMPTZ,
    revocation_reason TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (company_id, human_identity_id),
    CHECK (approved_by_principal_kind IN ('company_agent','human_membership')),
    CHECK ((status='revoked') = (revoked_at IS NOT NULL))
);

CREATE INDEX company_human_memberships_identity_idx
    ON public.company_human_memberships(human_identity_id, status, company_id);

CREATE TABLE public.company_device_authorizations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    membership_id UUID NOT NULL REFERENCES public.company_human_memberships(id) ON DELETE CASCADE,
    device_id UUID NOT NULL REFERENCES public.human_devices(id) ON DELETE CASCADE,
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','revoked')),
    authorization_version BIGINT NOT NULL DEFAULT 1 CHECK (authorization_version > 0),
    approved_by_principal_kind TEXT NOT NULL,
    approved_by_principal_id UUID NOT NULL,
    approval_source TEXT NOT NULL CHECK (approval_source IN ('owner_approval','invitation','owner_recovery')),
    approved_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    expires_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    revocation_reason TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (membership_id, device_id),
    CHECK ((status='revoked') = (revoked_at IS NOT NULL))
);

CREATE INDEX company_device_authorizations_device_idx
    ON public.company_device_authorizations(device_id, status, company_id);

CREATE TABLE public.company_access_requests (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    human_identity_id UUID NOT NULL REFERENCES public.human_identities(id) ON DELETE CASCADE,
    device_id UUID NOT NULL REFERENCES public.human_devices(id) ON DELETE CASCADE,
    requested_role TEXT NOT NULL DEFAULT 'member' CHECK (requested_role IN ('member','viewer')),
    note TEXT,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','approved','denied','cancelled')),
    idempotency_key UUID NOT NULL,
    decided_by_principal_kind TEXT,
    decided_by_principal_id UUID,
    decision_reason TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    decided_at TIMESTAMPTZ,
    UNIQUE (human_identity_id, idempotency_key),
    CHECK (note IS NULL OR octet_length(note) <= 1000)
);

CREATE UNIQUE INDEX company_access_requests_one_pending_device_uq
    ON public.company_access_requests(company_id,human_identity_id,device_id)
    WHERE status='pending';

CREATE TABLE public.company_membership_invitations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    invite_code_hash TEXT NOT NULL UNIQUE CHECK (invite_code_hash ~ '^[0-9a-f]{64}$'),
    target_human_identity_id UUID REFERENCES public.human_identities(id) ON DELETE CASCADE,
    target_normalized_email TEXT,
    proposed_role TEXT NOT NULL DEFAULT 'member' CHECK (proposed_role IN ('admin','member','viewer')),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','accepted','revoked','expired')),
    created_by_principal_kind TEXT NOT NULL,
    created_by_principal_id UUID NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    accepted_by_human_identity_id UUID REFERENCES public.human_identities(id) ON DELETE SET NULL,
    accepted_device_id UUID REFERENCES public.human_devices(id) ON DELETE SET NULL,
    accepted_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CHECK (expires_at > created_at),
    CHECK (target_human_identity_id IS NOT NULL OR target_normalized_email IS NOT NULL),
    CHECK (
        target_normalized_email IS NULL
        OR target_normalized_email = lower(btrim(target_normalized_email))
    )
);

CREATE TABLE public.human_access_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    human_identity_id UUID REFERENCES public.human_identities(id) ON DELETE SET NULL,
    device_id UUID REFERENCES public.human_devices(id) ON DELETE SET NULL,
    company_id UUID REFERENCES public.companies(id) ON DELETE SET NULL,
    action TEXT NOT NULL,
    reason_code TEXT NOT NULL,
    subject_type TEXT NOT NULL,
    subject_id TEXT,
    payload JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CHECK (action ~ '^[a-z0-9_]+$'),
    CHECK (reason_code ~ '^[a-z0-9_]+$')
);

-- A human bearer is bound to the exact approved membership/device pair.  It
-- is intentionally short-lived and remains unusable after any live authority
-- row is suspended or revoked.
ALTER TABLE public.company_principal_tokens
    ADD COLUMN IF NOT EXISTS device_authorization_id UUID
        REFERENCES public.company_device_authorizations(id) ON DELETE CASCADE,
    ADD COLUMN IF NOT EXISTS authorization_version BIGINT;

ALTER TABLE public.company_principal_tokens
    DROP CONSTRAINT IF EXISTS company_principal_tokens_active_identity_chk;
ALTER TABLE public.company_principal_tokens
    ADD CONSTRAINT company_principal_tokens_active_identity_chk CHECK (
        status <> 'active' OR (
            principal_id IS NOT NULL AND (
                (principal_kind IN ('company_agent','agent_binding')
                    AND device_authorization_id IS NULL
                    AND authorization_version IS NULL)
                OR
                (principal_kind='human_membership'
                    AND device_authorization_id IS NOT NULL
                    AND authorization_version IS NOT NULL
                    AND expires_at IS NOT NULL)
            )
        )
    );

CREATE OR REPLACE FUNCTION public.company_human_principal_token_issue(
    p_company_id UUID,
    p_device_authorization_id UUID,
    p_token_hash TEXT,
    p_expires_minutes BIGINT
) RETURNS TABLE(id UUID, expires_at TEXT, principal TEXT, role TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    authorized_device_id UUID;
    authorized_membership_id UUID;
    authorized_membership_version BIGINT;
    authorized_role TEXT;
BEGIN
    IF p_token_hash IS NULL OR p_token_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'invalid human principal token hash' USING ERRCODE='22023';
    END IF;
    IF p_expires_minutes < 1 OR p_expires_minutes > 60 THEN
        RAISE EXCEPTION 'human principal token lifetime must be 1..60 minutes'
            USING ERRCODE='22023';
    END IF;
    SELECT a.id,m.id,m.authorization_version,m.role
      INTO authorized_device_id,authorized_membership_id,
           authorized_membership_version,authorized_role
      FROM public.company_device_authorizations a
      JOIN public.company_human_memberships m
        ON m.id=a.membership_id AND m.company_id=a.company_id
      JOIN public.human_devices d
        ON d.id=a.device_id AND d.human_identity_id=m.human_identity_id
      JOIN public.human_identities h ON h.id=m.human_identity_id
     WHERE a.id=p_device_authorization_id AND a.company_id=p_company_id
       AND a.status='active' AND (a.expires_at IS NULL OR a.expires_at>clock_timestamp())
       AND m.status='active' AND d.status='active' AND h.status='active'
     FOR UPDATE OF a,m;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'active human membership device authorization required'
            USING ERRCODE='42501';
    END IF;
    RETURN QUERY
    INSERT INTO public.company_principal_tokens(
        company_id,principal,token_hash,status,expires_at,created_by,
        principal_kind,principal_id,device_authorization_id,authorization_version
    ) VALUES (
        p_company_id,'human-membership:'||authorized_membership_id::text,
        p_token_hash,'active',clock_timestamp()+(p_expires_minutes*interval '1 minute'),
        'human_access_exchange','human_membership',authorized_membership_id,
        authorized_device_id,authorized_membership_version
    )
    RETURNING company_principal_tokens.id,company_principal_tokens.expires_at::text,
              company_principal_tokens.principal,authorized_role;
END
$$;

-- Extend canonical authentication without weakening the two legacy immutable
-- identity kinds.  The human branch joins every live authority record.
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
         WHERE t.company_id=p_company_id AND t.token_hash=p_token_hash AND t.status='active'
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

CREATE OR REPLACE FUNCTION public.company_human_authority_fields_immutable()
RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.device_authorization_id IS DISTINCT FROM OLD.device_authorization_id
       OR NEW.authorization_version IS DISTINCT FROM OLD.authorization_version THEN
        RAISE EXCEPTION 'human principal device authority is immutable'
            USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS company_principal_tokens_human_authority_immutable
    ON public.company_principal_tokens;
CREATE TRIGGER company_principal_tokens_human_authority_immutable
    BEFORE UPDATE ON public.company_principal_tokens
    FOR EACH ROW EXECUTE FUNCTION public.company_human_authority_fields_immutable();

DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT,INSERT,UPDATE ON public.human_identities,public.human_devices,
            public.human_device_request_nonces,public.company_human_memberships,
            public.company_device_authorizations,public.company_access_requests,
            public.company_membership_invitations,public.human_access_events
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_human_principal_token_issue(UUID,UUID,TEXT,BIGINT)
            TO hsm_company_runtime;
    END IF;
END
$do$;

REVOKE ALL ON FUNCTION public.company_human_principal_token_issue(UUID,UUID,TEXT,BIGINT) FROM PUBLIC;

COMMENT ON TABLE public.company_human_memberships IS
    'Global human-to-company authority; ordinary company discovery begins here, never from the full company catalog.';
COMMENT ON TABLE public.company_device_authorizations IS
    'Owner-approved device grant for one human membership; the durable authority behind ephemeral internal principal credentials.';
