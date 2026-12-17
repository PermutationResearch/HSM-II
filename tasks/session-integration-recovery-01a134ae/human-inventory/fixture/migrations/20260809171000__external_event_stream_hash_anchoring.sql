-- Deterministic event-stream heads and an explicit external-attestation
-- boundary.  The database computes/export the bytes an independent anchor
-- store must retain; it does not pretend that storing the attestation here
-- defeats a database owner who can rewrite both tables.

CREATE TABLE public.company_event_stream_anchors (
    id                 UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id         UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    aggregate_kind     TEXT NOT NULL,
    aggregate_id       UUID NOT NULL,
    aggregate_version  BIGINT NOT NULL,
    event_count        BIGINT NOT NULL,
    source_event_id    UUID NOT NULL,
    head_hash          TEXT NOT NULL,
    anchor_namespace   TEXT NOT NULL,
    external_reference TEXT NOT NULL,
    external_receipt   JSONB NOT NULL,
    request_id         UUID NOT NULL,
    anchored_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    recorded_by        TEXT NOT NULL,
    CONSTRAINT company_event_stream_anchors_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'workflow_frame'
        )),
    CONSTRAINT company_event_stream_anchors_version_chk
        CHECK (aggregate_version > 0 AND event_count > 0),
    CONSTRAINT company_event_stream_anchors_hash_chk
        CHECK (head_hash ~ '^[0-9a-f]{64}$'),
    CONSTRAINT company_event_stream_anchors_namespace_chk
        CHECK (btrim(anchor_namespace) <> '' AND char_length(anchor_namespace) <= 200),
    CONSTRAINT company_event_stream_anchors_reference_chk
        CHECK (btrim(external_reference) <> '' AND char_length(external_reference) <= 1024),
    CONSTRAINT company_event_stream_anchors_receipt_chk
        CHECK (jsonb_typeof(external_receipt) = 'object'),
    CONSTRAINT company_event_stream_anchors_recorded_by_chk
        CHECK (btrim(recorded_by) <> '' AND char_length(recorded_by) <= 200),
    CONSTRAINT company_event_stream_anchors_request_uq
        UNIQUE (company_id, aggregate_kind, aggregate_id, request_id),
    CONSTRAINT company_event_stream_anchors_external_uq
        UNIQUE (
            company_id, aggregate_kind, aggregate_id, aggregate_version,
            head_hash, anchor_namespace, external_reference
        )
);

CREATE INDEX company_event_stream_anchors_latest_idx
    ON public.company_event_stream_anchors(
        company_id, aggregate_kind, aggregate_id, aggregate_version DESC
    );

COMMENT ON TABLE public.company_event_stream_anchors IS
    'Append-only records of externally retained canonical event-stream heads. The external namespace/reference/proof identify the independent attestation store.';
COMMENT ON COLUMN public.company_event_stream_anchors.external_receipt IS
    'Opaque external proof whose fields must bind exactly to the exported stream head; independent retention remains outside PostgreSQL.';

ALTER TABLE public.company_event_stream_anchors ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_event_stream_anchors
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

CREATE OR REPLACE FUNCTION public.company_event_stream_anchors_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    -- Company erasure is the explicit tenant-boundary exception. The parent
    -- row is already gone when PostgreSQL runs the cascading child delete.
    IF TG_OP = 'DELETE' AND NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_event_stream_anchors is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

REVOKE ALL ON FUNCTION public.company_event_stream_anchors_forbid_mutation() FROM PUBLIC;
DROP TRIGGER IF EXISTS company_event_stream_anchors_append_only
    ON public.company_event_stream_anchors;
CREATE TRIGGER company_event_stream_anchors_append_only
    BEFORE UPDATE OR DELETE ON public.company_event_stream_anchors
    FOR EACH ROW EXECUTE FUNCTION public.company_event_stream_anchors_forbid_mutation();

