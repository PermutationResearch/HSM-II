CREATE TABLE public.company_world_repair_gate_publications(
 id UUID PRIMARY KEY DEFAULT gen_random_uuid(),company_id UUID NOT NULL,episode_id UUID NOT NULL,
 generation BIGINT NOT NULL,evidence_digest TEXT NOT NULL,verification_id UUID NOT NULL,
 payload JSONB NOT NULL,lease_id UUID NOT NULL DEFAULT gen_random_uuid(),status TEXT NOT NULL DEFAULT 'pending' CHECK(status IN ('pending','observed','ambiguous')),
 created_at TIMESTAMPTZ NOT NULL DEFAULT now(),observed_at TIMESTAMPTZ NULL,
 UNIQUE(company_id,episode_id,generation,evidence_digest), FOREIGN KEY(company_id,episode_id) REFERENCES public.company_world_repair_episodes(company_id,id));
ALTER TABLE public.company_world_repair_gate_publications ENABLE ROW LEVEL SECURITY;ALTER TABLE public.company_world_repair_gate_publications FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public.company_world_repair_gate_publications USING(company_id=public.app_current_company_id()) WITH CHECK(company_id=public.app_current_company_id());
REVOKE ALL ON public.company_world_repair_gate_publications FROM PUBLIC;
DO $$ BEGIN
 IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN GRANT SELECT,INSERT,UPDATE ON public.company_world_repair_gate_publications TO hsm_company_runtime;END IF;
 IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN GRANT SELECT ON public.company_world_repair_gate_publications TO hsm_company_readonly;END IF;
END $$;
CREATE FUNCTION public.company_world_repair_gates_current(p_company UUID,p_task UUID,p_run UUID) RETURNS BOOLEAN LANGUAGE sql STABLE AS $$
 SELECT NOT EXISTS(SELECT 1 FROM public.company_world_repair_episodes WHERE company_id=p_company AND task_id=p_task)
 OR EXISTS(SELECT 1 FROM public.company_world_repair_episodes e JOIN public.company_world_repair_gate_publications g ON g.company_id=e.company_id AND g.episode_id=e.id WHERE e.company_id=p_company AND e.task_id=p_task AND e.verifier_run_id=p_run AND g.generation=e.generation AND g.verification_id=e.verification_id AND g.status='observed');
$$;
CREATE FUNCTION public.company_world_repair_settled() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
 IF NEW.state IN ('done','closed') AND OLD.state NOT IN ('done','closed') THEN
 IF NOT public.company_world_repair_gates_current(NEW.company_id,NEW.id,NEW.terminal_run_id) THEN RAISE EXCEPTION 'world_repair_gate_publication_required' USING ERRCODE='23514';END IF;
 INSERT INTO public.company_world_events(company_id,kind,name,version_id,actor,actor_kind,payload) SELECT company_id,'repair_closed',name,candidate_version_id,'world-repair-settlement','agent',jsonb_build_object('episode_id',id,'bead_id',bead_id,'task_id',task_id,'run_id',verifier_run_id,'candidate_version_id',candidate_version_id,'verification_id',verification_id,'generation',generation,'stage','closed') FROM public.company_world_repair_episodes WHERE company_id=NEW.company_id AND task_id=NEW.id AND verifier_run_id=NEW.terminal_run_id AND stage='verified';
 UPDATE public.company_world_repair_episodes SET stage='closed',updated_at=now() WHERE company_id=NEW.company_id AND task_id=NEW.id AND verifier_run_id=NEW.terminal_run_id AND stage='verified';
 END IF;RETURN NEW;
END $$;
CREATE TRIGGER company_world_repair_settled AFTER UPDATE OF state ON public.tasks FOR EACH ROW EXECUTE FUNCTION public.company_world_repair_settled();
