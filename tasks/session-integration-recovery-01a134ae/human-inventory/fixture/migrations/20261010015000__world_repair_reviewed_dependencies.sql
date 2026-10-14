-- Function-call context never creates a work dependency without human review.
CREATE TABLE public.company_world_repair_dependencies(
 company_id UUID NOT NULL,episode_id UUID NOT NULL,depends_on_episode_id UUID NOT NULL,
 decided_by TEXT NOT NULL,note TEXT NOT NULL,created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
 PRIMARY KEY(company_id,episode_id,depends_on_episode_id),CHECK(episode_id<>depends_on_episode_id),
 FOREIGN KEY(company_id,episode_id) REFERENCES public.company_world_repair_episodes(company_id,id),
 FOREIGN KEY(company_id,depends_on_episode_id) REFERENCES public.company_world_repair_episodes(company_id,id));
ALTER TABLE public.company_world_repair_dependencies ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_world_repair_dependencies FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public.company_world_repair_dependencies USING(company_id=public.app_current_company_id()) WITH CHECK(company_id=public.app_current_company_id());
REVOKE ALL ON public.company_world_repair_dependencies FROM PUBLIC;
CREATE TRIGGER company_human_only_decider BEFORE INSERT OR UPDATE ON public.company_world_repair_dependencies FOR EACH ROW EXECUTE FUNCTION public.company_forbid_model_driven_decider('decided_by');
DO $$ BEGIN
 IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN GRANT SELECT,INSERT,DELETE ON public.company_world_repair_dependencies TO hsm_company_runtime; END IF;
 IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN GRANT SELECT ON public.company_world_repair_dependencies TO hsm_company_readonly; END IF;
END $$;

ALTER TABLE public.company_world_repair_enrollment ADD COLUMN decision_receipt_id UUID NULL;
