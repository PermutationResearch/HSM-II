-- Operator overrides and rollback for admission candidates
-- (bead hsm-agent-flywheel-operator-rollout-bat).
--
-- Every row is ONE authenticated operator action, appended and never mutated.
-- `hold` withholds a candidate from admission; `release` deliberately clears a
-- hold going forward; `rollback` reverts exactly one prior override as a
-- correction and names it. Effective state is DERIVED from the ledger (latest
-- non-reverted hold/release per task), never stored, so the receipt trail and
-- the operator's view can never disagree.
--
-- An override withholds admission; it never grants it. A `release` only clears
-- an operator hold -- it cannot force a candidate past dependencies, gates,
-- evidence freshness, capacity, or budget, which stay owned by Company OS
-- admission. Viewing or overriding never confers execution authority.
CREATE TABLE company_flywheel_admission_overrides (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    task_id         UUID NOT NULL,
    action          TEXT NOT NULL,
    -- Set only on 'rollback': the hold/release row this action reverts.
    supersedes_id   UUID,
    reason          TEXT NOT NULL,
    actor           TEXT NOT NULL,
    receipt_id      UUID NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- Self-referencing tenant FK below needs this pair addressable.
    CONSTRAINT uq_company_flywheel_admission_overrides_company_id
        UNIQUE (company_id, id),
    CONSTRAINT company_flywheel_admission_overrides_task_fk
        FOREIGN KEY (company_id, task_id) REFERENCES tasks(company_id, id),
    CONSTRAINT company_flywheel_admission_overrides_receipt_fk
        FOREIGN KEY (company_id, receipt_id) REFERENCES governance_events(company_id, id),
    -- A rollback can only ever target an override in the SAME company.
    CONSTRAINT company_flywheel_admission_overrides_supersedes_fk
        FOREIGN KEY (company_id, supersedes_id)
        REFERENCES company_flywheel_admission_overrides(company_id, id),
    CONSTRAINT company_flywheel_admission_overrides_action_chk
        CHECK (action IN ('hold', 'release', 'rollback')),
    -- Exactly the rollbacks carry a target; overrides never do.
    CONSTRAINT company_flywheel_admission_overrides_supersedes_chk
        CHECK ((action = 'rollback') = (supersedes_id IS NOT NULL)),
    -- A receipt-backed action must say why, in bounded operator prose.
    CONSTRAINT company_flywheel_admission_overrides_reason_chk
        CHECK (btrim(reason) <> '' AND char_length(reason) <= 500),
    CONSTRAINT company_flywheel_admission_overrides_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 200)
);

-- An override is revertible at most once: two operators cannot both "undo" the
-- same hold and leave an ambiguous effective state.
CREATE UNIQUE INDEX uq_company_flywheel_admission_overrides_supersedes
    ON company_flywheel_admission_overrides(company_id, supersedes_id)
    WHERE supersedes_id IS NOT NULL;

-- Effective-state lookup: latest action per task.
CREATE INDEX idx_company_flywheel_admission_overrides_effective
    ON company_flywheel_admission_overrides(company_id, task_id, created_at DESC, id DESC);

CREATE OR REPLACE FUNCTION company_flywheel_admission_overrides_forbid_mutation()
RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'company_flywheel_admission_overrides is append-only';
END $$ LANGUAGE plpgsql;

CREATE TRIGGER company_flywheel_admission_overrides_append_only
BEFORE UPDATE OR DELETE ON company_flywheel_admission_overrides
FOR EACH ROW EXECUTE FUNCTION company_flywheel_admission_overrides_forbid_mutation();

-- A rollback reverts an OVERRIDE, never another rollback, and never an
-- override recorded against a different task. Without this, a chain of
-- rollbacks could make the derived effective state unreadable.
CREATE OR REPLACE FUNCTION company_flywheel_admission_overrides_validate_target()
RETURNS trigger AS $$
DECLARE
    target_action  TEXT;
    target_task    UUID;
BEGIN
    IF NEW.supersedes_id IS NULL THEN
        RETURN NEW;
    END IF;
    SELECT action, task_id INTO target_action, target_task
    FROM company_flywheel_admission_overrides
    WHERE company_id = NEW.company_id AND id = NEW.supersedes_id;
    IF target_action IS NULL THEN
        RAISE EXCEPTION 'rollback target % not found in this company', NEW.supersedes_id;
    END IF;
    IF target_action NOT IN ('hold', 'release') THEN
        RAISE EXCEPTION 'rollback may only revert a hold or release, not %', target_action;
    END IF;
    IF target_task <> NEW.task_id THEN
        RAISE EXCEPTION 'rollback must name the same task as the override it reverts';
    END IF;
    RETURN NEW;
END $$ LANGUAGE plpgsql;

CREATE TRIGGER company_flywheel_admission_overrides_target_valid
BEFORE INSERT ON company_flywheel_admission_overrides
FOR EACH ROW EXECUTE FUNCTION company_flywheel_admission_overrides_validate_target();
