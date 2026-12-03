-- Trace router lane: learned routing from production traces (not an LLM router).
-- Postgres holds versions + decision audit; training artifacts live on disk / Fil One.

CREATE TABLE IF NOT EXISTS trace_router_versions (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    version         TEXT NOT NULL,
    title           TEXT NOT NULL DEFAULT '',
    policy          JSONB NOT NULL DEFAULT '{}',
    evidence        JSONB NOT NULL DEFAULT '{}',
    activated_by    TEXT NOT NULL DEFAULT 'operator',
    activated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    is_active       BOOLEAN NOT NULL DEFAULT true,
    rolled_back_at  TIMESTAMPTZ,
    rollback_reason TEXT,
    CONSTRAINT uq_trace_router_version UNIQUE (company_id, version)
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_trace_router_one_active
    ON trace_router_versions(company_id)
    WHERE is_active;

CREATE INDEX IF NOT EXISTS idx_trace_router_versions_company
    ON trace_router_versions(company_id, activated_at DESC);

CREATE TABLE IF NOT EXISTS trace_router_export_runs (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id   UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    export_path  TEXT NOT NULL,
    row_count    INTEGER NOT NULL DEFAULT 0,
    window_days  INTEGER NOT NULL DEFAULT 7,
    metadata     JSONB NOT NULL DEFAULT '{}',
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_trace_router_exports_company
    ON trace_router_export_runs(company_id, created_at DESC);

CREATE TABLE IF NOT EXISTS trace_router_decisions (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    router_version_id UUID REFERENCES trace_router_versions(id) ON DELETE SET NULL,
    head              TEXT NOT NULL,
    decision          TEXT NOT NULL,
    confidence        REAL NOT NULL,
    escalate          BOOLEAN NOT NULL DEFAULT false,
    risk_level        TEXT,
    features          JSONB NOT NULL DEFAULT '{}',
    task_id           UUID,
    run_id            UUID,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_trace_router_decisions_company
    ON trace_router_decisions(company_id, created_at DESC);

COMMENT ON TABLE trace_router_versions IS
    'Activated trace-router policies (weights/thresholds). Consumed by worker path gate — not an LLM.';
