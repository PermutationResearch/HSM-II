-- Workflow-frame event sourcing and successor-lineage boundary.
--
-- `company_workflow_frames` remains the fast operational projection.  Every
-- admitted frame and every later projection change is also captured as a
-- complete immutable snapshot in this aggregate ledger.  Run execution events
-- remain the run-wide trace; this ledger is the frame-local replay source.

ALTER TABLE public.company_event_schema_registry
    DROP CONSTRAINT company_event_schema_registry_kind_chk;

ALTER TABLE public.company_event_schema_registry
    ADD CONSTRAINT company_event_schema_registry_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'workflow_frame'
        ));

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
)
VALUES
    ('workflow_frame', 'workflow_frame_baseline.v1', 1,
        'company_replay_workflow_frame', 'baseline', NULL, NULL,
        'migration:20260809173000'),
    ('workflow_frame', 'workflow_frame_changed.v1', 1,
        'company_replay_workflow_frame', 'baseline', NULL, NULL,
        'migration:20260809173000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

ALTER TABLE public.company_event_stream_anchors
    DROP CONSTRAINT company_event_stream_anchors_kind_chk;
ALTER TABLE public.company_event_stream_anchors
    ADD CONSTRAINT company_event_stream_anchors_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'workflow_frame'
        ));

-- Extend the external-head mapping in the same migration that introduces the
-- frame ledger.  The source migration is also updated for fresh installs;
-- this replacement is required for databases that already applied it.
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
        WHEN 'task_state' THEN event_table := 'company_task_state_events'; aggregate_column := 'task_id';
        WHEN 'task_metadata' THEN event_table := 'company_task_metadata_events'; aggregate_column := 'task_id';
        WHEN 'goal' THEN event_table := 'company_goal_events'; aggregate_column := 'goal_id';
        WHEN 'project' THEN event_table := 'company_project_events'; aggregate_column := 'project_id';
        WHEN 'agent' THEN event_table := 'company_agent_events'; aggregate_column := 'agent_id';
        WHEN 'memory_entry' THEN event_table := 'company_memory_entry_events'; aggregate_column := 'memory_id';
        WHEN 'memory_edge' THEN event_table := 'company_memory_edge_events'; aggregate_column := 'edge_id';
        WHEN 'company' THEN event_table := 'company_configuration_events'; aggregate_column := 'company_id';
        WHEN 'run' THEN event_table := 'company_run_lifecycle_events'; aggregate_column := 'run_id';
        WHEN 'task_run_snapshot' THEN event_table := 'company_task_run_snapshot_events'; aggregate_column := 'task_id';
        WHEN 'run_wait_condition' THEN event_table := 'company_wait_condition_events'; aggregate_column := 'run_id';
        WHEN 'workflow_frame' THEN event_table := 'company_workflow_frame_events'; aggregate_column := 'frame_id';
        ELSE
            RAISE EXCEPTION 'unsupported event-stream aggregate kind %', p_aggregate_kind
                USING ERRCODE = 'check_violation';
    END CASE;
    FOR event_row IN EXECUTE format(
        'SELECT event.id AS event_id,
                event.aggregate_version AS aggregate_version,
                to_jsonb(event) AS event_json
           FROM public.%I AS event
          WHERE event.company_id = $1 AND event.%I = $2
          ORDER BY event.aggregate_version',
        event_table, aggregate_column
    ) USING p_company_id, p_aggregate_id LOOP
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'event-stream version gap for %/%: expected %, found %',
                p_aggregate_kind, p_aggregate_id, expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        frame := jsonb_build_array(
            'company_os.event_stream_head.v1', p_aggregate_kind,
            p_aggregate_id::TEXT, head_hash, event_row.event_json
        );
        head_hash := encode(sha256(convert_to(frame::TEXT, 'UTF8')), 'hex');
        source_event_id := event_row.event_id;
        aggregate_version := event_row.aggregate_version;
        event_count := event_count + 1;
        expected_version := expected_version + 1;
    END LOOP;
    IF event_count = 0 THEN
        RAISE EXCEPTION 'event-stream history not found for %/%', p_aggregate_kind, p_aggregate_id
            USING ERRCODE = 'no_data_found';
    END IF;
    RETURN jsonb_build_object(
        'schema', 'company_os.event_stream_head.v1', 'company_id', p_company_id,
        'aggregate_kind', p_aggregate_kind, 'aggregate_id', p_aggregate_id,
        'aggregate_version', aggregate_version, 'event_count', event_count,
        'source_event_id', source_event_id, 'head_hash', head_hash
    );
END
$$;

-- Workflow definition metadata is immutable during normal operation, but
-- tenant erasure is the explicit physical-retention boundary.  Cascade-safe
-- guards keep that boundary usable without opening an UPDATE/DELETE lane.
CREATE OR REPLACE FUNCTION public.company_workflow_definition_identity_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'workflow definitions are not deletable; archive instead'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.slug IS DISTINCT FROM OLD.slug
       OR NEW.created_at IS DISTINCT FROM OLD.created_at
       OR NEW.created_by IS DISTINCT FROM OLD.created_by THEN
        RAISE EXCEPTION 'workflow definition identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    IF OLD.archived_at IS NOT NULL THEN
        RAISE EXCEPTION 'archived workflow definitions are immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.archived_at IS NULL OR NEW.archived_by IS NULL THEN
        RAISE EXCEPTION 'the only workflow definition transition is active to archived'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_workflow_registry_immutable_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION '% is append-only', TG_TABLE_NAME
        USING ERRCODE = 'check_violation';
END
$$;

