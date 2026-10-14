-- PEEK-style context map proposals from agent_run_traces (governance-gated promotion).

CREATE TABLE IF NOT EXISTS context_map_proposals (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    trace_id            UUID NOT NULL REFERENCES agent_run_traces(id) ON DELETE CASCADE,
    task_id             UUID REFERENCES tasks(id) ON DELETE SET NULL,
    source_outcome      TEXT NOT NULL DEFAULT 'success',
    distill_summary     TEXT NOT NULL DEFAULT '',
    proposed_edits      JSONB NOT NULL DEFAULT '[]',
    proposed_body       TEXT NOT NULL DEFAULT '',
    proposed_by         TEXT NOT NULL DEFAULT 'peek_trace',
    status              TEXT NOT NULL DEFAULT 'proposed',
    verifier            TEXT,
    verifier_notes      TEXT,
    verified_at         TIMESTAMPTZ,
    promoted_memory_id  UUID REFERENCES company_memory_entries(id) ON DELETE SET NULL,
    superseded_memory_id UUID REFERENCES company_memory_entries(id) ON DELETE SET NULL,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT context_map_proposals_status_chk CHECK (
        status IN ('proposed', 'promoted', 'rejected')
    )
);

CREATE INDEX IF NOT EXISTS idx_context_map_proposals_company_status
    ON context_map_proposals(company_id, status, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_context_map_proposals_trace
    ON context_map_proposals(trace_id);

COMMENT ON TABLE context_map_proposals IS
    'Trace-distilled orientation map edits. Promoted rows become shared context_map memory entries after verifier approval.';
