-- Immutable typed-evidence snapshots and their advisory readiness vector.
-- Multiple snapshots may exist as evidence changes; exact retries collapse.

CREATE TABLE company_review_readiness_snapshots (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    task_id UUID NOT NULL,
    run_id UUID NOT NULL,
    review_artifact_id UUID NOT NULL,
    projection_id UUID NOT NULL,
    review_map_id UUID NOT NULL,
    patch_digest TEXT NOT NULL,
    manifest_digest TEXT NOT NULL,
    evidence_digest TEXT NOT NULL,
    rules_digest TEXT NOT NULL,
    evidence JSONB NOT NULL,
    rule_requirements JSONB NOT NULL,
    rule_results JSONB NOT NULL,
    readiness JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_review_readiness_map_fk
        FOREIGN KEY (company_id, review_map_id)
        REFERENCES company_review_maps (company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_review_readiness_projection_fk
        FOREIGN KEY (company_id, projection_id)
        REFERENCES company_review_intelligence_projections (company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_review_readiness_artifact_fk
        FOREIGN KEY (company_id, review_artifact_id)
        REFERENCES company_vcs_review_artifacts (company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_review_readiness_digests_chk CHECK (
        patch_digest ~ '^[0-9a-f]{64}$'
        AND manifest_digest ~ '^[0-9a-f]{64}$'
        AND evidence_digest ~ '^[0-9a-f]{64}$'
        AND rules_digest ~ '^[0-9a-f]{64}$'
    ),
    CONSTRAINT company_review_readiness_json_chk CHECK (
        jsonb_typeof(evidence) = 'array'
        AND jsonb_typeof(rule_requirements) = 'array'
        AND jsonb_typeof(rule_results) = 'array'
        AND jsonb_typeof(readiness) = 'object'
        AND octet_length(evidence::text) <= 8388608
        AND octet_length(rule_requirements::text) <= 2097152
        AND octet_length(rule_results::text) <= 4194304
        AND octet_length(readiness::text) <= 2097152
    ),
    UNIQUE (company_id, id),
    UNIQUE (company_id, review_map_id, evidence_digest, rules_digest)
);

CREATE INDEX idx_company_review_readiness_scope
    ON company_review_readiness_snapshots
       (company_id, task_id, run_id, review_artifact_id, created_at DESC);

CREATE OR REPLACE FUNCTION company_review_readiness_immutable_guard()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'review readiness snapshots are immutable';
END;
$$;

CREATE TRIGGER trg_company_review_readiness_immutable_guard
    BEFORE UPDATE OR DELETE ON company_review_readiness_snapshots
    FOR EACH ROW EXECUTE FUNCTION company_review_readiness_immutable_guard();

REVOKE ALL ON company_review_readiness_snapshots FROM PUBLIC;
GRANT SELECT, INSERT ON company_review_readiness_snapshots TO hsm_company_runtime;
GRANT SELECT ON company_review_readiness_snapshots TO hsm_company_readonly;
