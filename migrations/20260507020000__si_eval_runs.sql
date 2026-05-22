-- Eval run results: one row per replay stage per proposal.
-- Separating into rows (rather than embedding in replay_report) allows querying
-- across proposals to spot which failure classes replay worst.

CREATE TABLE IF NOT EXISTS si_eval_runs (
    id          UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id  UUID        NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    proposal_id UUID        NOT NULL REFERENCES self_improvement_proposals(id) ON DELETE CASCADE,
    pack_id     UUID        REFERENCES si_benchmark_packs(id) ON DELETE SET NULL,
    -- 'statistical' : stage-1 recurrence check
    -- 'trace_replay': stage-2 deterministic check-function eval
    stage       TEXT        NOT NULL,
    result      JSONB       NOT NULL DEFAULT '{}',  -- full EvalResult JSON
    passed      BOOLEAN     NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_si_eval_runs_proposal
    ON si_eval_runs (proposal_id, stage, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_si_eval_runs_company
    ON si_eval_runs (company_id, passed, created_at DESC);
