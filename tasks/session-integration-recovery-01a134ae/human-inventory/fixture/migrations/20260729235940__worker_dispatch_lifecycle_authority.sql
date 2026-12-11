-- Classify the Console worker-dispatch mirror rows without granting them task
-- lifecycle authority. The authoritative task lifecycle is owned by checkout,
-- canonical execution, and terminal settlement; these rows are an operator
-- projection created through the generic AgentRuns API.

CREATE TABLE company_agent_run_lifecycle_classification_receipts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    run_id UUID NOT NULL REFERENCES agent_runs(id) ON DELETE RESTRICT,
    task_id UUID NOT NULL REFERENCES tasks(id) ON DELETE RESTRICT,
    external_system TEXT NOT NULL,
    original_status TEXT NOT NULL,
    task_state TEXT NOT NULL,
    started_at TIMESTAMPTZ NOT NULL,
    canonical_lane_overlap BOOLEAN NOT NULL,
    authority_classification TEXT NOT NULL,
    reconciliation_action TEXT NOT NULL,
    outcome_inferred BOOLEAN NOT NULL DEFAULT FALSE,
    evidence JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_agent_run_lifecycle_receipt_run_unique UNIQUE (run_id),
    CONSTRAINT company_agent_run_lifecycle_receipt_authority_chk CHECK (
        authority_classification IN ('none')
    ),
    CONSTRAINT company_agent_run_lifecycle_receipt_action_chk CHECK (
        reconciliation_action IN (
            'classified_observational',
            'cancelled_stale_observational_without_outcome_inference'
        )
    ),
    CONSTRAINT company_agent_run_lifecycle_receipt_no_inference_chk CHECK (
        outcome_inferred = FALSE
    ),
    CONSTRAINT company_agent_run_lifecycle_receipt_evidence_chk CHECK (
        evidence->>'schema' = 'hsm.agent_run_lifecycle_classification.v1'
        AND evidence->>'writer_contract' = 'console_generic_agent_runs_api'
        AND evidence->>'task_lifecycle_owner' = 'canonical_checkout_execution_settlement'
    )
);

CREATE INDEX idx_company_agent_run_lifecycle_receipts_company_created
    ON company_agent_run_lifecycle_classification_receipts(company_id, created_at DESC);
CREATE INDEX idx_company_agent_run_lifecycle_receipts_task
    ON company_agent_run_lifecycle_classification_receipts(company_id, task_id, created_at DESC);

CREATE OR REPLACE FUNCTION company_agent_run_lifecycle_receipts_append_only()
RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'AgentRun lifecycle classification receipts are append-only'
        USING ERRCODE='55000';
END
$$ LANGUAGE plpgsql;

CREATE TRIGGER company_agent_run_lifecycle_receipts_append_only
    BEFORE UPDATE OR DELETE ON company_agent_run_lifecycle_classification_receipts
    FOR EACH ROW EXECUTE FUNCTION company_agent_run_lifecycle_receipts_append_only();

-- Idempotent so an operator can run the exact reconciliation again after a
-- restored backup. Existing receipts make replays no-ops; no evidence row is
-- deleted or rewritten.
CREATE OR REPLACE FUNCTION company_reconcile_worker_dispatch_lifecycle_authority()
RETURNS TABLE(classified_count BIGINT, stale_cancelled_count BIGINT)
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
DECLARE
    classified BIGINT := 0;
    stale_cancelled BIGINT := 0;
