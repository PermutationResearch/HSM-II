-- Keep the tenant/aggregate key on the canonical append boundary.
--
-- Replay scopes every read by (company_id, aggregate_id), but a privileged
-- writer could otherwise append a first event for company A using an aggregate
-- UUID that belongs to company B.  The payload is intentionally not changed:
-- v1 snapshots use the event-row key as their identity boundary.  This guard
-- validates that key before the immutable row is accepted.

CREATE OR REPLACE FUNCTION public.company_core_event_tenant_identity_guard()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    aggregate_id UUID;
    projection_company_id UUID;
    has_prior_history BOOLEAN;
BEGIN
    aggregate_id := (to_jsonb(NEW) ->> TG_ARGV[1])::UUID;
    IF aggregate_id IS NULL THEN
        RAISE EXCEPTION
            'immutable % event is missing its aggregate identity',
            TG_TABLE_NAME
            USING ERRCODE = 'not_null_violation';
    END IF;

    EXECUTE format(
        'SELECT projection.company_id
           FROM public.%I AS projection
          WHERE projection.id = $1',
        TG_ARGV[0]
    )
    INTO projection_company_id
    USING aggregate_id;

    -- Dynamic EXECUTE ... INTO does not reliably update PL/pgSQL FOUND on all
    -- supported server versions; company_id is NOT NULL on every projection,
    -- so use the fetched value as the explicit row-presence signal.
    IF projection_company_id IS NOT NULL THEN
        IF projection_company_id IS DISTINCT FROM NEW.company_id THEN
            RAISE EXCEPTION
                'immutable % event crosses tenant boundary for aggregate %',
                TG_TABLE_NAME, aggregate_id
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN NEW;
    END IF;

    -- Create baselines are emitted by the projection's BEFORE INSERT trigger,
    -- so the NEW projection row is not query-visible yet.  pg_trigger_depth()
    -- distinguishes that nested, trusted append from a direct raw event
    -- insert; a standalone baseline for a phantom aggregate is rejected.
    IF NEW.aggregate_version = 1
       AND NEW.event_type ~ E'_baseline\\.v[0-9]+$'
       AND pg_trigger_depth() > 1 THEN
        RETURN NEW;
    END IF;

    -- A missing projection is valid only for a deletion tombstone emitted
    -- after the projection row has been removed.  Require an existing history
    -- row in the same tenant as well; this prevents a forged first tombstone.
    EXECUTE format(
        'SELECT EXISTS (
             SELECT 1
               FROM public.%I AS event
              WHERE event.company_id = $1
                AND event.%I = $2
         )',
        TG_TABLE_NAME, TG_ARGV[1]
    )
    INTO has_prior_history
    USING NEW.company_id, aggregate_id;

    IF NEW.event_type !~ E'_deleted\\.v[0-9]+$'
       OR NOT has_prior_history THEN
        RAISE EXCEPTION
            'immutable % event has no same-tenant aggregate projection/history for %',
            TG_TABLE_NAME, aggregate_id
            USING ERRCODE = 'check_violation';
    END IF;

    RETURN NEW;
END
$$;

REVOKE ALL ON FUNCTION public.company_core_event_tenant_identity_guard() FROM PUBLIC;

DROP TRIGGER IF EXISTS company_task_state_events_tenant_identity
    ON public.company_task_state_events;
CREATE TRIGGER company_task_state_events_tenant_identity
    BEFORE INSERT ON public.company_task_state_events
    FOR EACH ROW
    EXECUTE FUNCTION public.company_core_event_tenant_identity_guard('tasks', 'task_id');

DROP TRIGGER IF EXISTS company_task_metadata_events_tenant_identity
    ON public.company_task_metadata_events;
CREATE TRIGGER company_task_metadata_events_tenant_identity
    BEFORE INSERT ON public.company_task_metadata_events
    FOR EACH ROW
    EXECUTE FUNCTION public.company_core_event_tenant_identity_guard('tasks', 'task_id');

DROP TRIGGER IF EXISTS company_goal_events_tenant_identity
    ON public.company_goal_events;
CREATE TRIGGER company_goal_events_tenant_identity
    BEFORE INSERT ON public.company_goal_events
    FOR EACH ROW
    EXECUTE FUNCTION public.company_core_event_tenant_identity_guard('goals', 'goal_id');

DROP TRIGGER IF EXISTS company_project_events_tenant_identity
    ON public.company_project_events;
CREATE TRIGGER company_project_events_tenant_identity
    BEFORE INSERT ON public.company_project_events
    FOR EACH ROW
    EXECUTE FUNCTION public.company_core_event_tenant_identity_guard('projects', 'project_id');

COMMENT ON FUNCTION public.company_core_event_tenant_identity_guard() IS
    'Fail-closed tenant/aggregate identity guard for core immutable event appends; v1 payloads remain unchanged and deletion tombstones require prior same-tenant history.';
