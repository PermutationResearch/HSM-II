-- The host owns one-time CLI authorization intents. No bearer token is stored
-- here: the issuer runs only after redemption has locked and consumed a row.
CREATE TABLE public.company_cli_authorization_intents (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    kind TEXT NOT NULL CHECK (kind IN ('device','loopback')),
    code_hash TEXT NOT NULL UNIQUE CHECK (code_hash ~ '^[0-9a-f]{64}$'),
    user_code_hash TEXT UNIQUE CHECK (user_code_hash IS NULL OR user_code_hash ~ '^[0-9a-f]{64}$'),
    code_challenge TEXT CHECK (code_challenge IS NULL OR code_challenge ~ '^[A-Za-z0-9_-]{43}$'),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','approved','consumed')),
    company_id UUID REFERENCES public.companies(id) ON DELETE CASCADE,
    device_authorization_id UUID REFERENCES public.company_device_authorizations(id) ON DELETE CASCADE,
    idempotency_key UUID,
    receipt_id UUID,
    expires_at TIMESTAMPTZ NOT NULL,
    next_poll_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    poll_count INTEGER NOT NULL DEFAULT 0 CHECK (poll_count >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    approved_at TIMESTAMPTZ,
    consumed_at TIMESTAMPTZ,
    CHECK ((kind='device' AND user_code_hash IS NOT NULL AND code_challenge IS NULL)
        OR (kind='loopback' AND user_code_hash IS NULL AND code_challenge IS NOT NULL)),
    CHECK ((status='pending' AND company_id IS NULL AND device_authorization_id IS NULL)
        OR (status IN ('approved','consumed') AND company_id IS NOT NULL
            AND device_authorization_id IS NOT NULL AND idempotency_key IS NOT NULL
            AND receipt_id IS NOT NULL AND approved_at IS NOT NULL)),
    CHECK ((status='consumed') = (consumed_at IS NOT NULL))
);

CREATE UNIQUE INDEX company_cli_intent_idempotency_uq
    ON public.company_cli_authorization_intents(company_id,device_authorization_id,idempotency_key)
    WHERE status IN ('approved','consumed');
CREATE INDEX company_cli_intent_expiry_idx ON public.company_cli_authorization_intents(expires_at);

REVOKE ALL ON public.company_cli_authorization_intents FROM PUBLIC;
-- Migration-owner default privileges grant the read-only lane SELECT on new
-- tables. Code hashes are offline-guessable at user-code entropy, so remove it.
REVOKE ALL ON public.company_cli_authorization_intents FROM hsm_company_readonly;
REVOKE EXECUTE ON FUNCTION public.company_human_cli_session_issue(UUID,UUID,TEXT,UUID,TEXT,TEXT)
    FROM hsm_company_runtime;
GRANT SELECT, INSERT, UPDATE, DELETE ON public.company_cli_authorization_intents
    TO hsm_company_human_exchange;
GRANT SELECT(role) ON public.company_human_memberships
    TO hsm_company_human_exchange;
GRANT EXECUTE ON FUNCTION public.company_human_cli_session_issue(UUID,UUID,TEXT,UUID,TEXT,TEXT)
    TO hsm_company_human_exchange;

COMMENT ON TABLE public.company_cli_authorization_intents IS
    'Expiring, one-time, host-owned CLI code state. Code hashes and signed approval intent are durable; raw bearer credentials are minted only during locked redemption.';
