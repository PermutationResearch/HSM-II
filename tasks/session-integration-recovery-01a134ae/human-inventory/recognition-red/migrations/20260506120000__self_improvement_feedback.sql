-- Add effectiveness-tracking columns to self_improvement_applies.
-- pre_failure_count  : 7-day failure count of the proposal's class, snapshotted at apply time.
-- post_failure_count : failure count since apply, written by check-effectiveness endpoint.
-- effectiveness_score: (pre - post) / pre, range [0, 1].
-- effectiveness_checked_at: when check-effectiveness was last run.

ALTER TABLE self_improvement_applies
    ADD COLUMN IF NOT EXISTS pre_failure_count       INTEGER,
    ADD COLUMN IF NOT EXISTS post_failure_count      INTEGER,
    ADD COLUMN IF NOT EXISTS effectiveness_score     DOUBLE PRECISION,
    ADD COLUMN IF NOT EXISTS effectiveness_checked_at TIMESTAMPTZ;

CREATE INDEX IF NOT EXISTS idx_self_improve_applies_effectiveness
    ON self_improvement_applies (company_id, effectiveness_checked_at)
    WHERE outcome = 'applied';
