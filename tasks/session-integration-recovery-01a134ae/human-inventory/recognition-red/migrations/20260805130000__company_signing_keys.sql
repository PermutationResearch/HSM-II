-- Per-actor signing key registry (bead
-- hsm-collab-layer-trustworthy-core-eoqe.1).
--
-- The gap this closes: `extension_trust::TrustedSigner` is only ever
-- constructed in tests, so signature verification exists in this codebase with
-- no production key store behind it. Nothing can currently answer "which
-- registered public key belongs to this principal, and was it valid when the
-- event was signed".
--
-- Design notes that are load-bearing:
--
--   * Keys are company-scoped. Verification MUST look a key up by
--     (company_id, key_id) — a globally unique key_id alone would let a
--     signature from one tenant verify inside another.
--
--   * A key's identity is its public key. `key_id` is derived from it
--     (sha256, truncated) rather than assigned, so a key cannot be
--     re-registered under a second identity.
--
--   * Validity is evaluated at the moment the event was SIGNED, not at the
--     moment it is verified. Otherwise the ledger becomes progressively
--     unverifiable as short-lived keys expire — which would defeat the point
--     of signing an archival record. Short-lived per-run keys (the SPIFFE-
--     style model this is built for) make that distinction essential rather
--     than academic.
--
--   * Revocation is therefore not retroactive by default. A signature made
--     before `revoked_at` stays valid, because a key being retired is not
--     evidence that its past use was fraudulent. `compromised` is the
--     explicit, separate flag that DOES invalidate history, and it is a
--     column rather than a parsed reason string so the check cannot drift.

CREATE TABLE IF NOT EXISTS company_signing_keys (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,

    -- Mirrors company_principal_tokens so a key and a token can describe the
    -- same principal without a translation layer.
    principal         TEXT NOT NULL,
    principal_kind    TEXT NOT NULL,
    principal_id      UUID,

    algorithm         TEXT NOT NULL DEFAULT 'ed25519',
    public_key_base64 TEXT NOT NULL,
    key_id            TEXT NOT NULL,

    status            TEXT NOT NULL DEFAULT 'active',
    not_before        TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at        TIMESTAMPTZ,

    rotated_from      UUID REFERENCES company_signing_keys(id) ON DELETE SET NULL,

    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by        TEXT NOT NULL,

    revoked_at        TIMESTAMPTZ,
    revoked_by        TEXT,
    revocation_reason TEXT,
    -- Distinct from revocation: this key's past signatures are repudiated too.
    compromised       BOOLEAN NOT NULL DEFAULT FALSE,

    CONSTRAINT company_signing_keys_algorithm_check
        CHECK (algorithm = 'ed25519'),
    CONSTRAINT company_signing_keys_status_check
        CHECK (status IN ('active', 'revoked')),
    CONSTRAINT company_signing_keys_principal_kind_check
        CHECK (principal_kind IN ('company_agent', 'human', 'service')),
    CONSTRAINT company_signing_keys_validity_window_check
        CHECK (expires_at IS NULL OR expires_at > not_before),
    -- A revoked key must say when, and an active key must not claim it.
    CONSTRAINT company_signing_keys_revocation_coherent_check
        CHECK (
            (status = 'revoked' AND revoked_at IS NOT NULL)
            OR (status = 'active' AND revoked_at IS NULL)
        ),
    CONSTRAINT company_signing_keys_compromise_requires_revocation_check
        CHECK (NOT compromised OR status = 'revoked')
);

-- The public key is the identity: one registration per key, globally. This is
-- deliberately NOT company-scoped — the same key appearing under two tenants
-- would make attribution ambiguous.
CREATE UNIQUE INDEX IF NOT EXISTS company_signing_keys_public_key_uniq
    ON company_signing_keys (public_key_base64);
CREATE UNIQUE INDEX IF NOT EXISTS company_signing_keys_key_id_uniq
    ON company_signing_keys (key_id);
-- The verification lookup path.
CREATE INDEX IF NOT EXISTS company_signing_keys_company_key_idx
    ON company_signing_keys (company_id, key_id);
CREATE INDEX IF NOT EXISTS company_signing_keys_principal_idx
    ON company_signing_keys (company_id, principal_kind, principal_id)
    WHERE status = 'active';

-- ── The registry is a ledger, not mutable state ─────────────────────────────
--
-- Same shape as dead_star_royalty_events in
-- 20260805120000__append_only_event_ledgers.sql: one legitimate transition,
-- everything identifying immutable, no deletes. A key registry the runtime can
-- silently edit would undo the whole point — swapping a public key rewrites
-- who every past signature is attributed to.

CREATE OR REPLACE FUNCTION public.company_signing_keys_revocation_only()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'company_signing_keys is not deletable; revoke instead'
            USING ERRCODE = 'check_violation';
    END IF;

    -- Rewriting any of these re-attributes history.
    IF NEW.id                IS DISTINCT FROM OLD.id
    OR NEW.company_id        IS DISTINCT FROM OLD.company_id
    OR NEW.principal         IS DISTINCT FROM OLD.principal
    OR NEW.principal_kind    IS DISTINCT FROM OLD.principal_kind
    OR NEW.principal_id      IS DISTINCT FROM OLD.principal_id
    OR NEW.algorithm         IS DISTINCT FROM OLD.algorithm
    OR NEW.public_key_base64 IS DISTINCT FROM OLD.public_key_base64
    OR NEW.key_id            IS DISTINCT FROM OLD.key_id
    OR NEW.not_before        IS DISTINCT FROM OLD.not_before
    OR NEW.expires_at        IS DISTINCT FROM OLD.expires_at
    OR NEW.rotated_from      IS DISTINCT FROM OLD.rotated_from
    OR NEW.created_at        IS DISTINCT FROM OLD.created_at
    OR NEW.created_by        IS DISTINCT FROM OLD.created_by THEN
        RAISE EXCEPTION 'company_signing_keys identity and validity window are immutable'
            USING ERRCODE = 'check_violation';
    END IF;

    IF OLD.status IS DISTINCT FROM 'active' THEN
        RAISE EXCEPTION 'company_signing_keys is already revoked'
            USING ERRCODE = 'check_violation';
    END IF;

    IF NEW.status IS DISTINCT FROM 'revoked' THEN
        RAISE EXCEPTION 'the only permitted company_signing_keys transition is active -> revoked'
            USING ERRCODE = 'check_violation';
    END IF;

    RETURN NEW;
END
$$;

COMMENT ON FUNCTION public.company_signing_keys_revocation_only() IS
    'Permits only the one-shot active -> revoked transition. Key identity, principal binding and validity window are immutable; DELETE refused.';

DROP TRIGGER IF EXISTS company_signing_keys_revocation_only_trg
    ON public.company_signing_keys;
CREATE TRIGGER company_signing_keys_revocation_only_trg
    BEFORE UPDATE OR DELETE ON public.company_signing_keys
    FOR EACH ROW EXECUTE FUNCTION public.company_signing_keys_revocation_only();

-- The runtime registers and revokes keys; the trigger above constrains what
-- "revoke" may touch. Role DDL stays conditional — these migrations run
-- against shared catalogs under parallel sqlx tests.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON public.company_signing_keys TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_signing_keys TO hsm_company_readonly;
    END IF;
END
$$;
