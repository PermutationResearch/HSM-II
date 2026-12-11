-- Bind memory admission receipts to the run that produced the candidate.
--
-- `company_memory_admission_receipts` recorded what the arbitrator decided
-- and why, but not which run asked. `MemoryWriteProvenance.run_id` already
-- existed on the write request and was never populated, so the receipt could
-- not be joined into the run's "why" view. The column is nullable because
-- operator HTTP writes and imports have no run.

ALTER TABLE company_memory_admission_receipts
    ADD COLUMN IF NOT EXISTS run_id UUID;

CREATE INDEX company_memory_admission_receipts_run_idx
    ON company_memory_admission_receipts (company_id, run_id, created_at DESC)
    WHERE run_id IS NOT NULL;

COMMENT ON COLUMN company_memory_admission_receipts.run_id IS
    'The agent run whose write produced this admission decision; NULL for operator and import writes.';
