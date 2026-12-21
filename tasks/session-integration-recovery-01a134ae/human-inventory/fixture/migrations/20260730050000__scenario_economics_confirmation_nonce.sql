-- Review M-5 (hsm-scenario-lab-workflow-economics-6jr.10): conversational
-- workflow-economics confirmation must be a server-issued, single-use nonce
-- bound to the exact resolved specification and echoed from a distinct turn,
-- never a model-settable boolean supplied in the same call as the draft.
--
-- A ready draft resolution INSERTs one row here; the scenario run endpoints
-- consume it (company + source task + specification digest must all match).
-- Rows are immutable after issuance except for the single NULL -> consumed
-- transition, so a nonce can never be replayed or re-pointed.

CREATE TABLE company_scenario_economics_confirmations (
    id                      UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id              UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    source_task_id          UUID NOT NULL,
    nonce                   TEXT NOT NULL,
    specification_digest    TEXT NOT NULL,
    issued_at               TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    consumed_at             TIMESTAMPTZ,
    consumed_by_scenario_id UUID,

    CONSTRAINT scenario_economics_confirmations_nonce_uq UNIQUE(nonce),
    CONSTRAINT scenario_economics_confirmations_nonce_chk CHECK (
        nonce ~ '^wecn-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'
    ),
    CONSTRAINT scenario_economics_confirmations_digest_chk CHECK (
        specification_digest LIKE 'sha256:%'
    ),
    CONSTRAINT scenario_economics_confirmations_consumed_chk CHECK (
        (consumed_at IS NULL AND consumed_by_scenario_id IS NULL)
        OR (consumed_at IS NOT NULL AND consumed_by_scenario_id IS NOT NULL)
    )
);

CREATE INDEX idx_scenario_economics_confirmations_task
    ON company_scenario_economics_confirmations(company_id, source_task_id, issued_at DESC);

CREATE OR REPLACE FUNCTION company_scenario_economics_confirmations_guard()
RETURNS trigger AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'economics confirmation nonces are append-and-consume only'
            USING ERRCODE='23514';
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
        OR NEW.company_id IS DISTINCT FROM OLD.company_id
        OR NEW.source_task_id IS DISTINCT FROM OLD.source_task_id
        OR NEW.nonce IS DISTINCT FROM OLD.nonce
        OR NEW.specification_digest IS DISTINCT FROM OLD.specification_digest
        OR NEW.issued_at IS DISTINCT FROM OLD.issued_at
        OR OLD.consumed_at IS NOT NULL
    THEN
        RAISE EXCEPTION 'economics confirmation nonces are immutable once issued; consumption is single-use'
            USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$ LANGUAGE plpgsql SET search_path=pg_catalog,public;

CREATE TRIGGER company_scenario_economics_confirmations_guard
    BEFORE UPDATE OR DELETE ON company_scenario_economics_confirmations
    FOR EACH ROW EXECUTE FUNCTION company_scenario_economics_confirmations_guard();

ALTER TABLE company_scenario_economics_confirmations ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_scenario_economics_confirmations
    USING(company_id=app_current_company_id())
    WITH CHECK(company_id=app_current_company_id());

REVOKE ALL ON company_scenario_economics_confirmations FROM PUBLIC;
GRANT SELECT,INSERT,UPDATE ON company_scenario_economics_confirmations TO hsm_company_runtime;
GRANT SELECT ON company_scenario_economics_confirmations TO hsm_company_readonly;
REVOKE ALL ON FUNCTION company_scenario_economics_confirmations_guard() FROM PUBLIC;

COMMENT ON TABLE company_scenario_economics_confirmations IS
    'Single-use, cross-turn confirmation nonces binding a resolved workflow-economics draft (company/task/spec digest) to its later run; replaces the model-settable confirmed boolean.';
