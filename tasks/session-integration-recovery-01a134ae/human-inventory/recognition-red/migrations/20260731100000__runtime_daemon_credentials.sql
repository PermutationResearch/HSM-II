-- Company-bound daemon service identities (bead
-- hsm-verified-local-identity-ledger-convergence-tbh.1.2.5.5).
--
-- Before this, daemon mutations authenticated with the SHARED Company API
-- bearer (daemon_auth::env_daemon_token fell through to
-- HSM_COMPANY_API_BEARER_TOKEN / HSM_COMPANY_API_TOKEN) and then trusted the
-- device_id and agent_ref the caller put in the request body. Two consequences:
-- anything holding the transport bearer could register or deregister a daemon
-- for any company, and it could claim to be any agent.
--
-- A daemon credential is therefore its own thing, not a transport bearer: it is
-- bound to exactly one (company_id, device_id, agent_ref) and the server reads
-- the identity OFF the credential rather than out of the request.
CREATE TABLE IF NOT EXISTS runtime_daemon_credentials (
    id            UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id    UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    -- The immutable service identity this credential speaks for.
    device_id     TEXT NOT NULL,
    agent_ref     TEXT NOT NULL,
    -- Only the hash is stored: a leaked table must not yield usable tokens.
    token_sha256  TEXT NOT NULL,
    status        TEXT NOT NULL DEFAULT 'active',
    expires_at    TIMESTAMPTZ,
    revoked_at    TIMESTAMPTZ,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_used_at  TIMESTAMPTZ,
    CONSTRAINT runtime_daemon_credentials_status_check
        CHECK (status IN ('active', 'revoked')),
    -- Revocation must be legible in the row itself, not inferred.
    CONSTRAINT runtime_daemon_credentials_revoked_stamp
        CHECK ((status = 'revoked') = (revoked_at IS NOT NULL)),
    CONSTRAINT runtime_daemon_credentials_identity_nonempty
        CHECK (btrim(device_id) <> '' AND btrim(agent_ref) <> '')
);

-- Lookup is always (company, token): scoping the UNIQUE index by company_id is
-- what makes a credential minted for company A fail closed against company B
-- rather than authenticate and then be caught by a later check.
CREATE UNIQUE INDEX IF NOT EXISTS uq_runtime_daemon_credentials_company_token
    ON runtime_daemon_credentials (company_id, token_sha256);

-- One credential per service identity, so "which daemon is this" has exactly
-- one answer.
CREATE UNIQUE INDEX IF NOT EXISTS uq_runtime_daemon_credentials_identity
    ON runtime_daemon_credentials (company_id, device_id, agent_ref);

COMMENT ON TABLE runtime_daemon_credentials IS
    'Daemon capability credentials, separate from the Company API transport bearer. '
    'Binds one secret to one (company_id, device_id, agent_ref) service identity; '
    'the server derives daemon identity from this row, never from the request body.';
