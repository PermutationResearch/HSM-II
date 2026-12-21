-- Connector catalog as rows, so "any MCP server" is a product act instead of an
-- ops act.
--
-- Before this migration the catalog was a compile-time `Vec<ConnectorTemplate>`
-- in src/company_os/connectors.rs: eight vetted providers, no way to add a
-- ninth without a release. MCP servers could only be attached through the
-- `HSM_MCP_SERVERS` environment JSON, which no operator surface can reach.
--
-- Rows with `company_id IS NULL` are platform built-ins (the previous static
-- eight, seeded below). Rows with a company are that company's own registered
-- MCP servers. `company_connectors` stays what it always was — configured
-- instances with lifecycle and OAuth state; this table is the catalog those
-- instances are installed *from*.
--
-- Secrets never live here. `credential_ref` names an environment variable or a
-- credential key; the value is resolved at connect time by the same
-- secret-by-reference path the MCP transport already uses.
--
-- No RLS, deliberately: this table is read by the same handlers that scope
-- `company_connectors` by company_id in SQL, and that table carries no policy
-- either. Enabling RLS here without the matching session context would blank
-- the catalog for the runtime role.

CREATE TABLE IF NOT EXISTS public.company_mcp_connectors (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID REFERENCES public.companies(id) ON DELETE CASCADE,
    connector_key   TEXT NOT NULL,
    label           TEXT NOT NULL,
    category        TEXT NOT NULL DEFAULT 'generic',
    provider_key    TEXT NOT NULL,
    auth_mode       TEXT NOT NULL DEFAULT 'none',
    native_runtime  TEXT NOT NULL DEFAULT 'mcp',
    trigger_kinds   TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
    endpoint_url    TEXT,
    credential_ref  TEXT,
    scopes          TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
    notes           TEXT NOT NULL DEFAULT '',
    builtin         BOOLEAN NOT NULL DEFAULT FALSE,
    status          TEXT NOT NULL DEFAULT 'available',
    created_by      TEXT NOT NULL DEFAULT 'platform',
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT company_mcp_connectors_key_check
        CHECK (connector_key ~ '^[a-z0-9][a-z0-9_-]{0,63}$'),
    CONSTRAINT company_mcp_connectors_label_check
        CHECK (length(btrim(label)) > 0 AND octet_length(label) <= 200),
    CONSTRAINT company_mcp_connectors_provider_check
        CHECK (provider_key ~ '^[a-z0-9][a-z0-9_-]{0,63}$'),
    CONSTRAINT company_mcp_connectors_auth_mode_check
        CHECK (auth_mode IN ('none', 'bearer', 'api_key', 'oauth2')),
    CONSTRAINT company_mcp_connectors_status_check
        CHECK (status IN ('available', 'disabled')),
    CONSTRAINT company_mcp_connectors_notes_check
        CHECK (octet_length(notes) <= 2000),
    -- A built-in is a platform row and a platform row is a built-in.
    CONSTRAINT company_mcp_connectors_builtin_scope_check
        CHECK (builtin = (company_id IS NULL)),
    -- Company-registered entries are MCP servers: they must say where.
    CONSTRAINT company_mcp_connectors_endpoint_required_check
        CHECK (builtin OR endpoint_url IS NOT NULL),
    CONSTRAINT company_mcp_connectors_endpoint_shape_check
        CHECK (endpoint_url IS NULL
               OR (endpoint_url ~ '^https?://' AND octet_length(endpoint_url) <= 2000)),
    -- Secret material must never be pasted here: a reference is a name, and a
    -- name is all this column accepts.
    CONSTRAINT company_mcp_connectors_credential_ref_check
        CHECK (credential_ref IS NULL OR credential_ref ~ '^[A-Za-z_][A-Za-z0-9_]{0,127}$'),
    CONSTRAINT company_mcp_connectors_scopes_check
        CHECK (array_length(scopes, 1) IS NULL OR array_length(scopes, 1) <= 64),
    CONSTRAINT company_mcp_connectors_created_by_check
        CHECK (length(btrim(created_by)) > 0 AND octet_length(created_by) <= 200)
);

CREATE UNIQUE INDEX IF NOT EXISTS company_mcp_connectors_builtin_key_idx
    ON public.company_mcp_connectors(connector_key)
    WHERE company_id IS NULL;

CREATE UNIQUE INDEX IF NOT EXISTS company_mcp_connectors_company_key_idx
    ON public.company_mcp_connectors(company_id, connector_key)
    WHERE company_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS company_mcp_connectors_company_idx
    ON public.company_mcp_connectors(company_id, status, updated_at DESC);

