-- Stale proof reconciliation retains immutable success evidence, cancels only
-- unfinished deterministic settlement, and consumes an exact observed reopen.
-- A later intake generation may clear current episode proof pointers. Historical
-- reopen authority instead binds the exact terminal run and its retained report.
CREATE FUNCTION public.company_world_repair_reopen_bound(p_company UUID,p_task UUID,p_generation BIGINT,p_run UUID)
RETURNS BOOLEAN LANGUAGE sql STABLE SET search_path=pg_catalog,public AS $$
 SELECT EXISTS(
  SELECT 1 FROM public.company_world_repair_reconciliations x
  JOIN public.company_world_repair_episodes e ON e.company_id=x.company_id AND e.id=x.episode_id
  JOIN public.agent_runs r ON r.company_id=e.company_id AND r.task_id=e.task_id AND r.id=x.terminal_run_id
  JOIN public.company_world_repair_verifications v ON v.company_id=e.company_id AND v.episode_id=e.id AND v.id::text=r.meta->>'verification_id'
  JOIN public.governance_events g ON g.company_id=x.company_id AND g.id=(x.observation->>'receipt_id')::uuid
  WHERE x.company_id=p_company AND e.task_id=p_task AND x.generation=e.generation
   AND x.task_terminal_generation=p_generation AND x.terminal_run_id=p_run AND r.id=p_run
   AND x.status='observed' AND x.observation->>'external_status'='open'
   AND x.enrollment_snapshot=public.company_world_repair_policy(p_company)
   AND r.meta->>'execution_backend'='world_verifier' AND r.meta->>'episode_id'=e.id::text AND v.passed
   AND r.meta->>'verification_id'=v.id::text AND r.meta->>'report_sha256'=v.report_sha256
   AND r.finished_at IS NOT NULL AND (r.status='success' OR (r.status='cancelled' AND r.meta->>'stale_reconciliation_id'=x.id::text))
   AND g.action='authored_world_repair_stale_proof_cancelled' AND g.subject_type='task' AND g.subject_id=p_task::text
   AND g.payload->>'reconciliation_id'=x.id::text AND g.payload->>'run_id'=p_run::text AND g.payload->>'passed'='false'
   AND EXISTS(SELECT 1 FROM public.task_run_snapshots s WHERE s.company_id=p_company AND s.task_id=p_task AND s.run_id=p_run AND s.run_status=CASE WHEN r.status='cancelled' THEN 'error' ELSE r.status END AND s.finished_at IS NOT NULL)
 );
$$;
CREATE OR REPLACE FUNCTION company_tasks_guard_terminal_context()
RETURNS trigger AS $$
BEGIN
    -- Only the constrained observed-reopen primitive can consume stale context.
    IF TG_OP='UPDATE' AND OLD.state IN ('close_pending','done','closed')
       AND NEW.state='blocked' AND NEW.requires_human
       AND NEW.terminal_run_id IS NULL
       AND NEW.terminal_generation=OLD.terminal_generation
       AND public.company_world_repair_reopen_bound(OLD.company_id,OLD.id,OLD.terminal_generation,OLD.terminal_run_id)
    THEN RETURN NEW; END IF;
    IF TG_OP = 'INSERT' THEN
        IF NEW.terminal_generation IS DISTINCT FROM 0 THEN
            RAISE EXCEPTION USING
                ERRCODE = '23514',
                MESSAGE = 'terminal generation is trigger-owned';
        END IF;
        IF NEW.state <> 'close_pending' THEN
            IF NEW.terminal_run_id IS NOT NULL THEN
                RAISE EXCEPTION USING
                    ERRCODE = '23514',
                    MESSAGE = 'terminal run context is trigger-owned';
            END IF;
            RETURN NEW;
        END IF;
    ELSE
        IF NEW.terminal_generation IS DISTINCT FROM OLD.terminal_generation THEN
            RAISE EXCEPTION USING
                ERRCODE = '23514',
                MESSAGE = 'terminal generation is trigger-owned';
        END IF;
        IF NEW.terminal_run_id IS DISTINCT FROM OLD.terminal_run_id
           AND NOT (OLD.state IS DISTINCT FROM 'close_pending'
                    AND NEW.state = 'close_pending') THEN
            RAISE EXCEPTION USING
                ERRCODE = '23514',
                MESSAGE = 'terminal run context is trigger-owned';
        END IF;
    END IF;

    IF TG_OP = 'UPDATE'
       AND OLD.state = 'close_pending'
       AND NEW.state NOT IN ('close_pending', 'done', 'closed') THEN
        RAISE EXCEPTION USING
            ERRCODE = '23514',
            MESSAGE = 'close_pending may only leave through terminal settlement';
    END IF;

    IF NEW.state = 'close_pending' THEN
        IF NEW.terminal_run_id IS NULL OR NOT EXISTS (
            SELECT 1
            FROM agent_runs run
            WHERE run.company_id = NEW.company_id
              AND run.task_id = NEW.id
              AND run.id = NEW.terminal_run_id
              AND run.status = 'settlement_pending'
              AND run.finished_at IS NULL
        ) THEN
            RAISE EXCEPTION USING
                ERRCODE = '23514',
                MESSAGE = 'close_pending requires an exact settlement-pending run';
        END IF;
        IF EXISTS (
            SELECT 1
            FROM task_run_snapshots snapshot
            WHERE snapshot.company_id=NEW.company_id
              AND snapshot.task_id=NEW.id
        ) AND NOT EXISTS (
            SELECT 1
            FROM task_run_snapshots snapshot
            WHERE snapshot.company_id=NEW.company_id
              AND snapshot.task_id=NEW.id
              AND snapshot.run_id=NEW.terminal_run_id
              AND snapshot.run_status='settlement_pending'
              AND snapshot.finished_at IS NULL
        ) THEN
            RAISE EXCEPTION USING
                ERRCODE = '23514',
                MESSAGE = 'close_pending requires an absent or exact settlement-pending snapshot';
        END IF;
        IF TG_OP = 'INSERT'
           OR OLD.state IS DISTINCT FROM 'close_pending'
        THEN
            NEW.terminal_generation = CASE
                WHEN TG_OP = 'INSERT' THEN 1
                ELSE OLD.terminal_generation + 1
            END;
        END IF;
    ELSIF TG_OP = 'UPDATE' AND OLD.state = 'close_pending'
          AND NEW.state IN ('done', 'closed') THEN
        -- Preserve the settled run identity on terminal projection so exact
        -- worker retries can still be acknowledged without reopening work.
        NEW.terminal_run_id = OLD.terminal_run_id;
        NEW.terminal_generation = OLD.terminal_generation;
    ELSIF NEW.state NOT IN ('done', 'closed') THEN
        NEW.terminal_run_id = NULL;
    ELSIF TG_OP = 'INSERT' OR OLD.state NOT IN ('close_pending', 'done', 'closed') THEN
        -- Ordinary unlinked terminal transitions cannot smuggle in a run.
        NEW.terminal_run_id = NULL;
    END IF;
    RETURN NEW;
