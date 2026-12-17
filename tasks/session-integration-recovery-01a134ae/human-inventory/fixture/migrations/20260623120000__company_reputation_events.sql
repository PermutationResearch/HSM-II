CREATE TABLE IF NOT EXISTS company_reputation_events (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID REFERENCES companies(id) ON DELETE SET NULL,
    task_id         UUID REFERENCES tasks(id) ON DELETE SET NULL,
    run_id          UUID,
    agent_ref       TEXT,
    subject_type    TEXT NOT NULL,
    subject_ref     TEXT NOT NULL,
    event_kind      TEXT NOT NULL,
    score           DOUBLE PRECISION,
    verdict         TEXT,
    source          TEXT NOT NULL DEFAULT 'reputation_api',
    payload         JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CHECK (score IS NULL OR (score >= 0.0 AND score <= 1.0)),
    CHECK (subject_type IN ('agent','task','tool','run','approval','company','external')),
    CHECK (event_kind IN (
        'query',
        'gate_escalation',
        'success',
        'failure',
        'correction',
        'approval',
        'rejection',
        'rollback'
    ))
);

CREATE INDEX IF NOT EXISTS idx_company_reputation_events_company_created
    ON company_reputation_events(company_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_company_reputation_events_task_created
    ON company_reputation_events(task_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_company_reputation_events_run_created
    ON company_reputation_events(run_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_company_reputation_events_subject_created
    ON company_reputation_events(subject_type, subject_ref, created_at DESC);
