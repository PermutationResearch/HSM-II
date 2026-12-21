-- Explicit reviewed accountable builder; legacy enrollment stays unassigned.
ALTER TABLE public.company_world_repair_enrollment ADD COLUMN builder_agent_id UUID NULL;
ALTER TABLE public.company_world_repair_enrollment ADD CONSTRAINT world_repair_builder_tenant_fk FOREIGN KEY(company_id,builder_agent_id) REFERENCES public.company_agents(company_id,id);
CREATE OR REPLACE FUNCTION public.company_world_repair_policy(p_company UUID) RETURNS JSONB LANGUAGE sql STABLE AS $$
 SELECT jsonb_build_object('workspace_id',workspace_id,'ledger_path',ledger_path,'observe',observe,'publish',publish,'unattended',unattended,'decision_receipt_id',decision_receipt_id) || CASE WHEN builder_agent_id IS NULL THEN '{}'::jsonb ELSE jsonb_build_object('builder_agent_id',builder_agent_id) END FROM public.company_world_repair_enrollment WHERE company_id=p_company;
$$;
-- Selecting a different builder through a later task edit cannot expand the
-- immutable reviewed unattended execution authority.
CREATE FUNCTION public.company_world_repair_guard_builder_identity() RETURNS TRIGGER LANGUAGE plpgsql AS $$ BEGIN
 IF NEW.status<>'running' OR (TG_OP='UPDATE' AND OLD.status='running') OR NEW.meta->>'execution_backend'='world_verifier' THEN RETURN NEW; END IF;
 IF NOT EXISTS(SELECT 1 FROM public.company_world_repair_episodes WHERE company_id=NEW.company_id AND task_id=NEW.task_id) THEN RETURN NEW; END IF;
 -- Serialize actual admission with human enrollment pause/review and head/intake producers.
 INSERT INTO public.company_world_projection_counters(company_id,next_sequence) VALUES(NEW.company_id,0) ON CONFLICT(company_id) DO NOTHING;
 PERFORM 1 FROM public.company_world_projection_counters WHERE company_id=NEW.company_id FOR UPDATE;
 PERFORM pg_advisory_xact_lock(hashtextextended(NEW.company_id::text,6120917331));
 IF EXISTS(SELECT 1 FROM public.company_world_repair_episodes e JOIN public.company_world_repair_enrollment p ON p.company_id=e.company_id WHERE e.company_id=NEW.company_id AND e.task_id=NEW.task_id AND p.unattended)
 AND NOT EXISTS(SELECT 1 FROM public.company_world_repair_episodes e JOIN public.company_world_repair_enrollment p ON p.company_id=e.company_id JOIN public.company_agents a ON a.company_id=p.company_id AND a.id=p.builder_agent_id WHERE e.company_id=NEW.company_id AND e.task_id=NEW.task_id AND a.id=NEW.company_agent_id AND a.status='active' AND NULLIF(btrim(a.adapter_type),'') IS NOT NULL) THEN
  RAISE EXCEPTION 'world_repair_reviewed_builder_required' USING ERRCODE='23514';
 END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER company_world_repair_builder_identity BEFORE INSERT OR UPDATE OF status ON public.agent_runs_stored FOR EACH ROW EXECUTE FUNCTION public.company_world_repair_guard_builder_identity();
CREATE TABLE public.company_world_repair_claim_bindings(
 company_id UUID NOT NULL,operation_id UUID NOT NULL,episode_id UUID NOT NULL,generation BIGINT NOT NULL,
 builder_agent_id UUID NOT NULL,enrollment_snapshot JSONB NOT NULL,
 PRIMARY KEY(company_id,operation_id),FOREIGN KEY(company_id,episode_id) REFERENCES public.company_world_repair_episodes(company_id,id),
 FOREIGN KEY(company_id,builder_agent_id) REFERENCES public.company_agents(company_id,id));