END $$ LANGUAGE plpgsql;

CREATE FUNCTION public.company_world_repair_apply_reconciliation(p_company UUID,p_intent UUID)
RETURNS VOID LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE x public.company_world_repair_reconciliations%ROWTYPE; t public.tasks%ROWTYPE; r RECORD;
BEGIN
 IF public.app_current_company_id() IS DISTINCT FROM p_company THEN RAISE EXCEPTION 'tenant context mismatch' USING ERRCODE='42501'; END IF;
 SELECT * INTO STRICT x FROM public.company_world_repair_reconciliations WHERE company_id=p_company AND id=p_intent;
 SELECT task.* INTO STRICT t FROM public.tasks task JOIN public.company_world_repair_episodes e ON e.company_id=task.company_id AND e.task_id=task.id WHERE e.company_id=p_company AND e.id=x.episode_id FOR UPDATE OF task;
 INSERT INTO public.company_world_projection_counters(company_id,next_sequence) VALUES(p_company,0) ON CONFLICT(company_id) DO NOTHING;
 PERFORM 1 FROM public.company_world_projection_counters WHERE company_id=p_company FOR UPDATE;
 PERFORM pg_advisory_xact_lock(hashtextextended(p_company::text,6120917331));
 PERFORM 1 FROM public.company_world_repair_episodes WHERE company_id=p_company AND id=x.episode_id FOR UPDATE;
 SELECT * INTO STRICT x FROM public.company_world_repair_reconciliations WHERE company_id=p_company AND id=p_intent FOR UPDATE;
 SELECT * INTO STRICT r FROM public.agent_runs WHERE company_id=p_company AND task_id=t.id AND id=x.terminal_run_id FOR UPDATE;
 IF t.state NOT IN ('close_pending','done','closed') OR t.terminal_generation<>x.task_terminal_generation
    OR t.terminal_run_id IS DISTINCT FROM x.terminal_run_id OR x.status<>'observed'
    OR r.meta->>'execution_backend' IS DISTINCT FROM 'world_verifier'
    OR r.status NOT IN ('settlement_pending','success')
    OR public.company_world_repair_closeable(p_company,t.id,x.terminal_run_id)
 THEN RAISE EXCEPTION 'exact stale world verifier reconciliation required' USING ERRCODE='23514'; END IF;
 IF r.status='settlement_pending' THEN
  UPDATE public.agent_runs SET status='cancelled',finished_at=clock_timestamp(),summary='Stale verification settlement cancelled after governed external reopen',
   meta=meta || jsonb_build_object('stale_reconciliation_id',p_intent,'stale_proof_receipt_id',x.observation->>'receipt_id')
   WHERE company_id=p_company AND id=r.id AND status='settlement_pending';
  UPDATE public.task_run_snapshots SET run_status='error',finished_at=clock_timestamp(),updated_at=clock_timestamp()
   WHERE company_id=p_company AND task_id=t.id AND run_id=r.id AND run_status='settlement_pending';
 END IF;
 IF NOT public.company_world_repair_reopen_bound(p_company,t.id,t.terminal_generation,t.terminal_run_id) THEN
  RAISE EXCEPTION 'observed reopen and non-success receipt binding required' USING ERRCODE='23514';
 END IF;
 UPDATE public.tasks SET state='blocked',requires_human=true,terminal_run_id=NULL,checked_out_by=NULL,checked_out_until=NULL,updated_at=clock_timestamp() WHERE company_id=p_company AND id=t.id;
 UPDATE public.company_world_repair_episodes SET stage='reconciliation_required',last_error='External Bead reopened; human review/retry required',verifier_run_id=NULL,verification_id=NULL,updated_at=clock_timestamp() WHERE company_id=p_company AND id=x.episode_id;
END $$;
REVOKE ALL ON FUNCTION public.company_world_repair_apply_reconciliation(UUID,UUID) FROM PUBLIC;
DO $$ BEGIN IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN GRANT EXECUTE ON FUNCTION public.company_world_repair_apply_reconciliation(UUID,UUID) TO hsm_company_runtime; END IF; END $$;
