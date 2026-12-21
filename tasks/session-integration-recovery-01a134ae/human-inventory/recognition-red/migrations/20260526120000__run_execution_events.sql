-- Per-run execution trace (TurnPlan phases, harness, tools, fallbacks) — analytics + replay.

CREATE TABLE IF NOT EXISTS run_execution_events (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    run_id          UUID NOT NULL REFERENCES agent_runs(id) ON DELETE CASCADE,
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    task_id         UUID REFERENCES tasks(id) ON DELETE SET NULL,
    event_seq       BIGINT NOT NULL,
    event_type      TEXT NOT NULL,
    phase           TEXT,
    ts              TIMESTAMPTZ NOT NULL DEFAULT now(),
    lane            TEXT,
    backend         TEXT,
    model           TEXT,
    tool_name       TEXT,
    duration_ms     INTEGER,
    error_code      TEXT,
    fallback_reason TEXT,
    payload         JSONB NOT NULL DEFAULT '{}'::jsonb,
    CONSTRAINT run_execution_events_run_seq_uq UNIQUE (run_id, event_seq)
);

CREATE INDEX IF NOT EXISTS idx_run_execution_events_run_seq
    ON run_execution_events (run_id, event_seq ASC);

CREATE INDEX IF NOT EXISTS idx_run_execution_events_company_ts
    ON run_execution_events (company_id, ts DESC);
