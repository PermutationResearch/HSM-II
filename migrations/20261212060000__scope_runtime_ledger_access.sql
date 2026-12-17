-- Tenant context is installed by company_set_tenant_context in the calling transaction.
DO $$
DECLARE
    relation regclass;
BEGIN
    FOREACH relation IN ARRAY ARRAY[
        'public.company_ccir_conditions'::regclass,
        'public.company_customer_source_records'::regclass,
        'public.run_nudges'::regclass,
        'public.company_agent_substrate_environments'::regclass,
        'public.company_agent_substrate_operations'::regclass,
        'public.company_agent_substrate_operation_events'::regclass,
        'public.company_agent_substrate_processes'::regclass
    ] LOOP
        EXECUTE format('ALTER TABLE %s ENABLE ROW LEVEL SECURITY', relation);
        EXECUTE format('ALTER TABLE %s FORCE ROW LEVEL SECURITY', relation);
        EXECUTE format('CREATE POLICY company_isolation ON %s
            USING (company_id = (SELECT public.app_current_company_id()))
            WITH CHECK (company_id = (SELECT public.app_current_company_id()))', relation);
        EXECUTE format('GRANT SELECT, INSERT ON %s TO hsm_company_runtime', relation);
    END LOOP;
END $$;

GRANT UPDATE (reason, source, min_streak, action, armed, updated_at)
    ON public.company_ccir_conditions TO hsm_company_runtime;
GRANT UPDATE (customer_id, name, email, segment, status, lifetime_value, raw, last_seen_at, updated_at)
    ON public.company_customer_source_records TO hsm_company_runtime;
GRANT UPDATE (delivered_at, delivered_run_id)
    ON public.run_nudges TO hsm_company_runtime;
GRANT UPDATE (last_operation_id, reconciliation_required, updated_at, remote_status)
    ON public.company_agent_substrate_environments TO hsm_company_runtime;
GRANT UPDATE (remote_status, exit_code, observed_at)
    ON public.company_agent_substrate_processes TO hsm_company_runtime;
