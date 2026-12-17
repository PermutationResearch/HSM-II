-- Keep run feedback and its advisory failure derivation usable after the
-- least-privilege runtime cutover without granting raw evidence-table DML.

CREATE OR REPLACE FUNCTION company_runtime_append_run_feedback(
    p_company_id UUID,
    p_run_id UUID,
    p_step_index INTEGER,
    p_step_external_id TEXT,
    p_actor TEXT,
    p_kind TEXT,
    p_body TEXT
) RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE
    initial_task_id UUID;
    locked_task_id UUID;
    inserted_id UUID;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF btrim(p_actor)='' OR octet_length(p_actor)>256
       OR btrim(p_body)='' OR octet_length(p_body)>65536
       OR p_kind NOT IN ('comment','correction','blocker','praise')
       OR (p_step_external_id IS NOT NULL AND octet_length(p_step_external_id)>1024) THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid run feedback';
    END IF;

    SELECT run.task_id INTO initial_task_id
      FROM public.agent_runs run
     WHERE run.company_id=p_company_id AND run.id=p_run_id;
    IF NOT FOUND THEN RETURN NULL; END IF;

    IF initial_task_id IS NOT NULL THEN
        PERFORM 1 FROM public.tasks task
         WHERE task.company_id=p_company_id AND task.id=initial_task_id
         FOR UPDATE;
        IF NOT FOUND THEN
            RAISE EXCEPTION USING ERRCODE='23503',MESSAGE='run task not found';
        END IF;
    END IF;

    SELECT run.task_id INTO locked_task_id
      FROM public.agent_runs run
     WHERE run.company_id=p_company_id AND run.id=p_run_id
     FOR UPDATE;
    IF NOT FOUND THEN RETURN NULL; END IF;
    IF locked_task_id IS DISTINCT FROM initial_task_id THEN
        RAISE EXCEPTION USING ERRCODE='40001',MESSAGE='run task changed while posting feedback';
    END IF;

    INSERT INTO public.run_feedback_events(
        run_id,company_id,step_index,step_external_id,actor,kind,body
    ) VALUES (
        p_run_id,p_company_id,p_step_index,NULLIF(btrim(p_step_external_id),''),
        btrim(p_actor),p_kind,btrim(p_body)
    ) RETURNING id INTO inserted_id;
    RETURN inserted_id;
END $$;

-- A blocker may be published before the task itself reaches a terminal state.
-- Preserve that advisory learning behavior, while requiring a terminal task
-- to bind the exact terminal run so stale runs cannot derive evidence later.
CREATE OR REPLACE FUNCTION company_record_published_feedback_failure(
    p_company_id UUID,p_run_id UUID,p_task_id UUID,p_company_agent_id UUID,
    p_failure_class TEXT,p_confidence REAL,p_evidence JSONB
) RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE existing_id UUID; inserted_id UUID; run_row RECORD;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF p_failure_class NOT IN (
        'schema_mismatch','policy_or_permission','format_error',
        'context_missing','tool_runtime','reasoning_error','instruction_gap'
    ) OR p_confidence NOT BETWEEN 0.0 AND 1.0
       OR jsonb_typeof(p_evidence) IS DISTINCT FROM 'object'
       OR octet_length(p_evidence::text)>16384 THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid feedback failure classification';
    END IF;
    SELECT run.task_id,run.company_agent_id,run.status INTO STRICT run_row
      FROM public.agent_runs run
     WHERE run.company_id=p_company_id AND run.id=p_run_id FOR UPDATE;
    IF run_row.status='settlement_pending'
       OR run_row.task_id IS DISTINCT FROM p_task_id
       OR run_row.company_agent_id IS DISTINCT FROM p_company_agent_id
       OR NOT EXISTS (
           SELECT 1 FROM public.tasks task
            WHERE task.company_id=p_company_id AND task.id=p_task_id
              AND (
                  task.state NOT IN ('done','closed')
                  OR task.terminal_run_id=p_run_id
              )
       )
       OR NOT EXISTS (
           SELECT 1 FROM public.run_feedback_events feedback
            WHERE feedback.company_id=p_company_id AND feedback.run_id=p_run_id
              AND feedback.kind='blocker'
       ) THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='feedback failure requires an exact published run and blocker';
    END IF;
    SELECT failure.id INTO existing_id
      FROM public.run_failure_events failure
     WHERE failure.company_id=p_company_id AND failure.run_id=p_run_id
       AND failure.source='feedback_blocker'
     ORDER BY failure.created_at,failure.id LIMIT 1;
    IF FOUND THEN RETURN existing_id; END IF;
    INSERT INTO public.run_failure_events(
        company_id,run_id,task_id,company_agent_id,source,
        failure_class,confidence,evidence,classifier_version
    ) VALUES (
        p_company_id,p_run_id,p_task_id,p_company_agent_id,'feedback_blocker',
        p_failure_class,p_confidence,p_evidence,'v1'
    ) RETURNING id INTO inserted_id;
    RETURN inserted_id;
END $$;

