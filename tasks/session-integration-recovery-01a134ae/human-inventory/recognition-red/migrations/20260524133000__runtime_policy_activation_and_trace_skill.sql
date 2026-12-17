-- Activation/promotion ledgers for closing the eval -> runtime and trace -> skill loops.
-- These tables are intentionally narrow: proposals become live only through explicit,
-- audited activation or verifier approval.

CREATE TABLE IF NOT EXISTS runtime_policy_versions (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    source_delta_id UUID REFERENCES runtime_policy_deltas(id) ON DELETE SET NULL,
    version         TEXT NOT NULL,
    title           TEXT NOT NULL,
    policy          JSONB NOT NULL DEFAULT '{}',
    evidence        JSONB NOT NULL DEFAULT '{}',
    activated_by    TEXT NOT NULL DEFAULT 'operator',
    activated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    is_active       BOOLEAN NOT NULL DEFAULT true,
    rolled_back_at  TIMESTAMPTZ,
    rollback_reason TEXT,
    CONSTRAINT uq_runtime_policy_version UNIQUE (company_id, version)
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_runtime_policy_one_active
    ON runtime_policy_versions(company_id)
    WHERE is_active;

CREATE INDEX IF NOT EXISTS idx_runtime_policy_versions_company
    ON runtime_policy_versions(company_id, activated_at DESC);

COMMENT ON TABLE runtime_policy_versions IS
    'Explicitly activated RuntimePolicy versions consumed by Company OS worker context and telemetry.';

CREATE TABLE IF NOT EXISTS trace_skill_promotions (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    trace_id            UUID NOT NULL REFERENCES agent_run_traces(id) ON DELETE CASCADE,
    proposed_skill_slug TEXT NOT NULL,
    proposed_name       TEXT NOT NULL DEFAULT '',
    proposed_description TEXT NOT NULL DEFAULT '',
    proposed_body       TEXT NOT NULL DEFAULT '',
    proposed_memory_title TEXT,
    proposed_memory_body  TEXT,
    proposed_memory_tags  TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
    proposed_by         TEXT NOT NULL DEFAULT 'trace2skill',
    status              TEXT NOT NULL DEFAULT 'proposed',
    verifier            TEXT,
    verifier_notes      TEXT,
    verified_at         TIMESTAMPTZ,
    promoted_skill_id   UUID REFERENCES company_skills(id) ON DELETE SET NULL,
    promoted_memory_id  UUID REFERENCES company_memory_entries(id) ON DELETE SET NULL,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT trace_skill_promotions_status_chk CHECK (
        status IN ('proposed', 'verified', 'promoted', 'rejected')
    )
);

CREATE INDEX IF NOT EXISTS idx_trace_skill_promotions_company_status
    ON trace_skill_promotions(company_id, status, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_trace_skill_promotions_trace
    ON trace_skill_promotions(trace_id);

COMMENT ON TABLE trace_skill_promotions IS
    'Approval-gated trace -> skill/memory promotion ledger. Proposed artifacts are inert until verifier approval.';
