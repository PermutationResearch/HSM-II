CREATE TABLE public.company_world_repair_close_bindings(
 company_id UUID NOT NULL,operation_id UUID NOT NULL,episode_id UUID NOT NULL,generation BIGINT NOT NULL,
 verification_id UUID NOT NULL,report_sha256 TEXT NOT NULL,run_id UUID NOT NULL,
 PRIMARY KEY(company_id,operation_id),FOREIGN KEY(company_id,episode_id) REFERENCES public.company_world_repair_episodes(company_id,id));
ALTER TABLE public.company_world_repair_close_bindings ENABLE ROW LEVEL SECURITY;ALTER TABLE public.company_world_repair_close_bindings FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON public.company_world_repair_close_bindings USING(company_id=public.app_current_company_id()) WITH CHECK(company_id=public.app_current_company_id());REVOKE ALL ON public.company_world_repair_close_bindings FROM PUBLIC;
CREATE TRIGGER company_world_repair_close_binding_append_only BEFORE UPDATE OR DELETE ON public.company_world_repair_close_bindings FOR EACH ROW EXECUTE FUNCTION public.company_world_events_forbid_mutation();
DO $$ BEGIN IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN GRANT SELECT,INSERT ON public.company_world_repair_close_bindings TO hsm_company_runtime;END IF;IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN GRANT SELECT ON public.company_world_repair_close_bindings TO hsm_company_readonly;END IF;END $$;
CREATE FUNCTION public.company_world_repair_operation_current(p_company UUID,p_operation UUID) RETURNS BOOLEAN LANGUAGE sql STABLE AS $$
 SELECT NOT EXISTS(SELECT 1 FROM public.company_bead_outbox_operations o JOIN public.company_world_repair_episodes e ON e.company_id=o.company_id AND e.task_id=o.task_id WHERE o.company_id=p_company AND o.id=p_operation AND o.operation='close')
 OR EXISTS(SELECT 1 FROM public.company_world_repair_close_bindings b JOIN public.company_world_repair_episodes e ON e.company_id=b.company_id AND e.id=b.episode_id JOIN public.company_world_repair_verifications v ON v.company_id=e.company_id AND v.id=e.verification_id JOIN public.company_bead_outbox_operations o ON o.company_id=b.company_id AND o.id=b.operation_id
 WHERE b.company_id=p_company AND b.operation_id=p_operation AND b.generation=e.generation AND b.verification_id=e.verification_id AND b.report_sha256=v.report_sha256 AND b.run_id=e.verifier_run_id AND o.task_id=e.task_id AND o.bead_id=e.bead_id AND o.run_id=b.run_id AND public.company_world_repair_closeable(e.company_id,e.task_id,b.run_id) AND public.company_world_repair_gates_current(e.company_id,e.task_id,b.run_id));
$$;
