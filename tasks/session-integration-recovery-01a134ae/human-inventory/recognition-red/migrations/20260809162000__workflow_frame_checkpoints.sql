-- Exact frame -> governed snapshot bindings for workflow frame operations.
--
-- Rewind artifacts remain broker-owned and Company OS snapshots remain read-only
-- evidence. This table only joins those immutable identities to one terminal
-- workflow frame. Bindings are append-only so later frame operations never
-- rewrite the historical run.

CREATE TABLE company_workflow_frame_checkpoints (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    workflow_run_id UUID NOT NULL,
    frame_id UUID NOT NULL,
    rewind_point_id UUID REFERENCES company_vcs_rewind_points(snapshot_id) ON DELETE RESTRICT,
    snapshot_artifact_id UUID REFERENCES company_snapshots(id) ON DELETE RESTRICT,
    definition_hash TEXT NOT NULL CHECK (definition_hash ~ '^sha256:[0-9a-f]{64}$'),
    input_digest TEXT CHECK (input_digest ~ '^sha256:[0-9a-f]{64}$'),
    output_digest TEXT CHECK (output_digest ~ '^sha256:[0-9a-f]{64}$'),
    created_by TEXT NOT NULL CHECK (length(btrim(created_by)) BETWEEN 1 AND 256),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_workflow_frame_checkpoints_frame_company_fk
        FOREIGN KEY (company_id, frame_id)
        REFERENCES company_workflow_frames(company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_workflow_frame_checkpoints_frame_run_fk
        FOREIGN KEY (workflow_run_id, frame_id)
        REFERENCES company_workflow_frames(workflow_run_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_workflow_frame_checkpoints_evidence_chk
        CHECK (rewind_point_id IS NOT NULL OR snapshot_artifact_id IS NOT NULL),
    UNIQUE (company_id, frame_id)
);

CREATE INDEX company_workflow_frame_checkpoints_run_idx
    ON company_workflow_frame_checkpoints(company_id, workflow_run_id, created_at);

CREATE OR REPLACE FUNCTION company_workflow_frame_checkpoint_bind(
    p_company_id UUID,
    p_frame_id UUID,
    p_rewind_point_id UUID,
    p_snapshot_artifact_id UUID,
    p_expected_definition_hash TEXT,
    p_expected_input_digest TEXT,
    p_expected_output_digest TEXT,
    p_created_by TEXT
) RETURNS JSONB
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    frame company_workflow_frames%ROWTYPE;
    existing company_workflow_frame_checkpoints%ROWTYPE;
    bound company_workflow_frame_checkpoints%ROWTYPE;
    rewind_run_id UUID;
    snapshot_run_id UUID;
BEGIN
    IF p_company_id IS DISTINCT FROM app_current_company_id() THEN
        RAISE EXCEPTION 'workflow frame checkpoint tenant context mismatch'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_rewind_point_id IS NULL AND p_snapshot_artifact_id IS NULL THEN
        RAISE EXCEPTION 'workflow frame checkpoint requires governed evidence'
            USING ERRCODE = 'check_violation';
    END IF;
    IF length(btrim(COALESCE(p_created_by,''))) NOT BETWEEN 1 AND 256 THEN
        RAISE EXCEPTION 'workflow frame checkpoint actor is invalid'
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT * INTO frame
      FROM company_workflow_frames
     WHERE company_id=p_company_id AND id=p_frame_id
     FOR SHARE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'workflow frame not found' USING ERRCODE = 'no_data_found';
    END IF;
    IF frame.status NOT IN ('succeeded','failed','cancelled','skipped','interrupted')
       OR frame.end_event_seq IS NULL THEN
        RAISE EXCEPTION 'workflow frame checkpoint requires a terminal frame'
            USING ERRCODE = 'check_violation';
    END IF;
    IF frame.definition_hash IS DISTINCT FROM p_expected_definition_hash
       OR frame.input_digest IS DISTINCT FROM p_expected_input_digest
       OR frame.output_digest IS DISTINCT FROM p_expected_output_digest THEN
        RAISE EXCEPTION 'workflow frame checkpoint digest identity drifted'
            USING ERRCODE = 'serialization_failure';
    END IF;

    IF p_rewind_point_id IS NOT NULL THEN
        SELECT run_id INTO rewind_run_id
          FROM company_vcs_rewind_points
         WHERE company_id=p_company_id AND snapshot_id=p_rewind_point_id;
        IF rewind_run_id IS DISTINCT FROM frame.workflow_run_id THEN
            RAISE EXCEPTION 'rewind point does not belong to the workflow frame run'
                USING ERRCODE = 'foreign_key_violation';
        END IF;
    END IF;
    IF p_snapshot_artifact_id IS NOT NULL THEN
        SELECT run_id INTO snapshot_run_id
          FROM company_snapshots
         WHERE company_id=p_company_id AND id=p_snapshot_artifact_id;
        IF snapshot_run_id IS DISTINCT FROM frame.workflow_run_id THEN
            RAISE EXCEPTION 'snapshot artifact does not belong to the workflow frame run'
                USING ERRCODE = 'foreign_key_violation';
        END IF;
    END IF;

    SELECT * INTO existing
      FROM company_workflow_frame_checkpoints
     WHERE company_id=p_company_id AND frame_id=p_frame_id;
    IF FOUND THEN
        IF ROW(existing.rewind_point_id,existing.snapshot_artifact_id,
               existing.definition_hash,existing.input_digest,existing.output_digest)
           IS DISTINCT FROM
           ROW(p_rewind_point_id,p_snapshot_artifact_id,
               p_expected_definition_hash,p_expected_input_digest,p_expected_output_digest) THEN
            RAISE EXCEPTION 'workflow frame already has a different immutable checkpoint binding'
                USING ERRCODE = 'unique_violation';
        END IF;
        RETURN jsonb_build_object('created',false,'checkpoint',to_jsonb(existing));
    END IF;

    INSERT INTO company_workflow_frame_checkpoints(
        company_id,workflow_run_id,frame_id,rewind_point_id,snapshot_artifact_id,
        definition_hash,input_digest,output_digest,created_by
    ) VALUES (
        p_company_id,frame.workflow_run_id,frame.id,p_rewind_point_id,p_snapshot_artifact_id,
        frame.definition_hash,frame.input_digest,frame.output_digest,btrim(p_created_by)
    ) RETURNING * INTO bound;

    INSERT INTO governance_events(
        company_id,actor,action,subject_type,subject_id,payload,severity,origin
    ) VALUES (
        p_company_id,btrim(p_created_by),'workflow_frame_checkpoint_bound',
        'workflow_frame',frame.id::text,
        jsonb_build_object(
            'schema','hsm.company_os.workflow_frame_checkpoint.v1',
            'frame_id',frame.id,'workflow_run_id',frame.workflow_run_id,
            'rewind_point_id',p_rewind_point_id,
            'snapshot_artifact_id',p_snapshot_artifact_id,
            'definition_hash',frame.definition_hash,
            'input_digest',frame.input_digest,'output_digest',frame.output_digest
        ),'info','system'
    );
    RETURN jsonb_build_object('created',true,'checkpoint',to_jsonb(bound));
END
$$;

CREATE OR REPLACE FUNCTION company_workflow_frame_checkpoints_append_only()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION 'workflow frame checkpoint bindings are append-only';
END
$$;

CREATE TRIGGER company_workflow_frame_checkpoints_no_mutation
    BEFORE UPDATE OR DELETE ON company_workflow_frame_checkpoints
    FOR EACH ROW EXECUTE FUNCTION company_workflow_frame_checkpoints_append_only();

ALTER TABLE company_workflow_frame_checkpoints ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_workflow_frame_checkpoints
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

REVOKE ALL ON company_workflow_frame_checkpoints FROM PUBLIC;
REVOKE ALL ON FUNCTION company_workflow_frame_checkpoint_bind(
    UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT,TEXT
) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT ON company_workflow_frame_checkpoints TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION company_workflow_frame_checkpoint_bind(
            UUID,UUID,UUID,UUID,TEXT,TEXT,TEXT,TEXT
        ) TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON company_workflow_frame_checkpoints TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON TABLE company_workflow_frame_checkpoints IS
    'Append-only exact bindings from terminal workflow frames to broker-owned rewind points and/or Company OS snapshot artifacts.';
