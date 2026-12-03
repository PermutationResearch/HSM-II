-- Immutable, broker-authoritative artifacts for governed diff review (hsm-fle).
-- The Console never supplies a filesystem path or URL. A review artifact is
-- anchored to one completed broker publication and carries only bounded patch
-- bytes plus cryptographic/file proof produced inside the broker boundary.

CREATE TABLE company_vcs_review_artifacts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    publication_request_id UUID NOT NULL,
    patch TEXT NOT NULL,
    patch_digest TEXT NOT NULL,
    changed_file_proof JSONB NOT NULL,
    changed_file_proof_key TEXT NOT NULL,
    files JSONB NOT NULL,
    workspace_capability_fingerprint TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_vcs_review_artifacts_publication_fk
        FOREIGN KEY (company_id, publication_request_id)
        REFERENCES company_vcs_broker_publications (company_id, request_id)
        ON DELETE RESTRICT,
    CONSTRAINT company_vcs_review_artifacts_patch_chk CHECK (
        octet_length(patch) BETWEEN 1 AND 524288
        AND patch_digest ~ '^[0-9a-f]{64}$'
    ),
    CONSTRAINT company_vcs_review_artifacts_changed_proof_chk CHECK (
        jsonb_typeof(changed_file_proof) = 'object'
        AND changed_file_proof_key ~ '^[0-9a-f]{64}$'
    ),
    CONSTRAINT company_vcs_review_artifacts_files_chk CHECK (
        jsonb_typeof(files) = 'array'
        AND jsonb_array_length(files) BETWEEN 1 AND 512
    ),
    CONSTRAINT company_vcs_review_artifacts_capability_chk CHECK (
        workspace_capability_fingerprint ~ '^[0-9a-f]{64}$'
    ),
    UNIQUE (company_id, id),
    UNIQUE (company_id, publication_request_id, patch_digest, changed_file_proof_key)
);

CREATE INDEX idx_company_vcs_review_artifacts_scope
    ON company_vcs_review_artifacts (company_id, publication_request_id, created_at DESC);

CREATE OR REPLACE FUNCTION company_vcs_review_artifacts_immutable()
RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'Company OS VCS review artifacts are immutable';
END;
$$;

CREATE TRIGGER trg_company_vcs_review_artifacts_immutable
    BEFORE UPDATE OR DELETE ON company_vcs_review_artifacts
    FOR EACH ROW EXECUTE FUNCTION company_vcs_review_artifacts_immutable();

CREATE TRIGGER trg_company_vcs_review_artifacts_direct_dml
    BEFORE INSERT ON company_vcs_review_artifacts
    FOR EACH ROW EXECUTE FUNCTION company_vcs_workspace_direct_dml_guard();

-- Reproduce `ChangedFileProof::proof_key` at the storage boundary. The Rust
-- implementation hashes the snapshot key as lowercase hex text, then two
-- separately framed, ordered path arrays. `int8send` matches 64-bit Rust
-- `usize::to_be_bytes` on supported Company OS targets.
CREATE OR REPLACE FUNCTION company_vcs_changed_file_proof_key(p_proof JSONB)
RETURNS TEXT
LANGUAGE plpgsql IMMUTABLE STRICT
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_snapshot JSONB := p_proof->'snapshot';
    v_snapshot_preimage BYTEA;
    v_changed_preimage BYTEA;
    v_path JSONB;
    v_change_id TEXT := v_snapshot->>'change_id';
    v_backend TEXT := v_snapshot->>'backend';
