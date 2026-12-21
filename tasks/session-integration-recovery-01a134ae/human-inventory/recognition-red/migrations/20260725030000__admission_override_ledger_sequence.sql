-- Causal ordering for the append-only operator admission-override ledger.
--
-- PostgreSQL transaction timestamps are fixed when a transaction begins. An
-- older transaction may acquire the task-row lock after a newer transaction,
-- so (created_at, random UUID) cannot represent the serialized mutation order.
-- The sequence default is allocated by each INSERT, after the application has
-- acquired the task lock. Sequence gaps after rollbacks are intentional.

ALTER TABLE company_flywheel_admission_overrides
    ADD COLUMN ledger_sequence BIGINT;

CREATE SEQUENCE company_flywheel_admission_overrides_ledger_sequence_seq
    AS BIGINT
    OWNED BY company_flywheel_admission_overrides.ledger_sequence;

ALTER TABLE company_flywheel_admission_overrides
    ALTER COLUMN ledger_sequence SET DEFAULT
        nextval('company_flywheel_admission_overrides_ledger_sequence_seq'::regclass);

-- Preserve the former effective order exactly while backfilling. The named
-- append-only trigger is disabled only for this migration-owned update; the
-- surrounding migration transaction and ALTER TABLE lock exclude writers, and
-- any failure rolls the trigger state back with the migration.
ALTER TABLE company_flywheel_admission_overrides
    DISABLE TRIGGER company_flywheel_admission_overrides_append_only;

WITH ordered AS (
    SELECT id,
           row_number() OVER (ORDER BY created_at ASC, id ASC)::BIGINT AS ledger_sequence
    FROM company_flywheel_admission_overrides
)
UPDATE company_flywheel_admission_overrides override_row
SET ledger_sequence = ordered.ledger_sequence
FROM ordered
WHERE override_row.id = ordered.id;

ALTER TABLE company_flywheel_admission_overrides
    ENABLE TRIGGER company_flywheel_admission_overrides_append_only;

SELECT setval(
    'company_flywheel_admission_overrides_ledger_sequence_seq'::regclass,
    GREATEST(COALESCE(max(ledger_sequence), 1), 1),
    count(*) > 0
)
FROM company_flywheel_admission_overrides;

ALTER TABLE company_flywheel_admission_overrides
    ALTER COLUMN ledger_sequence SET NOT NULL,
    ADD CONSTRAINT uq_company_flywheel_admission_overrides_ledger_sequence
        UNIQUE (ledger_sequence);

DROP INDEX idx_company_flywheel_admission_overrides_effective;
CREATE INDEX idx_company_flywheel_admission_overrides_effective
    ON company_flywheel_admission_overrides(
        company_id,
        task_id,
        ledger_sequence DESC
    );
