-- WebAuthn human approval ceremonies (bead
-- hsm-collab-layer-trustworthy-core-eoqe.3).
--
-- The signing-key registry remains the attribution registry.  WebAuthn
-- credentials have a separate mutable projection because authenticator
-- counters and backup state legitimately change after an assertion; those
-- fields must never make an immutable signing-key row mutable.

ALTER TABLE company_signing_keys
    DROP CONSTRAINT IF EXISTS company_signing_keys_algorithm_check;

ALTER TABLE company_signing_keys
    ADD CONSTRAINT company_signing_keys_algorithm_check
    CHECK (algorithm IN ('ed25519', 'es256'));

ALTER TABLE company_signing_keys
    ADD COLUMN IF NOT EXISTS verification_scheme TEXT NOT NULL DEFAULT 'detached';

ALTER TABLE company_signing_keys
    ADD CONSTRAINT company_signing_keys_verification_scheme_check
    CHECK (
        verification_scheme IN ('detached', 'webauthn')
        AND (verification_scheme <> 'webauthn' OR algorithm = 'es256')
    );

CREATE OR REPLACE FUNCTION public.company_signing_keys_scheme_immutable()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NEW.verification_scheme IS DISTINCT FROM OLD.verification_scheme THEN
        RAISE EXCEPTION 'signing-key verification scheme is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS company_signing_keys_scheme_immutable_trg
    ON public.company_signing_keys;
CREATE TRIGGER company_signing_keys_scheme_immutable_trg
    BEFORE UPDATE ON public.company_signing_keys
    FOR EACH ROW EXECUTE FUNCTION public.company_signing_keys_scheme_immutable();

CREATE TABLE IF NOT EXISTS company_webauthn_credentials (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    signing_key_id    UUID NOT NULL REFERENCES company_signing_keys(id),
    principal         TEXT NOT NULL,
    user_unique_id    UUID NOT NULL,
    credential_id     TEXT NOT NULL,
    passkey           JSONB NOT NULL,
    counter           BIGINT NOT NULL DEFAULT 0 CHECK (counter >= 0),
    backup_eligible   BOOLEAN NOT NULL DEFAULT FALSE,
    backup_state      BOOLEAN NOT NULL DEFAULT FALSE,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_used_at      TIMESTAMPTZ,
    CONSTRAINT company_webauthn_credentials_key_algorithm_check
        CHECK (signing_key_id IS NOT NULL),
    CONSTRAINT company_webauthn_credentials_principal_check
        CHECK (length(btrim(principal)) > 0),
    CONSTRAINT company_webauthn_credentials_signing_key_uniq
        UNIQUE (signing_key_id),
    CONSTRAINT company_webauthn_credentials_credential_uniq
        UNIQUE (company_id, credential_id)
);

CREATE INDEX IF NOT EXISTS company_webauthn_credentials_principal_idx
    ON company_webauthn_credentials (company_id, principal);

