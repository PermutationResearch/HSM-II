CREATE TABLE public.company_world_repair_reproduction_reviews(
 id UUID PRIMARY KEY DEFAULT gen_random_uuid(),company_id UUID NOT NULL,episode_id UUID NOT NULL,generation BIGINT NOT NULL,
 heads JSONB NOT NULL CHECK(jsonb_typeof(heads)='array'),reason TEXT NOT NULL CHECK(length(reason) BETWEEN 1 AND 4000),
 decided_by TEXT NOT NULL,receipt_id UUID NOT NULL,created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
 UNIQUE(company_id,id),UNIQUE(company_id,episode_id,generation),FOREIGN KEY(company_id,episode_id) REFERENCES public.company_world_repair_episodes(company_id,id));
ALTER TABLE public.company_world_repair_reproduction_reviews ENABLE ROW LEVEL SECURITY;ALTER TABLE public.company_world_repair_reproduction_reviews FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public.company_world_repair_reproduction_reviews USING(company_id=public.app_current_company_id()) WITH CHECK(company_id=public.app_current_company_id());REVOKE ALL ON public.company_world_repair_reproduction_reviews FROM PUBLIC;
CREATE TRIGGER company_human_only_decider BEFORE INSERT ON public.company_world_repair_reproduction_reviews FOR EACH ROW EXECUTE FUNCTION public.company_forbid_model_driven_decider('decided_by');
CREATE TRIGGER company_world_repair_reproduction_review_append_only BEFORE UPDATE OR DELETE ON public.company_world_repair_reproduction_reviews FOR EACH ROW EXECUTE FUNCTION public.company_world_events_forbid_mutation();
DO $$ BEGIN IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN GRANT SELECT,INSERT ON public.company_world_repair_reproduction_reviews TO hsm_company_runtime;END IF;IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN GRANT SELECT ON public.company_world_repair_reproduction_reviews TO hsm_company_readonly;END IF;END $$;
