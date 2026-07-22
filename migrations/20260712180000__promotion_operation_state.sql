-- Durable operation state for external-side-effect promotion and rerun claims.
-- The state is committed before Git I/O so a crash can be reconciled safely.
ALTER TABLE company_memory_entries
    ADD COLUMN IF NOT EXISTS canonical_promotion_state TEXT NOT NULL DEFAULT 'idle',
    ADD COLUMN IF NOT EXISTS canonical_promotion_claim UUID,
    ADD COLUMN IF NOT EXISTS canonical_promotion_started_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS canonical_promotion_error TEXT;

UPDATE company_memory_entries
SET canonical_promotion_state = 'promoted'
WHERE canonical_at IS NOT NULL AND canonical_promotion_state = 'idle';

ALTER TABLE company_memory_entries
    DROP CONSTRAINT IF EXISTS company_memory_canonical_promotion_state_chk;
ALTER TABLE company_memory_entries
    ADD CONSTRAINT company_memory_canonical_promotion_state_chk
    CHECK (canonical_promotion_state IN ('idle', 'running', 'failed', 'promoted'));

CREATE INDEX IF NOT EXISTS idx_company_memory_canonical_promotion_running
    ON company_memory_entries(canonical_promotion_started_at)
    WHERE canonical_promotion_state = 'running';
