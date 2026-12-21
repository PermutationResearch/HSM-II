-- Versioned patch registry: every proposed fix becomes a versioned artifact with
-- explicit scope, guardrails, and a promotion lifecycle (pending → canary → promoted | rolled_back).

CREATE TABLE IF NOT EXISTS si_patch_versions (
    id                     UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id             UUID        NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    proposal_id            UUID        NOT NULL REFERENCES self_improvement_proposals(id) ON DELETE CASCADE,
    version                INTEGER     NOT NULL DEFAULT 1,
    patch                  JSONB       NOT NULL DEFAULT '{}',
    -- 'prompt_prefix' | 'skill_markdown' | 'tool_description'
    scope                  TEXT        NOT NULL,
    prohibited_surfaces    TEXT[]      NOT NULL DEFAULT '{}',
    rollback_condition     TEXT,       -- human-readable trigger (e.g. "effectiveness_score < 0.30 after 48h")
    expected_failure_delta DOUBLE PRECISION,  -- e.g. -0.40 means 40% fewer failures expected
    expected_quality_delta DOUBLE PRECISION,
    -- 'pending' | 'canary' | 'promoted' | 'rolled_back'
    promotion_state        TEXT        NOT NULL DEFAULT 'pending',
    canary_fraction        DOUBLE PRECISION NOT NULL DEFAULT 0.20,
    canary_started_at      TIMESTAMPTZ,
    promoted_at            TIMESTAMPTZ,
    rolled_back_at         TIMESTAMPTZ,
    rollback_reason        TEXT,
    created_at             TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (proposal_id, version),
    CONSTRAINT si_patch_versions_state_chk CHECK (
        promotion_state IN ('pending', 'canary', 'promoted', 'rolled_back')
    )
);

-- Canary metrics snapshot: written by check-effectiveness and the weekly nudge job.
CREATE TABLE IF NOT EXISTS si_canary_metrics (
    id               UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    patch_version_id UUID        NOT NULL REFERENCES si_patch_versions(id) ON DELETE CASCADE,
    company_id       UUID        NOT NULL,
    measured_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    run_count        INTEGER     NOT NULL DEFAULT 0,
    failure_rate     DOUBLE PRECISION,
    success_rate     DOUBLE PRECISION,
    quality_score    DOUBLE PRECISION,
    latency_p50_ms   INTEGER,
    token_cost_avg   DOUBLE PRECISION,
    human_overrides  INTEGER     NOT NULL DEFAULT 0,
    -- 0.4*Δfailure + 0.3*Δsuccess + 0.2*Δquality - 0.1*Δcost; null until baseline exists
    promotion_score  DOUBLE PRECISION
);

CREATE INDEX IF NOT EXISTS idx_si_patch_versions_company
    ON si_patch_versions (company_id, promotion_state, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_si_patch_versions_proposal
    ON si_patch_versions (proposal_id, version);

CREATE INDEX IF NOT EXISTS idx_si_canary_metrics_pv
    ON si_canary_metrics (patch_version_id, measured_at DESC);
