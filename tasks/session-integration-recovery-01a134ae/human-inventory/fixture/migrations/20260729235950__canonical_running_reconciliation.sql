-- Resolve historical canonical-running rows only when terminal evidence is exact.
-- Unknown/conflicting evidence remains untouched and blocks the unique index.
CREATE TABLE company_agent_run_terminal_reconciliation_receipts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    task_id UUID NOT NULL REFERENCES tasks(id) ON DELETE RESTRICT,
    run_id UUID NOT NULL REFERENCES agent_runs(id) ON DELETE RESTRICT UNIQUE,
    original_status TEXT NOT NULL CHECK (original_status='running'),
    disposition TEXT NOT NULL CHECK (disposition IN ('success','error','cancelled')),
    evidence_class TEXT NOT NULL CHECK (evidence_class IN ('explicit_trace_outcome','terminal_task_stale_run_without_terminal_evidence')),
    outcome_inferred BOOLEAN NOT NULL CHECK (outcome_inferred=FALSE),
    evidence JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CHECK (evidence->>'schema'='hsm.canonical_running_reconciliation.v1')
);

CREATE FUNCTION company_agent_run_terminal_reconciliation_append_only()
RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'AgentRun terminal reconciliation receipts are append-only'
        USING ERRCODE='55000';
END $$;
CREATE TRIGGER company_agent_run_terminal_reconciliation_append_only
BEFORE UPDATE OR DELETE ON company_agent_run_terminal_reconciliation_receipts
FOR EACH ROW EXECUTE FUNCTION company_agent_run_terminal_reconciliation_append_only();

CREATE FUNCTION company_reconcile_stale_canonical_running_agent_runs()
RETURNS TABLE(reconciled_count BIGINT, unresolved_group_count BIGINT)
LANGUAGE plpgsql SECURITY DEFINER SET search_path=public,pg_temp AS $$
DECLARE changed BIGINT;
BEGIN
    LOCK TABLE agent_runs IN SHARE ROW EXCLUSIVE MODE;

    WITH candidates AS (
        SELECT run.company_id,run.task_id,run.id AS run_id,run.status,
               task.state AS task_state,
               (SELECT count(*) FROM run_execution_events e WHERE e.company_id=run.company_id AND e.run_id=run.id) AS execution_count,
               (SELECT count(*) FROM run_failure_events f WHERE f.company_id=run.company_id AND f.run_id=run.id) AS failure_count,
               (SELECT count(*) FROM company_bead_outbox_operations o WHERE o.company_id=run.company_id AND o.run_id=run.id) AS outbox_count,
               (SELECT count(*) FROM agent_run_traces tr WHERE tr.company_id=run.company_id AND tr.run_id=run.id) AS trace_count,
               (SELECT min(tr.outcome) FROM agent_run_traces tr WHERE tr.company_id=run.company_id AND tr.run_id=run.id) AS trace_outcome,
               (SELECT count(DISTINCT tr.outcome) FROM agent_run_traces tr WHERE tr.company_id=run.company_id AND tr.run_id=run.id) AS distinct_trace_outcomes
        FROM agent_runs run JOIN tasks task ON task.company_id=run.company_id AND task.id=run.task_id
        WHERE run.status='running'
          AND run.external_system IN ('hsm','hsm_auto','external_adapter')
          AND COALESCE(run.meta->>'task_lifecycle_authority','canonical')<>'none'
          AND task.state='done'
          AND run.started_at<clock_timestamp()-interval '24 hours'
          AND run.worker_lease_expires_at IS NULL
    )
    INSERT INTO company_agent_run_terminal_reconciliation_receipts(
        company_id,task_id,run_id,original_status,disposition,evidence_class,outcome_inferred,evidence)
    SELECT company_id,task_id,run_id,status,
           CASE WHEN trace_count>0 THEN trace_outcome ELSE 'cancelled' END,
           CASE WHEN trace_count>0 THEN 'explicit_trace_outcome' ELSE 'terminal_task_stale_run_without_terminal_evidence' END,
           FALSE,
           jsonb_build_object(
               'schema','hsm.canonical_running_reconciliation.v1',
               'task_state',task_state,'trace_count',trace_count,
               'trace_outcome',trace_outcome,'execution_event_count',execution_count,
               'failure_event_count',failure_count,'outbox_operation_count',outbox_count,
               'outcome_inferred',FALSE)
    FROM candidates
    WHERE (trace_count>0 AND distinct_trace_outcomes=1 AND trace_outcome IN ('success','error'))
       OR (trace_count=0 AND execution_count=0 AND failure_count=0 AND outbox_count=0)
    ON CONFLICT (run_id) DO NOTHING;

    UPDATE agent_runs run
    SET status=receipt.disposition,
        finished_at=COALESCE(run.finished_at,receipt.created_at),
        meta=run.meta||jsonb_build_object(
            'terminal_reconciliation','hsm.canonical_running_reconciliation.v1',
            'historical_original_status',receipt.original_status,
            'outcome_inferred',FALSE)
    FROM company_agent_run_terminal_reconciliation_receipts receipt
    WHERE receipt.company_id=run.company_id AND receipt.run_id=run.id AND run.status='running';
    GET DIAGNOSTICS changed=ROW_COUNT;

    RETURN QUERY SELECT changed,count(*)::bigint FROM (
        SELECT company_id,task_id FROM agent_runs
        WHERE status='running' AND task_id IS NOT NULL
          AND external_system IN ('hsm','hsm_auto','external_adapter')
          AND COALESCE(meta->>'task_lifecycle_authority','canonical')<>'none'
        GROUP BY company_id,task_id HAVING count(*)>1
    ) unresolved;
END $$;

REVOKE ALL ON FUNCTION company_reconcile_stale_canonical_running_agent_runs() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_reconcile_stale_canonical_running_agent_runs() TO hsm_admin;
SELECT * FROM company_reconcile_stale_canonical_running_agent_runs();

DO $$ BEGIN
    IF EXISTS (
        SELECT 1 FROM agent_runs WHERE status='running' AND task_id IS NOT NULL
          AND external_system IN ('hsm','hsm_auto','external_adapter')
          AND COALESCE(meta->>'task_lifecycle_authority','canonical')<>'none'
        GROUP BY company_id,task_id HAVING count(*)>1
    ) THEN
        RAISE EXCEPTION 'canonical running AgentRun duplicates remain unresolved';
    END IF;
END $$;

CREATE UNIQUE INDEX uq_agent_runs_one_canonical_running_per_task
ON agent_runs(company_id,task_id)
WHERE status='running' AND task_id IS NOT NULL
  AND external_system IN ('hsm','hsm_auto','external_adapter')
  AND COALESCE(meta->>'task_lifecycle_authority','canonical')<>'none';

ALTER TABLE company_agent_run_terminal_reconciliation_receipts ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_agent_run_terminal_reconciliation_receipts
USING(company_id=app_current_company_id()) WITH CHECK(company_id=app_current_company_id());
REVOKE ALL ON company_agent_run_terminal_reconciliation_receipts FROM PUBLIC;
GRANT SELECT ON company_agent_run_terminal_reconciliation_receipts TO hsm_company_readonly;
