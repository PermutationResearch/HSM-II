-- A durable bot-owned workspace is shared by sequential runs for that bot.
-- Fence concurrent live leases so two generations cannot write the same root.
CREATE UNIQUE INDEX IF NOT EXISTS company_worker_environment_one_live_lease_per_bot_uq
    ON public.company_worker_environment_leases(company_id, company_agent_id)
    WHERE state IN ('provisioning', 'active', 'cleanup_pending');
