-- Make the non-atomic Beads boundary explicit. An immutable attempt is
-- recorded before `br` runs; an immutable result or reconciliation follows.
ALTER TABLE company_bead_outbox_operations
    DROP CONSTRAINT company_bead_outbox_status_chk;
ALTER TABLE company_bead_outbox_operations
    ADD CONSTRAINT company_bead_outbox_status_chk
    CHECK (status IN ('prepared','executing','applied','reconciliation_required','refused'));
ALTER TABLE company_bead_outbox_operations
    ADD COLUMN resolution_hash TEXT;

ALTER TABLE company_bead_outbox_events
    DROP CONSTRAINT company_bead_outbox_events_kind_chk;
ALTER TABLE company_bead_outbox_events
    ADD CONSTRAINT company_bead_outbox_events_kind_chk
    CHECK (kind IN (
        'prepared','executing','applied','reconciliation_required','refused',
        'reconciled_applied','reconciled_refused'
    ));

CREATE TABLE company_bead_outbox_attempts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    operation_id UUID NOT NULL REFERENCES company_bead_outbox_operations(id) ON DELETE CASCADE,
    attempt_number INTEGER NOT NULL,
    execution_key TEXT NOT NULL,
    executor_identity TEXT NOT NULL,
    executor_version TEXT NOT NULL,
    expected_before TEXT NOT NULL,
    expected_after TEXT NOT NULL,
    started_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_bead_outbox_attempt_number_chk CHECK (attempt_number > 0),
    CONSTRAINT company_bead_outbox_execution_key_chk CHECK (btrim(execution_key) <> '' AND char_length(execution_key) <= 256),
    CONSTRAINT company_bead_outbox_executor_identity_chk CHECK (btrim(executor_identity) <> '' AND char_length(executor_identity) <= 128),
    CONSTRAINT company_bead_outbox_executor_version_chk CHECK (btrim(executor_version) <> '' AND char_length(executor_version) <= 64),
    UNIQUE(operation_id, attempt_number),
    UNIQUE(operation_id, execution_key)
);

CREATE TABLE company_bead_outbox_attempt_results (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    attempt_id UUID NOT NULL UNIQUE REFERENCES company_bead_outbox_attempts(id) ON DELETE CASCADE,
    resolution_hash TEXT NOT NULL,
    classification TEXT NOT NULL,
    external_status TEXT,
    exit_code INTEGER,
    result_digest TEXT,
    gate_evidence_digest TEXT,
    detail JSONB NOT NULL DEFAULT '{}'::jsonb,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_bead_outbox_result_classification_chk CHECK (classification IN (
        'applied','refused','ambiguous','command_failed','gate_failed',
        'stale_claim','revoked_claim','lost_success'
    )),
    CONSTRAINT company_bead_outbox_external_status_chk CHECK (
        external_status IS NULL OR external_status IN ('open','in_progress','blocked','closed','missing','unknown')
    ),
    CONSTRAINT company_bead_outbox_result_digest_chk CHECK (result_digest IS NULL OR result_digest ~ '^[0-9a-f]{64}$'),
    CONSTRAINT company_bead_outbox_gate_digest_chk CHECK (gate_evidence_digest IS NULL OR gate_evidence_digest ~ '^[0-9a-f]{64}$')
);

CREATE OR REPLACE FUNCTION company_bead_outbox_attempts_forbid_mutation() RETURNS trigger AS $$
BEGIN RAISE EXCEPTION 'company_bead_outbox_attempts is append-only'; END $$ LANGUAGE plpgsql;
CREATE TRIGGER company_bead_outbox_attempts_append_only
BEFORE UPDATE OR DELETE ON company_bead_outbox_attempts
FOR EACH ROW EXECUTE FUNCTION company_bead_outbox_attempts_forbid_mutation();

CREATE OR REPLACE FUNCTION company_bead_outbox_attempt_results_forbid_mutation() RETURNS trigger AS $$
BEGIN RAISE EXCEPTION 'company_bead_outbox_attempt_results is append-only'; END $$ LANGUAGE plpgsql;
CREATE TRIGGER company_bead_outbox_attempt_results_append_only
BEFORE UPDATE OR DELETE ON company_bead_outbox_attempt_results
FOR EACH ROW EXECUTE FUNCTION company_bead_outbox_attempt_results_forbid_mutation();

CREATE INDEX idx_company_bead_outbox_attempts_operation
    ON company_bead_outbox_attempts(operation_id, attempt_number DESC);
