-- Native Company OS Scenario Lab: decision rehearsal, forecasts, and "what if" runs.
CREATE TABLE IF NOT EXISTS company_scenarios (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    task_id         UUID REFERENCES tasks(id) ON DELETE SET NULL,
    title           TEXT NOT NULL,
    prompt          TEXT NOT NULL,
    scenario_type   TEXT NOT NULL DEFAULT 'what_if',
    status          TEXT NOT NULL DEFAULT 'draft',
    assumptions     JSONB NOT NULL DEFAULT '[]'::jsonb,
    data_inputs     JSONB NOT NULL DEFAULT '[]'::jsonb,
    created_by      TEXT NOT NULL DEFAULT 'operator',
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (scenario_type IN ('what_if','forecast','risk','capacity','demand','decision')),
    CHECK (status IN ('draft','ready','running','completed','failed','archived'))
);

CREATE INDEX IF NOT EXISTS idx_company_scenarios_company_time
    ON company_scenarios(company_id, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_company_scenarios_company_status
    ON company_scenarios(company_id, status);

CREATE TABLE IF NOT EXISTS company_scenario_runs (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    scenario_id         UUID NOT NULL REFERENCES company_scenarios(id) ON DELETE CASCADE,
    task_id             UUID REFERENCES tasks(id) ON DELETE SET NULL,
    status              TEXT NOT NULL DEFAULT 'queued',
    method              TEXT NOT NULL DEFAULT 'company_os_native',
    prompt              TEXT NOT NULL DEFAULT '',
    assumptions         JSONB NOT NULL DEFAULT '[]'::jsonb,
    data_used           JSONB NOT NULL DEFAULT '[]'::jsonb,
    simulated_agents    JSONB NOT NULL DEFAULT '[]'::jsonb,
    timeline            JSONB NOT NULL DEFAULT '[]'::jsonb,
    recommendations     JSONB NOT NULL DEFAULT '[]'::jsonb,
    confidence          DOUBLE PRECISION NOT NULL DEFAULT 0.65,
    receipt             JSONB NOT NULL DEFAULT '{}'::jsonb,
    started_at          TIMESTAMPTZ,
    finished_at         TIMESTAMPTZ,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (status IN ('queued','running','completed','failed','cancelled'))
);

CREATE INDEX IF NOT EXISTS idx_company_scenario_runs_company_time
    ON company_scenario_runs(company_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_company_scenario_runs_scenario_time
    ON company_scenario_runs(scenario_id, created_at DESC);

CREATE TABLE IF NOT EXISTS company_scenario_events (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    scenario_id     UUID NOT NULL REFERENCES company_scenarios(id) ON DELETE CASCADE,
    run_id          UUID REFERENCES company_scenario_runs(id) ON DELETE CASCADE,
    task_id         UUID REFERENCES tasks(id) ON DELETE SET NULL,
    seq             INTEGER NOT NULL,
    event_type      TEXT NOT NULL,
    actor           TEXT NOT NULL DEFAULT 'scenario_lab',
    payload         JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE(run_id, seq)
);

CREATE INDEX IF NOT EXISTS idx_company_scenario_events_run_seq
    ON company_scenario_events(run_id, seq ASC);

CREATE INDEX IF NOT EXISTS idx_company_scenario_events_company_time
    ON company_scenario_events(company_id, created_at DESC);

CREATE TABLE IF NOT EXISTS company_scenario_reports (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    scenario_id         UUID NOT NULL REFERENCES company_scenarios(id) ON DELETE CASCADE,
    run_id              UUID NOT NULL REFERENCES company_scenario_runs(id) ON DELETE CASCADE,
    task_id             UUID REFERENCES tasks(id) ON DELETE SET NULL,
    title               TEXT NOT NULL,
    summary             TEXT NOT NULL DEFAULT '',
    markdown            TEXT NOT NULL DEFAULT '',
    assumptions         JSONB NOT NULL DEFAULT '[]'::jsonb,
    data_used           JSONB NOT NULL DEFAULT '[]'::jsonb,
    recommendations     JSONB NOT NULL DEFAULT '[]'::jsonb,
    tasks_created       JSONB NOT NULL DEFAULT '[]'::jsonb,
    proof               JSONB NOT NULL DEFAULT '{}'::jsonb,
    status              TEXT NOT NULL DEFAULT 'completed',
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_company_scenario_reports_run
    ON company_scenario_reports(run_id);

CREATE INDEX IF NOT EXISTS idx_company_scenario_reports_company_time
    ON company_scenario_reports(company_id, created_at DESC);
