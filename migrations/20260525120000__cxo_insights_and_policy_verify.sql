-- CXO dashboard persistence, scheduled insight checks, and runtime policy verifier columns.

CREATE TABLE IF NOT EXISTS executive_dashboard_versions (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    version         TEXT NOT NULL,
    title           TEXT NOT NULL,
    spec            JSONB NOT NULL DEFAULT '{}',
    source_preview  JSONB NOT NULL DEFAULT '{}',
    status          TEXT NOT NULL DEFAULT 'draft',
    activated_by    TEXT,
    activated_at    TIMESTAMPTZ,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT executive_dashboard_versions_status_chk CHECK (
        status IN ('draft', 'active', 'superseded')
    ),
    CONSTRAINT uq_executive_dashboard_version UNIQUE (company_id, version)
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_executive_dashboard_one_active
    ON executive_dashboard_versions(company_id)
    WHERE status = 'active';

CREATE INDEX IF NOT EXISTS idx_executive_dashboard_versions_company
    ON executive_dashboard_versions(company_id, created_at DESC);

CREATE TABLE IF NOT EXISTS scheduled_insight_checks (
    id                      UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id              UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    dashboard_version_id    UUID REFERENCES executive_dashboard_versions(id) ON DELETE SET NULL,
    title                   TEXT NOT NULL,
    check_kind              TEXT NOT NULL DEFAULT 'kpi_threshold',
    spec                    JSONB NOT NULL DEFAULT '{}',
    interval_sec            INT NOT NULL DEFAULT 86400,
    status                  TEXT NOT NULL DEFAULT 'active',
    last_run_at             TIMESTAMPTZ,
    last_value              JSONB,
    baseline_value          JSONB,
    anomaly_count           INT NOT NULL DEFAULT 0,
    created_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT scheduled_insight_checks_status_chk CHECK (
        status IN ('active', 'paused', 'superseded')
    )
);

CREATE INDEX IF NOT EXISTS idx_scheduled_insight_checks_company_status
    ON scheduled_insight_checks(company_id, status, last_run_at);

ALTER TABLE runtime_policy_deltas
    ADD COLUMN IF NOT EXISTS verifier TEXT,
    ADD COLUMN IF NOT EXISTS verified_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS verifier_notes TEXT;

COMMENT ON TABLE executive_dashboard_versions IS
    'Persisted DB-to-CXO dashboard specs promoted from db-preview after operator approval.';
COMMENT ON TABLE scheduled_insight_checks IS
    'Recurring insight checks installed from DB-to-CXO; anomaly worker creates tasks on breach.';
