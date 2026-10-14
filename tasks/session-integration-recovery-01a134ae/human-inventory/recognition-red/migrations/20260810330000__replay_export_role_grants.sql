-- The typed routine and connector-session event-head exporters are
-- SECURITY INVOKER functions.  The read-only role already has EXECUTE on the
-- exporters, but the underlying event tables were never readable by that
-- role, so an otherwise valid empty-stream probe failed with
-- insufficient_privilege before it could return the documented no-data result.
-- Keep repairs admin-only; this migration grants only the SELECT needed by
-- read-only replay/head export.  Runtime remains limited to the
-- SECURITY DEFINER current-checkpoint APIs.

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_routine_events,
                       public.company_routine_run_events,
                       public.company_connector_session_events
            TO hsm_company_readonly;
    END IF;
END
$$;
