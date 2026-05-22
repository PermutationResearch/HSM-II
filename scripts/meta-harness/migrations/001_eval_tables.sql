-- Meta-Harness Eval Persistence Schema
-- Run in Supabase SQL Editor to create required tables.
--
-- Enables: production dashboards, time-window queries, leaderboards,
--          token economics tracking, Pareto frontier history.

-- Eval runs (one per harness iteration)
CREATE TABLE IF NOT EXISTS eval_runs (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    candidate_id    text NOT NULL,
    company_id      text NOT NULL,
    created_at      timestamptz DEFAULT now(),
    mean_score      float4,
    finalize_rate   float4,
    error_rate      float4,
    mean_latency_s  float4,
    mean_tool_calls float4,
    total_tokens    int4 DEFAULT 0,
    mean_tokens_per_task float4 DEFAULT 0,
    total_llm_calls int4 DEFAULT 0,
    dominant_failure text,
    generation      int4 DEFAULT 0,
    model           text,
    n_tasks         int4
);

-- Per-task scores (many per run)
CREATE TABLE IF NOT EXISTS eval_task_scores (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    run_id          uuid REFERENCES eval_runs(id) ON DELETE CASCADE,
    label           text NOT NULL,
    persona         text,
    score           float4,
    kpi_score       float4,
    finalized       bool,
    tool_calls      int4,
    latency_s       float4,
    error           bool,
    failure_type    text,
    intervention    text,
    scorer          text,
    prompt_tokens   int4 DEFAULT 0,
    completion_tokens int4 DEFAULT 0,
    created_at      timestamptz DEFAULT now()
);

-- Pareto frontier tracking (historical + current)
CREATE TABLE IF NOT EXISTS eval_frontier (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    candidate_id    text NOT NULL,
    company_id      text NOT NULL,
    mean_score      float4,
    mean_latency_s  float4,
    total_tokens    int4 DEFAULT 0,
    created_at      timestamptz DEFAULT now(),
    is_pareto       bool DEFAULT true
);

-- Indexes for dashboard queries
CREATE INDEX IF NOT EXISTS idx_eval_runs_company_time
    ON eval_runs(company_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_eval_runs_model
    ON eval_runs(model, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_eval_task_scores_run
    ON eval_task_scores(run_id);

CREATE INDEX IF NOT EXISTS idx_eval_task_scores_failure
    ON eval_task_scores(failure_type, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_eval_frontier_company
    ON eval_frontier(company_id, is_pareto, created_at DESC);

-- Useful views for dashboards

-- Latest run per company
CREATE OR REPLACE VIEW v_latest_eval_runs AS
SELECT DISTINCT ON (company_id)
    *
FROM eval_runs
ORDER BY company_id, created_at DESC;

-- Score trend (last 30 runs per company)
CREATE OR REPLACE VIEW v_score_trend AS
SELECT
    company_id,
    candidate_id,
    created_at,
    mean_score,
    mean_latency_s,
    total_tokens,
    dominant_failure,
    model,
    generation
FROM eval_runs
ORDER BY company_id, created_at DESC
LIMIT 30;

-- Failure distribution (for failure taxonomy dashboard)
CREATE OR REPLACE VIEW v_failure_distribution AS
SELECT
    failure_type,
    COUNT(*) as count,
    AVG(score) as avg_score,
    AVG(latency_s) as avg_latency
FROM eval_task_scores
WHERE created_at > now() - interval '7 days'
GROUP BY failure_type
ORDER BY count DESC;
