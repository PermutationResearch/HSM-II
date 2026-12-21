-- Rolling back an ineffective self-improvement patch used to DELETE its
-- learned-skill row, destroying the evidence of what was applied and why it
-- was withdrawn. Retain the row instead and mark it rolled back; every reader
-- that injects or counts learned skills filters on status = 'active'.

ALTER TABLE self_improvement_skills
    ADD COLUMN IF NOT EXISTS status TEXT NOT NULL DEFAULT 'active',
    ADD COLUMN IF NOT EXISTS rolled_back_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS rolled_back_apply_id UUID;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
        WHERE conname = 'self_improvement_skills_status_check'
          AND conrelid = 'public.self_improvement_skills'::regclass
    ) THEN
        ALTER TABLE self_improvement_skills
            ADD CONSTRAINT self_improvement_skills_status_check
            CHECK (status IN ('active', 'rolled_back'));
    END IF;
END $$;

CREATE INDEX IF NOT EXISTS idx_self_improve_skills_company_active
    ON self_improvement_skills (company_id, updated_at DESC)
    WHERE status = 'active';
