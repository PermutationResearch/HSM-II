-- Local MCP servers over stdio, so "add a server" stops meaning "run a server".
--
-- The registry shipped HTTP-only, which forced every local MCP server to become
-- a listening loopback port that somebody has to start, supervise, and keep
-- alive. That is not what MCP requires: the stdio transport spawns the server
-- as a child process and speaks over its pipes. No port, no supervisor, no
-- orphan when the runtime exits — the same shape every desktop MCP client uses
-- for local servers.
--
-- `env_refs` continues the secret-by-reference rule: it holds environment
-- variable NAMES to forward into the child, never values.

ALTER TABLE public.company_mcp_connectors
    ADD COLUMN IF NOT EXISTS transport TEXT NOT NULL DEFAULT 'http',
    ADD COLUMN IF NOT EXISTS command   TEXT,
    ADD COLUMN IF NOT EXISTS args      TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
    ADD COLUMN IF NOT EXISTS env_refs  TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[];

ALTER TABLE public.company_mcp_connectors
    DROP CONSTRAINT IF EXISTS company_mcp_connectors_transport_check;
ALTER TABLE public.company_mcp_connectors
    ADD CONSTRAINT company_mcp_connectors_transport_check
    CHECK (transport IN ('http', 'stdio'));

-- A built-in is a catalog entry with no transport of its own. A company row
-- must say exactly how to reach its server: a URL for http, a command for
-- stdio — and never the other one's field.
ALTER TABLE public.company_mcp_connectors
    DROP CONSTRAINT IF EXISTS company_mcp_connectors_endpoint_required_check;
ALTER TABLE public.company_mcp_connectors
    ADD CONSTRAINT company_mcp_connectors_transport_shape_check
    CHECK (
        builtin
        OR (transport = 'http'  AND endpoint_url IS NOT NULL AND command IS NULL)
        OR (transport = 'stdio' AND command IS NOT NULL AND endpoint_url IS NULL)
    );

-- A command is an executable name or path, not a shell line. Refusing the
-- shell metacharacters here means no registry row can smuggle one into a spawn.
ALTER TABLE public.company_mcp_connectors
    DROP CONSTRAINT IF EXISTS company_mcp_connectors_command_shape_check;
ALTER TABLE public.company_mcp_connectors
    ADD CONSTRAINT company_mcp_connectors_command_shape_check
    CHECK (
        command IS NULL
        -- Bounded by octet_length, not by a repetition count: POSIX regex caps
        -- those at 255 and Postgres rejects anything larger outright.
        OR (command ~ '^[A-Za-z0-9_./@+-]+$'
            AND octet_length(command) <= 512
            AND command !~ '\.\.')
    );

ALTER TABLE public.company_mcp_connectors
    DROP CONSTRAINT IF EXISTS company_mcp_connectors_args_bound_check;
ALTER TABLE public.company_mcp_connectors
    ADD CONSTRAINT company_mcp_connectors_args_bound_check
    CHECK (
        (array_length(args, 1) IS NULL OR array_length(args, 1) <= 64)
        AND octet_length(array_to_string(args, ' ')) <= 4096
    );

-- Names only. A value that reached this column would be a secret at rest in a
-- table that redaction does not cover.
ALTER TABLE public.company_mcp_connectors
    DROP CONSTRAINT IF EXISTS company_mcp_connectors_env_refs_shape_check;
ALTER TABLE public.company_mcp_connectors
    ADD CONSTRAINT company_mcp_connectors_env_refs_shape_check
    -- Element-wise validation without a subquery (CHECK forbids those): the
    -- names cannot contain a comma, so joining and matching a repeated
    -- identifier pattern validates every element at once.
    CHECK (
        (array_length(env_refs, 1) IS NULL OR array_length(env_refs, 1) <= 32)
        AND octet_length(array_to_string(env_refs, ',')) <= 4096
        AND array_to_string(env_refs, ',')
            ~ '^([A-Za-z_][A-Za-z0-9_]*)?(,[A-Za-z_][A-Za-z0-9_]*)*$'
    );

COMMENT ON COLUMN public.company_mcp_connectors.transport IS
    'http = streamable-HTTP endpoint; stdio = spawned child process over pipes (no listening port).';
COMMENT ON COLUMN public.company_mcp_connectors.env_refs IS
    'Environment variable NAMES forwarded into a stdio child. Never values.';
