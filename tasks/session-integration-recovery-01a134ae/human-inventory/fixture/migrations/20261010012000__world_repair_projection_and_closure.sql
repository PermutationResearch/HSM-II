-- Company row counter locks survive to commit: cursors cannot overtake late commits.
CREATE TABLE public.company_world_projection_counters(company_id UUID PRIMARY KEY REFERENCES public.companies(id) ON DELETE CASCADE, next_sequence BIGINT NOT NULL DEFAULT 0);
CREATE TABLE public.company_world_projection(company_id UUID NOT NULL, sequence BIGINT NOT NULL, source_event_id UUID NOT NULL, PRIMARY KEY(company_id,sequence), UNIQUE(company_id,source_event_id), FOREIGN KEY(company_id,source_event_id) REFERENCES public.company_world_events(company_id,id));
CREATE FUNCTION public.company_world_project_event() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE seq BIGINT;
BEGIN
 INSERT INTO public.company_world_projection_counters(company_id,next_sequence) VALUES(NEW.company_id,1)
 ON CONFLICT(company_id) DO UPDATE SET next_sequence=company_world_projection_counters.next_sequence+1 RETURNING next_sequence INTO seq;
 INSERT INTO public.company_world_projection(company_id,sequence,source_event_id) VALUES(NEW.company_id,seq,NEW.id);
 RETURN NEW;
END $$;
-- Backfill occurs while migration transaction owns the table lock, before live trigger.
LOCK TABLE public.company_world_events IN SHARE ROW EXCLUSIVE MODE;
INSERT INTO public.company_world_projection(company_id,sequence,source_event_id)
 SELECT company_id,row_number() OVER(PARTITION BY company_id ORDER BY created_at,id),id FROM public.company_world_events;
INSERT INTO public.company_world_projection_counters SELECT company_id,max(sequence) FROM public.company_world_projection GROUP BY company_id;
CREATE TRIGGER company_world_project_event AFTER INSERT ON public.company_world_events FOR EACH ROW EXECUTE FUNCTION public.company_world_project_event();
DO $$ DECLARE t TEXT; BEGIN FOREACH t IN ARRAY ARRAY['company_world_projection','company_world_projection_counters'] LOOP
 EXECUTE format('ALTER TABLE public.%I ENABLE ROW LEVEL SECURITY',t);EXECUTE format('ALTER TABLE public.%I FORCE ROW LEVEL SECURITY',t);
 EXECUTE format('CREATE POLICY tenant_isolation ON public.%I USING(company_id=public.app_current_company_id()) WITH CHECK(company_id=public.app_current_company_id())',t);
 EXECUTE format('REVOKE ALL ON public.%I FROM PUBLIC',t);
 IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN EXECUTE format('GRANT SELECT, INSERT, UPDATE ON public.%I TO hsm_company_runtime',t);END IF;
 IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN EXECUTE format('GRANT SELECT ON public.%I TO hsm_company_readonly',t);END IF;
END LOOP;END $$;
-- A persisted report alone is insufficient: the exact canonical verifier run must bind it.
CREATE FUNCTION public.company_world_repair_closeable(p_company UUID,p_task UUID,p_run UUID) RETURNS BOOLEAN LANGUAGE sql STABLE AS $$
 SELECT NOT EXISTS(SELECT 1 FROM public.company_world_repair_episodes e WHERE e.company_id=p_company AND e.task_id=p_task)
 OR EXISTS(
 SELECT 1 FROM public.company_world_repair_episodes e
 JOIN public.company_world_repair_verifications v ON v.company_id=e.company_id AND v.id=e.verification_id
 JOIN public.company_world_versions candidate ON candidate.company_id=e.company_id AND candidate.id=e.candidate_version_id
 JOIN public.company_world_heads h ON h.company_id=e.company_id AND h.name=e.name
 WHERE e.company_id=p_company AND e.task_id=p_task AND e.verifier_run_id=p_run
 AND EXISTS(SELECT 1 FROM public.agent_runs r WHERE r.company_id=e.company_id AND r.id=e.verifier_run_id AND r.task_id=e.task_id AND r.external_system='hsm_auto' AND r.meta->>'execution_backend'='world_verifier' AND r.meta->>'verification_id'=v.id::text AND r.meta->>'report_sha256'=v.report_sha256 AND r.status IN ('settlement_pending','success'))
 AND EXISTS(SELECT 1 FROM public.governance_events receipt WHERE receipt.company_id=e.company_id AND receipt.action='authored_world_repair_verification_completed' AND receipt.origin='system' AND receipt.subject_type='task' AND receipt.subject_id=e.task_id::text AND receipt.payload->>'run_id'=e.verifier_run_id::text AND receipt.payload->>'verification_id'=v.id::text AND receipt.payload->>'report_sha256'=v.report_sha256 AND receipt.payload->>'passed'='true')
 AND EXISTS(SELECT 1 FROM public.company_world_repair_enrollment policy WHERE policy.company_id=e.company_id AND policy.observe AND policy.publish)
 AND e.stage IN ('verified','closed') AND v.passed AND v.generation=e.generation
 AND v.candidate_version_id=e.candidate_version_id AND candidate.status='accepted'
 AND candidate.decided_by IS NOT NULL AND h.status='active' AND h.version_id=e.candidate_version_id
 AND NOT EXISTS(SELECT 1 FROM jsonb_array_elements(v.head_snapshot) pinned WHERE NOT EXISTS(SELECT 1 FROM public.company_world_heads current_head WHERE current_head.company_id=e.company_id AND current_head.status='active' AND current_head.name=pinned->>'name' AND current_head.version_id=(pinned->>'version_id')::uuid))
 AND NOT EXISTS(SELECT 1 FROM public.company_world_heads current_head WHERE current_head.company_id=e.company_id AND current_head.status='active' AND NOT EXISTS(SELECT 1 FROM jsonb_array_elements(v.head_snapshot) pinned WHERE pinned->>'name'=current_head.name AND (pinned->>'version_id')::uuid=current_head.version_id))
 AND NOT EXISTS(SELECT 1 FROM public.company_world_repair_intake i JOIN public.company_world_events event ON event.company_id=i.company_id AND event.id=i.source_event_id WHERE i.company_id=e.company_id AND i.disposition='pending' AND event.name=e.name)
 );
$$;
CREATE FUNCTION public.company_world_repair_completion_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
 IF NEW.phase='completed' AND NEW.outcome='success' AND NOT public.company_world_repair_closeable(NEW.company_id,NEW.task_id,NEW.run_id) THEN
 RAISE EXCEPTION 'world_repair_verification_required: builder success cannot close repair' USING ERRCODE='23514';END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER company_world_repair_completion_guard BEFORE INSERT ON public.bead_task_correlations FOR EACH ROW EXECUTE FUNCTION public.company_world_repair_completion_guard();
CREATE FUNCTION public.company_world_repair_task_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
 IF NEW.state IN ('done','closed','close_pending') AND NOT public.company_world_repair_closeable(NEW.company_id,NEW.id,NEW.terminal_run_id) THEN
 RAISE EXCEPTION 'world_repair_verification_required: task cannot settle from builder success' USING ERRCODE='23514';END IF;RETURN NEW;
END $$;
CREATE TRIGGER company_world_repair_task_guard BEFORE UPDATE OF state ON public.tasks FOR EACH ROW EXECUTE FUNCTION public.company_world_repair_task_guard();
