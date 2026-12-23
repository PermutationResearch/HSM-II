-- Operating rule "split staffing" (docs/company-os/OPERATING_RULES.md): an
-- agent works one task at a time. Task admission refuses a fresh execution
-- checkout while the requested agent already holds this many other live task
-- leases. The company-wide cap stays max_concurrent_runs; this column is the
-- per-agent cap beneath it.
ALTER TABLE company_autonomy_policies
    ADD COLUMN IF NOT EXISTS max_active_tasks_per_agent INT NOT NULL DEFAULT 1;

ALTER TABLE company_autonomy_policies
    DROP CONSTRAINT IF EXISTS company_autonomy_policies_max_active_tasks_per_agent_chk;
ALTER TABLE company_autonomy_policies
    ADD CONSTRAINT company_autonomy_policies_max_active_tasks_per_agent_chk
    CHECK (max_active_tasks_per_agent BETWEEN 1 AND 64);

-- The admission gate counts live leases by holder.
CREATE INDEX IF NOT EXISTS idx_tasks_live_checkout_holder
    ON tasks(company_id, lower(btrim(checked_out_by)))
    WHERE state = 'in_progress' AND checked_out_by IS NOT NULL;
