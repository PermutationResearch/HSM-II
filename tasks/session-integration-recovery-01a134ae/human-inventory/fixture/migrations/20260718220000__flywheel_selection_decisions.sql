-- Durable, advisory task-selection evidence. This table records a server
-- recomputed recommendation; it never claims, checks out, or dispatches work.
CREATE TABLE company_flywheel_selection_decisions (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    task_id             UUID NOT NULL,
    agent_ref           TEXT,
    idempotency_key     TEXT NOT NULL,
    selector_version    TEXT NOT NULL,
    score               BIGINT NOT NULL,
    score_components    JSONB NOT NULL,
    required_skills     JSONB NOT NULL,
    matched_skills      JSONB NOT NULL,
    capability_fit      TEXT NOT NULL,
    recommendation      JSONB NOT NULL,
    created_by          TEXT NOT NULL,
    receipt_id          UUID NOT NULL,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_flywheel_selection_decisions_task_fk
        FOREIGN KEY (company_id, task_id) REFERENCES tasks(company_id, id),
    CONSTRAINT company_flywheel_selection_decisions_receipt_fk
        FOREIGN KEY (company_id, receipt_id) REFERENCES governance_events(company_id, id),
    CONSTRAINT company_flywheel_selection_decisions_version_chk
        CHECK (btrim(selector_version) <> ''),
    CONSTRAINT company_flywheel_selection_decisions_fit_chk
        CHECK (capability_fit IN ('not_required','not_evaluated','exact')),
    CONSTRAINT company_flywheel_selection_decisions_actor_chk
        CHECK (btrim(created_by) <> ''),
    CONSTRAINT company_flywheel_selection_decisions_idempotency_chk
        CHECK (btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 256)
);

CREATE INDEX idx_company_flywheel_selection_decisions_company_created
    ON company_flywheel_selection_decisions(company_id, created_at DESC);
CREATE INDEX idx_company_flywheel_selection_decisions_task
    ON company_flywheel_selection_decisions(company_id, task_id, created_at DESC);
CREATE UNIQUE INDEX uq_company_flywheel_selection_decisions_idempotency
    ON company_flywheel_selection_decisions(company_id, idempotency_key);

CREATE OR REPLACE FUNCTION company_flywheel_selection_decisions_forbid_mutation()
RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'company_flywheel_selection_decisions is append-only';
END $$ LANGUAGE plpgsql;

CREATE TRIGGER company_flywheel_selection_decisions_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_selection_decisions
FOR EACH ROW EXECUTE FUNCTION company_flywheel_selection_decisions_forbid_mutation();