-- The original checkpoint guard predates the event-sourced frame lane and
-- treated every DELETE as a caller mutation.  Permit only the same explicit
-- company cascade used by the other immutable ledgers.
CREATE OR REPLACE FUNCTION public.company_workflow_frame_checkpoints_append_only()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'workflow frame checkpoint bindings are append-only'
        USING ERRCODE = 'check_violation';
END
$$;

-- The compatibility migration predates the workflow-frame aggregate.  Replace
-- its admin registration body here so future decoder versions can use the same
-- append-only contract without relying on a special-case writer.
CREATE OR REPLACE FUNCTION public.company_register_event_schema(
    p_aggregate_kind TEXT,
    p_event_type TEXT,
    p_schema_version INTEGER,
    p_decoder_ref TEXT,
    p_compatibility_mode TEXT,
    p_predecessor_schema_version INTEGER,
    p_upcaster_ref TEXT,
    p_migration_ref TEXT
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing RECORD;
    normalized_event_type TEXT := btrim(p_event_type);
    normalized_event_family TEXT := regexp_replace(btrim(p_event_type), E'\\.v[0-9]+$', '');
    normalized_decoder_ref TEXT := btrim(p_decoder_ref);
    normalized_mode TEXT := lower(btrim(p_compatibility_mode));
    normalized_upcaster_ref TEXT := NULLIF(btrim(p_upcaster_ref), '');
    normalized_migration_ref TEXT := btrim(p_migration_ref);
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'registering event schemas requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_schema_version IS NULL OR p_schema_version <= 0
       OR COALESCE(normalized_event_type, '') = '' OR char_length(normalized_event_type) > 256
       OR COALESCE(normalized_decoder_ref, '') = '' OR char_length(normalized_decoder_ref) > 512
       OR COALESCE(normalized_migration_ref, '') = '' OR char_length(normalized_migration_ref) > 512 THEN
        RAISE EXCEPTION 'event schema identity or migration reference is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_aggregate_kind IS NULL OR p_aggregate_kind NOT IN (
        'task_state', 'task_metadata', 'goal', 'project', 'agent',
        'memory_entry', 'memory_edge', 'company', 'run',
        'task_run_snapshot', 'run_wait_condition', 'workflow_frame'
    ) THEN
        RAISE EXCEPTION 'unsupported immutable event aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF normalized_mode IS NULL OR normalized_mode NOT IN ('baseline', 'compatible', 'upcast', 'breaking') THEN
        RAISE EXCEPTION 'unsupported event schema compatibility mode %', p_compatibility_mode
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT schema.* INTO existing
      FROM public.company_event_schema_registry AS schema
     WHERE schema.aggregate_kind = p_aggregate_kind
       AND schema.event_type = normalized_event_type
       AND schema.schema_version = p_schema_version;
    IF FOUND THEN
        IF existing.decoder_ref IS DISTINCT FROM normalized_decoder_ref
           OR existing.compatibility_mode IS DISTINCT FROM normalized_mode
           OR existing.predecessor_schema_version IS DISTINCT FROM p_predecessor_schema_version
           OR existing.upcaster_ref IS DISTINCT FROM normalized_upcaster_ref
           OR existing.migration_ref IS DISTINCT FROM normalized_migration_ref THEN
            RAISE EXCEPTION 'event schema identity is already bound to different compatibility evidence'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN jsonb_build_object(
            'aggregate_kind', existing.aggregate_kind, 'event_type', existing.event_type,
            'schema_version', existing.schema_version, 'decoder_ref', existing.decoder_ref,
            'compatibility_mode', existing.compatibility_mode,
            'predecessor_schema_version', existing.predecessor_schema_version,
            'upcaster_ref', existing.upcaster_ref, 'migration_ref', existing.migration_ref,
            'idempotent', TRUE
        );
    END IF;
    IF p_schema_version = 1 THEN
        IF normalized_mode <> 'baseline'
           OR p_predecessor_schema_version IS NOT NULL
           OR normalized_upcaster_ref IS NOT NULL THEN
            RAISE EXCEPTION 'schema version 1 must be a baseline without predecessor or upcaster'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        IF normalized_mode = 'baseline'
           OR p_predecessor_schema_version IS NULL
           OR p_predecessor_schema_version >= p_schema_version THEN
            RAISE EXCEPTION 'schema versions after v1 require an older predecessor and non-baseline mode'
                USING ERRCODE = 'check_violation';
        END IF;
        IF NOT EXISTS (
            SELECT 1 FROM public.company_event_schema_registry AS predecessor
             WHERE predecessor.aggregate_kind = p_aggregate_kind
               AND regexp_replace(predecessor.event_type, E'\\.v[0-9]+$', '') = normalized_event_family
               AND predecessor.schema_version = p_predecessor_schema_version
        ) THEN
            RAISE EXCEPTION 'event schema predecessor %/% v% is not registered',
                p_aggregate_kind, normalized_event_type, p_predecessor_schema_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF normalized_mode = 'upcast' AND normalized_upcaster_ref IS NULL THEN
            RAISE EXCEPTION 'upcast schema versions require an upcaster reference'
                USING ERRCODE = 'check_violation';
        END IF;
        IF normalized_mode <> 'upcast' AND normalized_upcaster_ref IS NOT NULL THEN
            RAISE EXCEPTION 'only upcast schema versions may declare an upcaster reference'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    INSERT INTO public.company_event_schema_registry(
        aggregate_kind, event_type, schema_version, decoder_ref,
        compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
    ) VALUES (
        p_aggregate_kind, normalized_event_type, p_schema_version::SMALLINT,
        normalized_decoder_ref, normalized_mode, p_predecessor_schema_version::SMALLINT,
        normalized_upcaster_ref, normalized_migration_ref
    );
    RETURN jsonb_build_object(
        'aggregate_kind', p_aggregate_kind, 'event_type', normalized_event_type,
        'schema_version', p_schema_version, 'decoder_ref', normalized_decoder_ref,
        'compatibility_mode', normalized_mode,
        'predecessor_schema_version', p_predecessor_schema_version,
        'upcaster_ref', normalized_upcaster_ref, 'migration_ref', normalized_migration_ref,
        'idempotent', FALSE
    );
