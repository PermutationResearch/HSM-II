-- Economics report digests from the closed workflow-economics work predate
-- coverage of the rendered markdown. Preserve those persisted digest
-- semantics and protect the corresponding display rows from mutation instead.

CREATE OR REPLACE FUNCTION company_scenario_reports_forbid_economics_mutation()
RETURNS trigger AS $$
BEGIN
    IF TG_OP='DELETE' AND NOT EXISTS(
        SELECT 1 FROM companies WHERE id=OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;

    IF OLD.proof->>'method'='workflow_economics'
        OR EXISTS(
            SELECT 1
            FROM company_scenario_workflow_economics_runs economics
            WHERE economics.company_id=OLD.company_id
              AND economics.scenario_run_id=OLD.run_id
        )
    THEN
        RAISE EXCEPTION 'scenario workflow economics reports are append-only'
            USING ERRCODE='23514';
    END IF;

    IF TG_OP='DELETE' THEN
        RETURN OLD;
    END IF;
    RETURN NEW;
END $$ LANGUAGE plpgsql SET search_path=pg_catalog,public;

CREATE TRIGGER scenario_reports_economics_append_only
    BEFORE UPDATE OR DELETE ON company_scenario_reports
    FOR EACH ROW EXECUTE FUNCTION company_scenario_reports_forbid_economics_mutation();

REVOKE ALL ON FUNCTION company_scenario_reports_forbid_economics_mutation() FROM PUBLIC;

COMMENT ON FUNCTION company_scenario_reports_forbid_economics_mutation() IS
    'Preserves rendered workflow-economics reports as append-only evidence while retaining legacy mutability for other Scenario Lab methods.';