-- Ordinary terminal-run telemetry remains available to the live runtime, but
-- the runtime may no longer write the failure ledger directly. Bind the event
-- to one exact tenant run, fix its source, validate the classifier envelope,
-- and serialize replay on that run before the SECURITY DEFINER owner inserts.
CREATE OR REPLACE FUNCTION company_runtime_record_terminal_run_failure(
    p_company_id UUID,p_run_id UUID,p_task_id UUID,p_company_agent_id UUID,
    p_failure_class TEXT,p_confidence REAL,p_evidence JSONB
) RETURNS UUID LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE existing_id UUID; inserted_id UUID; run_row RECORD;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;
    IF p_failure_class NOT IN (
        'schema_mismatch','policy_or_permission','format_error',
        'context_missing','tool_runtime','reasoning_error','instruction_gap'
    ) OR p_confidence NOT BETWEEN 0.0 AND 1.0
       OR jsonb_typeof(p_evidence) IS DISTINCT FROM 'object'
       OR octet_length(p_evidence::text)>16384 THEN
        RAISE EXCEPTION USING ERRCODE='22023',MESSAGE='invalid terminal failure classification';
    END IF;

    SELECT run.task_id,run.company_agent_id,run.status,run.finished_at
      INTO STRICT run_row
      FROM public.agent_runs run
     WHERE run.company_id=p_company_id AND run.id=p_run_id
     FOR UPDATE;
    IF run_row.task_id IS DISTINCT FROM p_task_id
       OR run_row.company_agent_id IS DISTINCT FROM p_company_agent_id
       OR run_row.status='settlement_pending'
       OR (run_row.status NOT IN ('error','cancelled') AND run_row.finished_at IS NULL) THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='terminal failure requires the exact published or finished run';
    END IF;

    SELECT failure.id INTO existing_id
      FROM public.run_failure_events failure
     WHERE failure.company_id=p_company_id AND failure.run_id=p_run_id
       AND failure.source='run_terminal'
     ORDER BY failure.created_at,failure.id LIMIT 1;
    IF FOUND THEN RETURN NULL; END IF;

    INSERT INTO public.run_failure_events(
        company_id,run_id,task_id,company_agent_id,source,
        failure_class,confidence,evidence,classifier_version
    ) VALUES (
        p_company_id,p_run_id,p_task_id,p_company_agent_id,'run_terminal',
        p_failure_class,p_confidence,p_evidence,'v1'
    ) RETURNING id INTO inserted_id;
    RETURN inserted_id;
END $$;

-- Feedback promotion creates an ordinary task through the runtime lane, then
-- binds that task to one exact feedback event. Keep the evidence update
-- one-shot and owner-mediated so concurrent promotions cannot overwrite the
-- first task or leave a committed second task with a false provenance link.
CREATE OR REPLACE FUNCTION company_runtime_bind_feedback_spawned_task(
    p_company_id UUID,p_run_id UUID,p_feedback_event_id UUID,p_task_id UUID
) RETURNS BOOLEAN LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE event_row RECORD;
BEGIN
    IF app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION USING ERRCODE='42501',MESSAGE='tenant context mismatch';
    END IF;

    SELECT feedback.spawned_task_id INTO event_row
      FROM public.run_feedback_events feedback
     WHERE feedback.company_id=p_company_id
       AND feedback.run_id=p_run_id
       AND feedback.id=p_feedback_event_id
     FOR UPDATE;
    IF NOT FOUND OR event_row.spawned_task_id IS NOT NULL THEN
        RETURN FALSE;
    END IF;

    PERFORM 1 FROM public.tasks task
     WHERE task.company_id=p_company_id AND task.id=p_task_id
       AND task.source_run_id=p_run_id
       AND task.source_feedback_event_id=p_feedback_event_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE='23514',
            MESSAGE='spawned task does not bind the exact feedback provenance';
    END IF;

    UPDATE public.run_feedback_events
       SET spawned_task_id=p_task_id
     WHERE company_id=p_company_id AND run_id=p_run_id
       AND id=p_feedback_event_id AND spawned_task_id IS NULL;
    RETURN FOUND;
END $$;

-- The prior role migration deliberately granted broad ordinary-table CRUD so
-- the cutover could be staged. Feedback and learning evidence are now behind
-- exact functions; every live lane must be unable to forge, rewrite, or erase
-- those rows with raw SQL.
REVOKE INSERT,UPDATE,DELETE ON TABLE public.run_feedback_events,
    public.run_failure_events
FROM hsm_company_runtime,hsm_company_executor,hsm_company_reconciler,
    hsm_company_readonly;

REVOKE ALL ON FUNCTION company_runtime_append_run_feedback(
    UUID,UUID,INTEGER,TEXT,TEXT,TEXT,TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_record_published_feedback_failure(
    UUID,UUID,UUID,UUID,TEXT,REAL,JSONB
) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_runtime_record_terminal_run_failure(
    UUID,UUID,UUID,UUID,TEXT,REAL,JSONB
) FROM PUBLIC;
REVOKE ALL ON FUNCTION company_runtime_bind_feedback_spawned_task(
    UUID,UUID,UUID,UUID
) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_runtime_append_run_feedback(
    UUID,UUID,INTEGER,TEXT,TEXT,TEXT,TEXT
) TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_record_published_feedback_failure(
    UUID,UUID,UUID,UUID,TEXT,REAL,JSONB
) TO hsm_company_runtime,hsm_company_executor,hsm_company_reconciler;
GRANT EXECUTE ON FUNCTION company_runtime_record_terminal_run_failure(
    UUID,UUID,UUID,UUID,TEXT,REAL,JSONB
) TO hsm_company_runtime;
GRANT EXECUTE ON FUNCTION company_runtime_bind_feedback_spawned_task(
    UUID,UUID,UUID,UUID
) TO hsm_company_runtime;
