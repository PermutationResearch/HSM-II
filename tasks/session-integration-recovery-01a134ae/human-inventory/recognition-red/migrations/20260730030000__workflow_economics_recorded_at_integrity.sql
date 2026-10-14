-- recorded_at integrity for the workflow-economics evidence ledgers
-- (hsm-scenario-lab-workflow-economics-6jr.10 review findings I-1 and M-4).
--
-- The snapshot builder's as-of boundary keys on recorded_at, so recorded_at
-- must be trustworthy at the database layer:
--   1) recorded_at may never precede occurred_at nor sit in the future, on
--      any economics evidence table that carries the pair.
--   2) The runtime role's INSERT grant is column-restricted to exclude
--      recorded_at, so every runtime write receives the server default
--      clock_timestamp() and cannot back-date its recording time into an
--      already-observed as-of window. Historical backfill stays possible only
--      for the table owner through an explicit, audited migration path.

CREATE OR REPLACE FUNCTION workflow_economics_recorded_at_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.recorded_at > clock_timestamp() + interval '5 seconds' THEN
        RAISE EXCEPTION
            'recorded_at may not be in the future for % (recorded_at=%)',
            TG_TABLE_NAME, NEW.recorded_at
            USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER workflow_economics_run_event_recorded_at_guard
    BEFORE INSERT ON company_workflow_economics_run_events
    FOR EACH ROW EXECUTE FUNCTION workflow_economics_recorded_at_guard();
CREATE TRIGGER workflow_economics_spend_link_recorded_at_guard
    BEFORE INSERT ON company_workflow_economics_spend_links
    FOR EACH ROW EXECUTE FUNCTION workflow_economics_recorded_at_guard();
CREATE TRIGGER workflow_review_effort_recorded_at_guard
    BEFORE INSERT ON company_workflow_review_effort_receipts
    FOR EACH ROW EXECUTE FUNCTION workflow_economics_recorded_at_guard();
CREATE TRIGGER workflow_value_event_recorded_at_guard
    BEFORE INSERT ON company_workflow_value_events
    FOR EACH ROW EXECUTE FUNCTION workflow_economics_recorded_at_guard();
CREATE TRIGGER workflow_procurement_event_recorded_at_guard
    BEFORE INSERT ON company_workflow_procurement_events
    FOR EACH ROW EXECUTE FUNCTION workflow_economics_recorded_at_guard();

ALTER TABLE company_workflow_economics_run_events
    ADD CONSTRAINT workflow_economics_run_event_recorded_after_occurred_chk
    CHECK (occurred_at <= recorded_at);
ALTER TABLE company_workflow_economics_spend_links
    ADD CONSTRAINT workflow_economics_spend_link_recorded_after_occurred_chk
    CHECK (occurred_at <= recorded_at);
ALTER TABLE company_workflow_value_events
    ADD CONSTRAINT workflow_value_event_recorded_after_occurred_chk
    CHECK (occurred_at <= recorded_at);
ALTER TABLE company_workflow_procurement_events
    ADD CONSTRAINT workflow_procurement_event_recorded_after_occurred_chk
    CHECK (occurred_at <= recorded_at);

-- Column-restricted INSERT: the runtime role can no longer supply recorded_at.
REVOKE INSERT ON company_workflow_economics_run_events,
                 company_workflow_economics_spend_links,
                 company_workflow_review_effort_receipts,
                 company_workflow_value_events,
                 company_workflow_procurement_events
    FROM hsm_company_runtime;

GRANT INSERT (id,company_id,workflow_id,workflow_version,task_id,run_id,
              terminal_generation,event_kind,outcome_code,source_table,
              source_id,source_digest,idempotency_key,occurred_at,metadata)
    ON company_workflow_economics_run_events TO hsm_company_runtime;
GRANT INSERT (id,company_id,run_event_id,spend_event_id,source_digest,
              idempotency_key,occurred_at)
    ON company_workflow_economics_spend_links TO hsm_company_runtime;
GRANT INSERT (id,company_id,workflow_id,workflow_version,task_id,run_id,
              approval_request_id,reviewer_subject_hash,reviewer_role,
              measurement_method,active_started_at,active_ended_at,
              active_seconds,provenance,confidence,source_type,source_id,
              idempotency_key,supersedes_id,retention_until,metadata)
    ON company_workflow_review_effort_receipts TO hsm_company_runtime;
GRANT INSERT (id,company_id,workflow_id,workflow_version,task_id,customer_id,
              value_type,evidence_status,amount,unit,currency,provenance,
              confidence,source_type,source_id,evidence_ref,idempotency_key,
              supersedes_id,occurred_at,metadata)
    ON company_workflow_value_events TO hsm_company_runtime;
GRANT INSERT (id,company_id,workflow_id,workflow_version,customer_id,sequence,
              stage,commercial_evidence,amount,currency,blocker_code,
              blocker_detail,source_type,source_id,evidence_ref,confidence,
              idempotency_key,supersedes_id,occurred_at,metadata)
    ON company_workflow_procurement_events TO hsm_company_runtime;
