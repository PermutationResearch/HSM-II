-- Productized Paperclip-parity runtime surfaces for Company OS.
-- Additive only: existing agents, skills, runs, spend, and receipts remain canonical.

CREATE TABLE IF NOT EXISTS company_external_adapter_installs (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    package_name        TEXT NOT NULL,
    package_version     TEXT,
    adapter_type        TEXT NOT NULL DEFAULT 'external',
    adapter_config      JSONB NOT NULL DEFAULT '{}'::jsonb,
    capabilities        JSONB NOT NULL DEFAULT '{}'::jsonb,
    status              TEXT NOT NULL DEFAULT 'installed',
    verification        JSONB NOT NULL DEFAULT '{}'::jsonb,
    migrated_agent_id   UUID REFERENCES company_agents(id) ON DELETE SET NULL,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_external_adapter_installs_status_chk
        CHECK (status IN ('installed', 'verified', 'needs_config', 'error', 'disabled')),
    CONSTRAINT uq_company_external_adapter_package
        UNIQUE (company_id, package_name)
);

CREATE INDEX IF NOT EXISTS idx_company_external_adapter_installs_company
    ON company_external_adapter_installs(company_id, created_at DESC);

CREATE TABLE IF NOT EXISTS company_routines (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    slug                TEXT NOT NULL,
    name                TEXT NOT NULL,
    description         TEXT NOT NULL DEFAULT '',
    owner_agent_id      UUID REFERENCES company_agents(id) ON DELETE SET NULL,
    schedule            JSONB NOT NULL DEFAULT '{}'::jsonb,
    trigger_config      JSONB NOT NULL DEFAULT '{}'::jsonb,
    env                 JSONB NOT NULL DEFAULT '{}'::jsonb,
    secrets             JSONB NOT NULL DEFAULT '{}'::jsonb,
    coalescing          JSONB NOT NULL DEFAULT '{}'::jsonb,
    actions             JSONB NOT NULL DEFAULT '[]'::jsonb,
    status              TEXT NOT NULL DEFAULT 'active',
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_routines_status_chk
        CHECK (status IN ('active', 'paused', 'disabled')),
    CONSTRAINT uq_company_routine_slug UNIQUE (company_id, slug)
);

CREATE INDEX IF NOT EXISTS idx_company_routines_company
    ON company_routines(company_id, status, created_at DESC);

CREATE TABLE IF NOT EXISTS company_agent_squads (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    slug                TEXT NOT NULL,
    name                TEXT NOT NULL,
    description         TEXT NOT NULL DEFAULT '',
    leader_agent_id     UUID REFERENCES company_agents(id) ON DELETE SET NULL,
    routing_policy      JSONB NOT NULL DEFAULT '{}'::jsonb,
    status              TEXT NOT NULL DEFAULT 'active',
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_agent_squads_status_chk
        CHECK (status IN ('active', 'paused', 'disabled')),
    CONSTRAINT uq_company_agent_squad_slug UNIQUE (company_id, slug)
);

CREATE INDEX IF NOT EXISTS idx_company_agent_squads_company
    ON company_agent_squads(company_id, status, created_at DESC);

CREATE TABLE IF NOT EXISTS company_agent_squad_members (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    squad_id            UUID NOT NULL REFERENCES company_agent_squads(id) ON DELETE CASCADE,
    member_agent_id     UUID REFERENCES company_agents(id) ON DELETE CASCADE,
    member_ref          TEXT NOT NULL DEFAULT '',
    role                TEXT NOT NULL DEFAULT 'member',
    routing_weight      INTEGER NOT NULL DEFAULT 100,
    status              TEXT NOT NULL DEFAULT 'active',
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_agent_squad_members_status_chk
        CHECK (status IN ('active', 'paused', 'disabled')),
    CONSTRAINT company_agent_squad_member_ref_chk
        CHECK (member_agent_id IS NOT NULL OR length(trim(member_ref)) > 0)
);

