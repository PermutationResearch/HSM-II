-- Reflex loop: skill snapshot on traces, failure taxonomy, re-run verification on promotions.

ALTER TABLE agent_run_traces
    ADD COLUMN IF NOT EXISTS skill_snapshot_slug TEXT,
    ADD COLUMN IF NOT EXISTS skill_snapshot_body_hash TEXT,
    ADD COLUMN IF NOT EXISTS error_taxonomy JSONB NOT NULL DEFAULT '{}';

ALTER TABLE trace_skill_promotions
    ADD COLUMN IF NOT EXISTS source_outcome TEXT NOT NULL DEFAULT 'success',
    ADD COLUMN IF NOT EXISTS error_taxonomy JSONB NOT NULL DEFAULT '{}',
    ADD COLUMN IF NOT EXISTS skill_snapshot_slug TEXT,
    ADD COLUMN IF NOT EXISTS skill_snapshot_body_hash TEXT,
    ADD COLUMN IF NOT EXISTS re_run_task_id UUID REFERENCES tasks(id) ON DELETE SET NULL,
    ADD COLUMN IF NOT EXISTS re_run_trace_id UUID REFERENCES agent_run_traces(id) ON DELETE SET NULL,
    ADD COLUMN IF NOT EXISTS re_run_outcome TEXT,
    ADD COLUMN IF NOT EXISTS re_run_at TIMESTAMPTZ;

CREATE INDEX IF NOT EXISTS idx_trace_skill_promotions_reflex_queue
    ON trace_skill_promotions(company_id, status, source_outcome, created_at DESC)
    WHERE status = 'proposed';

COMMENT ON COLUMN agent_run_traces.skill_snapshot_body_hash IS
    'SHA-256 of company_skills.body (or disk skill) active at run start — pairs trace with skill for Reflex reflection.';
COMMENT ON COLUMN trace_skill_promotions.re_run_outcome IS
    'success | error | timeout — populated when re_run_task_id execute-worker finishes and flushes a trace.';
