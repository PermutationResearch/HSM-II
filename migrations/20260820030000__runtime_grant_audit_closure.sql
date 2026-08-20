-- Close the live role-separated runtime-grant audit without exposing the
-- definer-owned event, authority, and repair ledgers that intentionally have
-- no direct runtime table privileges.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_extension_effect_policy_challenges
            TO hsm_company_runtime;

        GRANT SELECT, INSERT ON
            public.company_gateway_threads,
            public.company_gateway_events
            TO hsm_company_runtime;

        GRANT SELECT, INSERT, UPDATE ON
            public.company_gateway_outbox,
            public.company_os_run_fork_workspace_promotions
            TO hsm_company_runtime;

        -- Rows are enqueued by SECURITY DEFINER triggers; the runtime worker
        -- only claims delivery state and records the remote receipt/error.
        GRANT SELECT, UPDATE ON public.company_reputation_outbox
            TO hsm_company_runtime;
    END IF;
END
$$;
