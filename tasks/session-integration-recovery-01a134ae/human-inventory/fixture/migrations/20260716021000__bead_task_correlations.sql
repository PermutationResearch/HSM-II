-- Bead ↔ Company OS task/run correlation (bead hsm-bead-task-run-correlation-7mm).
--
-- Beads (the external `br` ledger) and Company OS tasks/runs are separate
-- authorities. This append-only table is the authoritative join between them:
-- which Company OS task/run implements which bead, and — via the completion
-- receipt — the evidence that the work actually finished. Rows are never
-- updated; a completion is a second row in phase 'completed'. Task 13A keys
-- coordination threads by bead id, and Phase F swarm admission consumes this
-- join, so tenant integrity is enforced by composite foreign keys rather than
-- application discipline.

CREATE UNIQUE INDEX IF NOT EXISTS uq_agent_runs_company_id_id
    ON agent_runs(company_id, id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_governance_events_company_id_id
    ON governance_events(company_id, id);

CREATE TABLE bead_task_correlations (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    bead_id         TEXT NOT NULL,
    task_id         UUID NOT NULL,
    run_id          UUID,
    receipt_id      UUID,
    phase           TEXT NOT NULL,
    outcome         TEXT,
    provenance      TEXT NOT NULL,
    created_by      TEXT NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT bead_task_correlations_bead_id_chk
        CHECK (bead_id ~ '^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$'),
    CONSTRAINT bead_task_correlations_phase_chk
        CHECK (phase IN ('linked', 'completed')),
    CONSTRAINT bead_task_correlations_outcome_chk
        CHECK (outcome IS NULL OR outcome IN ('success', 'error', 'cancelled')),
    -- A completion without run, receipt, and outcome is not evidence.
    CONSTRAINT bead_task_correlations_completed_evidence_chk
        CHECK (
            phase <> 'completed'
            OR (run_id IS NOT NULL AND receipt_id IS NOT NULL AND outcome IS NOT NULL)
        ),
    CONSTRAINT bead_task_correlations_provenance_chk CHECK (btrim(provenance) <> ''),
    CONSTRAINT bead_task_correlations_created_by_chk CHECK (btrim(created_by) <> ''),
    -- Tenant integrity: a correlation may only reference a task/run/receipt
    -- belonging to its own company. NO ACTION (not RESTRICT) so company-level
    -- ON DELETE CASCADE still resolves at end of statement, while direct
    -- deletion of referenced evidence is refused.
    CONSTRAINT bead_task_correlations_task_tenant_fk
        FOREIGN KEY (company_id, task_id) REFERENCES tasks(company_id, id),
    CONSTRAINT bead_task_correlations_run_tenant_fk
        FOREIGN KEY (company_id, run_id) REFERENCES agent_runs(company_id, id),
    CONSTRAINT bead_task_correlations_receipt_tenant_fk
        FOREIGN KEY (company_id, receipt_id) REFERENCES governance_events(company_id, id)
);

-- One live link per (bead, task); one completion per (bead, run).
CREATE UNIQUE INDEX uq_bead_task_correlations_link
    ON bead_task_correlations(company_id, bead_id, task_id) WHERE phase = 'linked';
CREATE UNIQUE INDEX uq_bead_task_correlations_completion
    ON bead_task_correlations(company_id, bead_id, run_id) WHERE phase = 'completed';
CREATE INDEX idx_bead_task_correlations_bead
    ON bead_task_correlations(company_id, bead_id, created_at DESC);
CREATE INDEX idx_bead_task_correlations_task
    ON bead_task_correlations(company_id, task_id);

-- Append-only: no in-place mutation; corrections are new rows. Deletes are
-- intentionally not blocked here so companies(id) ON DELETE CASCADE works;
-- direct evidence deletion is already refused by the tenant FKs above.
CREATE OR REPLACE FUNCTION bead_task_correlations_forbid_update() RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'bead_task_correlations is append-only; corrections are new rows';
END $$ LANGUAGE plpgsql;

CREATE TRIGGER bead_task_correlations_append_only
    BEFORE UPDATE ON bead_task_correlations
    FOR EACH ROW EXECUTE FUNCTION bead_task_correlations_forbid_update();
