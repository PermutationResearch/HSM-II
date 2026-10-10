CREATE TABLE public.company_world_repair_reconciliations(
 id UUID PRIMARY KEY DEFAULT gen_random_uuid(),company_id UUID NOT NULL,episode_id UUID NOT NULL,
 generation BIGINT NOT NULL,task_terminal_generation BIGINT NOT NULL,terminal_run_id UUID NULL,
 bead_id TEXT NOT NULL,external_ref TEXT NOT NULL,lease_id UUID NOT NULL DEFAULT gen_random_uuid(),
 status TEXT NOT NULL DEFAULT 'pending' CHECK(status IN ('pending','observed','ambiguous')),
 observation JSONB NULL,created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
 UNIQUE(company_id,episode_id,generation,task_terminal_generation),FOREIGN KEY(company_id,episode_id) REFERENCES public.company_world_repair_episodes(company_id,id));
ALTER TABLE public.company_world_repair_reconciliations ENABLE ROW LEVEL SECURITY;ALTER TABLE public.company_world_repair_reconciliations FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public.company_world_repair_reconciliations USING(company_id=public.app_current_company_id()) WITH CHECK(company_id=public.app_current_company_id());REVOKE ALL ON public.company_world_repair_reconciliations FROM PUBLIC;
DO $$ BEGIN IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN GRANT SELECT,INSERT,UPDATE ON public.company_world_repair_reconciliations TO hsm_company_runtime;END IF;IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN GRANT SELECT ON public.company_world_repair_reconciliations TO hsm_company_readonly;END IF;END $$;
-- Human head changes invalidate historical success; external close is reconciled separately.
CREATE FUNCTION public.company_world_repair_head_changed() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
 UPDATE public.company_world_repair_episodes e SET stage='reconciliation_required',last_error='Accepted head or dependency changed after verification',updated_at=now()
 WHERE e.company_id=NEW.company_id AND e.stage IN ('verified','closed')
 AND EXISTS(SELECT 1 FROM public.company_world_repair_verifications v WHERE v.company_id=e.company_id AND v.id=e.verification_id AND (
 EXISTS(SELECT 1 FROM jsonb_array_elements(v.head_snapshot) p WHERE NOT EXISTS(SELECT 1 FROM public.company_world_heads h WHERE h.company_id=e.company_id AND h.status='active' AND h.name=p->>'name' AND h.version_id=(p->>'version_id')::uuid))
 OR EXISTS(SELECT 1 FROM public.company_world_heads h WHERE h.company_id=e.company_id AND h.status='active' AND NOT EXISTS(SELECT 1 FROM jsonb_array_elements(v.head_snapshot) p WHERE p->>'name'=h.name AND (p->>'version_id')::uuid=h.version_id))
 ));
 RETURN NEW;
END $$;
CREATE TRIGGER company_world_repair_head_changed AFTER INSERT OR UPDATE ON public.company_world_heads FOR EACH ROW EXECUTE FUNCTION public.company_world_repair_head_changed();
