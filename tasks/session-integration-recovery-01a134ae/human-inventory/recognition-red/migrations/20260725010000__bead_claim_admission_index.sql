-- Causal insertion order for Beads outbox operations. PostgreSQL `now()` is
-- the transaction-start timestamp, so `(created_at, random UUID)` can order a
-- later INSERT behind an operation committed by a transaction that began
-- later. The sequence is allocated by INSERT; rollback gaps are intentional.
ALTER TABLE company_bead_outbox_operations
    ADD COLUMN ledger_sequence BIGINT;

CREATE SEQUENCE company_bead_outbox_operations_ledger_sequence_seq
    AS BIGINT
    OWNED BY company_bead_outbox_operations.ledger_sequence;

ALTER TABLE company_bead_outbox_operations
    ALTER COLUMN ledger_sequence SET DEFAULT
        nextval('company_bead_outbox_operations_ledger_sequence_seq'::regclass);

WITH ordered AS (
    SELECT id,
           row_number() OVER (ORDER BY created_at ASC, id ASC)::BIGINT AS ledger_sequence
    FROM company_bead_outbox_operations
)
UPDATE company_bead_outbox_operations operation
SET ledger_sequence = ordered.ledger_sequence
FROM ordered
WHERE operation.id = ordered.id;

SELECT setval(
    'company_bead_outbox_operations_ledger_sequence_seq'::regclass,
    GREATEST(COALESCE(max(ledger_sequence), 1), 1),
    count(*) > 0
)
FROM company_bead_outbox_operations;

ALTER TABLE company_bead_outbox_operations
    ALTER COLUMN ledger_sequence SET NOT NULL,
    ADD CONSTRAINT uq_company_bead_outbox_operations_ledger_sequence
        UNIQUE (ledger_sequence);

-- A tuple with multiple pre-migration claims cannot be causally reconstructed:
-- its historical transaction timestamps may be inverted and its UUIDs are
-- random. Fail every such claim closed instead of blessing the backfill order.
WITH ambiguous_tuple AS (
    SELECT company_id, task_id, bead_id
    FROM company_bead_outbox_operations
    WHERE operation = 'claim'
    GROUP BY company_id, task_id, bead_id
    HAVING count(*) > 1
)
UPDATE company_bead_outbox_operations operation
SET status = 'reconciliation_required',
    updated_at = clock_timestamp()
FROM ambiguous_tuple
WHERE operation.company_id = ambiguous_tuple.company_id
  AND operation.task_id = ambiguous_tuple.task_id
  AND operation.bead_id = ambiguous_tuple.bead_id
  AND operation.operation = 'claim';

WITH ambiguous_operation AS (
    SELECT operation.id
    FROM company_bead_outbox_operations operation
    WHERE operation.operation = 'claim'
      AND EXISTS (
          SELECT 1
          FROM company_bead_outbox_operations peer
          WHERE peer.company_id = operation.company_id
            AND peer.task_id = operation.task_id
            AND peer.bead_id = operation.bead_id
            AND peer.operation = 'claim'
            AND peer.id <> operation.id
      )
)
INSERT INTO company_bead_outbox_events(operation_id, sequence, kind, detail)
SELECT ambiguous_operation.id,
       COALESCE((
           SELECT max(existing.sequence) + 1
           FROM company_bead_outbox_events existing
           WHERE existing.operation_id = ambiguous_operation.id
       ), 0),
       'reconciliation_required',
       jsonb_build_object(
           'reason', 'legacy_claim_causal_order_unknown',
           'migration', '20260725010000__bead_claim_admission_index'
       )
FROM ambiguous_operation;

-- Supports the canonical admission lookup for the causally latest external
-- claim settlement bound to an exact company/task/bead tuple.
CREATE INDEX IF NOT EXISTS idx_company_bead_outbox_claim_admission
    ON company_bead_outbox_operations (
        company_id,
        task_id,
        bead_id,
        ledger_sequence DESC
    )
    WHERE operation = 'claim';