BEGIN
    IF v_backend NOT IN ('git', 'jujutsu')
       OR jsonb_typeof(p_proof->'paths') <> 'array'
       OR jsonb_typeof(p_proof->'ignored_paths') <> 'array' THEN
        RAISE EXCEPTION 'review artifact changed-file proof shape is invalid';
    END IF;
    v_snapshot_preimage := convert_to('vcs-snapshot/v1', 'UTF8') || decode('00', 'hex')
        || convert_to(CASE v_backend WHEN 'git' THEN 'git' ELSE 'jj' END, 'UTF8')
        || uuid_send((v_snapshot->'repository_id'->>'company_id')::uuid)
        || uuid_send((v_snapshot->'repository_id'->>'repository_id')::uuid)
        || int8send(octet_length(convert_to(v_snapshot->>'workspace_id', 'UTF8'))::bigint)
        || convert_to(v_snapshot->>'workspace_id', 'UTF8')
        || int8send(octet_length(convert_to(v_snapshot->>'head_id', 'UTF8'))::bigint)
        || convert_to(v_snapshot->>'head_id', 'UTF8')
        || CASE WHEN v_change_id IS NULL
                THEN decode('00', 'hex')
                ELSE decode('01', 'hex')
                     || int8send(octet_length(convert_to(v_change_id, 'UTF8'))::bigint)
                     || convert_to(v_change_id, 'UTF8') END;
    v_changed_preimage := convert_to(encode(sha256(v_snapshot_preimage), 'hex'), 'UTF8')
        || convert_to('changed', 'UTF8') || decode('00', 'hex')
        || int8send(jsonb_array_length(p_proof->'paths')::bigint);
    FOR v_path IN SELECT value FROM jsonb_array_elements(p_proof->'paths') LOOP
        IF jsonb_typeof(v_path) <> 'string' THEN
            RAISE EXCEPTION 'review artifact changed path is invalid';
        END IF;
        v_changed_preimage := v_changed_preimage
            || int8send(octet_length(convert_to(v_path#>>'{}', 'UTF8'))::bigint)
            || convert_to(v_path#>>'{}', 'UTF8');
    END LOOP;
    v_changed_preimage := v_changed_preimage
        || convert_to('ignored', 'UTF8') || decode('00', 'hex')
        || int8send(jsonb_array_length(p_proof->'ignored_paths')::bigint);
    FOR v_path IN SELECT value FROM jsonb_array_elements(p_proof->'ignored_paths') LOOP
        IF jsonb_typeof(v_path) <> 'string' THEN
            RAISE EXCEPTION 'review artifact ignored path is invalid';
        END IF;
        v_changed_preimage := v_changed_preimage
            || int8send(octet_length(convert_to(v_path#>>'{}', 'UTF8'))::bigint)
            || convert_to(v_path#>>'{}', 'UTF8');
    END LOOP;
    RETURN encode(sha256(v_changed_preimage), 'hex');
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_broker_record_review_artifact(
    p_capability_hash TEXT,
    p_company_id UUID,
    p_publication_request_id UUID,
    p_patch TEXT,
    p_patch_digest TEXT,
    p_changed_file_proof JSONB,
    p_changed_file_proof_key TEXT,
    p_files JSONB
) RETURNS UUID
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_publication public.company_vcs_broker_publications%ROWTYPE;
    v_id UUID;
    v_file_paths JSONB;
    v_anchor_count BIGINT;
    v_lease_count BIGINT;
    v_snapshot_backend TEXT;
BEGIN
    SELECT * INTO v_publication
      FROM public.company_vcs_broker_publications
     WHERE company_id = p_company_id
       AND request_id = p_publication_request_id
     FOR SHARE;
    IF NOT FOUND OR v_publication.state NOT IN ('published', 'completed') THEN
        RAISE EXCEPTION 'review artifact requires a published broker publication';
    END IF;
    v_snapshot_backend := CASE
        WHEN v_publication.backend = 'jj' THEN 'jujutsu'
        ELSE v_publication.backend
    END;
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, v_publication.company_id, v_publication.repository_id,
        v_publication.repository_generation, v_publication.task_id,
        v_publication.run_id, v_publication.agent_id,
        v_publication.workspace_generation, v_publication.backend,
        v_publication.workspace_slug
    );
    IF octet_length(p_patch) NOT BETWEEN 1 AND 524288
       OR p_patch_digest !~ '^[0-9a-f]{64}$'
       OR p_changed_file_proof_key !~ '^[0-9a-f]{64}$'
       OR jsonb_typeof(p_changed_file_proof) <> 'object'
       OR jsonb_typeof(p_files) <> 'array'
       OR jsonb_array_length(p_files) NOT BETWEEN 1 AND 512
       OR octet_length(convert_to(p_files::text, 'UTF8')) > 8388608 THEN
        RAISE EXCEPTION 'review artifact bounds or evidence shape is invalid';
    END IF;
    IF p_patch_digest <> encode(sha256(convert_to(p_patch, 'UTF8')), 'hex') THEN
        RAISE EXCEPTION 'review artifact patch digest mismatch';
    END IF;
    IF p_changed_file_proof->'snapshot'->'repository_id'->>'company_id'
           IS DISTINCT FROM p_company_id::text
       OR p_changed_file_proof->'snapshot'->'repository_id'->>'repository_id'
           IS DISTINCT FROM v_publication.repository_id::text
       OR p_changed_file_proof->'snapshot'->>'workspace_id'
           IS DISTINCT FROM v_publication.workspace_slug
       OR p_changed_file_proof->'snapshot'->>'backend'
           IS DISTINCT FROM v_snapshot_backend
       OR p_changed_file_proof->'snapshot'->>'head_id'
           IS DISTINCT FROM v_publication.vcs_commit_id
       OR p_changed_file_proof->'snapshot'->>'change_id'
           IS DISTINCT FROM v_publication.vcs_change_id THEN
        RAISE EXCEPTION 'review artifact changed-file proof does not match broker publication';
    END IF;
    IF jsonb_typeof(p_changed_file_proof->'paths') <> 'array'
       OR jsonb_typeof(p_changed_file_proof->'ignored_paths') <> 'array' THEN
        RAISE EXCEPTION 'review artifact changed-file proof shape is invalid';
    END IF;
    IF public.company_vcs_changed_file_proof_key(p_changed_file_proof)
           IS DISTINCT FROM p_changed_file_proof_key THEN
        RAISE EXCEPTION 'review artifact changed-file proof key mismatch';
    END IF;
    SELECT COALESCE(jsonb_agg(element->'path' ORDER BY ordinal), '[]'::jsonb),
           COALESCE(sum(jsonb_array_length(element->'line_anchors')), 0)
      INTO v_file_paths, v_anchor_count
      FROM jsonb_array_elements(p_files) WITH ORDINALITY AS proof(element, ordinal)
     WHERE jsonb_typeof(element)='object'
       AND jsonb_typeof(element->'path')='string'
       AND jsonb_typeof(element->'line_anchors')='array';
    IF v_file_paths IS DISTINCT FROM p_changed_file_proof->'paths'
       OR v_anchor_count > 200000
       OR jsonb_array_length(v_file_paths) <> jsonb_array_length(p_files) THEN
        RAISE EXCEPTION 'review artifact file proofs do not exactly cover changed paths';
    END IF;
    IF EXISTS (
        SELECT 1
          FROM jsonb_array_elements(p_files) AS proof(element)
         WHERE jsonb_typeof(element) <> 'object'
            OR jsonb_typeof(element->'path') <> 'string'
            OR jsonb_typeof(element->'file_lease_agent_id') <> 'string'
            OR length(element->>'file_lease_agent_id') NOT BETWEEN 1 AND 256
            OR jsonb_typeof(element->'disposition') <> 'string'
            OR element->>'disposition' NOT IN ('text', 'binary', 'deleted')
            OR jsonb_typeof(element->'file_digest') <> 'string'
            OR element->>'file_digest' !~ '^[0-9a-f]{64}$'
            OR jsonb_typeof(element->'file_lease_generation') <> 'number'
            OR element->>'file_lease_generation' !~ '^[1-9][0-9]*$'
            OR jsonb_typeof(element->'file_lease_fence_digest') <> 'string'
            OR element->>'file_lease_fence_digest' !~ '^[0-9a-f]{64}$'
            OR jsonb_typeof(element->'anchor_len') <> 'number'
            OR element->>'anchor_len' !~ '^[0-9]+$'
            OR jsonb_typeof(element->'line_anchors') <> 'array'
            OR CASE
                 WHEN element->>'disposition' = 'text'
                      AND element->>'anchor_len' ~ '^[0-9]+$'
                 THEN (element->>'anchor_len')::int NOT BETWEEN 4 AND 64
                      OR (
                          jsonb_array_length(element->'line_anchors') = 0
                          AND element->>'file_digest' <>
                              'faee3ae544518f7783934cbdd7c5f23ffd9c1e5deddadefaf94c8a9785e2c142'
                      )
                 WHEN element->>'disposition' IN ('binary', 'deleted')
                      AND element->>'anchor_len' ~ '^[0-9]+$'
                 THEN (element->>'anchor_len')::int <> 0
                      OR jsonb_array_length(element->'line_anchors') <> 0
                 ELSE TRUE
               END
            OR EXISTS (
                SELECT 1
                  FROM jsonb_array_elements(
                       CASE WHEN jsonb_typeof(element->'line_anchors') = 'array'
                            THEN element->'line_anchors' ELSE '[]'::jsonb END
                  ) AS anchor(value)
                 WHERE element->>'disposition' <> 'text'
                    OR jsonb_typeof(anchor.value) <> 'string'
                    OR anchor.value#>>'{}' !~ '^[0-9a-f]+$'
                    OR length(anchor.value#>>'{}') <>
                       CASE WHEN element->>'anchor_len' ~ '^[0-9]+$'
                            THEN (element->>'anchor_len')::int ELSE -1 END
            )
    ) THEN
        RAISE EXCEPTION 'review artifact file proof shape is invalid';
    END IF;
    SELECT count(*) INTO v_lease_count
      FROM jsonb_array_elements(p_files) AS proof(element)
      JOIN public.company_os_agent_file_leases lease
        ON lease.company_id=v_publication.company_id
       AND lease.task_id=v_publication.task_id
       AND lease.run_id=v_publication.run_id
       AND lease.agent_id=proof.element->>'file_lease_agent_id'
       AND lease.path=proof.element->>'path'
       AND lease.generation=(proof.element->>'file_lease_generation')::bigint
       AND encode(sha256(
             convert_to('hsm-file-lease-fence-v1:' || lease.fence, 'UTF8')
           ), 'hex')=proof.element->>'file_lease_fence_digest'
      JOIN public.company_os_agent_file_lease_events event
        ON event.company_id=lease.company_id
       AND event.lease_id=lease.id
       AND event.path=lease.path
       AND event.agent_id=lease.agent_id
       AND event.event='edit_publish'
       AND event.detail->>'new_file_digest'=proof.element->>'file_digest';
    IF v_lease_count <> jsonb_array_length(p_files) THEN
        RAISE EXCEPTION 'review artifact requires exact run-scoped edit-publish evidence';
    END IF;

    INSERT INTO public.company_vcs_review_artifacts
        (company_id, publication_request_id, patch, patch_digest,
         changed_file_proof, changed_file_proof_key, files,
         workspace_capability_fingerprint)
    VALUES
        (p_company_id, p_publication_request_id, p_patch, p_patch_digest,
         p_changed_file_proof, p_changed_file_proof_key, p_files,
         encode(sha256(convert_to(
             'hsm-vcs-review-capability-v1:' || p_capability_hash, 'UTF8'
         )), 'hex'))
    ON CONFLICT (company_id, publication_request_id, patch_digest, changed_file_proof_key)
    DO NOTHING
    RETURNING id INTO v_id;
    IF v_id IS NULL THEN
        SELECT id INTO v_id
          FROM public.company_vcs_review_artifacts
         WHERE company_id = p_company_id
           AND publication_request_id = p_publication_request_id
           AND patch_digest = p_patch_digest
           AND changed_file_proof_key = p_changed_file_proof_key
           AND patch = p_patch
           AND changed_file_proof = p_changed_file_proof
           AND files = p_files;
        IF v_id IS NULL THEN
            RAISE EXCEPTION 'conflicting review artifact replay';
        END IF;
    END IF;
    RETURN v_id;
END;
$$;

ALTER TABLE company_os_review_annotations
    ADD COLUMN review_artifact_id UUID;
ALTER TABLE company_os_review_annotations
    ADD CONSTRAINT company_os_review_annotations_artifact_fk
    FOREIGN KEY (company_id, review_artifact_id)
    REFERENCES company_vcs_review_artifacts(company_id, id)
    ON DELETE RESTRICT;

CREATE OR REPLACE FUNCTION company_vcs_review_artifact_annotation_authorized(
    p_company_id UUID,
    p_artifact_id UUID,
    p_task_id UUID,
    p_run_id UUID,
    p_workspace_generation BIGINT,
    p_backend TEXT,
    p_vcs_commit_id TEXT,
    p_vcs_change_id TEXT,
    p_path TEXT,
    p_file_digest TEXT,
    p_file_agent_id TEXT,
    p_file_lease_generation BIGINT,
    p_file_lease_fence_digest TEXT
) RETURNS BOOLEAN
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT EXISTS (
        SELECT 1
          FROM public.company_vcs_review_artifacts artifact
          JOIN public.company_vcs_broker_publications publication
            ON publication.company_id=artifact.company_id
           AND publication.request_id=artifact.publication_request_id
          JOIN public.company_vcs_workspace_capabilities capability
            ON capability.company_id=publication.company_id
           AND capability.repository_id=publication.repository_id
           AND capability.repository_generation=publication.repository_generation
           AND capability.task_id=publication.task_id
           AND capability.run_id=publication.run_id
           AND capability.agent_id=publication.agent_id
           AND capability.generation=publication.workspace_generation
           AND capability.backend=publication.backend
           AND capability.workspace_slug=publication.workspace_slug
          JOIN LATERAL jsonb_array_elements(artifact.files) proof(element)
            ON proof.element->>'path'=p_path
         WHERE artifact.company_id=p_company_id
           AND artifact.id=p_artifact_id
           AND publication.state='completed'
           AND publication.task_id=p_task_id
           AND publication.run_id=p_run_id
           AND publication.workspace_generation=p_workspace_generation
           AND publication.backend=p_backend
           AND publication.vcs_commit_id=p_vcs_commit_id
           AND publication.vcs_change_id IS NOT DISTINCT FROM p_vcs_change_id
           AND proof.element->>'file_digest'=p_file_digest
           AND proof.element->>'file_lease_agent_id'=p_file_agent_id
           AND (proof.element->>'file_lease_generation')::bigint=p_file_lease_generation
           AND proof.element->>'file_lease_fence_digest'=p_file_lease_fence_digest
           AND capability.status='active'
           AND capability.expires_at > statement_timestamp()
           AND artifact.workspace_capability_fingerprint=encode(sha256(convert_to(
               'hsm-vcs-review-capability-v1:' || capability.capability_hash, 'UTF8'
           )), 'hex')
    )
$$;

-- Resolve the immutable historical edit authority for one exact final file
-- digest. The broker needs the raw fence only inside its private process to
-- build Hashline anchors; the operator-facing artifact stores its
-- domain-separated digest, never the bearer itself.
CREATE OR REPLACE FUNCTION company_vcs_broker_resolve_edit_publish(
    p_capability_hash TEXT,
    p_company_id UUID,
    p_publication_request_id UUID,
    p_path TEXT,
    p_file_digest TEXT
) RETURNS TABLE(agent_id TEXT, lease_generation BIGINT, lease_fence TEXT)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_publication public.company_vcs_broker_publications%ROWTYPE;
BEGIN
    SELECT * INTO v_publication
      FROM public.company_vcs_broker_publications
     WHERE company_id=p_company_id AND request_id=p_publication_request_id
       AND state IN ('prepared', 'published', 'completed')
     FOR SHARE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'review artifact publication is unavailable';
    END IF;
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash, v_publication.company_id, v_publication.repository_id,
        v_publication.repository_generation, v_publication.task_id,
        v_publication.run_id, v_publication.agent_id,
        v_publication.workspace_generation, v_publication.backend,
        v_publication.workspace_slug
    );
    IF p_path IS NULL OR length(p_path) NOT BETWEEN 1 AND 4096
       OR p_file_digest !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'review artifact file evidence input is invalid';
    END IF;
    RETURN QUERY
    SELECT lease.agent_id, lease.generation, lease.fence
      FROM public.company_os_agent_file_leases lease
      JOIN public.company_os_agent_file_lease_events event
        ON event.company_id=lease.company_id
       AND event.lease_id=lease.id
       AND event.path=lease.path
       AND event.agent_id=lease.agent_id
       AND event.event='edit_publish'
     WHERE lease.company_id=v_publication.company_id
       AND lease.task_id=v_publication.task_id
       AND lease.run_id=v_publication.run_id
       AND lease.path=p_path
       AND event.detail->>'new_file_digest'=p_file_digest
     ORDER BY event.created_at DESC, event.id DESC
     LIMIT 1;
END;
$$;

CREATE OR REPLACE FUNCTION company_vcs_broker_resolve_review_predecessor(
    p_capability_hash TEXT,
    p_company_id UUID,
    p_repository_id UUID,
    p_repository_generation BIGINT,
    p_task_id UUID,
    p_run_id UUID,
    p_agent_id TEXT,
    p_workspace_generation BIGINT,
    p_backend TEXT,
    p_workspace_slug TEXT
) RETURNS TABLE(
    request_id UUID,
    successor_device BIGINT,
    successor_inode BIGINT,
    vcs_commit_id TEXT,
    vcs_change_id TEXT
)
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_vcs_workspace_assert_capability(
        p_capability_hash,p_company_id,p_repository_id,p_repository_generation,
        p_task_id,p_run_id,p_agent_id,p_workspace_generation,p_backend,p_workspace_slug
    );
    RETURN QUERY
    SELECT publication.request_id,publication.successor_device,
           publication.successor_inode,publication.vcs_commit_id,
           publication.vcs_change_id
      FROM public.company_vcs_broker_publications publication
     WHERE publication.company_id=p_company_id
       AND publication.repository_id=p_repository_id
       AND publication.repository_generation=p_repository_generation
       AND publication.task_id=p_task_id
       AND publication.run_id=p_run_id
       AND publication.agent_id=p_agent_id
       AND publication.workspace_generation=p_workspace_generation
       AND publication.backend=p_backend
       AND publication.workspace_slug=p_workspace_slug
       AND publication.state='completed'
     ORDER BY publication.completed_at DESC,publication.request_id DESC
     LIMIT 1;
END;
$$;

ALTER FUNCTION company_vcs_broker_record_review_artifact(
    TEXT, UUID, UUID, TEXT, TEXT, JSONB, TEXT, JSONB
) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_resolve_edit_publish(TEXT, UUID, UUID, TEXT, TEXT)
OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_broker_resolve_review_predecessor(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) OWNER TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_review_artifact_annotation_authorized(
    UUID,UUID,UUID,UUID,BIGINT,TEXT,TEXT,TEXT,TEXT,TEXT,TEXT,BIGINT,TEXT
) OWNER TO hsm_vcs_ledger_owner;
GRANT SELECT, INSERT ON company_vcs_review_artifacts TO hsm_vcs_ledger_owner;
GRANT SELECT ON company_os_agent_file_lease_events TO hsm_vcs_ledger_owner;
ALTER FUNCTION company_vcs_changed_file_proof_key(JSONB) OWNER TO hsm_vcs_ledger_owner;

REVOKE ALL ON FUNCTION company_vcs_broker_record_review_artifact(
    TEXT, UUID, UUID, TEXT, TEXT, JSONB, TEXT, JSONB
) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_broker_record_review_artifact(
    TEXT, UUID, UUID, TEXT, TEXT, JSONB, TEXT, JSONB
) TO hsm_vcs_broker;
REVOKE ALL ON FUNCTION company_vcs_broker_resolve_edit_publish(
    TEXT, UUID, UUID, TEXT, TEXT
) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_broker_resolve_edit_publish(
    TEXT, UUID, UUID, TEXT, TEXT
) TO hsm_vcs_broker;
REVOKE ALL ON FUNCTION company_vcs_broker_resolve_review_predecessor(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_broker_resolve_review_predecessor(
    TEXT,UUID,UUID,BIGINT,UUID,UUID,TEXT,BIGINT,TEXT,TEXT
) TO hsm_vcs_broker;
REVOKE ALL ON FUNCTION company_vcs_review_artifact_annotation_authorized(
    UUID,UUID,UUID,UUID,BIGINT,TEXT,TEXT,TEXT,TEXT,TEXT,TEXT,BIGINT,TEXT
) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_review_artifact_annotation_authorized(
    UUID,UUID,UUID,UUID,BIGINT,TEXT,TEXT,TEXT,TEXT,TEXT,TEXT,BIGINT,TEXT
) TO hsm_company_runtime, hsm_vcs_broker;
REVOKE ALL ON FUNCTION company_vcs_changed_file_proof_key(JSONB) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION company_vcs_changed_file_proof_key(JSONB)
TO hsm_vcs_ledger_owner, hsm_vcs_broker;

REVOKE INSERT, UPDATE, DELETE ON company_vcs_review_artifacts FROM PUBLIC;
GRANT SELECT ON company_vcs_review_artifacts TO hsm_company_runtime, hsm_company_readonly, hsm_vcs_broker;
