-- Trace router deltas: eval/harness → review → activate (mirrors runtime_policy_deltas).

CREATE TABLE IF NOT EXISTS trace_router_deltas (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    source          TEXT NOT NULL,
    source_ref      TEXT,
    title           TEXT NOT NULL,
    rationale       TEXT NOT NULL,
    policy          JSONB NOT NULL DEFAULT '{}',
    evidence        JSONB NOT NULL DEFAULT '{}',
    proposed_by     TEXT NOT NULL DEFAULT 'trace_router_train',
    status          TEXT NOT NULL DEFAULT 'pending_review',
    review_decision TEXT,
    reviewed_by     TEXT,
    reviewed_at     TIMESTAMPTZ,
    review_notes    TEXT,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT trace_router_deltas_status_chk CHECK (
        status IN ('pending_review', 'approved_review', 'rejected', 'superseded')
    ),
    CONSTRAINT trace_router_deltas_decision_chk CHECK (
        review_decision IS NULL OR review_decision IN ('approve', 'reject', 'supersede')
    )
);

CREATE INDEX IF NOT EXISTS idx_trace_router_deltas_company_status
    ON trace_router_deltas (company_id, status, created_at DESC);

COMMENT ON TABLE trace_router_deltas IS
    'Proposed trace-router policy changes from nightly train or meta-harness. Activate into trace_router_versions after review.';