ALTER TABLE public.company_world_repair_claim_bindings ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_world_repair_claim_bindings FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public.company_world_repair_claim_bindings USING(company_id=public.app_current_company_id()) WITH CHECK(company_id=public.app_current_company_id());
REVOKE ALL ON public.company_world_repair_claim_bindings FROM PUBLIC;
CREATE TRIGGER company_world_repair_claim_binding_append_only BEFORE UPDATE OR DELETE ON public.company_world_repair_claim_bindings FOR EACH ROW EXECUTE FUNCTION public.company_world_events_forbid_mutation();
DO $$ BEGIN IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN GRANT SELECT,INSERT ON public.company_world_repair_claim_bindings TO hsm_company_runtime;END IF;IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN GRANT SELECT ON public.company_world_repair_claim_bindings TO hsm_company_readonly;END IF;END $$;
CREATE FUNCTION public.company_world_repair_claim_current(p_company UUID,p_operation UUID) RETURNS BOOLEAN LANGUAGE sql STABLE AS $$
 SELECT NOT EXISTS(
  SELECT 1 FROM public.company_bead_outbox_operations o
  JOIN public.company_world_repair_episodes e ON e.company_id=o.company_id AND e.task_id=o.task_id
  JOIN public.company_world_repair_publications p ON p.company_id=e.company_id AND p.episode_id=e.id
  WHERE o.company_id=p_company AND o.id=p_operation AND o.operation='claim' AND p.payload->'executionPolicy'->>'unattended'='true'
 ) OR EXISTS(
  SELECT 1 FROM public.company_world_repair_claim_bindings b
  JOIN public.company_world_repair_episodes e ON e.company_id=b.company_id AND e.id=b.episode_id
  JOIN public.company_bead_outbox_operations o ON o.company_id=b.company_id AND o.id=b.operation_id AND o.operation='claim'
  JOIN public.company_world_repair_enrollment p ON p.company_id=e.company_id
  JOIN public.company_agents a ON a.company_id=p.company_id AND a.id=p.builder_agent_id
  JOIN public.tasks t ON t.company_id=e.company_id AND t.id=e.task_id
  WHERE b.company_id=p_company AND b.operation_id=p_operation AND b.generation=e.generation
   AND b.enrollment_snapshot=public.company_world_repair_policy(p_company) AND public.company_world_repair_policy_current(p_company,e.id)
   AND p.observe AND p.publish AND p.unattended AND a.status='active'
   AND b.builder_agent_id=a.id AND t.owner_persona=a.id::text AND o.created_by=a.name
   AND o.task_id=e.task_id AND o.bead_id=e.bead_id
 );
$$;

-- Only an applied prior-generation claim can become historical, and only
-- after an exact append-only human-reviewed retry of this same repair.
CREATE FUNCTION public.company_world_repair_claim_historical(p_company UUID,p_operation UUID) RETURNS BOOLEAN LANGUAGE sql STABLE AS $$
 SELECT EXISTS(
  SELECT 1 FROM public.company_world_repair_claim_bindings b
  JOIN public.company_world_repair_episodes e ON e.company_id=b.company_id AND e.id=b.episode_id
  JOIN public.company_bead_outbox_operations o ON o.company_id=b.company_id AND o.id=b.operation_id
  JOIN public.company_world_repair_enrollment p ON p.company_id=e.company_id
  JOIN public.company_agents a ON a.company_id=p.company_id AND a.id=p.builder_agent_id
  JOIN public.tasks t ON t.company_id=e.company_id AND t.id=e.task_id
  WHERE b.company_id=p_company AND b.operation_id=p_operation AND o.operation='claim' AND o.status='applied'
   AND b.generation<e.generation AND b.builder_agent_id=p.builder_agent_id AND a.status='active'
   AND o.task_id=e.task_id AND o.bead_id=e.bead_id AND o.created_by=a.name AND t.owner_persona=a.id::text
   AND p.observe AND p.publish AND p.unattended
   AND b.enrollment_snapshot=public.company_world_repair_policy(p_company) AND public.company_world_repair_policy_current(p_company,e.id)
   AND EXISTS(SELECT 1 FROM public.company_world_events w JOIN public.governance_events g ON g.company_id=w.company_id AND g.actor=w.actor
    WHERE w.company_id=e.company_id AND w.kind='repair_queued' AND w.actor_kind='human'
     AND w.payload->>'reason'='reviewed_retry' AND w.payload->>'episode_id'=e.id::text AND w.payload->>'generation'=e.generation::text
     AND g.action='world_repair_retry_reviewed' AND g.subject_type='world_repair' AND g.subject_id=e.id::text AND g.payload->>'generation'=e.generation::text)
 );
$$;