END
$$;

CREATE TABLE public.company_workflow_frame_events (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    frame_id            UUID NOT NULL,
    aggregate_version   BIGINT NOT NULL CHECK (aggregate_version > 0),
    event_type          TEXT NOT NULL,
    schema_version      SMALLINT NOT NULL DEFAULT 1 CHECK (schema_version = 1),
    from_status         TEXT,
    to_status           TEXT,
    snapshot            JSONB,
    actor               TEXT NOT NULL CHECK (char_length(btrim(actor)) BETWEEN 1 AND 256),
    reason              TEXT,
    source_revision     TEXT,
    causation_id        UUID,
    correlation_id      UUID,
    idempotency_key     TEXT,
    created_at          TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_workflow_frame_events_type_chk
        CHECK (event_type IN ('workflow_frame_baseline.v1', 'workflow_frame_changed.v1')),
    CONSTRAINT company_workflow_frame_events_snapshot_chk
        CHECK (
            snapshot IS NOT NULL
            AND jsonb_typeof(snapshot) = 'object'
            AND snapshot ? 'id'
            AND snapshot ? 'company_id'
            AND snapshot->>'status' = to_status
        ),
    CONSTRAINT company_workflow_frame_events_shape_chk
        CHECK (
            (event_type = 'workflow_frame_baseline.v1'
                AND aggregate_version = 1
                AND from_status IS NULL
                AND to_status IS NOT NULL)
            OR
            (event_type = 'workflow_frame_changed.v1'
                AND aggregate_version > 1
                AND from_status IS NOT NULL
                AND to_status IS NOT NULL)
        ),
    CONSTRAINT company_workflow_frame_events_status_chk
        CHECK (
            from_status IS NULL OR char_length(btrim(from_status)) BETWEEN 1 AND 64
        ),
    CONSTRAINT company_workflow_frame_events_to_status_chk
        CHECK (char_length(btrim(to_status)) BETWEEN 1 AND 64),
    CONSTRAINT company_workflow_frame_events_idempotency_chk
        CHECK (
            idempotency_key IS NULL
            OR (char_length(btrim(idempotency_key)) BETWEEN 1 AND 512)
        ),
    CONSTRAINT company_workflow_frame_events_version_uq
        UNIQUE (company_id, frame_id, aggregate_version)
);

CREATE UNIQUE INDEX company_workflow_frame_events_idempotency_uq
    ON public.company_workflow_frame_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;
CREATE INDEX company_workflow_frame_events_replay_idx
    ON public.company_workflow_frame_events(company_id, frame_id, aggregate_version);

-- Existing rows are the honest migration-boundary baseline.  No pre-migration
-- frame history is invented.
INSERT INTO public.company_workflow_frame_events(
    company_id, frame_id, aggregate_version, event_type, schema_version,
    from_status, to_status, snapshot, actor, reason, source_revision
)
SELECT frame.company_id,
       frame.id,
       1,
       'workflow_frame_baseline.v1',
       1,
       NULL,
       frame.status,
       to_jsonb(frame),
       'migration:20260809173000',
       'migration boundary baseline',
       '20260809173000'
  FROM public.company_workflow_frames AS frame;

CREATE OR REPLACE FUNCTION public.company_workflow_frame_events_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'workflow frame event history is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_workflow_frame_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_workflow_frame_events
    FOR EACH ROW EXECUTE FUNCTION public.company_workflow_frame_events_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_workflow_frame_identity_before_update()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF ROW(
        NEW.id, NEW.company_id, NEW.workflow_run_id, NEW.workflow_task_id,
        NEW.workflow_definition_id, NEW.workflow_definition_version_id,
        NEW.definition_version, NEW.definition_hash, NEW.node_id,
        NEW.node_kind, NEW.node_order, NEW.attempt, NEW.parent_frame_id,
        NEW.iteration_index, NEW.composition_child_index, NEW.isolation_key,
        NEW.created_at
    ) IS DISTINCT FROM ROW(
        OLD.id, OLD.company_id, OLD.workflow_run_id, OLD.workflow_task_id,
        OLD.workflow_definition_id, OLD.workflow_definition_version_id,
        OLD.definition_version, OLD.definition_hash, OLD.node_id,
        OLD.node_kind, OLD.node_order, OLD.attempt, OLD.parent_frame_id,
        OLD.iteration_index, OLD.composition_child_index, OLD.isolation_key,
        OLD.created_at
    ) THEN
        RAISE EXCEPTION 'workflow frame identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS company_workflow_frames_identity_before_update
    ON public.company_workflow_frames;
CREATE TRIGGER company_workflow_frames_identity_before_update
    BEFORE UPDATE ON public.company_workflow_frames
    FOR EACH ROW EXECUTE FUNCTION public.company_workflow_frame_identity_before_update();