CREATE INDEX IF NOT EXISTS idx_company_agent_squad_members_squad
    ON company_agent_squad_members(company_id, squad_id, status);

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_agent_squad_member_agent
    ON company_agent_squad_members(company_id, squad_id, member_agent_id)
    WHERE member_agent_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS company_routine_runs (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    routine_id          UUID NOT NULL REFERENCES company_routines(id) ON DELETE CASCADE,
    task_id             UUID REFERENCES tasks(id) ON DELETE SET NULL,
    agent_run_id        UUID REFERENCES agent_runs(id) ON DELETE SET NULL,
    status              TEXT NOT NULL DEFAULT 'queued',
    env_snapshot        JSONB NOT NULL DEFAULT '{}'::jsonb,
    coalescing_key      TEXT,
    receipt             JSONB NOT NULL DEFAULT '{}'::jsonb,
    started_at          TIMESTAMPTZ,
    finished_at         TIMESTAMPTZ,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_routine_runs_status_chk
        CHECK (status IN ('queued', 'running', 'waiting_approval', 'success', 'error', 'cancelled', 'coalesced'))
);

CREATE INDEX IF NOT EXISTS idx_company_routine_runs_routine
    ON company_routine_runs(company_id, routine_id, created_at DESC);

CREATE UNIQUE INDEX IF NOT EXISTS uq_company_routine_runs_coalescing_open
    ON company_routine_runs(company_id, routine_id, coalescing_key)
    WHERE coalescing_key IS NOT NULL AND status IN ('queued', 'running', 'waiting_approval');

CREATE TABLE IF NOT EXISTS company_skill_installs (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    skill_slug          TEXT NOT NULL,
    source              TEXT NOT NULL DEFAULT 'company_skills',
    installed_by        TEXT NOT NULL DEFAULT 'operator',
    install_count       INTEGER NOT NULL DEFAULT 1,
    status              TEXT NOT NULL DEFAULT 'installed',
    metadata            JSONB NOT NULL DEFAULT '{}'::jsonb,
    installed_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_skill_installs_status_chk
        CHECK (status IN ('installed', 'disabled')),
    CONSTRAINT uq_company_skill_install UNIQUE (company_id, skill_slug)
);

CREATE INDEX IF NOT EXISTS idx_company_skill_installs_company
    ON company_skill_installs(company_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS company_sandbox_providers (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    name                TEXT NOT NULL,
    provider_type       TEXT NOT NULL,
    endpoint            TEXT,
    capabilities        JSONB NOT NULL DEFAULT '{}'::jsonb,
    diagnostics         JSONB NOT NULL DEFAULT '{}'::jsonb,
    status              TEXT NOT NULL DEFAULT 'registered',
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_sandbox_providers_status_chk
        CHECK (status IN ('registered', 'healthy', 'degraded', 'disabled', 'error')),
    CONSTRAINT uq_company_sandbox_provider UNIQUE (company_id, name)
);

CREATE INDEX IF NOT EXISTS idx_company_sandbox_providers_company
    ON company_sandbox_providers(company_id, status);

CREATE TABLE IF NOT EXISTS company_tenant_jwt_keys (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    kid                 TEXT NOT NULL,
    purpose             TEXT NOT NULL DEFAULT 'local_agent_writeback',
    status              TEXT NOT NULL DEFAULT 'active',
    public_jwk          JSONB NOT NULL DEFAULT '{}'::jsonb,
    metadata            JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    rotated_at          TIMESTAMPTZ,
    CONSTRAINT company_tenant_jwt_keys_status_chk
        CHECK (status IN ('active', 'rotated', 'revoked')),
    CONSTRAINT uq_company_tenant_jwt_kid UNIQUE (company_id, kid)
);

CREATE INDEX IF NOT EXISTS idx_company_tenant_jwt_keys_company
    ON company_tenant_jwt_keys(company_id, status);
