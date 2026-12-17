-- Registered executor service identities (bead
-- hsm-verified-local-identity-ledger-convergence-tbh.1.2.5.6).
--
-- `bead_outbox::begin_execution` takes `executor_identity: &str` from the
-- caller, validates only its length and charset, and binds it straight into
-- `company_bead_outbox_attempts` — where it is append-only execution identity.
-- A holder of a valid executor token can therefore label its attempts as any
-- executor it likes, and that forged label becomes durable evidence.
--
-- The fix has the same shape as `runtime_daemon_credentials` (bead
-- tbh.1.2.5.5): the credential is bound to one immutable service identity, and
-- the server reads the identity OFF the credential. The difference is what
-- happens to the request's own label — for daemons a mismatch is refused,
-- because a daemon naming another daemon is a forgery attempt. Here the label
-- is a display hint by contract, so it is simply overridden rather than
-- rejected, and callers keep working without knowing the identity moved
-- server-side.
CREATE TABLE IF NOT EXISTS company_executor_credentials (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    -- The immutable service identity this credential speaks for. This is what
    -- gets persisted on an attempt, never the caller's label.
    executor_identity TEXT NOT NULL,
    -- Only the hash is stored: a leaked table must not yield usable tokens.
    token_sha256      TEXT NOT NULL,
    status            TEXT NOT NULL DEFAULT 'active',
    expires_at        TIMESTAMPTZ,
    revoked_at        TIMESTAMPTZ,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_used_at      TIMESTAMPTZ,
    CONSTRAINT company_executor_credentials_status_check
        CHECK (status IN ('active', 'revoked')),
    -- Revocation must be legible in the row itself, not inferred.
    CONSTRAINT company_executor_credentials_revoked_stamp
        CHECK ((status = 'revoked') = (revoked_at IS NOT NULL)),
    -- Mirrors valid_identity(.., 128) in bead_outbox so a credential cannot
    -- register an identity the attempt writer would then reject.
    CONSTRAINT company_executor_credentials_identity_bounded
        CHECK (btrim(executor_identity) <> '' AND length(executor_identity) <= 128)
);

-- Lookup is always (company, token): scoping the UNIQUE index by company_id is
-- what makes a credential minted for company A fail at LOOKUP against company
-- B, rather than authenticate and depend on a later check.
CREATE UNIQUE INDEX IF NOT EXISTS uq_company_executor_credentials_company_token
    ON company_executor_credentials (company_id, token_sha256);

-- One credential per service identity, so "which executor is this" has exactly
-- one answer and a legitimate retry resolves to the same registered identity.
CREATE UNIQUE INDEX IF NOT EXISTS uq_company_executor_credentials_identity
    ON company_executor_credentials (company_id, executor_identity);

COMMENT ON TABLE company_executor_credentials IS
    'Registered executor service identities (tbh.1.2.5.6). Binds one secret to one '
    '(company_id, executor_identity); the server derives attempt identity from this row, '
    'never from the caller-supplied executor_identity label.';
