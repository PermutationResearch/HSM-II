-- Per-principal authentication tokens for the work-package lane.
-- The shared company bearer token remains transport/root auth; a principal
-- token additionally AUTHENTICATES the acting identity (not just classifies a
-- claimed name). Only the SHA-256 hash is stored; the plaintext token is
-- returned exactly once at issuance.

CREATE TABLE IF NOT EXISTS company_principal_tokens (
    id            UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id    UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    principal     TEXT NOT NULL,
    token_hash    TEXT NOT NULL,
    status        TEXT NOT NULL DEFAULT 'active',
    expires_at    TIMESTAMPTZ,
    created_by    TEXT NOT NULL DEFAULT 'operator',
    last_used_at  TIMESTAMPTZ,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_principal_tokens_status_chk
        CHECK (status IN ('active', 'revoked', 'expired')),
    CONSTRAINT uq_company_principal_token_hash UNIQUE (token_hash)
);

CREATE INDEX IF NOT EXISTS idx_company_principal_tokens_lookup
    ON company_principal_tokens(company_id, principal, status);