-- The mapping is deliberately closed.  A new canonical event ledger must add
-- its aggregate kind and column here before an anchor can claim it.
CREATE OR REPLACE FUNCTION public.company_export_event_stream_head(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_table TEXT;
    aggregate_column TEXT;
    event_row RECORD;
    expected_version BIGINT := 1;
    event_count BIGINT := 0;
    aggregate_version BIGINT := 0;
    source_event_id UUID;
    head_hash TEXT := repeat('0', 64);
    frame JSONB;
BEGIN
    IF p_company_id IS NULL OR p_aggregate_id IS NULL THEN
        RAISE EXCEPTION 'event-stream head export requires company_id and aggregate_id'
            USING ERRCODE = 'not_null_violation';
    END IF;
    IF p_aggregate_kind = 'company'
       AND p_aggregate_id IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'company event-stream aggregate_id must equal company_id'
            USING ERRCODE = 'check_violation';
    END IF;

    CASE p_aggregate_kind
        WHEN 'task_state' THEN
            event_table := 'company_task_state_events';
            aggregate_column := 'task_id';
        WHEN 'task_metadata' THEN
            event_table := 'company_task_metadata_events';
            aggregate_column := 'task_id';
        WHEN 'goal' THEN
            event_table := 'company_goal_events';
            aggregate_column := 'goal_id';
        WHEN 'project' THEN
            event_table := 'company_project_events';
            aggregate_column := 'project_id';
        WHEN 'agent' THEN
            event_table := 'company_agent_events';
            aggregate_column := 'agent_id';
        WHEN 'memory_entry' THEN
            event_table := 'company_memory_entry_events';
            aggregate_column := 'memory_id';
        WHEN 'memory_edge' THEN
            event_table := 'company_memory_edge_events';
            aggregate_column := 'edge_id';
        WHEN 'company' THEN
            event_table := 'company_configuration_events';
            aggregate_column := 'company_id';
        WHEN 'run' THEN
            event_table := 'company_run_lifecycle_events';
            aggregate_column := 'run_id';
        WHEN 'task_run_snapshot' THEN
            event_table := 'company_task_run_snapshot_events';
            aggregate_column := 'task_id';
        WHEN 'run_wait_condition' THEN
            event_table := 'company_wait_condition_events';
            aggregate_column := 'run_id';
        WHEN 'workflow_frame' THEN
            event_table := 'company_workflow_frame_events';
            aggregate_column := 'frame_id';
        ELSE
            RAISE EXCEPTION 'unsupported event-stream aggregate kind %', p_aggregate_kind
                USING ERRCODE = 'check_violation';
    END CASE;

    FOR event_row IN EXECUTE format(
        'SELECT event.id AS event_id,
                event.aggregate_version AS aggregate_version,
                to_jsonb(event) AS event_json
           FROM public.%I AS event
          WHERE event.company_id = $1
            AND event.%I = $2
          ORDER BY event.aggregate_version',
        event_table, aggregate_column
    ) USING p_company_id, p_aggregate_id LOOP
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION
                'event-stream version gap for %/%: expected %, found %',
                p_aggregate_kind, p_aggregate_id,
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        frame := jsonb_build_array(
            'company_os.event_stream_head.v1',
            p_aggregate_kind,
            p_aggregate_id::TEXT,
            head_hash,
            event_row.event_json
        );
        head_hash := encode(sha256(convert_to(frame::TEXT, 'UTF8')), 'hex');
        source_event_id := event_row.event_id;
        aggregate_version := event_row.aggregate_version;
        event_count := event_count + 1;
        expected_version := expected_version + 1;
    END LOOP;

    IF event_count = 0 THEN
        RAISE EXCEPTION 'event-stream history not found for %/%',
            p_aggregate_kind, p_aggregate_id
            USING ERRCODE = 'no_data_found';
    END IF;

    RETURN jsonb_build_object(
        'schema', 'company_os.event_stream_head.v1',
        'company_id', p_company_id,
        'aggregate_kind', p_aggregate_kind,
        'aggregate_id', p_aggregate_id,
        'aggregate_version', aggregate_version,
        'event_count', event_count,
        'source_event_id', source_event_id,
        'head_hash', head_hash
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_record_event_stream_anchor(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID,
    p_request_id UUID,
    p_anchor_namespace TEXT,
    p_external_reference TEXT,
    p_external_receipt JSONB
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing RECORD;
    current_head JSONB;
    current_version BIGINT;
    current_count BIGINT;
    current_source_event_id UUID;
    current_hash TEXT;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'recording external event-stream anchors requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'event-stream anchor request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    IF p_external_receipt IS NULL OR jsonb_typeof(p_external_receipt) IS DISTINCT FROM 'object' THEN
        RAISE EXCEPTION 'external event-stream receipt must be a JSON object'
            USING ERRCODE = 'check_violation';
    END IF;
    p_anchor_namespace := btrim(p_anchor_namespace);
    p_external_reference := btrim(p_external_reference);
    IF p_anchor_namespace = '' OR char_length(p_anchor_namespace) > 200
       OR p_external_reference = '' OR char_length(p_external_reference) > 1024 THEN
        RAISE EXCEPTION 'external event-stream namespace/reference is invalid'
            USING ERRCODE = 'check_violation';
    END IF;

    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext(p_aggregate_kind || ':' || p_aggregate_id::TEXT)
    );
    SELECT anchor.*
      INTO existing
      FROM public.company_event_stream_anchors AS anchor
     WHERE anchor.company_id = p_company_id
       AND anchor.aggregate_kind = p_aggregate_kind
       AND anchor.aggregate_id = p_aggregate_id
       AND anchor.request_id = p_request_id;
    IF FOUND THEN
        IF existing.anchor_namespace IS DISTINCT FROM p_anchor_namespace
           OR existing.external_reference IS DISTINCT FROM p_external_reference
           OR existing.external_receipt IS DISTINCT FROM p_external_receipt THEN
            RAISE EXCEPTION 'event-stream anchor request_id is already bound to different evidence'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN jsonb_build_object(
            'anchor_id', existing.id,
            'request_id', existing.request_id,
            'aggregate_kind', existing.aggregate_kind,
            'aggregate_id', existing.aggregate_id,
            'aggregate_version', existing.aggregate_version,
            'event_count', existing.event_count,
            'source_event_id', existing.source_event_id,
            'head_hash', existing.head_hash,
            'anchor_namespace', existing.anchor_namespace,
            'external_reference', existing.external_reference,
            'idempotent', TRUE
        );
    END IF;

    current_head := public.company_export_event_stream_head(
        p_company_id, p_aggregate_kind, p_aggregate_id
    );
    current_version := (current_head ->> 'aggregate_version')::BIGINT;
    current_count := (current_head ->> 'event_count')::BIGINT;
    current_source_event_id := (current_head ->> 'source_event_id')::UUID;
    current_hash := current_head ->> 'head_hash';

    IF p_external_receipt ->> 'schema' IS DISTINCT FROM
           'company_os.external_event_stream_anchor.v1'
       OR p_external_receipt ->> 'namespace' IS DISTINCT FROM p_anchor_namespace
       OR p_external_receipt ->> 'reference' IS DISTINCT FROM p_external_reference
       OR p_external_receipt ->> 'company_id' IS DISTINCT FROM p_company_id::TEXT
       OR p_external_receipt ->> 'aggregate_kind' IS DISTINCT FROM p_aggregate_kind
       OR p_external_receipt ->> 'aggregate_id' IS DISTINCT FROM p_aggregate_id::TEXT
       OR p_external_receipt ->> 'aggregate_version' IS DISTINCT FROM current_version::TEXT
       OR p_external_receipt ->> 'event_count' IS DISTINCT FROM current_count::TEXT
       OR p_external_receipt ->> 'source_event_id' IS DISTINCT FROM current_source_event_id::TEXT
       OR p_external_receipt ->> 'head_hash' IS DISTINCT FROM current_hash
       OR p_external_receipt -> 'proof' IS NULL
       OR jsonb_typeof(p_external_receipt -> 'proof') IS DISTINCT FROM 'object'
       OR p_external_receipt -> 'proof' = '{}'::JSONB THEN
        RAISE EXCEPTION 'external event-stream receipt is not bound to the current canonical head'
            USING ERRCODE = 'check_violation';
    END IF;

    INSERT INTO public.company_event_stream_anchors(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        event_count, source_event_id, head_hash, anchor_namespace,
        external_reference, external_receipt, request_id, recorded_by
    ) VALUES (
        p_company_id, p_aggregate_kind, p_aggregate_id, current_version,
        current_count, current_source_event_id, current_hash, p_anchor_namespace,
        p_external_reference, p_external_receipt, p_request_id, session_user
    ) ON CONFLICT DO NOTHING;

    SELECT anchor.*
      INTO existing
      FROM public.company_event_stream_anchors AS anchor
     WHERE anchor.company_id = p_company_id
       AND anchor.aggregate_kind = p_aggregate_kind
       AND anchor.aggregate_id = p_aggregate_id
       AND anchor.request_id = p_request_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'event-stream anchor insert was not observable'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN jsonb_build_object(
        'anchor_id', existing.id,
        'request_id', existing.request_id,
        'aggregate_kind', existing.aggregate_kind,
        'aggregate_id', existing.aggregate_id,
        'aggregate_version', existing.aggregate_version,
        'event_count', existing.event_count,
        'source_event_id', existing.source_event_id,
        'head_hash', existing.head_hash,
        'anchor_namespace', existing.anchor_namespace,
        'external_reference', existing.external_reference,
        'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_verify_event_stream_anchor(
    p_anchor_id UUID
) RETURNS TABLE(
    anchor_id UUID,
    valid BOOLEAN,
    verification_kind TEXT,
    anchored_head JSONB,
    current_head JSONB
)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    anchor RECORD;
    expected_head JSONB;
    stored_head JSONB;
BEGIN
    SELECT *
      INTO anchor
      FROM public.company_event_stream_anchors
     WHERE id = p_anchor_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'event-stream anchor % was not found', p_anchor_id
            USING ERRCODE = 'no_data_found';
    END IF;

    expected_head := public.company_export_event_stream_head(
        anchor.company_id, anchor.aggregate_kind, anchor.aggregate_id
    );
    stored_head := jsonb_build_object(
        'schema', 'company_os.event_stream_head.v1',
        'company_id', anchor.company_id,
        'aggregate_kind', anchor.aggregate_kind,
        'aggregate_id', anchor.aggregate_id,
        'aggregate_version', anchor.aggregate_version,
        'event_count', anchor.event_count,
        'source_event_id', anchor.source_event_id,
        'head_hash', anchor.head_hash
    );

    anchor_id := anchor.id;
    anchored_head := stored_head;
    current_head := expected_head;
    IF stored_head IS DISTINCT FROM expected_head THEN
        valid := FALSE;
        verification_kind := 'stream_drift';
    ELSIF anchor.external_receipt ->> 'schema' IS DISTINCT FROM
              'company_os.external_event_stream_anchor.v1'
       OR anchor.external_receipt ->> 'namespace' IS DISTINCT FROM anchor.anchor_namespace
       OR anchor.external_receipt ->> 'reference' IS DISTINCT FROM anchor.external_reference
       OR anchor.external_receipt ->> 'company_id' IS DISTINCT FROM anchor.company_id::TEXT
       OR anchor.external_receipt ->> 'aggregate_kind' IS DISTINCT FROM anchor.aggregate_kind
       OR anchor.external_receipt ->> 'aggregate_id' IS DISTINCT FROM anchor.aggregate_id::TEXT
       OR anchor.external_receipt ->> 'aggregate_version' IS DISTINCT FROM anchor.aggregate_version::TEXT
       OR anchor.external_receipt ->> 'event_count' IS DISTINCT FROM anchor.event_count::TEXT
       OR anchor.external_receipt ->> 'source_event_id' IS DISTINCT FROM anchor.source_event_id::TEXT
       OR anchor.external_receipt ->> 'head_hash' IS DISTINCT FROM anchor.head_hash
       OR anchor.external_receipt -> 'proof' IS NULL
       OR jsonb_typeof(anchor.external_receipt -> 'proof') IS DISTINCT FROM 'object'
       OR anchor.external_receipt -> 'proof' = '{}'::JSONB THEN
        valid := FALSE;
        verification_kind := 'external_attestation_mismatch';
    ELSE
        valid := TRUE;
        verification_kind := 'in_sync';
    END IF;
    RETURN NEXT;
END
$$;

REVOKE ALL ON FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_event_stream_anchor(UUID, TEXT, UUID, UUID, TEXT, TEXT, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_verify_event_stream_anchor(UUID) FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_event_stream_anchors FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT SELECT ON public.company_event_stream_anchors TO hsm_admin;
        GRANT EXECUTE ON FUNCTION
            public.company_record_event_stream_anchor(UUID, TEXT, UUID, UUID, TEXT, TEXT, JSONB)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_event_stream_anchors TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION
            public.company_export_event_stream_head(UUID, TEXT, UUID),
            public.company_verify_event_stream_anchor(UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_event_stream_anchors TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_export_event_stream_head(UUID, TEXT, UUID),
            public.company_verify_event_stream_anchor(UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID) IS
    'Deterministic domain-separated SHA-256 head over complete immutable event rows; export this payload to an independently retained anchor store.';
COMMENT ON FUNCTION public.company_record_event_stream_anchor(UUID, TEXT, UUID, UUID, TEXT, TEXT, JSONB) IS
    'Admin-only import of an external event-stream attestation. The external store must retain the exact exported head independently of PostgreSQL.';
COMMENT ON FUNCTION public.company_verify_event_stream_anchor(UUID) IS
    'Compares an append-only external anchor record with the current canonical event-stream head and reports stream drift or attestation mismatch.';
