-- Cross-store Beads operations are deliberately not transactional with `br`.
-- This journal records durable intent and observed outcome separately.
CREATE TABLE company_bead_outbox_operations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    bead_id TEXT NOT NULL,
    task_id UUID NOT NULL,
    run_id UUID,
    operation TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'prepared',
    receipt_id UUID NOT NULL,
    created_by TEXT NOT NULL,
    external_observation JSONB,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_bead_outbox_operation_chk CHECK (operation IN ('claim','close')),
    CONSTRAINT company_bead_outbox_status_chk CHECK (status IN ('prepared','applied','reconciliation_required','refused')),
    CONSTRAINT company_bead_outbox_idempotency_chk CHECK (btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 256),
    CONSTRAINT company_bead_outbox_actor_chk CHECK (btrim(created_by) <> ''),
    CONSTRAINT company_bead_outbox_task_fk FOREIGN KEY (company_id, task_id) REFERENCES tasks(company_id, id),
    CONSTRAINT company_bead_outbox_run_fk FOREIGN KEY (company_id, run_id) REFERENCES agent_runs(company_id, id),
    CONSTRAINT company_bead_outbox_receipt_fk FOREIGN KEY (company_id, receipt_id) REFERENCES governance_events(company_id, id)
);
CREATE UNIQUE INDEX uq_company_bead_outbox_idempotency
    ON company_bead_outbox_operations(company_id, idempotency_key);
CREATE INDEX idx_company_bead_outbox_reconcile
    ON company_bead_outbox_operations(company_id, status, created_at)
    WHERE status IN ('prepared','reconciliation_required');

CREATE TABLE company_bead_outbox_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    operation_id UUID NOT NULL REFERENCES company_bead_outbox_operations(id) ON DELETE CASCADE,
    sequence BIGINT NOT NULL,
    kind TEXT NOT NULL,
    detail JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_bead_outbox_events_kind_chk CHECK (kind IN ('prepared','applied','reconciliation_required','refused')),
    CONSTRAINT company_bead_outbox_events_sequence_chk CHECK (sequence >= 0),
    UNIQUE(operation_id, sequence)
);
CREATE OR REPLACE FUNCTION company_bead_outbox_events_forbid_mutation() RETURNS trigger AS $$
BEGIN RAISE EXCEPTION 'company_bead_outbox_events is append-only'; END $$ LANGUAGE plpgsql;
CREATE TRIGGER company_bead_outbox_events_append_only
BEFORE UPDATE OR DELETE ON company_bead_outbox_events
FOR EACH ROW EXECUTE FUNCTION company_bead_outbox_events_forbid_mutation();