BEGIN
    LOCK TABLE agent_runs IN SHARE ROW EXCLUSIVE MODE;

    INSERT INTO company_agent_run_lifecycle_classification_receipts(
        company_id,
        run_id,
        task_id,
        external_system,
        original_status,
        task_state,
        started_at,
        canonical_lane_overlap,
        authority_classification,
        reconciliation_action,
        outcome_inferred,
        evidence
    )
    SELECT run.company_id,
           run.id,
           run.task_id,
           run.external_system,
           run.status,
           task.state,
           run.started_at,
           EXISTS (
               SELECT 1
               FROM agent_runs canonical
               WHERE canonical.company_id=run.company_id
                 AND canonical.task_id=run.task_id
                 AND canonical.id<>run.id
                 AND canonical.external_system IN ('hsm','hsm_auto','external_adapter')
                 AND COALESCE(canonical.meta->>'task_lifecycle_authority','canonical')<>'none'
           ),
           'none',
           CASE
               WHEN run.status='running'
                AND run.started_at < clock_timestamp()-interval '24 hours'
               THEN 'cancelled_stale_observational_without_outcome_inference'
               ELSE 'classified_observational'
           END,
           FALSE,
           jsonb_build_object(
               'schema','hsm.agent_run_lifecycle_classification.v1',
               'writer_contract','console_generic_agent_runs_api',
               'writer_paths',jsonb_build_array(
                   'web/company-console/app/lib/agent-chat-server.ts:createAgentRun',
                   'src/company_os/agent_runs.rs:post_agent_run'
               ),
               'task_lifecycle_owner','canonical_checkout_execution_settlement',
               'original_meta_digest',md5(run.meta::text),
               'outcome_inferred',FALSE
           )
    FROM agent_runs run
    JOIN tasks task
      ON task.company_id=run.company_id
     AND task.id=run.task_id
    WHERE run.task_id IS NOT NULL
      AND run.external_system IN (
          'worker-dispatch',
          'worker-dispatch-chat',
          'worker-dispatch-resume'
      )
    ON CONFLICT (run_id) DO NOTHING;

    GET DIAGNOSTICS classified = ROW_COUNT;

    UPDATE agent_runs run
    SET status = CASE
            WHEN run.status='running'
             AND run.started_at < clock_timestamp()-interval '24 hours'
            THEN 'cancelled'
            ELSE run.status
        END,
        finished_at = CASE
            WHEN run.status='running'
             AND run.started_at < clock_timestamp()-interval '24 hours'
            THEN COALESCE(run.finished_at, clock_timestamp())
            ELSE run.finished_at
        END,
        meta = run.meta || jsonb_build_object(
            'task_lifecycle_authority','none',
            'result_classification','observational_nonterminal',
            'lifecycle_classification_version','hsm.agent_run_lifecycle_classification.v1',
            'historical_original_status',run.status,
            'outcome_inferred',FALSE
        )
    WHERE run.task_id IS NOT NULL
      AND run.external_system IN (
          'worker-dispatch',
          'worker-dispatch-chat',
          'worker-dispatch-resume'
      )
      AND EXISTS (
          SELECT 1
          FROM company_agent_run_lifecycle_classification_receipts receipt
          WHERE receipt.company_id=run.company_id
            AND receipt.run_id=run.id
      )
      AND (
          COALESCE(run.meta->>'task_lifecycle_authority','')<>'none'
          OR COALESCE(run.meta->>'result_classification','')<>'observational_nonterminal'
          OR (run.status='running' AND run.started_at < clock_timestamp()-interval '24 hours')
      );

    SELECT count(*)
    INTO stale_cancelled
    FROM company_agent_run_lifecycle_classification_receipts
    WHERE reconciliation_action='cancelled_stale_observational_without_outcome_inference';

    IF EXISTS (
        SELECT 1
        FROM agent_runs run
        WHERE run.task_id IS NOT NULL
          AND run.external_system IN (
              'worker-dispatch',
              'worker-dispatch-chat',
              'worker-dispatch-resume'
          )
          AND (
              run.meta->>'task_lifecycle_authority'<>'none'
              OR run.meta->>'task_lifecycle_authority' IS NULL
              OR run.meta->>'result_classification'<>'observational_nonterminal'
              OR run.meta->>'result_classification' IS NULL
          )
    ) THEN
        RAISE EXCEPTION 'worker-dispatch lifecycle reconciliation left unclassified rows'
            USING ERRCODE='23514';
    END IF;

    RETURN QUERY SELECT classified, stale_cancelled;
END
$$;

REVOKE ALL ON FUNCTION company_reconcile_worker_dispatch_lifecycle_authority() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_reconcile_worker_dispatch_lifecycle_authority() TO hsm_admin;

-- Existing live evidence is classified transactionally by the migration. This
-- is a status correction for abandoned observational rows, not a claim about
-- whether their underlying worker execution succeeded or failed.
SELECT * FROM company_reconcile_worker_dispatch_lifecycle_authority();

CREATE OR REPLACE FUNCTION agent_runs_enforce_worker_dispatch_observational()
RETURNS trigger AS $$
BEGIN
    IF NEW.task_id IS NOT NULL
       AND NEW.external_system IN (
           'worker-dispatch',
           'worker-dispatch-chat',
           'worker-dispatch-resume'
       )
       AND (
           NEW.meta->>'task_lifecycle_authority' IS DISTINCT FROM 'none'
           OR NEW.meta->>'result_classification' IS DISTINCT FROM 'observational_nonterminal'
       )
    THEN
        RAISE EXCEPTION 'worker-dispatch AgentRuns are observational and cannot own task lifecycle'
            USING ERRCODE='23514',
                  HINT='Persist task_lifecycle_authority=none and result_classification=observational_nonterminal.';
    END IF;
    RETURN NEW;
END
$$ LANGUAGE plpgsql;

CREATE TRIGGER agent_runs_enforce_worker_dispatch_observational
    BEFORE INSERT OR UPDATE OF task_id,external_system,meta ON agent_runs
    FOR EACH ROW EXECUTE FUNCTION agent_runs_enforce_worker_dispatch_observational();

CREATE VIEW company_worker_dispatch_lifecycle_authority_report
WITH (security_invoker=true) AS
SELECT run.company_id,
       run.external_system,
       count(*) AS total_rows,
       count(*) FILTER (
           WHERE run.meta->>'task_lifecycle_authority'='none'
             AND run.meta->>'result_classification'='observational_nonterminal'
       ) AS classified_observational_rows,
       count(*) FILTER (
           WHERE run.meta->>'task_lifecycle_authority' IS DISTINCT FROM 'none'
              OR run.meta->>'result_classification' IS DISTINCT FROM 'observational_nonterminal'
       ) AS unclassified_rows,
       count(*) FILTER (WHERE run.status='running') AS running_rows
FROM agent_runs run
WHERE run.task_id IS NOT NULL
  AND run.company_id=app_current_company_id()
  AND run.external_system IN (
      'worker-dispatch',
      'worker-dispatch-chat',
      'worker-dispatch-resume'
  )
GROUP BY run.company_id, run.external_system;

ALTER TABLE company_agent_run_lifecycle_classification_receipts ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_agent_run_lifecycle_classification_receipts
    USING (company_id=app_current_company_id())
    WITH CHECK (company_id=app_current_company_id());

REVOKE ALL ON company_agent_run_lifecycle_classification_receipts FROM PUBLIC;
REVOKE ALL ON company_worker_dispatch_lifecycle_authority_report FROM PUBLIC;
GRANT SELECT ON company_agent_run_lifecycle_classification_receipts TO hsm_company_readonly;
GRANT SELECT ON company_worker_dispatch_lifecycle_authority_report TO hsm_company_readonly;
