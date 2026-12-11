-- Governed Extension Center product surfaces.
--
-- These tables are projections and admission records only.  Trust, capability
-- grants, rollout authority, and execution remain owned by company_extensions,
-- the rollout ledger, and the extension host.  No table below stores a secret
-- value or an arbitrary native library path.

CREATE TABLE IF NOT EXISTS company_extension_mcp_declarations (
    declaration_id       UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id           UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    extension_row_id     UUID NOT NULL,
    extension_id         TEXT NOT NULL,
    extension_version    TEXT NOT NULL,
    name                 TEXT NOT NULL,
    transport            TEXT NOT NULL,
    endpoint             TEXT,
    command              TEXT,
    args                 JSONB NOT NULL DEFAULT '[]'::jsonb,
    env_refs             JSONB NOT NULL DEFAULT '[]'::jsonb,
    requested_capabilities JSONB NOT NULL DEFAULT '[]'::jsonb,
    status               TEXT NOT NULL DEFAULT 'pending_policy',
    broker               TEXT NOT NULL DEFAULT 'company_os',
    receipt_id           UUID,
    created_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_extension_mcp_declaration_extension_fk
        FOREIGN KEY (extension_row_id, company_id)
        REFERENCES company_extensions(id, company_id) ON DELETE CASCADE,
    CONSTRAINT company_extension_mcp_declaration_transport_chk
        CHECK (transport IN ('stdio', 'streamable_http')),
    CONSTRAINT company_extension_mcp_declaration_status_chk
        CHECK (status IN ('pending_policy', 'enabled', 'disabled', 'quarantined')),
    CONSTRAINT company_extension_mcp_declaration_broker_chk
        CHECK (broker = 'company_os'),
    CONSTRAINT company_extension_mcp_declaration_shape_chk
        CHECK (jsonb_typeof(args) = 'array'
               AND jsonb_typeof(env_refs) = 'array'
               AND jsonb_typeof(requested_capabilities) = 'array'),
    CONSTRAINT company_extension_mcp_declaration_no_inline_secret_chk
        CHECK (NOT (env_refs::text ~* '"(value|secret|token|password|credential)"\s*:'))
);

CREATE INDEX IF NOT EXISTS idx_company_extension_mcp_declarations_extension
    ON company_extension_mcp_declarations(company_id, extension_id, extension_version);

CREATE TABLE IF NOT EXISTS company_extension_broker_contributions (
    contribution_id     UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    extension_row_id    UUID NOT NULL,
    extension_id        TEXT NOT NULL,
    extension_version   TEXT NOT NULL,
    kind                TEXT NOT NULL,
    contract_schema     TEXT NOT NULL,
    capabilities        JSONB NOT NULL DEFAULT '[]'::jsonb,
    status              TEXT NOT NULL DEFAULT 'pending_policy',
    broker              TEXT NOT NULL,
    receipt_id          UUID,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_extension_broker_contribution_extension_fk
        FOREIGN KEY (extension_row_id, company_id)
        REFERENCES company_extensions(id, company_id) ON DELETE CASCADE,
    CONSTRAINT company_extension_broker_contribution_kind_chk
        CHECK (kind IN ('wasi_hostcall', 'gpui_surface')),
    CONSTRAINT company_extension_broker_contribution_status_chk
        CHECK (status IN ('pending_policy', 'enabled', 'disabled', 'quarantined')),
    CONSTRAINT company_extension_broker_contribution_broker_chk
        CHECK ((kind = 'wasi_hostcall' AND broker = 'company_os_wasi')
            OR (kind = 'gpui_surface' AND broker = 'company_os_gpui')),
    CONSTRAINT company_extension_broker_contribution_capabilities_chk
        CHECK (jsonb_typeof(capabilities) = 'array')
);

CREATE INDEX IF NOT EXISTS idx_company_extension_broker_contributions_extension
    ON company_extension_broker_contributions(company_id, extension_id, extension_version);

CREATE TABLE IF NOT EXISTS company_extension_dev_links (
    link_id             UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    extension_row_id    UUID NOT NULL,
    extension_id        TEXT NOT NULL,
    extension_version   TEXT NOT NULL,
    source_path         TEXT NOT NULL,
    source_digest       TEXT NOT NULL,
    hot_reload          BOOLEAN NOT NULL DEFAULT FALSE,
    status              TEXT NOT NULL DEFAULT 'linked',
    actor               TEXT NOT NULL,
    last_reload_at      TIMESTAMPTZ,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_extension_dev_link_extension_fk
        FOREIGN KEY (extension_row_id, company_id)
        REFERENCES company_extensions(id, company_id) ON DELETE CASCADE,
    CONSTRAINT company_extension_dev_link_digest_chk
        CHECK (source_digest ~ '^sha256:[A-Fa-f0-9]{64}$'),
    CONSTRAINT company_extension_dev_link_status_chk
        CHECK (status IN ('linked', 'reloaded', 'disabled', 'rejected'))
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_extension_dev_link_identity
    ON company_extension_dev_links(company_id, extension_id, extension_version, source_path);

CREATE TABLE IF NOT EXISTS company_extension_runtime_controls (
    company_id          UUID PRIMARY KEY REFERENCES companies(id) ON DELETE CASCADE,
    safe_mode           BOOLEAN NOT NULL DEFAULT FALSE,
    reason              TEXT,
    actor               TEXT,
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS company_extension_runtime_health (
    company_id          UUID NOT NULL,
    extension_row_id    UUID NOT NULL,
    extension_id        TEXT NOT NULL,
    extension_version   TEXT NOT NULL,
    crash_count         INTEGER NOT NULL DEFAULT 0,
    last_crash_at       TIMESTAMPTZ,
    last_reason         TEXT,
    quarantined_at      TIMESTAMPTZ,
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, extension_row_id),
    CONSTRAINT company_extension_runtime_health_extension_fk
        FOREIGN KEY (extension_row_id, company_id)
        REFERENCES company_extensions(id, company_id) ON DELETE CASCADE,
    CONSTRAINT company_extension_runtime_health_crash_chk
        CHECK (crash_count >= 0)
);

REVOKE ALL ON company_extension_mcp_declarations,
    company_extension_broker_contributions,
    company_extension_dev_links,
    company_extension_runtime_controls,
    company_extension_runtime_health FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON company_extension_mcp_declarations,
    company_extension_broker_contributions,
    company_extension_dev_links,
    company_extension_runtime_controls,
    company_extension_runtime_health TO hsm_company_runtime;
GRANT ALL ON company_extension_mcp_declarations,
    company_extension_broker_contributions,
    company_extension_dev_links,
    company_extension_runtime_controls,
    company_extension_runtime_health TO hsm_admin;
