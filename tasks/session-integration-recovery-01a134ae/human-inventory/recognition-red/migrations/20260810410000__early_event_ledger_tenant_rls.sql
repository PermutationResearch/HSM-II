-- Bind raw reads of the first immutable ledgers to the signed tenant context.
--
-- These tables remain readable by the runtime/readonly roles because their
-- SECURITY INVOKER replay functions need the event rows.  That grant is not a
-- cross-tenant read capability: every direct SELECT must see only the tenant
-- installed by company_set_tenant_context().  Replay/export APIs remain the
-- canonical typed read surface; this policy closes the lower-level escape
-- hatch without changing the v1 event payloads.

DO $$
DECLARE
    table_name TEXT;
BEGIN
    FOREACH table_name IN ARRAY ARRAY[
        'company_task_state_events',
        'company_task_metadata_events',
        'company_goal_events',
        'company_project_events',
        'company_agent_events',
        'company_memory_entry_events',
        'company_memory_edge_events',
        'company_configuration_events',
        'company_workflow_frame_events'
    ] LOOP
        IF to_regclass(format('public.%I', table_name)) IS NOT NULL THEN
            EXECUTE format(
                'ALTER TABLE public.%I ENABLE ROW LEVEL SECURITY',
                table_name
            );
            EXECUTE format(
                'DROP POLICY IF EXISTS company_isolation ON public.%I',
                table_name
            );
            EXECUTE format(
                'CREATE POLICY company_isolation ON public.%I
                 USING (company_id = public.app_current_company_id())
                 WITH CHECK (company_id = public.app_current_company_id())',
                table_name
            );
        END IF;
    END LOOP;
END
$$;

COMMENT ON TABLE public.company_task_state_events IS
    'Canonical immutable task-state history; direct role reads are signed-tenant RLS filtered.';
COMMENT ON TABLE public.company_task_metadata_events IS
    'Canonical immutable task-metadata history; direct role reads are signed-tenant RLS filtered.';
COMMENT ON TABLE public.company_goal_events IS
    'Canonical immutable goal history; direct role reads are signed-tenant RLS filtered.';
COMMENT ON TABLE public.company_project_events IS
    'Canonical immutable project history; direct role reads are signed-tenant RLS filtered.';
COMMENT ON TABLE public.company_agent_events IS
    'Canonical immutable agent history; direct role reads are signed-tenant RLS filtered.';
COMMENT ON TABLE public.company_memory_entry_events IS
    'Canonical immutable memory-entry history; direct role reads are signed-tenant RLS filtered.';
COMMENT ON TABLE public.company_memory_edge_events IS
    'Canonical immutable memory-edge history; direct role reads are signed-tenant RLS filtered.';
COMMENT ON TABLE public.company_configuration_events IS
    'Canonical immutable company-configuration history; direct role reads are signed-tenant RLS filtered.';
COMMENT ON TABLE public.company_workflow_frame_events IS
    'Canonical immutable workflow-frame history; direct role reads are signed-tenant RLS filtered.';
