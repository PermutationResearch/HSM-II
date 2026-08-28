-- Append-only protection for persisted economics scenario reports
-- (hsm-scenario-lab-workflow-economics-6jr.10 review finding M-3).
--
-- report_digest covers the typed analysis (method, status, specification,
-- calculator/sensitivity digests, completeness, refusals, citations) but NOT
-- the rendered markdown/proof persisted into company_scenario_reports, and
-- that pre-existing table is mutable. A writer with UPDATE could therefore
-- swap the displayed numbers while every digest still verified.
--
-- Persisted report_digest values from the closed 6jr.8/.9/.10 work must stay
-- valid, so instead of changing the digest's meaning this extends the
-- append-only trigger discipline (see 20260729020000 and 20260729050000) to
-- economics rows of company_scenario_reports: the rendered report surface is
-- frozen at insert time, when it is rendered from the digest-covered
-- calculator receipt inside the same transaction that writes the typed
-- ledger row.
--
-- A row is economics if its stored proof says so OR if its run has a typed
-- economics ledger row, so mislabelling the proof at insert time does not
-- unfreeze the row for later mutation. Non-economics reports keep their
-- existing mutable-table semantics, and company-cascade deletes stay allowed
-- through the same companies-existence escape the other economics
-- append-only triggers use.

CREATE OR REPLACE FUNCTION company_scenario_reports_economics_append_only()
RETURNS trigger AS $$
BEGIN
    IF COALESCE(OLD.proof->>'method','') <> 'workflow_economics'
       AND NOT EXISTS(
           SELECT 1 FROM company_scenario_workflow_economics_runs r
            WHERE r.company_id=OLD.company_id
              AND r.scenario_run_id=OLD.run_id
       ) THEN
        IF TG_OP='DELETE' THEN
            RETURN OLD;
        END IF;
        RETURN NEW;
    END IF;
    IF TG_OP='DELETE' AND NOT EXISTS(
        SELECT 1 FROM companies WHERE id=OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'scenario economics reports are append-only'
        USING ERRCODE='23514';
END $$ LANGUAGE plpgsql SET search_path=pg_catalog,public;

CREATE TRIGGER company_scenario_reports_economics_append_only
    BEFORE UPDATE OR DELETE ON company_scenario_reports
    FOR EACH ROW EXECUTE FUNCTION company_scenario_reports_economics_append_only();

REVOKE ALL ON FUNCTION company_scenario_reports_economics_append_only() FROM PUBLIC;

COMMENT ON TRIGGER company_scenario_reports_economics_append_only
    ON company_scenario_reports IS
    'Economics-method report rows are append-only so the displayed markdown/proof cannot be swapped after report_digest verification (6jr.10 finding M-3).';
