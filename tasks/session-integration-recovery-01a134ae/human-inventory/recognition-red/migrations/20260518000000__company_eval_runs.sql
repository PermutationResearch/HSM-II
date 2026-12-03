-- Per-company eval run history (Productization Phase 2c — dashboard read-side).
--
-- eval_scheduler.sh appends one row per completed run: the candidate id, the
-- scorer/harness git sha that produced the score (provenance — every verdict
-- is stamped with the instrument version, per the session's governance rule),
-- the headline metrics, and the full summary.json for richer UI drill-down.
--
-- This is the durable store the dashboard reads, and the spine Phase 3 hangs
-- governance off (kill-criteria evaluation, scorer-version drift detection).

CREATE TABLE IF NOT EXISTS company_eval_runs (
    id              UUID         PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID         NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    candidate       TEXT         NOT NULL,                    -- meta-harness candidate dir, e.g. iter00_140620
    scorer_version  TEXT,                                     -- git short sha of the harness that scored this run
    n_tasks         INT          NOT NULL DEFAULT 0,
    mean_score      NUMERIC,
    finalize_rate   NUMERIC,
    error_rate      NUMERIC,
    pass_threshold  NUMERIC      NOT NULL DEFAULT 0.75,        -- the bar this run was judged against
    passed          BOOL         NOT NULL DEFAULT FALSE,       -- mean_score >= pass_threshold
    summary         JSONB        NOT NULL DEFAULT '{}'::jsonb, -- full summary.json for drill-down
    started_at      TIMESTAMPTZ,
    finished_at     TIMESTAMPTZ  NOT NULL DEFAULT now(),
    created_at      TIMESTAMPTZ  NOT NULL DEFAULT now()
);

COMMENT ON TABLE company_eval_runs IS
    'Per-company eval run history. One row per scheduler run; scorer_version stamps the harness git sha for provenance/drift detection.';

COMMENT ON COLUMN company_eval_runs.scorer_version IS
    'git short sha of the harness at run time. Insights derived under a different sha are stale and must be re-derived (governance invariant).';

-- Primary access pattern: latest N runs for one company, newest first.
CREATE INDEX IF NOT EXISTS idx_company_eval_runs_company
    ON company_eval_runs (company_id, finished_at DESC);