CREATE OR REPLACE FUNCTION public.company_webauthn_credentials_guard()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    key_company UUID;
    key_principal TEXT;
    key_algorithm TEXT;
    key_scheme TEXT;
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'WebAuthn credentials are revoked through their signing key; delete is forbidden'
            USING ERRCODE = 'check_violation';
    END IF;

    IF TG_OP = 'UPDATE' AND (
        NEW.id IS DISTINCT FROM OLD.id
        OR NEW.company_id IS DISTINCT FROM OLD.company_id
        OR NEW.signing_key_id IS DISTINCT FROM OLD.signing_key_id
        OR NEW.principal IS DISTINCT FROM OLD.principal
        OR NEW.user_unique_id IS DISTINCT FROM OLD.user_unique_id
        OR NEW.credential_id IS DISTINCT FROM OLD.credential_id
        OR NEW.created_at IS DISTINCT FROM OLD.created_at
        OR (
            NEW.passkey #- '{cred,counter}' #- '{cred,backup_eligible}' #- '{cred,backup_state}'
        ) IS DISTINCT FROM (
            OLD.passkey #- '{cred,counter}' #- '{cred,backup_eligible}' #- '{cred,backup_state}'
        )
    ) THEN
        RAISE EXCEPTION 'WebAuthn credential identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;

    IF NEW.passkey #>> '{cred,cred_id}' IS DISTINCT FROM NEW.credential_id
       OR (NEW.passkey #>> '{cred,counter}')::BIGINT IS DISTINCT FROM NEW.counter
       OR (NEW.passkey #>> '{cred,backup_eligible}')::BOOLEAN IS DISTINCT FROM NEW.backup_eligible
       OR (NEW.passkey #>> '{cred,backup_state}')::BOOLEAN IS DISTINCT FROM NEW.backup_state THEN
        RAISE EXCEPTION 'WebAuthn credential projection does not match serialized state'
            USING ERRCODE = 'check_violation';
    END IF;

    IF TG_OP = 'UPDATE' AND (
        NEW.counter < OLD.counter
        OR (OLD.backup_eligible AND NOT NEW.backup_eligible)
    ) THEN
        RAISE EXCEPTION 'WebAuthn credential counter or backup eligibility regressed'
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT company_id, principal, algorithm, verification_scheme
      INTO key_company, key_principal, key_algorithm, key_scheme
      FROM company_signing_keys
     WHERE id = NEW.signing_key_id;
    IF key_company IS NULL
       OR key_company IS DISTINCT FROM NEW.company_id
       OR key_principal IS DISTINCT FROM NEW.principal
       OR key_algorithm IS DISTINCT FROM 'es256'
       OR key_scheme IS DISTINCT FROM 'webauthn' THEN
        RAISE EXCEPTION 'WebAuthn credential must bind to an ES256 signing key in the same company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS company_webauthn_credentials_guard_trg
    ON public.company_webauthn_credentials;
CREATE TRIGGER company_webauthn_credentials_guard_trg
    BEFORE INSERT OR UPDATE OR DELETE ON public.company_webauthn_credentials
    FOR EACH ROW EXECUTE FUNCTION public.company_webauthn_credentials_guard();

CREATE TABLE IF NOT EXISTS company_webauthn_ceremonies (
    id               UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id       UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    principal        TEXT NOT NULL,
    user_unique_id   UUID NOT NULL,
    kind             TEXT NOT NULL,
    payload_digest   TEXT,
    challenge        TEXT NOT NULL,
    state            JSONB NOT NULL,
    rp_id            TEXT NOT NULL,
    origin           TEXT NOT NULL,
    expires_at       TIMESTAMPTZ NOT NULL,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by       TEXT NOT NULL,
    consumed_at      TIMESTAMPTZ,
    CONSTRAINT company_webauthn_ceremonies_kind_check
        CHECK (kind IN ('registration', 'authentication')),
    CONSTRAINT company_webauthn_ceremonies_payload_check
        CHECK (
            (kind = 'authentication' AND payload_digest IS NOT NULL)
            OR (kind = 'registration' AND payload_digest IS NULL)
        ),
    CONSTRAINT company_webauthn_ceremonies_principal_check
        CHECK (length(btrim(principal)) > 0),
    CONSTRAINT company_webauthn_ceremonies_expiry_check
        CHECK (expires_at > created_at)
);

CREATE INDEX IF NOT EXISTS company_webauthn_ceremonies_active_idx
    ON company_webauthn_ceremonies (company_id, principal, kind, expires_at)
    WHERE consumed_at IS NULL;

CREATE OR REPLACE FUNCTION public.company_webauthn_ceremonies_guard()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        RETURN NEW;
    END IF;
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'WebAuthn ceremonies are append-only; expiry is represented by expires_at'
            USING ERRCODE = 'check_violation';
    END IF;
    IF TG_OP = 'UPDATE' AND (
        NEW.id IS DISTINCT FROM OLD.id
        OR NEW.company_id IS DISTINCT FROM OLD.company_id
        OR NEW.principal IS DISTINCT FROM OLD.principal
        OR NEW.user_unique_id IS DISTINCT FROM OLD.user_unique_id
        OR NEW.kind IS DISTINCT FROM OLD.kind
        OR NEW.payload_digest IS DISTINCT FROM OLD.payload_digest
        OR NEW.challenge IS DISTINCT FROM OLD.challenge
        OR NEW.state IS DISTINCT FROM OLD.state
        OR NEW.rp_id IS DISTINCT FROM OLD.rp_id
        OR NEW.origin IS DISTINCT FROM OLD.origin
        OR NEW.expires_at IS DISTINCT FROM OLD.expires_at
        OR NEW.created_at IS DISTINCT FROM OLD.created_at
        OR NEW.created_by IS DISTINCT FROM OLD.created_by
        OR (OLD.consumed_at IS NOT NULL AND NEW.consumed_at IS DISTINCT FROM OLD.consumed_at)
    ) THEN
        RAISE EXCEPTION 'WebAuthn ceremony identity and state are immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    IF TG_OP = 'UPDATE'
       AND OLD.consumed_at IS NULL
       AND NEW.consumed_at IS NULL THEN
        RETURN NEW;
    END IF;
    IF TG_OP = 'UPDATE'
       AND OLD.consumed_at IS NULL
       AND NEW.consumed_at IS NOT NULL THEN
        RETURN NEW;
    END IF;
    RAISE EXCEPTION 'invalid WebAuthn ceremony transition'
        USING ERRCODE = 'check_violation';
END
$$;

DROP TRIGGER IF EXISTS company_webauthn_ceremonies_guard_trg
    ON public.company_webauthn_ceremonies;
CREATE TRIGGER company_webauthn_ceremonies_guard_trg
    BEFORE INSERT OR UPDATE OR DELETE ON public.company_webauthn_ceremonies
    FOR EACH ROW EXECUTE FUNCTION public.company_webauthn_ceremonies_guard();

ALTER TABLE hitl_override_events
    ADD COLUMN IF NOT EXISTS webauthn_key_id TEXT,
    ADD COLUMN IF NOT EXISTS webauthn_credential_id TEXT,
    ADD COLUMN IF NOT EXISTS webauthn_counter BIGINT,
    ADD COLUMN IF NOT EXISTS webauthn_ceremony_id UUID
        REFERENCES company_webauthn_ceremonies(id),
    ADD COLUMN IF NOT EXISTS webauthn_payload_digest TEXT,
    ADD COLUMN IF NOT EXISTS webauthn_response JSONB;

ALTER TABLE hitl_override_events
    DROP CONSTRAINT IF EXISTS hitl_override_events_signature_pair_check;

ALTER TABLE hitl_override_events
    ADD CONSTRAINT hitl_override_events_signature_pair_check
    CHECK (
        (
            (signing_key_id IS NULL AND signature_base64 IS NULL)
            OR (signing_key_id IS NOT NULL AND signature_base64 IS NOT NULL)
        )
        AND (
            (
                webauthn_key_id IS NULL
                AND webauthn_credential_id IS NULL
                AND webauthn_counter IS NULL
                AND webauthn_ceremony_id IS NULL
                AND webauthn_payload_digest IS NULL
                AND webauthn_response IS NULL
            )
            OR (
                webauthn_key_id IS NOT NULL
                AND webauthn_credential_id IS NOT NULL
                AND webauthn_counter IS NOT NULL
                AND webauthn_counter >= 0
                AND webauthn_ceremony_id IS NOT NULL
                AND webauthn_payload_digest IS NOT NULL
                AND webauthn_response IS NOT NULL
            )
        )
        AND NOT (
            signing_key_id IS NOT NULL
            AND webauthn_key_id IS NOT NULL
        )
    );

CREATE OR REPLACE FUNCTION public.hitl_override_webauthn_evidence_guard()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    evidence_matches BOOLEAN;
BEGIN
    IF NEW.webauthn_key_id IS NULL THEN
        RETURN NEW;
    END IF;
    IF NEW.webauthn_credential_id IS NULL
       OR NEW.webauthn_counter IS NULL
       OR NEW.webauthn_ceremony_id IS NULL
       OR NEW.webauthn_payload_digest IS NULL
       OR NEW.webauthn_response IS NULL THEN
        -- The all-or-none CHECK below owns incomplete tuple diagnostics.
        RETURN NEW;
    END IF;

    SELECT EXISTS (
        SELECT 1
          FROM company_webauthn_ceremonies ceremony
          JOIN company_webauthn_credentials credential
            ON credential.company_id = ceremony.company_id
           AND credential.principal = ceremony.principal
           AND credential.credential_id = NEW.webauthn_credential_id
          JOIN company_signing_keys signing_key
            ON signing_key.id = credential.signing_key_id
           AND signing_key.company_id = credential.company_id
         WHERE ceremony.id = NEW.webauthn_ceremony_id
           AND ceremony.company_id = NEW.company_id
           AND ceremony.principal = NEW.user_ref
           AND ceremony.kind = 'authentication'
           AND ceremony.payload_digest = NEW.webauthn_payload_digest
           AND ceremony.consumed_at IS NOT NULL
           AND credential.counter = NEW.webauthn_counter
           AND signing_key.key_id = NEW.webauthn_key_id
           AND signing_key.algorithm = 'es256'
           AND signing_key.verification_scheme = 'webauthn'
    ) INTO evidence_matches;

    IF NOT evidence_matches THEN
        RAISE EXCEPTION 'WebAuthn approval evidence does not match a consumed ceremony and enrolled credential'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS hitl_override_webauthn_evidence_guard_trg
    ON public.hitl_override_events;
CREATE TRIGGER hitl_override_webauthn_evidence_guard_trg
    BEFORE INSERT OR UPDATE ON public.hitl_override_events
    FOR EACH ROW EXECUTE FUNCTION public.hitl_override_webauthn_evidence_guard();

CREATE INDEX IF NOT EXISTS hitl_override_events_webauthn_idx
    ON hitl_override_events (company_id, webauthn_key_id, created_at DESC)
    WHERE webauthn_key_id IS NOT NULL;

COMMENT ON TABLE company_webauthn_ceremonies IS
    'Server-owned, expiring WebAuthn registration/authentication state. A ceremony is consumed atomically before approval mutation.';
COMMENT ON COLUMN company_webauthn_ceremonies.payload_digest IS
    'Server-derived HITL payload digest, domain-separated with the ceremony id into the unique WebAuthn challenge.';
COMMENT ON COLUMN company_webauthn_credentials.passkey IS
    'Serialized public WebAuthn credential state only; no authenticator private material is stored.';
COMMENT ON COLUMN hitl_override_events.webauthn_key_id IS
    'company_signing_keys.key_id for an assertion verified through the WebAuthn verifier.';
COMMENT ON COLUMN hitl_override_events.webauthn_credential_id IS
    'Base64url WebAuthn credential id used for this human override.';
COMMENT ON COLUMN hitl_override_events.webauthn_response IS
    'Public WebAuthn assertion evidence retained for independent verification; contains no authenticator private material.';

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON public.company_webauthn_credentials TO hsm_company_runtime;
        GRANT SELECT, INSERT, UPDATE ON public.company_webauthn_ceremonies TO hsm_company_runtime;
        GRANT SELECT, INSERT ON public.hitl_override_events TO hsm_company_runtime;
        REVOKE UPDATE, DELETE ON public.hitl_override_events FROM hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_webauthn_credentials TO hsm_company_readonly;
        GRANT SELECT ON public.company_webauthn_ceremonies TO hsm_company_readonly;
    END IF;
END
$$;
