-- Bound builder inference across every canonical execution adapter. Verifiers do no inference.
ALTER TABLE public.company_world_repair_episodes ADD COLUMN builder_attempt_limit INTEGER NOT NULL DEFAULT 3 CHECK(builder_attempt_limit BETWEEN 3 AND 30);
CREATE FUNCTION public.company_world_repair_builder_admission() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE budget INTEGER; attempts INTEGER;
BEGIN
 IF NEW.status <> 'running' OR NEW.task_id IS NULL OR NEW.meta->>'execution_backend'='world_verifier' THEN RETURN NEW; END IF;
 IF NOT EXISTS(SELECT 1 FROM public.company_world_repair_episodes WHERE company_id=NEW.company_id AND task_id=NEW.task_id) THEN RETURN NEW; END IF;
 -- Serialize actual admission with human enrollment pause/review and head/intake producers.
 INSERT INTO public.company_world_projection_counters(company_id,next_sequence) VALUES(NEW.company_id,0) ON CONFLICT(company_id) DO NOTHING;
 PERFORM 1 FROM public.company_world_projection_counters WHERE company_id=NEW.company_id FOR UPDATE;
 PERFORM pg_advisory_xact_lock(hashtextextended(NEW.company_id::text,6120917331));
 SELECT builder_attempt_limit INTO budget FROM public.company_world_repair_episodes WHERE company_id=NEW.company_id AND task_id=NEW.task_id AND stage NOT IN ('closed','disposition');
 IF NOT FOUND THEN RETURN NEW; END IF;
 IF TG_OP='UPDATE' AND OLD.status='running' THEN RETURN NEW; END IF;
 IF TG_OP='UPDATE' AND OLD.status IN ('waiting','error','success','cancelled','settlement_pending') THEN RAISE EXCEPTION 'world_repair_fresh_run_required: terminal builder reuse cannot evade reviewed attempt bounds' USING ERRCODE='23514'; END IF;
 IF NOT EXISTS(SELECT 1 FROM public.company_world_repair_enrollment WHERE company_id=NEW.company_id AND observe AND publish) THEN
 RAISE EXCEPTION 'beads_not_enrolled: repair admission was revoked' USING ERRCODE='23514'; END IF;
 IF EXISTS(SELECT 1 FROM public.company_world_repair_episodes e WHERE e.company_id=NEW.company_id AND e.task_id=NEW.task_id AND NOT public.company_world_repair_policy_current(NEW.company_id,e.id)) THEN
 RAISE EXCEPTION 'world_repair_policy_changed: repair builder grant is bound to a previous human enrollment policy' USING ERRCODE='23514'; END IF;
 IF (NEW.external_system='hsm_auto' OR EXISTS(SELECT 1 FROM public.tasks t,jsonb_array_elements(t.capability_refs) ref WHERE t.company_id=NEW.company_id AND t.id=NEW.task_id AND ref->>'kind'='mode' AND ref->>'ref'='unattended')) AND NOT EXISTS(SELECT 1 FROM public.company_world_repair_enrollment WHERE company_id=NEW.company_id AND unattended AND decision_receipt_id IS NOT NULL) THEN
 RAISE EXCEPTION 'world_repair_unattended_not_approved: current human policy required' USING ERRCODE='23514'; END IF;
 -- Every producer already locks its task. This company-scoped advisory lock only
 -- serializes repair admission; it never acquires another task row afterward.
 PERFORM pg_advisory_xact_lock(hashtextextended(NEW.company_id::text,810013));
 SELECT count(*) INTO attempts FROM public.agent_runs_stored r WHERE r.company_id=NEW.company_id AND r.task_id=NEW.task_id AND r.id<>NEW.id AND COALESCE(r.meta->>'execution_backend','')<>'world_verifier';
 IF attempts >= budget THEN RAISE EXCEPTION 'world_repair_attempts_exhausted: reviewed retry required' USING ERRCODE='23514'; END IF;
 IF EXISTS(SELECT 1 FROM public.agent_runs_stored r JOIN public.company_world_repair_episodes e ON e.company_id=r.company_id AND e.task_id=r.task_id WHERE r.company_id=NEW.company_id AND r.status='running' AND r.id<>NEW.id AND COALESCE(r.meta->>'execution_backend','')<>'world_verifier') THEN
 RAISE EXCEPTION 'world_repair_capacity: one builder per company' USING ERRCODE='23514'; END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER company_world_repair_builder_admission BEFORE INSERT OR UPDATE OF status ON public.agent_runs_stored FOR EACH ROW EXECUTE FUNCTION public.company_world_repair_builder_admission();
