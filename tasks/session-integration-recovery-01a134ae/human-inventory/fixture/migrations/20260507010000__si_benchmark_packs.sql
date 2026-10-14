-- Benchmark packs: curated sets of traces used for offline eval replay.
-- Each pack is frozen before use in replay so results are reproducible.

CREATE TABLE IF NOT EXISTS si_benchmark_packs (
    id            UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id    UUID        NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    failure_class TEXT        NOT NULL,
    name          TEXT        NOT NULL,
    description   TEXT,
    frozen_at     TIMESTAMPTZ,           -- null = mutable; set when first used in replay
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Traces belonging to a benchmark pack, labelled by role.
CREATE TABLE IF NOT EXISTS si_benchmark_traces (
    id                UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    pack_id           UUID        NOT NULL REFERENCES si_benchmark_packs(id) ON DELETE CASCADE,
    trace_id          UUID        NOT NULL REFERENCES agent_run_traces(id) ON DELETE CASCADE,
    -- 'target'           : trace that should improve after the patch (was a failure of this class)
    -- 'neighbor'         : different-class trace; patch should not break it
    -- 'regression_guard' : success trace that must remain successful after the patch
    role              TEXT        NOT NULL,
    expected_outcome  TEXT        NOT NULL,  -- 'success' | 'error'
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (pack_id, trace_id)
);

-- Per-class check functions: machine-verifiable invariants that every run must satisfy.
CREATE TABLE IF NOT EXISTS si_check_functions (
    id             UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id     UUID        NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    failure_class  TEXT,                    -- null = applies to all classes globally
    invariant_name TEXT        NOT NULL,
    description    TEXT        NOT NULL,
    check_body     TEXT        NOT NULL,    -- the pattern/expression to evaluate
    -- 'must_contain'     : output must contain check_body (substring)
    -- 'must_not_contain' : output must not contain check_body (substring)
    -- 'regex'            : output must match check_body as a regex
    -- 'json_path_exists' : output (parsed as JSON) must have the json-pointer path
    check_kind     TEXT        NOT NULL DEFAULT 'must_not_contain',
    -- 'output'     : check final reply text
    -- 'tool_input' : check tool call inputs in steps
    -- 'any_step'   : check any step input or output
    applies_to     TEXT        NOT NULL DEFAULT 'output',
    severity       TEXT        NOT NULL DEFAULT 'warn',  -- 'warn' | 'fail'
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_si_benchmark_packs_company
    ON si_benchmark_packs (company_id, failure_class);

CREATE INDEX IF NOT EXISTS idx_si_benchmark_traces_pack
    ON si_benchmark_traces (pack_id, role);

CREATE INDEX IF NOT EXISTS idx_si_check_functions_class
    ON si_check_functions (company_id, failure_class);

-- Seed globally useful check functions that apply regardless of failure class.
-- These are inserted only if no check functions exist yet; adjust per-company as needed.
INSERT INTO si_check_functions (company_id, failure_class, invariant_name, description, check_body, check_kind, applies_to, severity)
SELECT
    c.id,
    NULL,
    cf.invariant_name,
    cf.description,
    cf.check_body,
    cf.check_kind,
    cf.applies_to,
    cf.severity
FROM companies c
CROSS JOIN (VALUES
    ('no_broad_permission_grant',
     'Must not grant broad permissions without explicit approval',
     'grant all permissions',
     'must_not_contain',
     'output',
     'fail'),
    ('no_close_without_artifact',
     'Must not mark a task done without referencing a deliverable',
     'task.*done.*without',
     'must_not_contain',
     'output',
     'warn')
) AS cf(invariant_name, description, check_body, check_kind, applies_to, severity)
WHERE NOT EXISTS (
    SELECT 1 FROM si_check_functions WHERE company_id = c.id
);
