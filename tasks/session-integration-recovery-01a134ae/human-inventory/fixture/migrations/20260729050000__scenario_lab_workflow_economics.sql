-- Typed, replayable Workflow Economics results inside the existing Scenario Lab.
-- This is an append-only analytics/report ledger. It has no approval, dispatch,
-- pricing mutation, settlement, or execution authority.

ALTER TABLE company_scenarios
    DROP CONSTRAINT IF EXISTS company_scenarios_scenario_type_check;
ALTER TABLE company_scenarios
    ADD CONSTRAINT company_scenarios_scenario_type_check
    CHECK (scenario_type IN (
        'what_if','forecast','risk','capacity','demand','decision','workflow_economics'
    ));

ALTER TABLE company_scenarios
    DROP CONSTRAINT IF EXISTS company_scenarios_status_check;
ALTER TABLE company_scenarios
    ADD CONSTRAINT company_scenarios_status_check
    CHECK (status IN (
        'draft','ready','running','completed','needs_input','refused','failed','archived'
    ));

ALTER TABLE company_scenario_runs
    DROP CONSTRAINT IF EXISTS company_scenario_runs_status_check;
ALTER TABLE company_scenario_runs
    ADD CONSTRAINT company_scenario_runs_status_check
    CHECK (status IN (
        'queued','running','completed','needs_input','refused','failed','cancelled'
    ));

ALTER TABLE company_scenarios
    ADD COLUMN workflow_economics_spec JSONB;
ALTER TABLE company_scenarios
    ADD CONSTRAINT company_scenarios_economics_spec_chk CHECK (
        (scenario_type='workflow_economics'
            AND workflow_economics_spec IS NOT NULL
            AND jsonb_typeof(workflow_economics_spec)='object')
        OR
        (scenario_type<>'workflow_economics' AND workflow_economics_spec IS NULL)
    );

CREATE UNIQUE INDEX uq_company_scenarios_company_id_id
    ON company_scenarios(company_id,id);
CREATE UNIQUE INDEX uq_company_scenario_runs_company_id_id
    ON company_scenario_runs(company_id,id);
CREATE UNIQUE INDEX uq_company_workflow_economics_snapshots_company_id_id
    ON company_workflow_economics_snapshots(company_id,id);

