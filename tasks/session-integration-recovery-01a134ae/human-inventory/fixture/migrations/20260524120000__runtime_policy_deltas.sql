-- Runtime policy deltas are the review-only bridge from eval/meta-harness
-- artifacts into Company OS governance. They do not change live worker behavior
-- until a later explicit RuntimePolicy activation path consumes approved rows.

CREATE TABLE IF NOT EXISTS runtime_policy_deltas (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    source          TEXT NOT NULL,
    source_ref      TEXT,
    title           TEXT NOT NULL,
    rationale       TEXT NOT NULL,
    delta           JSONB NOT NULL DEFAULT '{}',
    evidence        JSONB NOT NULL DEFAULT '{}',
    proposed_by     TEXT NOT NULL DEFAULT 'operator',
    status          TEXT NOT NULL DEFAULT 'pending_review',
    review_decision TEXT,
    reviewed_by     TEXT,
    reviewed_at     TIMESTAMPTZ,
    review_notes    TEXT,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT runtime_policy_deltas_status_chk CHECK (
        status IN ('pending_review', 'approved_review', 'rejected', 'superseded')
    ),
    CONSTRAINT runtime_policy_deltas_decision_chk CHECK (
        review_decision IS NULL OR review_decision IN ('approve', 'reject', 'supersede')
    )
);

CREATE INDEX IF NOT EXISTS idx_runtime_policy_deltas_company_status
    ON runtime_policy_deltas (company_id, status, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_runtime_policy_deltas_source
    ON runtime_policy_deltas (company_id, source, source_ref)
    WHERE source_ref IS NOT NULL;

COMMENT ON TABLE runtime_policy_deltas IS
    'Review-only proposed runtime policy changes from eval/meta-harness/self-improvement lanes. Approved rows are not live runtime policy until an explicit activation path consumes them.';