-- Discovered-tool governance. A tool that arrived from `tools/list` on a server
-- nobody vetted is not runnable evidence of anything: it stays `unvetted` until
-- an operator promotes it, and the execution path refuses it by name until then.
CREATE TABLE IF NOT EXISTS public.company_mcp_connector_tools (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    connector_id      UUID NOT NULL,
    tool_name         TEXT NOT NULL,
    tool_key          TEXT NOT NULL,
    display_name      TEXT NOT NULL,
    description       TEXT NOT NULL DEFAULT '',
    input_schema      JSONB NOT NULL DEFAULT '{}'::jsonb,
    governance_state  TEXT NOT NULL DEFAULT 'unvetted',
    effect_class      TEXT NOT NULL DEFAULT 'propose_only',
    promoted_by       TEXT,
    promoted_at       TIMESTAMPTZ,
    discovered_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT company_mcp_connector_tools_name_check
        CHECK (length(btrim(tool_name)) > 0 AND octet_length(tool_name) <= 200),
    CONSTRAINT company_mcp_connector_tools_key_check
        CHECK (tool_key ~ '^[a-z0-9][a-z0-9_.:-]{0,190}$'),
    CONSTRAINT company_mcp_connector_tools_description_check
        CHECK (octet_length(description) <= 4000),
    CONSTRAINT company_mcp_connector_tools_schema_check
        CHECK (jsonb_typeof(input_schema) = 'object'
               AND octet_length(input_schema::text) <= 131072),
    CONSTRAINT company_mcp_connector_tools_state_check
        CHECK (governance_state IN ('unvetted', 'promoted', 'blocked')),
    CONSTRAINT company_mcp_connector_tools_effect_check
        CHECK (effect_class IN ('propose_only', 'read_only', 'effectful')),
    -- Promotion is an operator act with a name on it. An unvetted or blocked
    -- tool carries neither a promoter nor a promotion time.
    CONSTRAINT company_mcp_connector_tools_promotion_check
        CHECK ((governance_state = 'promoted')
               = (promoted_by IS NOT NULL AND promoted_at IS NOT NULL)),
    -- An unvetted tool is propose-only by construction; promotion is what
    -- widens the effect class.
    CONSTRAINT company_mcp_connector_tools_unvetted_effect_check
        CHECK (governance_state <> 'unvetted' OR effect_class = 'propose_only'),
    CONSTRAINT company_mcp_connector_tools_connector_fk
        FOREIGN KEY (connector_id) REFERENCES public.company_mcp_connectors(id)
        ON DELETE CASCADE,
    UNIQUE (company_id, connector_id, tool_name)
);

CREATE INDEX IF NOT EXISTS company_mcp_connector_tools_company_idx
    ON public.company_mcp_connector_tools(company_id, governance_state, updated_at DESC);

CREATE UNIQUE INDEX IF NOT EXISTS company_mcp_connector_tools_key_idx
    ON public.company_mcp_connector_tools(company_id, tool_key);

-- The previous static catalog, verbatim, as platform rows. `trigger_kinds` and
-- `native_runtime` are copied from the Rust structs so the served catalog shape
-- is unchanged for existing readers.
INSERT INTO public.company_mcp_connectors
    (company_id, connector_key, label, category, provider_key, auth_mode,
     native_runtime, trigger_kinds, notes, builtin, created_by)
VALUES
    (NULL, 'github', 'GitHub', 'dev', 'github', 'bearer',
     'native_or_mcp', ARRAY['webhook','poll'],
     'Code hosting, PRs, issues, and repo automation.', TRUE, 'platform'),
    (NULL, 'slack', 'Slack', 'comms', 'slack', 'bearer',
     'mcp_or_http', ARRAY['webhook','poll'],
     'Messaging, notifications, and incident-room automation.', TRUE, 'platform'),
    (NULL, 'notion', 'Notion', 'knowledge', 'notion', 'bearer',
     'mcp_or_http', ARRAY['poll'],
     'Docs, databases, and operational knowledge sync.', TRUE, 'platform'),
    (NULL, 'gmail_business', 'Gmail Business', 'email', 'gmail', 'oauth2',
     'mcp_or_http', ARRAY['webhook','poll'],
     'Mailbox workflows, operator queues, and outbound email automation.', TRUE, 'platform'),
    (NULL, 'google_ads', 'Google Ads', 'growth', 'google_ads', 'oauth2',
     'http', ARRAY['poll'],
     'Campaign metrics, budget reads, and reporting triggers.', TRUE, 'platform'),
    (NULL, 'stripe', 'Stripe', 'finance', 'stripe', 'bearer',
     'http', ARRAY['webhook'],
     'Billing events, subscriptions, and payment operations.', TRUE, 'platform'),
    (NULL, 'openapi', 'Generic OpenAPI', 'generic', 'openapi', 'api_key',
     'tool_source', ARRAY['manual'],
     'Import custom APIs into the Company OS tool catalog.', TRUE, 'platform'),
    (NULL, 'baselayer_browser', 'BaseLayer Browser Hosting', 'browser', 'baselayer', 'api_key',
     'provider_api', ARRAY['manual','poll'],
     'Self-hosted Chromium sessions via BaseLayer /v1 with CDP connect, release, logs, artifacts, regions, runtime profiles, and idempotency.',
     TRUE, 'platform')
ON CONFLICT DO NOTHING;

REVOKE ALL ON public.company_mcp_connectors, public.company_mcp_connector_tools FROM PUBLIC;
DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE, DELETE ON public.company_mcp_connectors TO hsm_company_runtime;
        GRANT SELECT, INSERT, UPDATE, DELETE ON public.company_mcp_connector_tools TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_mcp_connectors TO hsm_company_readonly;
        GRANT SELECT ON public.company_mcp_connector_tools TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT ALL ON public.company_mcp_connectors, public.company_mcp_connector_tools TO hsm_admin;
    END IF;
END
$do$;

COMMENT ON TABLE public.company_mcp_connectors IS
    'Connector catalog rows: platform built-ins (company_id IS NULL) plus company-registered MCP servers. Credential references only, never secret values.';
COMMENT ON TABLE public.company_mcp_connector_tools IS
    'Tools discovered from a registered MCP server. Unvetted and propose-only until an operator promotes them by name.';
