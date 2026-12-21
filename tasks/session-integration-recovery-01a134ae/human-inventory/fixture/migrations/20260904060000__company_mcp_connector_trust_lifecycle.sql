-- A registered MCP server is inert until an operator trusts the exact source
-- descriptor that was installed.  Discovery, authentication, connection, and
-- promotion advance explicit states; no package or endpoint is contacted while
-- `trust_state` is untrusted.

ALTER TABLE public.company_mcp_connectors
    ADD COLUMN IF NOT EXISTS executor_namespace TEXT,
    ADD COLUMN IF NOT EXISTS registry_name TEXT,
    ADD COLUMN IF NOT EXISTS source_version TEXT,
    ADD COLUMN IF NOT EXISTS source_digest TEXT,
    ADD COLUMN IF NOT EXISTS trust_state TEXT NOT NULL DEFAULT 'untrusted',
    ADD COLUMN IF NOT EXISTS auth_state TEXT NOT NULL DEFAULT 'pending',
    ADD COLUMN IF NOT EXISTS connection_state TEXT NOT NULL DEFAULT 'installed',
    ADD COLUMN IF NOT EXISTS auth_header TEXT,
    ADD COLUMN IF NOT EXISTS trusted_by TEXT,
    ADD COLUMN IF NOT EXISTS trusted_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS connected_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS last_connection_error TEXT;

ALTER TABLE public.company_mcp_connectors
    ALTER COLUMN source_digest SET DEFAULT
        'sha256:0000000000000000000000000000000000000000000000000000000000000000';

-- Platform rows are reviewed release artifacts.  Company rows remain
-- untrusted until the explicit trust mutation records the operator and digest.
UPDATE public.company_mcp_connectors
   SET trust_state = 'trusted',
       auth_state = CASE WHEN auth_mode = 'none' THEN 'not_required' ELSE 'external' END
 WHERE company_id IS NULL;

-- Make the two OAuth catalog entries use the already-governed Executor browser
-- handoff.  This metadata is projected to the desktop; tokens never are.
UPDATE public.company_mcp_connectors
   SET native_runtime = 'executor_mcp', executor_namespace = 'google_gmail'
 WHERE company_id IS NULL AND connector_key = 'gmail_business';
UPDATE public.company_mcp_connectors
   SET native_runtime = 'executor_mcp', executor_namespace = 'google_ads'
 WHERE company_id IS NULL AND connector_key = 'google_ads';

-- Existing company rows predate source digests.  Give them a stable descriptor
-- digest without silently trusting them.
UPDATE public.company_mcp_connectors
   SET source_digest = 'sha256:' || encode(
       digest(
           concat_ws(E'\n', connector_key, transport, COALESCE(endpoint_url, ''),
                     COALESCE(command, ''), array_to_string(args, E'\n')),
           'sha256'
       ),
       'hex'
   )
 WHERE company_id IS NOT NULL AND source_digest IS NULL;

ALTER TABLE public.company_mcp_connectors
    DROP CONSTRAINT IF EXISTS company_mcp_connectors_executor_namespace_check;
ALTER TABLE public.company_mcp_connectors
    ADD CONSTRAINT company_mcp_connectors_executor_namespace_check
    CHECK (executor_namespace IS NULL OR executor_namespace ~ '^[A-Za-z0-9_.-]{1,128}$');

ALTER TABLE public.company_mcp_connectors
    DROP CONSTRAINT IF EXISTS company_mcp_connectors_source_digest_check;
ALTER TABLE public.company_mcp_connectors
    ADD CONSTRAINT company_mcp_connectors_source_digest_check
    CHECK (
        (company_id IS NULL AND source_digest IS NULL)
        OR source_digest ~ '^sha256:[0-9a-f]{64}$'
    );

ALTER TABLE public.company_mcp_connectors
    DROP CONSTRAINT IF EXISTS company_mcp_connectors_directory_pin_check;
ALTER TABLE public.company_mcp_connectors
    ADD CONSTRAINT company_mcp_connectors_directory_pin_check
    CHECK (
        registry_name IS NULL
        OR (length(btrim(source_version)) > 0 AND source_digest IS NOT NULL)
    );

ALTER TABLE public.company_mcp_connectors
    DROP CONSTRAINT IF EXISTS company_mcp_connectors_trust_state_check;
ALTER TABLE public.company_mcp_connectors
    ADD CONSTRAINT company_mcp_connectors_trust_state_check
    CHECK (trust_state IN ('untrusted', 'trusted', 'revoked'));

ALTER TABLE public.company_mcp_connectors
    DROP CONSTRAINT IF EXISTS company_mcp_connectors_auth_state_check;
ALTER TABLE public.company_mcp_connectors
    ADD CONSTRAINT company_mcp_connectors_auth_state_check
    CHECK (auth_state IN ('not_required', 'pending', 'ready', 'external', 'error'));

ALTER TABLE public.company_mcp_connectors
    DROP CONSTRAINT IF EXISTS company_mcp_connectors_connection_state_check;
ALTER TABLE public.company_mcp_connectors
    ADD CONSTRAINT company_mcp_connectors_connection_state_check
    CHECK (connection_state IN ('installed', 'connecting', 'connected', 'error', 'disabled'));

ALTER TABLE public.company_mcp_connectors
    DROP CONSTRAINT IF EXISTS company_mcp_connectors_trusted_actor_check;
ALTER TABLE public.company_mcp_connectors
    ADD CONSTRAINT company_mcp_connectors_trusted_actor_check
    CHECK ((trust_state = 'trusted') = (trusted_by IS NOT NULL AND trusted_at IS NOT NULL)
           OR company_id IS NULL);

ALTER TABLE public.company_mcp_connectors
    DROP CONSTRAINT IF EXISTS company_mcp_connectors_auth_header_check;
ALTER TABLE public.company_mcp_connectors
    ADD CONSTRAINT company_mcp_connectors_auth_header_check
    CHECK (auth_header IS NULL OR auth_header ~ '^[A-Za-z0-9!#$%&''*+.^_`|~-]{1,128}$');

COMMENT ON COLUMN public.company_mcp_connectors.source_digest IS
    'SHA-256 identity of the installed endpoint/package descriptor. Trust confirms this exact digest.';
COMMENT ON COLUMN public.company_mcp_connectors.trust_state IS
    'Server-level trust gate. Discovery and execution require trusted.';
COMMENT ON COLUMN public.company_mcp_connectors.executor_namespace IS
    'Secret-free Executor integration namespace used for browser OAuth handoff.';
