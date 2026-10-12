CREATE FUNCTION public.company_world_repair_reopen_bound(p_company UUID,p_task UUID,p_generation BIGINT,p_run UUID)
RETURNS BOOLEAN LANGUAGE sql STABLE SET search_path=pg_catalog,public AS $$
 SELECT EXISTS(
  SELECT 1 FROM public.company_world_repair_reconciliations x
  JOIN public.company_world_repair_episodes e ON e.company_id=x.company_id AND e.id=x.episode_id
  JOIN public.agent_runs r ON r.company_id=e.company_id AND r.task_id=e.task_id AND r.id=e.verifier_run_id
  JOIN public.company_world_repair_verifications v ON v.company_id=e.company_id AND v.id=e.verification_id
  JOIN public.governance_events g ON g.company_id=x.company_id AND g.id=(x.observation->>'receipt_id')::uuid
  WHERE x.company_id=p_company AND e.task_id=p_task AND x.generation=e.generation
   AND x.task_terminal_generation=p_generation AND x.terminal_run_id=p_run AND r.id=p_run
   AND x.status='observed' AND x.observation->>'external_status'='open'
   AND x.enrollment_snapshot=public.company_world_repair_policy(p_company)
   AND r.meta->>'execution_backend'='world_verifier' AND v.passed
   AND r.meta->>'verification_id'=v.id::text AND r.meta->>'report_sha256'=v.report_sha256
   AND r.finished_at IS NOT NULL AND (r.status='success' OR (r.status='cancelled' AND r.meta->>'stale_reconciliation_id'=x.id::text))
   AND g.action='authored_world_repair_stale_proof_cancelled' AND g.subject_type='task' AND g.subject_id=p_task::text
   AND g.payload->>'reconciliation_id'=x.id::text AND g.payload->>'run_id'=p_run::text AND g.payload->>'passed'='false'
   AND EXISTS(SELECT 1 FROM public.task_run_snapshots s WHERE s.company_id=p_company AND s.task_id=p_task AND s.run_id=p_run AND s.run_status=CASE WHEN r.status='cancelled' THEN 'error' ELSE r.status END AND s.finished_at IS NOT NULL)
 );
$$;
