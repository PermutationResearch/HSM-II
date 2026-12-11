-- Keep raw runtime writes to settled tasks fenced. Only an authenticated human
-- may reopen a local task, and the existing state and Flywheel triggers record it.
CREATE FUNCTION public.company_runtime_reopen_task(
    p_company_id UUID, p_task_id UUID, p_expected_state TEXT, p_expected_version BIGINT,
    p_actor TEXT, p_token_hash TEXT, p_reason TEXT, p_source_revision TEXT
) RETURNS TEXT
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    v_state TEXT;
    v_actor TEXT;
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'tenant context mismatch' USING ERRCODE='42501';
    END IF;
    SELECT task.state INTO v_state FROM public.tasks task
     WHERE task.company_id=p_company_id AND task.id=p_task_id FOR UPDATE;

    SELECT authority.actor INTO v_actor
      FROM public.company_human_admin_actor(p_company_id,p_token_hash) authority
     WHERE authority.actor=p_actor;
    IF v_actor IS NULL THEN
        RETURN 'task_reopen_authority_required';
    END IF;
    IF v_state IS NULL OR v_state NOT IN ('done','closed')
       OR v_state IS DISTINCT FROM p_expected_state
       OR p_expected_version IS NULL
       OR p_expected_version IS DISTINCT FROM (
           SELECT event.aggregate_version FROM public.company_task_state_events event
            WHERE event.company_id=p_company_id AND event.task_id=p_task_id
            ORDER BY event.aggregate_version DESC LIMIT 1
       ) THEN
        RETURN 'task_state_version_stale';
    END IF;
    IF EXISTS (SELECT 1 FROM public.bead_task_correlations link
                WHERE link.company_id=p_company_id AND link.task_id=p_task_id)
       OR EXISTS (SELECT 1 FROM public.company_bead_outbox_operations operation
                   WHERE operation.company_id=p_company_id AND operation.task_id=p_task_id)
       OR EXISTS (SELECT 1 FROM public.company_world_repair_episodes episode
                   WHERE episode.company_id=p_company_id AND episode.task_id=p_task_id) THEN
        RETURN 'task_reopen_requires_reconciliation';
    END IF;
    IF EXISTS (SELECT 1 FROM public.agent_runs run
                WHERE run.company_id=p_company_id AND run.task_id=p_task_id
                  AND run.finished_at IS NULL) THEN
        RETURN 'task_reopen_active_run';
    END IF;

    PERFORM set_config('hsm.task_event_actor',v_actor,true),
            set_config('hsm.task_event_reason',COALESCE(p_reason,''),true),
            set_config('hsm.task_event_source_revision',COALESCE(p_source_revision,''),true);
    UPDATE public.tasks
       SET state='open', checked_out_by=NULL, checked_out_until=NULL, updated_at=clock_timestamp()
     WHERE company_id=p_company_id AND id=p_task_id;
    RETURN NULL;
END $$;

REVOKE ALL ON FUNCTION public.company_runtime_reopen_task(UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT,TEXT)
    FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.company_runtime_reopen_task(UUID,UUID,TEXT,BIGINT,TEXT,TEXT,TEXT,TEXT)
    TO hsm_company_runtime;