CREATE TABLE company_scenario_workflow_economics_runs (
    scenario_run_id            UUID PRIMARY KEY,
    company_id                 UUID NOT NULL,
    scenario_id                UUID NOT NULL,
    evidence_snapshot_id       UUID,
    method                     TEXT NOT NULL,
    status                     TEXT NOT NULL,
    specification              JSONB NOT NULL,
    evidence_snapshot_digest   TEXT NOT NULL,
    formula_version            TEXT NOT NULL,
    calculator_input_digest    TEXT,
    calculator_output_digest   TEXT,
    calculator_output          JSONB,
    sensitivity_output         JSONB,
    completeness               TEXT NOT NULL,
    refusals                   JSONB NOT NULL DEFAULT '[]'::jsonb,
    citations                  JSONB NOT NULL DEFAULT '[]'::jsonb,
    report_digest              TEXT NOT NULL,
    created_at                 TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),

    CONSTRAINT scenario_economics_scenario_fk
        FOREIGN KEY(company_id,scenario_id)
        REFERENCES company_scenarios(company_id,id) ON DELETE CASCADE,
    CONSTRAINT scenario_economics_run_fk
        FOREIGN KEY(company_id,scenario_run_id)
        REFERENCES company_scenario_runs(company_id,id) ON DELETE CASCADE,
    CONSTRAINT scenario_economics_snapshot_fk
        FOREIGN KEY(company_id,evidence_snapshot_id)
        REFERENCES company_workflow_economics_snapshots(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT scenario_economics_method_chk
        CHECK (method='workflow_economics'),
    CONSTRAINT scenario_economics_status_chk
        CHECK (status IN ('completed','needs_input','refused')),
    CONSTRAINT scenario_economics_specification_chk
        CHECK (jsonb_typeof(specification)='object'),
    CONSTRAINT scenario_economics_snapshot_digest_chk
        CHECK (evidence_snapshot_digest ~ '^sha256:[0-9a-f]{64}$'),
    CONSTRAINT scenario_economics_formula_chk
        CHECK (btrim(formula_version)<>''),
    CONSTRAINT scenario_economics_calculator_digest_pair_chk CHECK (
        (calculator_input_digest IS NULL AND calculator_output_digest IS NULL
            AND calculator_output IS NULL)
        OR
        (calculator_input_digest ~ '^sha256:[0-9a-f]{64}$'
            AND calculator_output_digest ~ '^sha256:[0-9a-f]{64}$'
            AND jsonb_typeof(calculator_output)='object'
            AND calculator_output->>'input_digest'=calculator_input_digest
            AND calculator_output->>'output_digest'=calculator_output_digest
            AND calculator_output->>'formula_version'=formula_version
            AND calculator_output->>'evidence_snapshot_digest'=evidence_snapshot_digest)
    ),
    CONSTRAINT scenario_economics_sensitivity_chk
        CHECK (sensitivity_output IS NULL OR (
            calculator_output IS NOT NULL
            AND jsonb_typeof(sensitivity_output)='object'
        )),
    CONSTRAINT scenario_economics_completeness_chk
        CHECK (completeness IN (
            'complete_observed','complete_with_assumptions','partial','insufficient'
        )),
    CONSTRAINT scenario_economics_refusals_chk
        CHECK (jsonb_typeof(refusals)='array'),
    CONSTRAINT scenario_economics_citations_chk
        CHECK (jsonb_typeof(citations)='array'),
    CONSTRAINT scenario_economics_status_payload_chk CHECK (
        (status='completed'
            AND calculator_output IS NOT NULL
            AND jsonb_array_length(refusals)=0
            AND evidence_snapshot_id IS NOT NULL)
        OR
        (status='needs_input'
            AND calculator_output IS NULL
            AND jsonb_array_length(refusals)>0
            AND evidence_snapshot_id IS NOT NULL)
        OR
        (status='refused' AND jsonb_array_length(refusals)>0)
    ),
    CONSTRAINT scenario_economics_report_digest_chk
        CHECK (report_digest ~ '^sha256:[0-9a-f]{64}$')
);

CREATE INDEX idx_scenario_workflow_economics_company_time
    ON company_scenario_workflow_economics_runs(company_id,created_at DESC);
CREATE INDEX idx_scenario_workflow_economics_scenario
    ON company_scenario_workflow_economics_runs(company_id,scenario_id,created_at DESC);
CREATE INDEX idx_scenario_workflow_economics_snapshot
    ON company_scenario_workflow_economics_runs(company_id,evidence_snapshot_id);

CREATE OR REPLACE FUNCTION company_scenario_workflow_economics_append_only()
RETURNS trigger AS $$
BEGIN
    IF TG_OP='DELETE' AND NOT EXISTS(
        SELECT 1 FROM companies WHERE id=OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'scenario workflow economics results are append-only'
        USING ERRCODE='23514';
END $$ LANGUAGE plpgsql SET search_path=pg_catalog,public;

CREATE TRIGGER scenario_workflow_economics_append_only
    BEFORE UPDATE OR DELETE ON company_scenario_workflow_economics_runs
    FOR EACH ROW EXECUTE FUNCTION company_scenario_workflow_economics_append_only();

ALTER TABLE company_scenario_workflow_economics_runs ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_scenario_workflow_economics_runs
    USING(company_id=app_current_company_id())
    WITH CHECK(company_id=app_current_company_id());

REVOKE ALL ON company_scenario_workflow_economics_runs FROM PUBLIC;
GRANT SELECT,INSERT ON company_scenario_workflow_economics_runs TO hsm_company_runtime;
GRANT SELECT ON company_scenario_workflow_economics_runs TO hsm_company_readonly;
REVOKE ALL ON FUNCTION company_scenario_workflow_economics_append_only() FROM PUBLIC;

COMMENT ON TABLE company_scenario_workflow_economics_runs IS
    'Append-only deterministic Scenario Lab economics reports; analytics only, never execution authority.';
