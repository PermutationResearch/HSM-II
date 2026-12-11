-- Immutable configuration ledger for advisory review-intelligence generations.
-- The authoritative patch remains company_vcs_review_artifacts; these rows are
-- inert projections and deliberately carry no task/approval mutation surface.

CREATE TABLE company_review_intelligence_projections (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    task_id UUID NOT NULL,
    run_id UUID NOT NULL,
    review_artifact_id UUID NOT NULL,
    patch_digest TEXT NOT NULL,
    root_content_digest TEXT NOT NULL,
    changed_file_proof_key TEXT NOT NULL,
    model_id TEXT NOT NULL,
    provider_route TEXT NOT NULL,
    prompt_policy_digest TEXT NOT NULL,
    compiler_protocol_version TEXT NOT NULL,
    generation_status TEXT NOT NULL DEFAULT 'queued',
    change_summary TEXT,
    change_type TEXT,
    blast_radius TEXT,
    input_tokens BIGINT,
    output_tokens BIGINT,
    latency_ms BIGINT,
    cost_evidence JSONB,
    requested_by TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    completed_at TIMESTAMPTZ,
    CONSTRAINT company_review_intelligence_artifact_fk
        FOREIGN KEY (company_id, review_artifact_id)
        REFERENCES company_vcs_review_artifacts (company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_review_intelligence_scope_chk CHECK (
        company_id <> '00000000-0000-0000-0000-000000000000'::uuid
        AND task_id <> '00000000-0000-0000-0000-000000000000'::uuid
        AND run_id <> '00000000-0000-0000-0000-000000000000'::uuid
    ),
    CONSTRAINT company_review_intelligence_digest_chk CHECK (
        patch_digest ~ '^[0-9a-f]{64}$'
        AND root_content_digest ~ '^[0-9a-f]{64}$'
        AND changed_file_proof_key ~ '^[0-9a-f]{64}$'
        AND prompt_policy_digest ~ '^[0-9a-f]{64}$'
    ),
    CONSTRAINT company_review_intelligence_config_chk CHECK (
        length(model_id) BETWEEN 1 AND 256
        AND length(provider_route) BETWEEN 1 AND 256
        AND length(compiler_protocol_version) BETWEEN 1 AND 128
        AND length(requested_by) BETWEEN 1 AND 256
    ),
    CONSTRAINT company_review_intelligence_status_chk CHECK (
        generation_status IN ('queued', 'running', 'completed', 'failed')
    ),
    CONSTRAINT company_review_intelligence_output_chk CHECK (
        (change_summary IS NULL OR octet_length(change_summary) <= 16384)
        AND (change_type IS NULL OR length(change_type) <= 128)
        AND (blast_radius IS NULL OR length(blast_radius) <= 128)
        AND (input_tokens IS NULL OR input_tokens >= 0)
        AND (output_tokens IS NULL OR output_tokens >= 0)
        AND (latency_ms IS NULL OR latency_ms >= 0)
        AND (cost_evidence IS NULL OR jsonb_typeof(cost_evidence) = 'object')
        AND ((generation_status = 'completed') = (completed_at IS NOT NULL))
    ),
    UNIQUE (company_id, id),
    UNIQUE (
        company_id, review_artifact_id, patch_digest, root_content_digest,
        changed_file_proof_key, model_id, provider_route,
        prompt_policy_digest, compiler_protocol_version
    )
);

CREATE INDEX idx_company_review_intelligence_scope
    ON company_review_intelligence_projections
       (company_id, task_id, run_id, review_artifact_id, created_at DESC);

CREATE OR REPLACE FUNCTION company_review_intelligence_projection_guard()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'review intelligence projection attempts cannot be deleted';
    END IF;
    IF NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.task_id IS DISTINCT FROM OLD.task_id
       OR NEW.run_id IS DISTINCT FROM OLD.run_id
       OR NEW.review_artifact_id IS DISTINCT FROM OLD.review_artifact_id
       OR NEW.patch_digest IS DISTINCT FROM OLD.patch_digest
       OR NEW.root_content_digest IS DISTINCT FROM OLD.root_content_digest
       OR NEW.changed_file_proof_key IS DISTINCT FROM OLD.changed_file_proof_key
       OR NEW.model_id IS DISTINCT FROM OLD.model_id
       OR NEW.provider_route IS DISTINCT FROM OLD.provider_route
       OR NEW.prompt_policy_digest IS DISTINCT FROM OLD.prompt_policy_digest
       OR NEW.compiler_protocol_version IS DISTINCT FROM OLD.compiler_protocol_version
       OR NEW.requested_by IS DISTINCT FROM OLD.requested_by
       OR NEW.created_at IS DISTINCT FROM OLD.created_at THEN
        RAISE EXCEPTION 'review intelligence projection binding is immutable';
    END IF;
    IF OLD.generation_status IN ('completed', 'failed') THEN
        RAISE EXCEPTION 'terminal review intelligence projection attempts are immutable';
    END IF;
    IF (OLD.generation_status, NEW.generation_status) NOT IN (
        ('queued', 'queued'), ('queued', 'running'), ('queued', 'failed'),
        ('running', 'running'), ('running', 'completed'), ('running', 'failed')
    ) THEN
        RAISE EXCEPTION 'invalid review intelligence generation transition';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_company_review_intelligence_projection_guard
    BEFORE UPDATE OR DELETE ON company_review_intelligence_projections
    FOR EACH ROW EXECUTE FUNCTION company_review_intelligence_projection_guard();

REVOKE ALL ON company_review_intelligence_projections FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON company_review_intelligence_projections
TO hsm_company_runtime;
GRANT SELECT ON company_review_intelligence_projections
TO hsm_company_readonly;
