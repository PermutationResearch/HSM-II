-- Native Company OS snapshot serving + held-out promotion experiment registry.

CREATE TABLE IF NOT EXISTS company_snapshots (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    task_id UUID REFERENCES tasks(id) ON DELETE SET NULL,
    run_id UUID REFERENCES agent_runs(id) ON DELETE SET NULL,
    workflow TEXT NOT NULL DEFAULT '',
    source_system TEXT NOT NULL DEFAULT '',
    version INTEGER NOT NULL,
    hash TEXT NOT NULL,
    state JSONB NOT NULL DEFAULT '{}',
    dom_summary TEXT,
    screenshot_ref TEXT,
    golden_labels JSONB NOT NULL DEFAULT '{}',
    metadata JSONB NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (company_id, workflow, source_system, version),
    UNIQUE (company_id, hash)
);

CREATE INDEX IF NOT EXISTS idx_company_snapshots_company_created
    ON company_snapshots (company_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_company_snapshots_workflow
    ON company_snapshots (company_id, workflow, source_system, version DESC);

CREATE TABLE IF NOT EXISTS company_promotion_experiments (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    candidate_slug TEXT NOT NULL,
    candidate_version TEXT NOT NULL,
    baseline_version TEXT,
    status TEXT NOT NULL DEFAULT 'candidate',
    held_out_snapshot_ids UUID[] NOT NULL DEFAULT '{}',
    metrics JSONB NOT NULL DEFAULT '{}',
    decision JSONB NOT NULL DEFAULT '{}',
    rollback JSONB NOT NULL DEFAULT '{}',
    promoted_at TIMESTAMPTZ,
    rolled_back_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_company_promotion_experiments_company_created
    ON company_promotion_experiments (company_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_company_promotion_experiments_candidate
    ON company_promotion_experiments (company_id, candidate_slug, candidate_version);
