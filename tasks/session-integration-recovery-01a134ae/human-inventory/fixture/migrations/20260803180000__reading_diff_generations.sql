-- Exact-config cache for canonical Reading Diff generation outcomes.

CREATE TABLE company_review_reading_diffs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    task_id UUID NOT NULL,
    run_id UUID NOT NULL,
    review_artifact_id UUID NOT NULL,
    projection_id UUID NOT NULL,
    patch_digest TEXT NOT NULL,
    manifest_digest TEXT NOT NULL,
    policy_digest TEXT NOT NULL,
    compiler_protocol_version TEXT NOT NULL,
    plan_digest TEXT NOT NULL,
    outcome_digest TEXT NOT NULL,
    status TEXT NOT NULL,
    plan JSONB,
    outcome JSONB NOT NULL,
    refusal TEXT,
    latency_ms BIGINT NOT NULL,
    output_tokens BIGINT NOT NULL,
    gateway_receipt JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_review_reading_projection_fk
        FOREIGN KEY (company_id, projection_id)
        REFERENCES company_review_intelligence_projections (company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_review_reading_artifact_fk
        FOREIGN KEY (company_id, review_artifact_id)
        REFERENCES company_vcs_review_artifacts (company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_review_reading_digest_chk CHECK (
        patch_digest ~ '^[0-9a-f]{64}$'
        AND manifest_digest ~ '^[0-9a-f]{64}$'
        AND policy_digest ~ '^[0-9a-f]{64}$'
        AND plan_digest ~ '^[0-9a-f]{64}$'
        AND outcome_digest ~ '^[0-9a-f]{64}$'
    ),
    CONSTRAINT company_review_reading_status_chk CHECK (status IN ('compiled','refused')),
    CONSTRAINT company_review_reading_outcome_chk CHECK (
        jsonb_typeof(outcome) = 'object'
        AND (plan IS NULL OR jsonb_typeof(plan) = 'object')
        AND jsonb_typeof(gateway_receipt) = 'object'
        AND ((status = 'compiled') = (refusal IS NULL))
        AND latency_ms >= 0 AND output_tokens >= 0
        AND length(compiler_protocol_version) BETWEEN 1 AND 128
        AND octet_length(outcome::text) <= 8388608
        AND (plan IS NULL OR octet_length(plan::text) <= 2097152)
        AND (refusal IS NULL OR octet_length(refusal) <= 16384)
    ),
    UNIQUE (company_id, id),
    UNIQUE (company_id, projection_id)
);

CREATE INDEX idx_company_review_reading_scope
    ON company_review_reading_diffs
       (company_id, task_id, run_id, review_artifact_id, created_at DESC);

CREATE OR REPLACE FUNCTION company_review_reading_immutable_guard()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'Reading Diff generation outcomes are immutable';
END;
$$;

CREATE TRIGGER trg_company_review_reading_immutable_guard
    BEFORE UPDATE OR DELETE ON company_review_reading_diffs
    FOR EACH ROW EXECUTE FUNCTION company_review_reading_immutable_guard();

REVOKE ALL ON company_review_reading_diffs FROM PUBLIC;
GRANT SELECT, INSERT ON company_review_reading_diffs TO hsm_company_runtime;
GRANT SELECT ON company_review_reading_diffs TO hsm_company_readonly;
