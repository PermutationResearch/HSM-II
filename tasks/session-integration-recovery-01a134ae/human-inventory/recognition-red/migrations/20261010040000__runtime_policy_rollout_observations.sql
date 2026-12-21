-- A version UUID is the immutable activation generation. Observations only flag;
-- they never modify is_active or independently authorize rollback.
CREATE UNIQUE INDEX runtime_policy_versions_company_generation
    ON runtime_policy_versions(company_id,id);
CREATE TABLE runtime_policy_rollout_observations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    runtime_policy_version_id UUID NOT NULL,
    candidate_digest TEXT NOT NULL CHECK(candidate_digest ~ '^sha256:[0-9a-f]{64}$'),
    baseline_digest TEXT NOT NULL CHECK(baseline_digest ~ '^sha256:[0-9a-f]{64}$'),
    criteria_snapshot_digest TEXT NOT NULL CHECK(criteria_snapshot_digest ~ '^sha256:[0-9a-f]{64}$'),
    evaluation_run_ids UUID[] NOT NULL CHECK(cardinality(evaluation_run_ids)<=10000 AND array_position(evaluation_run_ids,NULL) IS NULL),
    state TEXT NOT NULL CHECK(state IN ('unknown','clear','firing')),
    observations JSONB NOT NULL CHECK(jsonb_typeof(observations)='object'),
    observed_by TEXT NOT NULL,
    governance JSONB NOT NULL,
    observed_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    FOREIGN KEY(company_id,runtime_policy_version_id)
        REFERENCES runtime_policy_versions(company_id,id) ON DELETE CASCADE
);
ALTER TABLE runtime_policy_rollout_observations ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON runtime_policy_rollout_observations
    USING(company_id=public.app_current_company_id())
    WITH CHECK(company_id=public.app_current_company_id());
GRANT SELECT,INSERT ON runtime_policy_rollout_observations TO hsm_company_runtime;
GRANT SELECT ON runtime_policy_rollout_observations TO hsm_company_readonly,hsm_company_reconciler;
REVOKE UPDATE,DELETE ON runtime_policy_rollout_observations FROM hsm_company_runtime,hsm_company_readonly,hsm_company_reconciler;
REVOKE ALL ON runtime_policy_rollout_observations FROM PUBLIC;
CREATE FUNCTION runtime_policy_rollout_history_immutable() RETURNS trigger
LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
    IF TG_OP='DELETE' AND NOT EXISTS(SELECT 1 FROM companies WHERE id=OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'runtime policy rollout observations are append-only';
END $$;
CREATE TRIGGER runtime_policy_rollout_history_immutable BEFORE UPDATE OR DELETE
    ON runtime_policy_rollout_observations FOR EACH ROW
    EXECUTE FUNCTION runtime_policy_rollout_history_immutable();

CREATE FUNCTION runtime_policy_version_content_immutable() RETURNS trigger
LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
    IF (NEW.company_id,NEW.source_delta_id,NEW.version,NEW.title,NEW.policy,
        NEW.evidence,NEW.activated_by,NEW.activated_at)
       IS DISTINCT FROM
       (OLD.company_id,OLD.source_delta_id,OLD.version,OLD.title,OLD.policy,
        OLD.evidence,OLD.activated_by,OLD.activated_at) THEN
        RAISE EXCEPTION 'runtime policy activation content/evidence is immutable';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER runtime_policy_version_content_immutable BEFORE UPDATE
    ON runtime_policy_versions FOR EACH ROW EXECUTE FUNCTION runtime_policy_version_content_immutable();
