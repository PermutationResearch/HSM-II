-- Human-review queue (Productization Phase 3, step 3).
--
-- The automated scorer can be confidently wrong (this session proved it:
-- task_state read 0.25 for months and was 100% scaffolding artifact). A
-- sampled human check is the ONLY thing that catches the verifier itself
-- being fooled. This table holds a sampled % of scored turns for a human to
-- AGREE with or OVERRIDE; the override rate is the measurable convincing-vs-
-- correct gap, surfaced per company on the dashboard.

CREATE TABLE IF NOT EXISTS company_eval_reviews (
    id               UUID         PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id       UUID         NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    run_id           UUID         REFERENCES company_eval_runs(id) ON DELETE CASCADE,
    candidate        TEXT         NOT NULL,                    -- meta-harness candidate dir (traceability)
    task_label       TEXT         NOT NULL,
    scorer           TEXT         NOT NULL,
    scorer_version   TEXT,                                     -- which instrument produced auto_score
    prompt           TEXT,                                     -- the business task the agent received
    agent_answer     TEXT,                                     -- what the agent produced (for the human to judge)
    auto_score       NUMERIC,                                  -- the automated KPI score for this task
    auto_passed      BOOL,                                     -- automated pass verdict
    status           TEXT         NOT NULL DEFAULT 'pending',  -- pending | agree | override
    reviewer         TEXT,                                     -- who reviewed
    reviewer_verdict TEXT,                                     -- on override: the human's correct pass|fail
    note             TEXT,
    reviewed_at      TIMESTAMPTZ,
    created_at       TIMESTAMPTZ  NOT NULL DEFAULT now(),
    CONSTRAINT ck_review_status CHECK (status IN ('pending', 'agree', 'override')),
    CONSTRAINT ck_review_verdict CHECK (
        reviewer_verdict IS NULL OR reviewer_verdict IN ('pass', 'fail')
    ),
    -- An override must record what the human says the verdict should have been.
    CONSTRAINT ck_review_override_has_verdict CHECK (
        status <> 'override' OR reviewer_verdict IS NOT NULL
    )
);

COMMENT ON TABLE company_eval_reviews IS
    'Sampled human review of scored turns. status=override means a human judged the automated scorer wrong; the override rate is the per-company convincing-vs-correct signal.';

-- Primary access patterns: the pending queue, and the override rate.
CREATE INDEX IF NOT EXISTS idx_company_eval_reviews_queue
    ON company_eval_reviews (company_id, status, created_at DESC);
