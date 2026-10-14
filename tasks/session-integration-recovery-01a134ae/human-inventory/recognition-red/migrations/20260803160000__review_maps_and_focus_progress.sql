-- Persisted, advisory Review Maps and reviewer navigation progress.
-- The immutable broker artifact remains the only diff authority. These rows
-- cannot mutate task, approval, publication, or verification state.

CREATE TABLE company_review_maps (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    task_id UUID NOT NULL,
    run_id UUID NOT NULL,
    review_artifact_id UUID NOT NULL,
    projection_id UUID NOT NULL,
    patch_digest TEXT NOT NULL,
    manifest_digest TEXT NOT NULL,
    map_digest TEXT NOT NULL,
    manifest JSONB NOT NULL,
    review_map JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_review_maps_projection_fk
        FOREIGN KEY (company_id, projection_id)
        REFERENCES company_review_intelligence_projections (company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_review_maps_artifact_fk
        FOREIGN KEY (company_id, review_artifact_id)
        REFERENCES company_vcs_review_artifacts (company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_review_maps_digest_chk CHECK (
        patch_digest ~ '^[0-9a-f]{64}$'
        AND manifest_digest ~ '^[0-9a-f]{64}$'
        AND map_digest ~ '^[0-9a-f]{64}$'
    ),
    CONSTRAINT company_review_maps_json_chk CHECK (
        jsonb_typeof(manifest) = 'object'
        AND jsonb_typeof(review_map) = 'object'
        AND octet_length(manifest::text) <= 4194304
        AND octet_length(review_map::text) <= 2097152
    ),
    UNIQUE (company_id, id),
    UNIQUE (company_id, projection_id)
);

CREATE INDEX idx_company_review_maps_scope
    ON company_review_maps
       (company_id, task_id, run_id, review_artifact_id, created_at DESC);

CREATE OR REPLACE FUNCTION company_review_map_immutable_guard()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'validated review maps are immutable';
END;
$$;

CREATE TRIGGER trg_company_review_map_immutable_guard
    BEFORE UPDATE OR DELETE ON company_review_maps
    FOR EACH ROW EXECUTE FUNCTION company_review_map_immutable_guard();

CREATE TABLE company_review_focus_progress (
    company_id UUID NOT NULL,
    review_map_id UUID NOT NULL,
    focus_id TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'todo',
    status_reason TEXT,
    reviewed_by TEXT,
    reviewed_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, review_map_id, focus_id),
    CONSTRAINT company_review_focus_progress_map_fk
        FOREIGN KEY (company_id, review_map_id)
        REFERENCES company_review_maps (company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_review_focus_progress_focus_chk CHECK (
        length(focus_id) BETWEEN 1 AND 96 AND focus_id !~ '[[:cntrl:]]'
    ),
    CONSTRAINT company_review_focus_progress_status_chk CHECK (
        status IN ('todo', 'in_progress', 'reviewed', 'ignored')
    ),
    CONSTRAINT company_review_focus_progress_reason_chk CHECK (
        status_reason IS NULL OR octet_length(status_reason) <= 4096
    ),
    CONSTRAINT company_review_focus_progress_actor_chk CHECK (
        reviewed_by IS NULL OR length(reviewed_by) BETWEEN 1 AND 256
    ),
    CONSTRAINT company_review_focus_progress_reviewed_chk CHECK (
        (status = 'reviewed') = (reviewed_at IS NOT NULL)
    )
);

CREATE OR REPLACE FUNCTION company_review_focus_progress_authority_guard()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'review focus progress is retained as advisory audit history';
    END IF;
    IF NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.review_map_id IS DISTINCT FROM OLD.review_map_id
       OR NEW.focus_id IS DISTINCT FROM OLD.focus_id THEN
        RAISE EXCEPTION 'review focus progress binding is immutable';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_company_review_focus_progress_authority_guard
    BEFORE UPDATE OR DELETE ON company_review_focus_progress
    FOR EACH ROW EXECUTE FUNCTION company_review_focus_progress_authority_guard();

REVOKE ALL ON company_review_maps, company_review_focus_progress FROM PUBLIC;
GRANT SELECT ON company_review_maps TO hsm_company_runtime;
GRANT SELECT, INSERT, UPDATE ON company_review_focus_progress TO hsm_company_runtime;
GRANT SELECT ON company_review_maps, company_review_focus_progress TO hsm_company_readonly;
