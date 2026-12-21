-- Explicit finding outcomes and append-only review-policy calibration lineage.

CREATE TABLE company_review_finding_outcomes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    task_id UUID NOT NULL,
    run_id UUID NOT NULL,
    review_artifact_id UUID NOT NULL,
    annotation_id UUID NOT NULL REFERENCES company_os_review_annotations(id) ON DELETE RESTRICT,
    submission_key UUID NOT NULL,
    patch_digest TEXT NOT NULL CHECK (patch_digest ~ '^[0-9a-f]{64}$'),
    pattern_fingerprint TEXT NOT NULL CHECK (pattern_fingerprint ~ '^[0-9a-f]{64}$'),
    outcome TEXT NOT NULL CHECK (outcome IN ('accepted','fixed','false_positive','low_value','duplicate','disputed')),
    reason TEXT NOT NULL CHECK (octet_length(reason) BETWEEN 1 AND 4096),
    evidence_refs JSONB NOT NULL CHECK (jsonb_typeof(evidence_refs)='array' AND jsonb_array_length(evidence_refs) BETWEEN 1 AND 64),
    recorded_by TEXT NOT NULL CHECK (length(recorded_by) BETWEEN 1 AND 256),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT review_finding_outcome_artifact_fk FOREIGN KEY(company_id,review_artifact_id)
        REFERENCES company_vcs_review_artifacts(company_id,id) ON DELETE RESTRICT,
    UNIQUE(company_id,id),
    UNIQUE(company_id,annotation_id,submission_key)
);

CREATE INDEX idx_review_finding_pattern
    ON company_review_finding_outcomes(company_id,pattern_fingerprint,created_at,id);

CREATE TABLE company_review_policy_candidates (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    candidate_digest TEXT NOT NULL CHECK(candidate_digest ~ '^[0-9a-f]{64}$'),
    pattern_fingerprint TEXT NOT NULL CHECK(pattern_fingerprint ~ '^[0-9a-f]{64}$'),
    delta JSONB NOT NULL CHECK(jsonb_typeof(delta)='object' AND octet_length(delta::text)<=16384),
    support_outcome_ids UUID[] NOT NULL CHECK(cardinality(support_outcome_ids) BETWEEN 0 AND 100),
    counterexample_outcome_ids UUID[] NOT NULL CHECK(cardinality(counterexample_outcome_ids) BETWEEN 0 AND 100),
    held_out_eval JSONB NOT NULL CHECK(jsonb_typeof(held_out_eval)='object' AND octet_length(held_out_eval::text)<=65536),
    eval_pack_digest TEXT NOT NULL CHECK(eval_pack_digest ~ '^[0-9a-f]{64}$'),
    eligible BOOLEAN NOT NULL,
    refusal_reasons TEXT[] NOT NULL,
    created_by TEXT NOT NULL CHECK(length(created_by) BETWEEN 1 AND 256),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE(company_id,id),
    UNIQUE(company_id,candidate_digest)
);

CREATE TABLE company_review_policy_version_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE RESTRICT,
    version BIGINT NOT NULL CHECK(version>0),
    decision_key UUID NOT NULL,
    decision TEXT NOT NULL CHECK(decision IN ('promoted','rolled_back')),
    candidate_id UUID NOT NULL,
    previous_active_candidate_id UUID,
    active_candidate_id UUID,
    reverses_event_id UUID,
    decided_by TEXT NOT NULL CHECK(length(decided_by) BETWEEN 1 AND 256),
    reason TEXT NOT NULL CHECK(octet_length(reason) BETWEEN 1 AND 4096),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT review_policy_event_candidate_fk FOREIGN KEY(company_id,candidate_id)
        REFERENCES company_review_policy_candidates(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT review_policy_event_previous_fk FOREIGN KEY(company_id,previous_active_candidate_id)
        REFERENCES company_review_policy_candidates(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT review_policy_event_active_fk FOREIGN KEY(company_id,active_candidate_id)
        REFERENCES company_review_policy_candidates(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT review_policy_event_reversal_fk FOREIGN KEY(reverses_event_id)
        REFERENCES company_review_policy_version_events(id) ON DELETE RESTRICT,
    CHECK(
      (decision='promoted' AND active_candidate_id=candidate_id AND reverses_event_id IS NULL)
      OR
      (decision='rolled_back' AND reverses_event_id IS NOT NULL AND active_candidate_id IS NOT DISTINCT FROM previous_active_candidate_id)
    ),
    UNIQUE(company_id,version),
    UNIQUE(company_id,decision_key),
    UNIQUE(reverses_event_id)
);

CREATE OR REPLACE FUNCTION company_review_calibration_immutable_guard()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'review calibration evidence is append-only';
END;
$$;

CREATE TRIGGER trg_review_finding_outcome_immutable
    BEFORE UPDATE OR DELETE ON company_review_finding_outcomes
    FOR EACH ROW EXECUTE FUNCTION company_review_calibration_immutable_guard();
CREATE TRIGGER trg_review_policy_candidate_immutable
    BEFORE UPDATE OR DELETE ON company_review_policy_candidates
    FOR EACH ROW EXECUTE FUNCTION company_review_calibration_immutable_guard();
CREATE TRIGGER trg_review_policy_event_immutable
    BEFORE UPDATE OR DELETE ON company_review_policy_version_events
    FOR EACH ROW EXECUTE FUNCTION company_review_calibration_immutable_guard();

REVOKE ALL ON company_review_finding_outcomes,company_review_policy_candidates,company_review_policy_version_events FROM PUBLIC;
GRANT SELECT,INSERT ON company_review_finding_outcomes TO hsm_company_runtime;
GRANT SELECT ON company_review_policy_candidates,company_review_policy_version_events TO hsm_company_runtime;
GRANT SELECT ON company_review_finding_outcomes,company_review_policy_candidates,company_review_policy_version_events TO hsm_company_readonly;
