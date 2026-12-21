-- Trusted, bounded projection of external Beads/bv evidence used by the
-- advisory selector. The external ledger remains authoritative; these rows
-- are immutable observations and never claim or close a Bead.
CREATE TABLE company_flywheel_bead_evidence (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    bead_id             TEXT NOT NULL,
    task_id             UUID NOT NULL,
    snapshot_digest     TEXT NOT NULL,
    captured_at         TIMESTAMPTZ NOT NULL,
    expires_at          TIMESTAMPTZ NOT NULL,
    gate_summary        JSONB NOT NULL,
    capacity_summary    JSONB NOT NULL,
    source_revision     TEXT NOT NULL,
    recorded_by         TEXT NOT NULL,
    receipt_id          UUID NOT NULL,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_flywheel_bead_evidence_task_fk
        FOREIGN KEY(company_id,task_id) REFERENCES tasks(company_id,id),
    CONSTRAINT company_flywheel_bead_evidence_receipt_fk
        FOREIGN KEY(company_id,receipt_id) REFERENCES governance_events(company_id,id),
    CONSTRAINT company_flywheel_bead_evidence_bead_chk
        CHECK (btrim(bead_id) <> '' AND char_length(bead_id) <= 128),
    CONSTRAINT company_flywheel_bead_evidence_digest_chk
        CHECK (snapshot_digest ~ '^[0-9a-f]{64}$'),
    CONSTRAINT company_flywheel_bead_evidence_window_chk
        CHECK (expires_at > captured_at AND expires_at <= captured_at + interval '24 hours'),
    CONSTRAINT company_flywheel_bead_evidence_source_chk
        CHECK (btrim(source_revision) <> '' AND char_length(source_revision) <= 256),
    CONSTRAINT company_flywheel_bead_evidence_actor_chk
        CHECK (btrim(recorded_by) <> '')
);

CREATE UNIQUE INDEX uq_company_flywheel_bead_evidence_digest
    ON company_flywheel_bead_evidence(company_id,bead_id,snapshot_digest);
CREATE INDEX idx_company_flywheel_bead_evidence_current
    ON company_flywheel_bead_evidence(company_id,task_id,captured_at DESC,id DESC);

CREATE OR REPLACE FUNCTION company_flywheel_bead_evidence_forbid_mutation()
RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'company_flywheel_bead_evidence is append-only';
END $$ LANGUAGE plpgsql;

CREATE TRIGGER company_flywheel_bead_evidence_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_bead_evidence
FOR EACH ROW EXECUTE FUNCTION company_flywheel_bead_evidence_forbid_mutation();

-- One selection decision may prepare exactly one external Beads claim intent.
-- The operation remains reconciled by the outbox; this link prevents a later
-- decision or retry from silently reusing another decision's intent.
CREATE UNIQUE INDEX uq_company_flywheel_selection_decisions_company_id
    ON company_flywheel_selection_decisions(company_id,id);
CREATE UNIQUE INDEX uq_company_bead_outbox_operations_company_id
    ON company_bead_outbox_operations(company_id,id);

CREATE TABLE company_flywheel_claim_handoffs (
    decision_id         UUID PRIMARY KEY,
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    operation_id        UUID NOT NULL UNIQUE,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_flywheel_claim_handoffs_decision_fk
        FOREIGN KEY(company_id,decision_id)
        REFERENCES company_flywheel_selection_decisions(company_id,id),
    CONSTRAINT company_flywheel_claim_handoffs_operation_fk
        FOREIGN KEY(company_id,operation_id)
        REFERENCES company_bead_outbox_operations(company_id,id)
);

CREATE OR REPLACE FUNCTION company_flywheel_claim_handoffs_forbid_mutation()
RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'company_flywheel_claim_handoffs is append-only';
END $$ LANGUAGE plpgsql;

CREATE TRIGGER company_flywheel_claim_handoffs_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_claim_handoffs
FOR EACH ROW EXECUTE FUNCTION company_flywheel_claim_handoffs_forbid_mutation();
