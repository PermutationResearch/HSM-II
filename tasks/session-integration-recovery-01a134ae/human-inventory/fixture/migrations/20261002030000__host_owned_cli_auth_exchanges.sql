-- Host-owned, short-lived CLI authorization exchanges. The Console is a
-- transport and presentation layer; pending device requests, approved grants,
-- PKCE codes, and response-loss retries live with the Company OS host.
--
-- This is intentionally a host-scoped table: device authorization begins
-- before the user selects a company. Presented device/user/browser codes are
-- stored only as SHA-256 digests. Credential responses and browser codes are
-- AES-GCM envelopes written by the host with HSM_COMPANY_CREDENTIALS_KEY.
CREATE TABLE public.host_cli_auth_exchanges (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    client_id TEXT NOT NULL CHECK (client_id='companyos-cli'),
    exchange_kind TEXT NOT NULL CHECK (exchange_kind IN ('device','browser')),
    exchange_state TEXT NOT NULL CHECK (exchange_state IN ('pending','approved')),
    device_code_hash TEXT,
    user_code_hash TEXT,
    browser_code_hash TEXT,
    browser_code_envelope TEXT,
    code_challenge TEXT,
    state_hash TEXT,
    scopes TEXT[] NOT NULL,
    company_id UUID,
    device_authorization_id UUID,
    grant_idempotency_key UUID,
    session_id UUID,
    company_slug TEXT,
    principal TEXT,
    grant_receipt_id UUID,
    refresh_expires_at TEXT,
    replaced_sessions INTEGER,
    grant_envelope TEXT,
    review_attempts INTEGER NOT NULL DEFAULT 0,
    poll_count INTEGER NOT NULL DEFAULT 0,
    last_polled_at TIMESTAMPTZ,
    exchanged_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    expires_at TIMESTAMPTZ NOT NULL,
    CONSTRAINT host_cli_auth_exchanges_scope_set_chk CHECK (
        scopes=ARRAY[
            'company_os:connectors',
            'company_os:customers',
            'company_os:memory',
            'company_os:tasks',
            'company_os:tools',
            'company_os:validation',
            'company_os:workspace_files'
        ]::TEXT[]
    ),
    CONSTRAINT host_cli_auth_exchanges_codes_chk CHECK (
        (exchange_kind='device'
            AND device_code_hash ~ '^[0-9a-f]{64}$'
            AND user_code_hash ~ '^[0-9a-f]{64}$'
            AND browser_code_hash IS NULL
            AND browser_code_envelope IS NULL
            AND code_challenge IS NULL
            AND state_hash IS NULL)
        OR
        (exchange_kind='browser'
            AND device_code_hash IS NULL
            AND user_code_hash IS NULL
            AND browser_code_hash ~ '^[0-9a-f]{64}$'
            AND browser_code_envelope LIKE 'enc:v2:%'
            AND code_challenge ~ '^[A-Za-z0-9_-]{43}$'
            AND state_hash ~ '^[0-9a-f]{64}$'
            AND exchange_state='approved')
    ),
    CONSTRAINT host_cli_auth_exchanges_state_chk CHECK (
        (exchange_state='pending'
            AND exchange_kind='device'
            AND company_id IS NULL
            AND device_authorization_id IS NULL
            AND grant_idempotency_key IS NULL
            AND session_id IS NULL
            AND company_slug IS NULL
            AND principal IS NULL
            AND grant_receipt_id IS NULL
            AND refresh_expires_at IS NULL
            AND replaced_sessions IS NULL
            AND grant_envelope IS NULL
            AND exchanged_at IS NULL)
        OR
        (exchange_state='approved'
            AND company_id IS NOT NULL
            AND device_authorization_id IS NOT NULL
            AND grant_idempotency_key IS NOT NULL
            AND session_id IS NOT NULL
            AND company_slug IS NOT NULL
            AND principal IS NOT NULL
            AND grant_receipt_id IS NOT NULL
            AND refresh_expires_at IS NOT NULL
            AND replaced_sessions IS NOT NULL
            AND grant_envelope LIKE 'enc:v2:%')
    ),
    CONSTRAINT host_cli_auth_exchanges_attempts_chk CHECK (
        review_attempts BETWEEN 0 AND 20 AND poll_count BETWEEN 0 AND 600
    ),
    CONSTRAINT host_cli_auth_exchanges_ttl_chk CHECK (
        expires_at > created_at AND expires_at <= created_at + INTERVAL '15 minutes'
    )
);

CREATE UNIQUE INDEX host_cli_auth_exchanges_device_code_uq
    ON public.host_cli_auth_exchanges(device_code_hash)
    WHERE device_code_hash IS NOT NULL;
CREATE UNIQUE INDEX host_cli_auth_exchanges_user_code_uq
    ON public.host_cli_auth_exchanges(user_code_hash)
    WHERE user_code_hash IS NOT NULL;
CREATE UNIQUE INDEX host_cli_auth_exchanges_browser_code_uq
    ON public.host_cli_auth_exchanges(browser_code_hash)
    WHERE browser_code_hash IS NOT NULL;
CREATE UNIQUE INDEX host_cli_auth_exchanges_grant_request_uq
    ON public.host_cli_auth_exchanges(device_authorization_id, grant_idempotency_key)
    WHERE device_authorization_id IS NOT NULL AND grant_idempotency_key IS NOT NULL;
CREATE UNIQUE INDEX host_cli_auth_exchanges_browser_state_uq
    ON public.host_cli_auth_exchanges(device_authorization_id, state_hash)
    WHERE exchange_kind='browser';
CREATE INDEX host_cli_auth_exchanges_expiry_idx
    ON public.host_cli_auth_exchanges(expires_at);

COMMENT ON TABLE public.host_cli_auth_exchanges IS
    'Host-owned bounded CLI authorization state; codes are hashed and credential responses are encrypted.';

REVOKE ALL ON public.host_cli_auth_exchanges FROM PUBLIC;
REVOKE ALL ON public.host_cli_auth_exchanges
    FROM hsm_company_executor,hsm_company_reconciler,hsm_company_readonly;
DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT,INSERT,UPDATE,DELETE ON public.host_cli_auth_exchanges TO hsm_company_runtime;
    END IF;
END
$do$;
