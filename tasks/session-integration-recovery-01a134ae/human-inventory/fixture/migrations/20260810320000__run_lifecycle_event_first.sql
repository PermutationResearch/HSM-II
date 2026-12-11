-- The run lifecycle ledger is the source of truth.  Its baseline must be
-- appended before the operational projection becomes visible.  The event
-- table intentionally has no run-row foreign key (tombstones outlive the
-- projection), so a BEFORE trigger can append the complete NEW row image.

CREATE OR REPLACE FUNCTION public.company_run_lifecycle_baseline_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('run') THEN
        RETURN NEW;
    END IF;
    INSERT INTO public.company_run_lifecycle_events(
        company_id, run_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        NEW.company_id, NEW.id, 1, 'run_baseline.v1', 1, NULL, to_jsonb(NEW),
        COALESCE(NULLIF(current_setting('hsm.run_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.run_event_reason', true), ''),
        NULLIF(current_setting('hsm.run_event_source_revision', true), '')
    );
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS agent_runs_lifecycle_baseline_after_insert
    ON public.agent_runs_stored;
DROP TRIGGER IF EXISTS agent_runs_lifecycle_baseline_before_insert
    ON public.agent_runs_stored;
CREATE TRIGGER agent_runs_lifecycle_baseline_before_insert
    BEFORE INSERT ON public.agent_runs_stored
    FOR EACH ROW EXECUTE FUNCTION public.company_run_lifecycle_baseline_before_insert();

REVOKE ALL ON FUNCTION public.company_run_lifecycle_baseline_before_insert() FROM PUBLIC;

COMMENT ON FUNCTION public.company_run_lifecycle_baseline_before_insert() IS
    'Appends the immutable run baseline before the agent_runs_stored projection insert; repair mode bypasses the projection trigger explicitly.';
