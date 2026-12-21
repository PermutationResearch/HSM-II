-- Structured trace capture for every company-OS agent run.
-- One header row per run (chat or worker); one step row per LLM call / tool event.
-- Enables benchmark pack curation, offline eval replay, and root-cause analysis.

CREATE TABLE IF NOT EXISTS agent_run_traces (
    id               UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id       UUID        NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    run_id           UUID,                                -- references agent_runs(id) when available
    task_id          UUID,                                -- references tasks(id) when applicable
    actor            TEXT        NOT NULL,
    prompt_hash      TEXT        NOT NULL,                -- SHA-256 of the full constructed prompt
    context_snapshot JSONB       NOT NULL DEFAULT '{}',  -- keys of goals/skills/memories injected
    outcome          TEXT        NOT NULL,                -- 'success' | 'error' | 'timeout' | 'cancelled'
    failure_class    TEXT,                                -- populated when outcome != 'success'
    task_quality     SMALLINT,                           -- 0–100 quality score; null until scored
    total_turns      SMALLINT    NOT NULL DEFAULT 0,
    total_tool_calls SMALLINT    NOT NULL DEFAULT 0,
    total_tokens     INTEGER,
    latency_ms       INTEGER,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS agent_run_trace_steps (
    id         UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    trace_id   UUID        NOT NULL REFERENCES agent_run_traces(id) ON DELETE CASCADE,
    turn       SMALLINT    NOT NULL,
    step_kind  TEXT        NOT NULL,   -- 'llm_call' | 'tool_start' | 'tool_end' | 'decision'
    tool_name  TEXT,
    input      JSONB,
    output     JSONB,
    latency_ms INTEGER,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Efficient lookup by failure class for benchmark curation.
CREATE INDEX IF NOT EXISTS idx_art_company_failure
    ON agent_run_traces (company_id, failure_class, created_at DESC)
    WHERE failure_class IS NOT NULL;

-- General listing by outcome.
CREATE INDEX IF NOT EXISTS idx_art_company_outcome
    ON agent_run_traces (company_id, outcome, created_at DESC);

-- Join from agent_runs.
CREATE INDEX IF NOT EXISTS idx_art_run
    ON agent_run_traces (run_id)
    WHERE run_id IS NOT NULL;

-- Step lookup by trace.
CREATE INDEX IF NOT EXISTS idx_arts_trace
    ON agent_run_trace_steps (trace_id, turn);
