-- Fence derived task-run telemetry to the native/RLM dispatch that owns it.
ALTER TABLE task_run_snapshots
    ADD COLUMN IF NOT EXISTS run_id UUID,
    ADD COLUMN IF NOT EXISTS dispatch_generation UUID;

CREATE INDEX IF NOT EXISTS idx_task_run_snapshots_dispatch_identity
    ON task_run_snapshots(company_id, run_id, dispatch_generation)
    WHERE run_id IS NOT NULL AND dispatch_generation IS NOT NULL;
