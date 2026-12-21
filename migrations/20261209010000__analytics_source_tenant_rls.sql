-- The read-only lane reads these three tables for governed analytics and the
-- operational catalog. Until now nothing in the database tied those reads to
-- the caller's company: an approved query whose SQL left out the company
-- predicate would have returned every company's rows.
--
-- The restrictive policy binds hsm_company_readonly to the tenant context its
-- transactions already set (begin_read_only_tenant_transaction). With no
-- context, app_current_company_id() is NULL and the role reads nothing.
--
-- The permissive policy keeps every other role exactly as it was: enabling
-- row-level security with no permissive policy would hide all rows from the
-- runtime role, whose handlers do not all set a tenant context.
DO $$
DECLARE source_table TEXT;
BEGIN
    FOREACH source_table IN ARRAY ARRAY[
        'company_business_sources', 'company_orders', 'company_customer_source_records'
    ] LOOP
        EXECUTE format('ALTER TABLE public.%I ENABLE ROW LEVEL SECURITY', source_table);
        EXECUTE format(
            'CREATE POLICY %I ON public.%I FOR ALL TO PUBLIC USING (true) WITH CHECK (true)',
            source_table || '_unchanged_access', source_table);
        EXECUTE format(
            'CREATE POLICY %I ON public.%I AS RESTRICTIVE FOR SELECT TO hsm_company_readonly
                 USING (company_id = public.app_current_company_id())',
            source_table || '_readonly_tenant', source_table);
    END LOOP;
END $$;
