-- Chrome DevTools for agents as a governed local MCP capability.
--
-- The server is pinned instead of following `@latest`: Company OS must be able
-- to reconstruct the executable descriptor an operator reviewed. It starts an
-- isolated Chrome profile, redacts sensitive network headers, and disables the
-- two upstream telemetry paths by default. Individual tools discovered from
-- this server still enter `company_mcp_connector_tools` as unvetted and
-- propose-only; the existing per-company promotion gate remains authoritative.

ALTER TABLE public.company_mcp_connectors
    DROP CONSTRAINT IF EXISTS company_mcp_connectors_source_digest_check;
ALTER TABLE public.company_mcp_connectors
    ADD CONSTRAINT company_mcp_connectors_source_digest_check
    CHECK (
        (company_id IS NULL AND source_digest IS NULL)
        OR source_digest ~ '^sha256:[0-9a-f]{64}$'
    );

INSERT INTO public.company_mcp_connectors
    (company_id, connector_key, label, category, provider_key, auth_mode,
     native_runtime, trigger_kinds, notes, builtin, status, created_by,
     transport, command, args, env_refs, source_version, source_digest,
     trust_state, auth_state, connection_state)
VALUES
    (NULL, 'chrome_devtools', 'Chrome DevTools for agents', 'browser',
     'chrome_devtools', 'none', 'mcp', ARRAY['manual'],
     'Isolated local Chrome inspection, automation, emulation, console/network debugging, accessibility checks, screenshots, Lighthouse, and performance traces through the official Chrome DevTools MCP server. Browser content is sensitive; discovered tools require per-company promotion.',
     TRUE, 'available', 'platform', 'stdio', 'npx',
     ARRAY['-y', 'chrome-devtools-mcp@1.9.0', '--headless', '--isolated',
           '--no-performance-crux', '--no-usage-statistics',
           '--redact-network-headers'],
     ARRAY[]::TEXT[], '1.9.0',
     'sha256:ad8225630685cf4fe77d81398632059764b6eb6b0adba27cb8bd8255f8bc2c66',
     'trusted', 'not_required', 'installed')
ON CONFLICT DO NOTHING;