CREATE OR REPLACE FUNCTION public.company_workflow_frame_event_after_insert()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('workflow_frame') THEN
        RETURN NEW;
    END IF;
    IF EXISTS (
        SELECT 1 FROM public.company_workflow_frame_events
         WHERE company_id = NEW.company_id AND frame_id = NEW.id
    ) THEN
        RAISE EXCEPTION 'workflow frame already has canonical history'
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_workflow_frame_events(
        company_id, frame_id, aggregate_version, event_type, schema_version,
        from_status, to_status, snapshot, actor, reason, source_revision,
        causation_id, correlation_id, idempotency_key
    ) VALUES (
        NEW.company_id,
        NEW.id,
        1,
        'workflow_frame_baseline.v1',
        1,
        NULL,
        NEW.status,
        to_jsonb(NEW),
        COALESCE(NULLIF(current_setting('hsm.workflow_frame_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.workflow_frame_event_reason', true), ''),
        NULLIF(current_setting('hsm.workflow_frame_event_source_revision', true), ''),
        NULLIF(current_setting('hsm.event_causation_id', true), '')::UUID,
        NULLIF(current_setting('hsm.event_correlation_id', true), '')::UUID,
        NULLIF(btrim(current_setting('hsm.event_idempotency_key', true)), '')
    );
    RETURN NEW;
END
$$;

CREATE TRIGGER company_workflow_frames_event_after_insert
    AFTER INSERT ON public.company_workflow_frames
    FOR EACH ROW EXECUTE FUNCTION public.company_workflow_frame_event_after_insert();

CREATE OR REPLACE FUNCTION public.company_workflow_frame_event_after_update()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    previous_event RECORD;
    old_snapshot JSONB := to_jsonb(OLD);
    new_snapshot JSONB := to_jsonb(NEW);
BEGIN
    IF public.company_projection_rebuild_authorized('workflow_frame') THEN
        RETURN NEW;
    END IF;
    IF new_snapshot IS NOT DISTINCT FROM old_snapshot THEN
        RETURN NEW;
    END IF;

    SELECT event.aggregate_version, event.event_type, event.snapshot,
           event.to_status
      INTO previous_event
      FROM public.company_workflow_frame_events AS event
     WHERE event.company_id = OLD.company_id
       AND event.frame_id = OLD.id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'workflow frame history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM old_snapshot
       OR previous_event.to_status IS DISTINCT FROM OLD.status THEN
        RAISE EXCEPTION 'workflow frame projection drifted before transition'
            USING ERRCODE = 'check_violation';
    END IF;

    INSERT INTO public.company_workflow_frame_events(
        company_id, frame_id, aggregate_version, event_type, schema_version,
        from_status, to_status, snapshot, actor, reason, source_revision,
        causation_id, correlation_id, idempotency_key
    ) VALUES (
        NEW.company_id,
        NEW.id,
        previous_event.aggregate_version + 1,
        'workflow_frame_changed.v1',
        1,
        OLD.status,
        NEW.status,
        new_snapshot,
        COALESCE(NULLIF(current_setting('hsm.workflow_frame_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.workflow_frame_event_reason', true), ''),
        NULLIF(current_setting('hsm.workflow_frame_event_source_revision', true), ''),
        NULLIF(current_setting('hsm.event_causation_id', true), '')::UUID,
        NULLIF(current_setting('hsm.event_correlation_id', true), '')::UUID,
        NULLIF(btrim(current_setting('hsm.event_idempotency_key', true)), '')
    );
    RETURN NEW;
END
$$;

CREATE TRIGGER company_workflow_frames_event_after_update
    AFTER UPDATE ON public.company_workflow_frames
    FOR EACH ROW EXECUTE FUNCTION public.company_workflow_frame_event_after_update();

-- Company erasure is the physical-retention boundary.  A frame projection is
-- otherwise function-owned; the explicit cascade is the only delete allowed.
CREATE OR REPLACE FUNCTION public.company_workflow_frames_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE'
       AND (NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id)
            OR public.company_projection_rebuild_authorized('workflow_frame')) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'workflow frames are function-owned and not directly mutable'
        USING ERRCODE = 'insufficient_privilege';
END
$$;

-- Deterministic frame replay.  Snapshots make the cache disposable while the
-- status predecessor check detects gaps and forged projection history.
CREATE OR REPLACE FUNCTION public.company_replay_workflow_frame(
    p_company_id UUID,
    p_frame_id UUID
) RETURNS TABLE(
    snapshot JSONB,
    status TEXT,
    aggregate_version BIGINT,
    deleted BOOLEAN
)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event RECORD;
    expected_version BIGINT := 1;
    current_snapshot JSONB;
    current_status TEXT;
    current_deleted BOOLEAN := FALSE;
BEGIN
    FOR event IN
        SELECT *
          FROM public.company_workflow_frame_events
         WHERE company_id = p_company_id AND frame_id = p_frame_id
         ORDER BY aggregate_version ASC
    LOOP
        IF event.aggregate_version <> expected_version THEN
            RAISE EXCEPTION 'workflow frame history has a version gap at %, expected %',
                event.aggregate_version, expected_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF event.snapshot->>'id' IS DISTINCT FROM p_frame_id::TEXT
           OR event.snapshot->>'company_id' IS DISTINCT FROM p_company_id::TEXT THEN
            RAISE EXCEPTION 'workflow frame event identity does not match its aggregate'
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event.event_type IS DISTINCT FROM 'workflow_frame_baseline.v1'
               OR event.from_status IS NOT NULL
               OR event.to_status IS NULL THEN
                RAISE EXCEPTION 'workflow frame history must begin with a baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
        ELSE
            IF event.event_type IS DISTINCT FROM 'workflow_frame_changed.v1'
               OR current_deleted
               OR event.from_status IS DISTINCT FROM current_status THEN
                RAISE EXCEPTION 'workflow frame transition predecessor is invalid'
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        IF event.snapshot->>'status' IS DISTINCT FROM event.to_status THEN
            RAISE EXCEPTION 'workflow frame event snapshot/status mismatch'
                USING ERRCODE = 'check_violation';
        END IF;
        current_snapshot := event.snapshot;
        current_status := event.to_status;
        current_deleted := FALSE;
        expected_version := expected_version + 1;
    END LOOP;

    IF expected_version = 1 THEN
        RAISE EXCEPTION 'workflow frame has no canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := current_snapshot;
    status := current_status;
    aggregate_version := expected_version - 1;
    deleted := current_deleted;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_workflow_frame_projection_drift(
    p_company_id UUID
) RETURNS TABLE(
    frame_id UUID,
    issue TEXT,
    replay_status TEXT,
    projection_status TEXT
)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_frame_id UUID;
    replay_row RECORD;
    projection_row RECORD;
BEGIN
    FOR v_frame_id IN
        SELECT DISTINCT event.frame_id
          FROM public.company_workflow_frame_events AS event
         WHERE event.company_id = p_company_id
         ORDER BY event.frame_id
    LOOP
        SELECT replay.snapshot, replay.status, replay.aggregate_version, replay.deleted
          INTO replay_row
          FROM public.company_replay_workflow_frame(p_company_id, v_frame_id) AS replay;
        SELECT frame.status, to_jsonb(frame) AS snapshot
          INTO projection_row
          FROM public.company_workflow_frames AS frame
         WHERE frame.company_id = p_company_id AND frame.id = v_frame_id;
        IF NOT FOUND THEN
            frame_id := v_frame_id;
            issue := 'projection_missing';
            replay_status := replay_row.status;
            projection_status := NULL;
        ELSIF projection_row.snapshot IS DISTINCT FROM replay_row.snapshot THEN
            frame_id := v_frame_id;
            issue := 'projection_mismatch';
            replay_status := replay_row.status;
            projection_status := projection_row.status;
        ELSE
            frame_id := v_frame_id;
            issue := 'clean';
            replay_status := replay_row.status;
            projection_status := projection_row.status;
        END IF;
        RETURN NEXT;
    END LOOP;

    FOR v_frame_id IN
        SELECT frame.id
          FROM public.company_workflow_frames AS frame
         WHERE frame.company_id = p_company_id
           AND NOT EXISTS (
               SELECT 1 FROM public.company_workflow_frame_events AS event
                WHERE event.company_id = frame.company_id AND event.frame_id = frame.id
           )
         ORDER BY frame.id
    LOOP
        frame_id := v_frame_id;
        issue := 'history_missing';
        replay_status := NULL;
        SELECT frame.status INTO projection_status
          FROM public.company_workflow_frames AS frame
         WHERE frame.company_id = p_company_id AND frame.id = v_frame_id;
        RETURN NEXT;
    END LOOP;
END
$$;

-- A frame-local replay cache is separate from terminal rewind evidence: the
-- former accelerates reads, while the latter binds an immutable artifact.
CREATE TABLE public.company_workflow_frame_replay_checkpoints (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    frame_id            UUID NOT NULL,
    aggregate_version   BIGINT NOT NULL CHECK (aggregate_version > 0),
    source_event_id     UUID NOT NULL,
    snapshot            JSONB NOT NULL CHECK (jsonb_typeof(snapshot) = 'object'),
    request_id          UUID NOT NULL,
    created_by          TEXT NOT NULL CHECK (char_length(btrim(created_by)) BETWEEN 1 AND 200),
    created_at          TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (company_id, frame_id, aggregate_version),
    UNIQUE (company_id, frame_id, request_id)
);

CREATE INDEX company_workflow_frame_replay_checkpoints_latest_idx
    ON public.company_workflow_frame_replay_checkpoints(company_id, frame_id, aggregate_version DESC);

CREATE OR REPLACE FUNCTION public.company_workflow_frame_replay_checkpoint_forward_only()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    previous_version BIGINT;
BEGIN
    PERFORM pg_advisory_xact_lock(hashtext(NEW.company_id::TEXT), hashtext('workflow_frame:' || NEW.frame_id::TEXT));
    SELECT checkpoint.aggregate_version INTO previous_version
      FROM public.company_workflow_frame_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = NEW.company_id AND checkpoint.frame_id = NEW.frame_id
     ORDER BY checkpoint.aggregate_version DESC LIMIT 1;
    IF previous_version IS NOT NULL AND NEW.aggregate_version < previous_version THEN
        RAISE EXCEPTION 'workflow frame replay checkpoint would move backwards'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER company_workflow_frame_replay_checkpoint_forward_only
    BEFORE INSERT ON public.company_workflow_frame_replay_checkpoints
    FOR EACH ROW EXECUTE FUNCTION public.company_workflow_frame_replay_checkpoint_forward_only();

CREATE OR REPLACE FUNCTION public.company_workflow_frame_replay_checkpoint_no_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'workflow frame replay checkpoints are append-only'
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_workflow_frame_replay_checkpoint_append_only
    BEFORE UPDATE OR DELETE ON public.company_workflow_frame_replay_checkpoints
    FOR EACH ROW EXECUTE FUNCTION public.company_workflow_frame_replay_checkpoint_no_mutation();

CREATE OR REPLACE FUNCTION public.company_current_workflow_frame_replay_checkpoint(
    p_company_id UUID,
    p_frame_id UUID
) RETURNS TABLE(
    checkpoint_id UUID,
    snapshot JSONB,
    aggregate_version BIGINT,
    source_event_id UUID
)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    checkpoint RECORD;
    head_version BIGINT;
    head_event_id UUID;
BEGIN
    SELECT * INTO checkpoint
      FROM public.company_workflow_frame_replay_checkpoints
     WHERE company_id = p_company_id AND frame_id = p_frame_id
     ORDER BY aggregate_version DESC LIMIT 1;
    IF NOT FOUND THEN RETURN; END IF;
    SELECT event.aggregate_version, event.id INTO head_version, head_event_id
      FROM public.company_workflow_frame_events AS event
     WHERE event.company_id = p_company_id AND event.frame_id = p_frame_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF checkpoint.aggregate_version IS DISTINCT FROM head_version
       OR checkpoint.source_event_id IS DISTINCT FROM head_event_id THEN
        RETURN;
    END IF;
    checkpoint_id := checkpoint.id;
    snapshot := checkpoint.snapshot;
    aggregate_version := checkpoint.aggregate_version;
    source_event_id := checkpoint.source_event_id;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_record_workflow_frame_replay_checkpoint(
    p_company_id UUID,
    p_frame_id UUID,
    p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing RECORD;
    replay_row RECORD;
    source_event_id UUID;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'recording workflow frame replay checkpoints requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'workflow frame checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(hashtext(p_company_id::TEXT), hashtext('workflow_frame:' || p_frame_id::TEXT));
    SELECT checkpoint.* INTO existing
      FROM public.company_workflow_frame_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id AND checkpoint.frame_id = p_frame_id
       AND checkpoint.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object('checkpoint_id',existing.id,'aggregate_version',existing.aggregate_version,
                                  'snapshot',existing.snapshot,'idempotent',TRUE);
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_workflow_frame(p_company_id, p_frame_id) AS replay;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'cannot checkpoint workflow frame without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    SELECT event.id INTO source_event_id
      FROM public.company_workflow_frame_events AS event
     WHERE event.company_id = p_company_id AND event.frame_id = p_frame_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    INSERT INTO public.company_workflow_frame_replay_checkpoints(
        company_id, frame_id, aggregate_version, source_event_id,
        snapshot, request_id, created_by
    ) VALUES (
        p_company_id, p_frame_id, replay_row.aggregate_version, source_event_id,
        replay_row.snapshot, p_request_id, session_user
    ) ON CONFLICT DO NOTHING;
    SELECT checkpoint.* INTO existing
      FROM public.company_workflow_frame_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id AND checkpoint.frame_id = p_frame_id
       AND checkpoint.request_id = p_request_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'workflow frame checkpoint request was lost to a conflicting append'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN jsonb_build_object('checkpoint_id',existing.id,'aggregate_version',existing.aggregate_version,
                              'snapshot',existing.snapshot,'idempotent',FALSE);
END
$$;

CREATE TABLE public.company_workflow_frame_projection_repair_receipts (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    frame_id            UUID NOT NULL,
    aggregate_version   BIGINT NOT NULL CHECK (aggregate_version > 0),
    source_event_id     UUID NOT NULL,
    request_id          UUID NOT NULL,
    result              JSONB NOT NULL CHECK (jsonb_typeof(result) = 'object'),
    created_by          TEXT NOT NULL CHECK (char_length(btrim(created_by)) BETWEEN 1 AND 200),
    created_at          TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (company_id, frame_id, request_id)
);

CREATE OR REPLACE FUNCTION public.company_workflow_frame_projection_repair_no_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'workflow frame projection repair receipts are append-only'
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_workflow_frame_projection_repair_append_only
    BEFORE UPDATE OR DELETE ON public.company_workflow_frame_projection_repair_receipts
    FOR EACH ROW EXECUTE FUNCTION public.company_workflow_frame_projection_repair_no_mutation();

CREATE OR REPLACE FUNCTION public.company_rebuild_workflow_frame(
    p_company_id UUID,
    p_frame_id UUID,
    p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing RECORD;
    replay_row RECORD;
    restored public.company_workflow_frames%ROWTYPE;
    source_event_id UUID;
    result JSONB;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'workflow frame projection repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'workflow frame repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(hashtext(p_company_id::TEXT), hashtext('workflow_frame:' || p_frame_id::TEXT));
    SELECT receipt.* INTO existing
      FROM public.company_workflow_frame_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id AND receipt.frame_id = p_frame_id
       AND receipt.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object('receipt_id',existing.id,'result',existing.result,'idempotent',TRUE);
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_workflow_frame(p_company_id, p_frame_id) AS replay;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'cannot repair workflow frame without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    IF replay_row.deleted OR replay_row.snapshot IS NULL THEN
        RAISE EXCEPTION 'workflow frame tombstones are not a projection-recreation path'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT * INTO restored
      FROM jsonb_populate_record(NULL::public.company_workflow_frames, replay_row.snapshot);
    PERFORM set_config('hsm.projection_rebuild_kind', 'workflow_frame', TRUE);
    UPDATE public.company_workflow_frames AS frame
       SET status = restored.status,
           start_event_seq = restored.start_event_seq,
           end_event_seq = restored.end_event_seq,
           input_digest = restored.input_digest,
           output_digest = restored.output_digest,
           output_refs = restored.output_refs,
           node_task_id = restored.node_task_id,
           node_run_id = restored.node_run_id,
           wait_condition_id = restored.wait_condition_id,
           approval_request_id = restored.approval_request_id,
           producer_actor = restored.producer_actor,
           reviewer_actor = restored.reviewer_actor,
           executor_evidence = restored.executor_evidence,
           started_at = restored.started_at,
           finished_at = restored.finished_at
     WHERE frame.company_id = p_company_id AND frame.id = p_frame_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'workflow frame projection is missing and cannot be recreated safely'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT event.id INTO source_event_id
      FROM public.company_workflow_frame_events AS event
     WHERE event.company_id = p_company_id AND event.frame_id = p_frame_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    result := jsonb_build_object('repaired',TRUE,'aggregate_version',replay_row.aggregate_version,
                                 'source_event_id',source_event_id);
    INSERT INTO public.company_workflow_frame_projection_repair_receipts(
        company_id,frame_id,aggregate_version,source_event_id,request_id,result,created_by
    ) VALUES (p_company_id,p_frame_id,replay_row.aggregate_version,source_event_id,
              p_request_id,result,session_user);
    SELECT receipt.* INTO existing
      FROM public.company_workflow_frame_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id AND receipt.frame_id = p_frame_id
       AND receipt.request_id = p_request_id;
    RETURN jsonb_build_object('receipt_id',existing.id,'result',existing.result,'idempotent',FALSE);
END
$$;

-- A frame-targeted rewind is not complete until a successor frame/run is
-- explicitly bound.  This ledger records that lineage without pretending that
-- the database can restore a workspace or schedule the successor itself.
CREATE TABLE public.company_workflow_frame_successor_lineage (
    id                         UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id                 UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    source_frame_id            UUID NOT NULL,
    source_workflow_run_id     UUID NOT NULL,
    source_checkpoint_id       UUID NOT NULL,
    successor_frame_id         UUID NOT NULL,
    successor_workflow_run_id  UUID NOT NULL,
    source_end_event_seq       BIGINT NOT NULL CHECK (source_end_event_seq > 0),
    successor_start_event_seq  BIGINT NOT NULL CHECK (successor_start_event_seq > 0),
    lineage_digest              TEXT NOT NULL CHECK (lineage_digest ~ '^sha256:[0-9a-f]{64}$'),
    created_by                  TEXT NOT NULL CHECK (char_length(btrim(created_by)) BETWEEN 1 AND 256),
    created_at                  TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_workflow_frame_successor_source_fk
        FOREIGN KEY (company_id, source_frame_id)
        REFERENCES public.company_workflow_frames(company_id, id),
    CONSTRAINT company_workflow_frame_successor_target_fk
        FOREIGN KEY (company_id, successor_frame_id)
        REFERENCES public.company_workflow_frames(company_id, id),
    CONSTRAINT company_workflow_frame_successor_source_run_fk
        FOREIGN KEY (company_id, source_workflow_run_id)
        REFERENCES public.agent_runs_stored(company_id, id),
    CONSTRAINT company_workflow_frame_successor_target_run_fk
        FOREIGN KEY (company_id, successor_workflow_run_id)
        REFERENCES public.agent_runs_stored(company_id, id),
    CONSTRAINT company_workflow_frame_successor_distinct_runs_chk
        CHECK (source_workflow_run_id <> successor_workflow_run_id),
    UNIQUE (company_id, source_frame_id),
    UNIQUE (company_id, successor_frame_id)
);

CREATE OR REPLACE FUNCTION public.company_workflow_frame_successor_lineage_no_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'workflow frame successor lineage is append-only'
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_workflow_frame_successor_lineage_append_only
    BEFORE UPDATE OR DELETE ON public.company_workflow_frame_successor_lineage
    FOR EACH ROW EXECUTE FUNCTION public.company_workflow_frame_successor_lineage_no_mutation();

CREATE OR REPLACE FUNCTION public.company_workflow_frame_bind_successor(
    p_company_id UUID,
    p_source_frame_id UUID,
    p_successor_frame_id UUID,
    p_source_checkpoint_id UUID,
    p_source_end_event_seq BIGINT,
    p_successor_start_event_seq BIGINT,
    p_created_by TEXT
) RETURNS JSONB
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    source public.company_workflow_frames%ROWTYPE;
    successor public.company_workflow_frames%ROWTYPE;
    existing public.company_workflow_frame_successor_lineage%ROWTYPE;
    checkpoint public.company_workflow_frame_checkpoints%ROWTYPE;
    source_replay RECORD;
    successor_replay RECORD;
    digest TEXT;
    preimage JSONB;
BEGIN
    IF p_company_id IS DISTINCT FROM app_current_company_id() THEN
        RAISE EXCEPTION 'workflow frame successor tenant context mismatch'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF char_length(btrim(COALESCE(p_created_by, ''))) NOT BETWEEN 1 AND 256 THEN
        RAISE EXCEPTION 'workflow frame successor actor is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT * INTO source
      FROM public.company_workflow_frames
     WHERE company_id = p_company_id AND id = p_source_frame_id
     FOR SHARE;
    IF NOT FOUND OR source.status NOT IN ('succeeded','failed','cancelled','skipped','interrupted')
       OR source.end_event_seq IS NULL OR source.end_event_seq IS DISTINCT FROM p_source_end_event_seq THEN
        RAISE EXCEPTION 'source workflow frame is not a terminal exact checkpoint'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT * INTO checkpoint
      FROM public.company_workflow_frame_checkpoints
     WHERE company_id = p_company_id AND frame_id = p_source_frame_id
       AND id = p_source_checkpoint_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'source workflow frame checkpoint binding is missing'
            USING ERRCODE = 'check_violation';
    END IF;
    IF checkpoint.definition_hash IS DISTINCT FROM source.definition_hash
       OR checkpoint.input_digest IS DISTINCT FROM source.input_digest
       OR checkpoint.output_digest IS DISTINCT FROM source.output_digest THEN
        RAISE EXCEPTION 'source workflow frame checkpoint evidence drifted'
            USING ERRCODE = 'serialization_failure';
    END IF;
    SELECT replay.* INTO source_replay
      FROM public.company_replay_workflow_frame(p_company_id, p_source_frame_id) AS replay;
    IF NOT FOUND OR source_replay.snapshot IS DISTINCT FROM to_jsonb(source) THEN
        RAISE EXCEPTION 'source workflow frame projection is not at the canonical replay head'
            USING ERRCODE = 'serialization_failure';
    END IF;
    SELECT * INTO successor
      FROM public.company_workflow_frames
     WHERE company_id = p_company_id AND id = p_successor_frame_id
     FOR SHARE;
    IF NOT FOUND OR successor.workflow_run_id = source.workflow_run_id
       OR successor.node_id IS DISTINCT FROM source.node_id
       OR successor.node_kind IS DISTINCT FROM source.node_kind
       OR successor.definition_hash IS DISTINCT FROM source.definition_hash
       OR successor.attempt <= source.attempt
       OR successor.start_event_seq IS DISTINCT FROM p_successor_start_event_seq THEN
        RAISE EXCEPTION 'successor workflow frame does not carry exact cross-run lineage identity'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT replay.* INTO successor_replay
      FROM public.company_replay_workflow_frame(p_company_id, p_successor_frame_id) AS replay;
    IF NOT FOUND OR successor_replay.snapshot IS DISTINCT FROM to_jsonb(successor) THEN
        RAISE EXCEPTION 'successor workflow frame projection is not at the canonical replay head'
            USING ERRCODE = 'serialization_failure';
    END IF;
    preimage := jsonb_build_object(
        'schema','hsm.company_os.workflow_frame_successor_lineage.v1',
        'company_id',p_company_id,
        'source_frame_id',source.id,
        'source_workflow_run_id',source.workflow_run_id,
        'source_checkpoint_id',checkpoint.id,
        'source_end_event_seq',p_source_end_event_seq,
        'successor_frame_id',successor.id,
        'successor_workflow_run_id',successor.workflow_run_id,
        'successor_start_event_seq',p_successor_start_event_seq,
        'definition_hash',source.definition_hash
    );
    digest := 'sha256:' || encode(sha256(convert_to(preimage::TEXT, 'UTF8')), 'hex');
    SELECT * INTO existing
      FROM public.company_workflow_frame_successor_lineage
     WHERE company_id = p_company_id AND source_frame_id = p_source_frame_id;
    IF FOUND THEN
        IF existing.successor_frame_id IS DISTINCT FROM successor.id
           OR existing.lineage_digest IS DISTINCT FROM digest THEN
            RAISE EXCEPTION 'source workflow frame already has different successor lineage'
                USING ERRCODE = 'unique_violation';
        END IF;
        RETURN jsonb_build_object('created',FALSE,'lineage',to_jsonb(existing));
    END IF;
    INSERT INTO public.company_workflow_frame_successor_lineage(
        company_id,source_frame_id,source_workflow_run_id,source_checkpoint_id,
        successor_frame_id,successor_workflow_run_id,source_end_event_seq,
        successor_start_event_seq,lineage_digest,created_by
    ) VALUES (
        p_company_id,source.id,source.workflow_run_id,checkpoint.id,
        successor.id,successor.workflow_run_id,p_source_end_event_seq,
        p_successor_start_event_seq,digest,btrim(p_created_by)
    ) RETURNING * INTO existing;
    INSERT INTO public.governance_events(
        company_id,actor,action,subject_type,subject_id,payload,severity,origin
    ) VALUES (
        p_company_id,btrim(p_created_by),'workflow_frame_successor_bound',
        'workflow_frame',source.id::TEXT,
        preimage || jsonb_build_object('lineage_digest',digest), 'info','system'
    );
    RETURN jsonb_build_object('created',TRUE,'lineage',to_jsonb(existing));
END
$$;

REVOKE INSERT, UPDATE, DELETE ON public.company_workflow_frame_events FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_workflow_frame_replay_checkpoints FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_workflow_frame_projection_repair_receipts FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_workflow_frame_successor_lineage FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_workflow_frame(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_workflow_frame_projection_drift(UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_workflow_frame_replay_checkpoint(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_workflow_frame_replay_checkpoint(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_workflow_frame(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_workflow_frame_bind_successor(UUID, UUID, UUID, UUID, BIGINT, BIGINT, TEXT) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT SELECT ON public.company_workflow_frame_events,
            public.company_workflow_frame_replay_checkpoints,
            public.company_workflow_frame_projection_repair_receipts,
            public.company_workflow_frame_successor_lineage TO hsm_admin;
        GRANT EXECUTE ON FUNCTION public.company_rebuild_workflow_frame(UUID, UUID, UUID),
            public.company_record_workflow_frame_replay_checkpoint(UUID, UUID, UUID),
            public.company_workflow_frame_bind_successor(UUID, UUID, UUID, UUID, BIGINT, BIGINT, TEXT)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_workflow_frame_events,
            public.company_workflow_frame_replay_checkpoints,
            public.company_workflow_frame_projection_repair_receipts,
            public.company_workflow_frame_successor_lineage TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_replay_workflow_frame(UUID, UUID),
            public.company_workflow_frame_projection_drift(UUID),
            public.company_current_workflow_frame_replay_checkpoint(UUID, UUID)
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_workflow_frame_events,
            public.company_workflow_frame_replay_checkpoints,
            public.company_workflow_frame_projection_repair_receipts,
            public.company_workflow_frame_successor_lineage TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION public.company_replay_workflow_frame(UUID, UUID),
            public.company_workflow_frame_projection_drift(UUID),
            public.company_current_workflow_frame_replay_checkpoint(UUID, UUID)
            TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON TABLE public.company_workflow_frame_events IS
    'Append-only complete snapshots for workflow-frame replay; company_workflow_frames is the disposable projection.';
COMMENT ON TABLE public.company_workflow_frame_replay_checkpoints IS
    'Privileged append-only cache of a complete workflow-frame replay at the canonical head.';
COMMENT ON TABLE public.company_workflow_frame_successor_lineage IS
    'Append-only exact source-frame to successor-run/frame binding; workspace restore and scheduling remain broker/runtime responsibilities.';
