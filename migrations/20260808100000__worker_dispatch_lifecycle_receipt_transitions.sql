-- A worker-dispatch run can be classified while fresh and become stale before
-- a later reconciliation. Preserve both decisions as append-only evidence and
-- require the cancellation action receipt before changing the run status.

ALTER TABLE company_agent_run_lifecycle_classification_receipts
    DROP CONSTRAINT company_agent_run_lifecycle_receipt_run_unique;

ALTER TABLE company_agent_run_lifecycle_classification_receipts
    ADD CONSTRAINT company_agent_run_lifecycle_receipt_run_action_unique
    UNIQUE (run_id, reconciliation_action);

CREATE OR REPLACE FUNCTION company_reconcile_worker_dispatch_lifecycle_authority()
RETURNS TABLE(classified_count BIGINT, stale_cancelled_count BIGINT)
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = public, pg_temp
AS $$
DECLARE
    classified BIGINT := 0;
    stale_cancelled BIGINT := 0;
    reconciled_at TIMESTAMPTZ := clock_timestamp();
BEGIN
    LOCK TABLE agent_runs IN SHARE ROW EXCLUSIVE MODE;

    -- Record the first classification exactly once per run. A run first seen
    -- after the threshold receives the cancellation action directly.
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
                AND run.started_at < reconciled_at-interval '24 hours'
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
               'outcome_inferred',FALSE,
               'reconciled_at',reconciled_at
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
      AND NOT EXISTS (
          SELECT 1
          FROM company_agent_run_lifecycle_classification_receipts receipt
          WHERE receipt.company_id=run.company_id
            AND receipt.run_id=run.id
      )
    ON CONFLICT (run_id, reconciliation_action) DO NOTHING;

    GET DIAGNOSTICS classified = ROW_COUNT;

    -- A fresh run may cross the stale threshold between invocations. Append a
    -- second action receipt; never rewrite or invalidate its first receipt.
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
           prior.original_status,
           task.state,
           run.started_at,
           prior.canonical_lane_overlap,
           'none',
           'cancelled_stale_observational_without_outcome_inference',
           FALSE,
           prior.evidence || jsonb_build_object(
               'transition_schema','hsm.agent_run_lifecycle_classification_transition.v1',
               'transition_from_action','classified_observational',
               'reconciled_at',reconciled_at
           )
    FROM agent_runs run
    JOIN tasks task
      ON task.company_id=run.company_id
     AND task.id=run.task_id
    JOIN company_agent_run_lifecycle_classification_receipts prior
      ON prior.company_id=run.company_id
     AND prior.run_id=run.id
     AND prior.reconciliation_action='classified_observational'
    WHERE run.task_id IS NOT NULL
      AND run.external_system IN (
          'worker-dispatch',
          'worker-dispatch-chat',
          'worker-dispatch-resume'
      )
      AND run.status='running'
      AND run.started_at < reconciled_at-interval '24 hours'
    ON CONFLICT (run_id, reconciliation_action) DO NOTHING;

    UPDATE agent_runs run
    SET status = CASE
            WHEN run.status='running'
             AND run.started_at < reconciled_at-interval '24 hours'
            THEN 'cancelled'
            ELSE run.status
        END,
        finished_at = CASE
            WHEN run.status='running'
             AND run.started_at < reconciled_at-interval '24 hours'
            THEN COALESCE(run.finished_at, reconciled_at)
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
          run.status<>'running'
          OR run.started_at >= reconciled_at-interval '24 hours'
          OR EXISTS (
              SELECT 1
              FROM company_agent_run_lifecycle_classification_receipts cancellation
              WHERE cancellation.company_id=run.company_id
                AND cancellation.run_id=run.id
                AND cancellation.reconciliation_action=
                    'cancelled_stale_observational_without_outcome_inference'
          )
      )
      AND (
          COALESCE(run.meta->>'task_lifecycle_authority','')<>'none'
          OR COALESCE(run.meta->>'result_classification','')<>'observational_nonterminal'
          OR (run.status='running' AND run.started_at < reconciled_at-interval '24 hours')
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
