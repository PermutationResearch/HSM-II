-- Append-only protection for persisted economics scenario reports.
--
-- report_digest covers the typed analysis (method, status, specification,
-- calculator/sensitivity digests, completeness, refusals, citations) but not
-- the rendered markdown/proof persisted into company_scenario_reports. Freeze
-- that rendered surface for economics reports so a later UPDATE cannot swap
-- displayed numbers while the digest still verifies.
--
-- A row is economics when its proof says so or its run has a typed economics
-- ledger row. Non-economics reports retain their existing mutable semantics.
-- Company-cascade deletes remain allowed through the companies-existence
-- escape used by the other economics append-only triggers.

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
    'Economics-method report rows are append-only so displayed markdown/proof cannot be swapped after report_digest verification.';
