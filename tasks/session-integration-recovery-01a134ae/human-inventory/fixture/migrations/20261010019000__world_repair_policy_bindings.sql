CREATE FUNCTION public.company_world_repair_policy(p_company UUID) RETURNS JSONB LANGUAGE sql STABLE AS $$
 SELECT jsonb_build_object('workspace_id',workspace_id,'ledger_path',ledger_path,'observe',observe,'publish',publish,'unattended',unattended,'decision_receipt_id',decision_receipt_id) FROM public.company_world_repair_enrollment WHERE company_id=p_company;
$$;
ALTER TABLE public.company_world_repair_publications ADD COLUMN enrollment_snapshot JSONB;
ALTER TABLE public.company_world_repair_gate_publications ADD COLUMN enrollment_snapshot JSONB;
ALTER TABLE public.company_world_repair_reconciliations ADD COLUMN enrollment_snapshot JSONB;
CREATE FUNCTION public.company_world_repair_pin_policy() RETURNS TRIGGER LANGUAGE plpgsql AS $$ BEGIN
 IF TG_OP='INSERT' THEN NEW.enrollment_snapshot:=public.company_world_repair_policy(NEW.company_id);
 ELSIF NEW.enrollment_snapshot IS DISTINCT FROM OLD.enrollment_snapshot THEN RAISE EXCEPTION 'immutable repair enrollment binding'; END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER repair_publication_policy BEFORE INSERT OR UPDATE ON public.company_world_repair_publications FOR EACH ROW EXECUTE FUNCTION public.company_world_repair_pin_policy();
CREATE TRIGGER repair_gate_policy BEFORE INSERT OR UPDATE ON public.company_world_repair_gate_publications FOR EACH ROW EXECUTE FUNCTION public.company_world_repair_pin_policy();
CREATE TRIGGER repair_reconciliation_policy BEFORE INSERT OR UPDATE ON public.company_world_repair_reconciliations FOR EACH ROW EXECUTE FUNCTION public.company_world_repair_pin_policy();
CREATE FUNCTION public.company_world_repair_policy_current(p_company UUID,p_episode UUID) RETURNS BOOLEAN LANGUAGE sql STABLE AS $$
 SELECT EXISTS(SELECT 1 FROM public.company_world_repair_publications p WHERE p.company_id=p_company AND p.episode_id=p_episode AND p.enrollment_snapshot=public.company_world_repair_policy(p_company));
$$;
ALTER FUNCTION public.company_world_repair_closeable(UUID,UUID,UUID) RENAME TO company_world_repair_closeable_proof;
CREATE FUNCTION public.company_world_repair_closeable(p_company UUID,p_task UUID,p_run UUID) RETURNS BOOLEAN LANGUAGE sql STABLE AS $$
 SELECT public.company_world_repair_closeable_proof(p_company,p_task,p_run) AND NOT EXISTS(SELECT 1 FROM public.company_world_repair_episodes e WHERE e.company_id=p_company AND e.task_id=p_task AND NOT public.company_world_repair_policy_current(p_company,e.id));
$$;
