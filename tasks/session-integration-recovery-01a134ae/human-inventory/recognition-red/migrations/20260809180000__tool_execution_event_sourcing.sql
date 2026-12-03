-- Immutable lifecycle history for company_tool_executions.
--
-- The execution row is a hot operational projection because providers need to
-- claim and finish one execution.  It is not the source of truth: every
-- insert/update/delete appends a complete public lifecycle snapshot.  The
-- encrypted operand escrow is deliberately not copied into that ledger.  A
-- SHA-256 digest records presence/identity without creating another decryptable
-- secret store, so replay and repair can prove the escrow boundary without
-- exposing ciphertext or a bearer capability.

ALTER TABLE public.company_event_schema_registry
    DROP CONSTRAINT company_event_schema_registry_kind_chk;
ALTER TABLE public.company_event_schema_registry
    ADD CONSTRAINT company_event_schema_registry_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'workflow_frame',
            'run_fork', 'run_fork_branch', 'run_fork_branch_execution_intent',
            'active_model', 'tool_execution'
        ));

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
)
VALUES
    ('tool_execution', 'tool_execution_baseline.v1', 1,
        'company_replay_tool_execution', 'baseline', NULL, NULL,
        'migration:20260809180000'),
    ('tool_execution', 'tool_execution_changed.v1', 1,
        'company_replay_tool_execution', 'baseline', NULL, NULL,
        'migration:20260809180000'),
    ('tool_execution', 'tool_execution_deleted.v1', 1,
        'company_replay_tool_execution', 'baseline', NULL, NULL,
        'migration:20260809180000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

-- The external head exporter and replay-checkpoint caches are closed-world
-- registries too.  Extend them in the same migration as the new ledger.
ALTER TABLE public.company_event_stream_anchors
    DROP CONSTRAINT company_event_stream_anchors_kind_chk;
ALTER TABLE public.company_event_stream_anchors
    ADD CONSTRAINT company_event_stream_anchors_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'workflow_frame',
            'run_fork', 'run_fork_branch', 'run_fork_branch_execution_intent',
            'active_model', 'tool_execution'
        ));

ALTER TABLE public.company_aggregate_replay_checkpoints
    DROP CONSTRAINT company_aggregate_replay_checkpoints_kind_chk;
ALTER TABLE public.company_aggregate_replay_checkpoints
    ADD CONSTRAINT company_aggregate_replay_checkpoints_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'tool_execution'
        ));

ALTER TABLE public.company_projection_repair_receipts
    DROP CONSTRAINT company_projection_repair_receipts_kind_chk;
ALTER TABLE public.company_projection_repair_receipts
    ADD CONSTRAINT company_projection_repair_receipts_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'tool_execution'
        ));

CREATE OR REPLACE FUNCTION public.company_tool_execution_snapshot_from_values(
    p_id UUID,
    p_company_id UUID,
    p_tool_key TEXT,
    p_status TEXT,
    p_args JSONB,
    p_flow JSONB,
    p_result JSONB,
    p_error TEXT,
    p_resume_token TEXT,
    p_resumed_from UUID,
    p_created_at TIMESTAMPTZ,
    p_updated_at TIMESTAMPTZ,
    p_resume_claimed_by TEXT,
    p_resume_lease_expires_at TIMESTAMPTZ,
    p_resume_claim_generation BIGINT,
    p_encrypted_args TEXT,
    p_idempotency_key TEXT
) RETURNS JSONB
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_build_object(
        'id', p_id,
        'company_id', p_company_id,
        'tool_key', p_tool_key,
        'status', p_status,
        'args', COALESCE(p_args, '{}'::jsonb),
        'flow', COALESCE(p_flow, '{}'::jsonb),
        'result', p_result,
        'error', p_error,
        'resume_token', p_resume_token,
        'resumed_from', p_resumed_from,
        'created_at', p_created_at,
        'updated_at', p_updated_at,
        'resume_claimed_by', p_resume_claimed_by,
        'resume_lease_expires_at', p_resume_lease_expires_at,
        'resume_claim_generation', COALESCE(p_resume_claim_generation, 0),
        'encrypted_args_sha256', CASE
            WHEN p_encrypted_args IS NULL THEN NULL
            ELSE encode(sha256(convert_to(p_encrypted_args, 'UTF8')), 'hex')
        END,
        'idempotency_key', p_idempotency_key
    )
$$;

CREATE OR REPLACE FUNCTION public.company_tool_execution_current_snapshot(
    p_company_id UUID,
    p_execution_id UUID
) RETURNS JSONB
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_tool_execution_snapshot_from_values(
        execution.id,
        execution.company_id,
        execution.tool_key,
        execution.status,
        execution.args,
        execution.flow,
        execution.result,
        execution.error,
        execution.resume_token,
        execution.resumed_from,
        execution.created_at,
        execution.updated_at,
        execution.resume_claimed_by,
        execution.resume_lease_expires_at,
        execution.resume_claim_generation,
        execution.encrypted_args,
        execution.idempotency_key
    )
      FROM public.company_tool_executions AS execution
     WHERE execution.company_id = p_company_id
       AND execution.id = p_execution_id
$$;

CREATE TABLE public.company_tool_execution_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    execution_id      UUID NOT NULL,
    aggregate_version BIGINT NOT NULL,
    event_type        TEXT NOT NULL,
    schema_version    SMALLINT NOT NULL DEFAULT 1,
    from_snapshot     JSONB,
    snapshot          JSONB,
    actor             TEXT NOT NULL,
    reason            TEXT,
    source_revision   TEXT,
    causation_id      UUID,
    correlation_id    UUID,
    idempotency_key   TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_tool_execution_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_tool_execution_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_tool_execution_events_kind_chk
        CHECK (event_type IN (
            'tool_execution_baseline.v1',
            'tool_execution_changed.v1',
            'tool_execution_deleted.v1'
        )),
    CONSTRAINT company_tool_execution_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 256),
    CONSTRAINT company_tool_execution_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_tool_execution_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_tool_execution_events_idempotency_key_chk
        CHECK (idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )),
    CONSTRAINT company_tool_execution_events_shape_chk
        CHECK (
            (event_type = 'tool_execution_baseline.v1'
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL)
            OR
            (event_type = 'tool_execution_changed.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot)
            OR
            (event_type = 'tool_execution_deleted.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL)
        ),
    CONSTRAINT company_tool_execution_events_snapshot_chk
        CHECK (
            (from_snapshot IS NULL OR (
                jsonb_typeof(from_snapshot) = 'object'
                AND from_snapshot ?& ARRAY[
                    'id', 'company_id', 'tool_key', 'status', 'args', 'flow',
                    'result', 'error', 'resume_token', 'resumed_from',
                    'created_at', 'updated_at', 'resume_claimed_by',
                    'resume_lease_expires_at', 'resume_claim_generation',
                    'encrypted_args_sha256', 'idempotency_key'
                ]
                AND from_snapshot ->> 'id' IS NOT NULL
                AND from_snapshot ->> 'company_id' IS NOT NULL
                AND from_snapshot ->> 'tool_key' IS NOT NULL
                AND from_snapshot ->> 'status' IS NOT NULL
                AND jsonb_typeof(from_snapshot -> 'args') = 'object'
                AND jsonb_typeof(from_snapshot -> 'flow') = 'object'
                AND jsonb_typeof(from_snapshot -> 'encrypted_args_sha256') IN ('string', 'null')
                AND (from_snapshot ->> 'encrypted_args_sha256' IS NULL
                     OR from_snapshot ->> 'encrypted_args_sha256' ~ '^[0-9a-f]{64}$')
            ))
            AND
            (snapshot IS NULL OR (
                jsonb_typeof(snapshot) = 'object'
                AND snapshot ?& ARRAY[
                    'id', 'company_id', 'tool_key', 'status', 'args', 'flow',
                    'result', 'error', 'resume_token', 'resumed_from',
                    'created_at', 'updated_at', 'resume_claimed_by',
                    'resume_lease_expires_at', 'resume_claim_generation',
                    'encrypted_args_sha256', 'idempotency_key'
                ]
                AND snapshot ->> 'id' IS NOT NULL
                AND snapshot ->> 'company_id' IS NOT NULL
                AND snapshot ->> 'tool_key' IS NOT NULL
                AND snapshot ->> 'status' IS NOT NULL
                AND jsonb_typeof(snapshot -> 'args') = 'object'
                AND jsonb_typeof(snapshot -> 'flow') = 'object'
                AND jsonb_typeof(snapshot -> 'encrypted_args_sha256') IN ('string', 'null')
                AND (snapshot ->> 'encrypted_args_sha256' IS NULL
                     OR snapshot ->> 'encrypted_args_sha256' ~ '^[0-9a-f]{64}$')
            ))
        ),
    CONSTRAINT company_tool_execution_events_version_uq
        UNIQUE (company_id, execution_id, aggregate_version)
);

CREATE INDEX company_tool_execution_events_replay_idx
    ON public.company_tool_execution_events(company_id, execution_id, aggregate_version);
CREATE UNIQUE INDEX company_tool_execution_events_idempotency_uq
    ON public.company_tool_execution_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_tool_execution_events IS
    'Canonical immutable tool execution lifecycle snapshots. encrypted_args is never copied; encrypted_args_sha256 proves escrow continuity without exposing ciphertext.';

INSERT INTO public.company_tool_execution_events(
    company_id, execution_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT execution.company_id,
       execution.id,
       1,
       'tool_execution_baseline.v1',
       1,
       NULL,
       public.company_tool_execution_snapshot_from_values(
           execution.id,
           execution.company_id,
           execution.tool_key,
           execution.status,
           execution.args,
           execution.flow,
           execution.result,
           execution.error,
           execution.resume_token,
           execution.resumed_from,
           execution.created_at,
           execution.updated_at,
           execution.resume_claimed_by,
           execution.resume_lease_expires_at,
           execution.resume_claim_generation,
           execution.encrypted_args,
           execution.idempotency_key
       ),
       'migration:20260809180000',
       'migration boundary baseline',
       '20260809180000'
  FROM public.company_tool_executions AS execution
 ORDER BY execution.company_id, execution.id;

CREATE OR REPLACE FUNCTION public.company_tool_execution_event_provenance_before_insert()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    raw_causation TEXT := NULLIF(current_setting('hsm.event_causation_id', true), '');
    raw_correlation TEXT := NULLIF(current_setting('hsm.event_correlation_id', true), '');
    raw_idempotency TEXT := NULLIF(btrim(current_setting('hsm.event_idempotency_key', true)), '');
BEGIN
    IF NEW.causation_id IS NULL AND raw_causation IS NOT NULL THEN
        NEW.causation_id := raw_causation::UUID;
    END IF;
    IF NEW.correlation_id IS NULL AND raw_correlation IS NOT NULL THEN
        NEW.correlation_id := raw_correlation::UUID;
    END IF;
    IF NEW.idempotency_key IS NULL AND raw_idempotency IS NOT NULL THEN
        NEW.idempotency_key := raw_idempotency;
    ELSIF NEW.idempotency_key IS NOT NULL THEN
        NEW.idempotency_key := btrim(NEW.idempotency_key);
    END IF;
    IF NOT EXISTS (
        SELECT 1
          FROM public.company_event_schema_registry AS schema
         WHERE schema.aggregate_kind = 'tool_execution'
           AND schema.event_type = NEW.event_type
           AND schema.schema_version = NEW.schema_version
    ) THEN
        RAISE EXCEPTION 'unsupported immutable tool-execution event schema: %, %',
            NEW.event_type, NEW.schema_version
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

-- The admin schema-registration API is another closed-world gate.  Preserve
-- its compatibility contract while admitting the new aggregate kind.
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
       OR COALESCE(normalized_event_type, '') = ''
       OR char_length(normalized_event_type) > 256
       OR COALESCE(normalized_decoder_ref, '') = ''
       OR char_length(normalized_decoder_ref) > 512
       OR COALESCE(normalized_migration_ref, '') = ''
       OR char_length(normalized_migration_ref) > 512 THEN
        RAISE EXCEPTION 'event schema identity or migration reference is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_aggregate_kind IS NULL OR p_aggregate_kind NOT IN (
        'task_state', 'task_metadata', 'goal', 'project', 'agent',
        'memory_entry', 'memory_edge', 'company', 'run',
        'task_run_snapshot', 'run_wait_condition', 'workflow_frame',
        'run_fork', 'run_fork_branch', 'run_fork_branch_execution_intent',
        'active_model', 'tool_execution'
    ) THEN
        RAISE EXCEPTION 'unsupported immutable event aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF normalized_mode IS NULL
       OR normalized_mode NOT IN ('baseline', 'compatible', 'upcast', 'breaking') THEN
        RAISE EXCEPTION 'unsupported event schema compatibility mode %', p_compatibility_mode
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT schema.*
      INTO existing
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
            'aggregate_kind', existing.aggregate_kind,
            'event_type', existing.event_type,
            'schema_version', existing.schema_version,
            'decoder_ref', existing.decoder_ref,
            'compatibility_mode', existing.compatibility_mode,
            'predecessor_schema_version', existing.predecessor_schema_version,
            'upcaster_ref', existing.upcaster_ref,
            'migration_ref', existing.migration_ref,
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
            SELECT 1
              FROM public.company_event_schema_registry AS predecessor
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
        normalized_decoder_ref, normalized_mode,
        p_predecessor_schema_version::SMALLINT,
        normalized_upcaster_ref, normalized_migration_ref
    );
    RETURN jsonb_build_object(
        'aggregate_kind', p_aggregate_kind,
        'event_type', normalized_event_type,
        'schema_version', p_schema_version,
        'decoder_ref', normalized_decoder_ref,
        'compatibility_mode', normalized_mode,
        'predecessor_schema_version', p_predecessor_schema_version,
        'upcaster_ref', normalized_upcaster_ref,
        'migration_ref', normalized_migration_ref,
        'idempotent', FALSE
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_register_event_schema(
    TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT
) FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION public.company_register_event_schema(
            TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT
        ) TO hsm_admin;
    END IF;
END
$$;

-- Add the tool-execution event table to the deterministic external-head
-- exporter.  The hash frame still contains only the immutable public event
-- row, never the encrypted operand escrow.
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
            event_table := 'company_task_state_events'; aggregate_column := 'task_id';
        WHEN 'task_metadata' THEN
            event_table := 'company_task_metadata_events'; aggregate_column := 'task_id';
        WHEN 'goal' THEN
            event_table := 'company_goal_events'; aggregate_column := 'goal_id';
        WHEN 'project' THEN
            event_table := 'company_project_events'; aggregate_column := 'project_id';
        WHEN 'agent' THEN
            event_table := 'company_agent_events'; aggregate_column := 'agent_id';
        WHEN 'memory_entry' THEN
            event_table := 'company_memory_entry_events'; aggregate_column := 'memory_id';
        WHEN 'memory_edge' THEN
            event_table := 'company_memory_edge_events'; aggregate_column := 'edge_id';
        WHEN 'company' THEN
            event_table := 'company_configuration_events'; aggregate_column := 'company_id';
        WHEN 'run' THEN
            event_table := 'company_run_lifecycle_events'; aggregate_column := 'run_id';
        WHEN 'task_run_snapshot' THEN
            event_table := 'company_task_run_snapshot_events'; aggregate_column := 'task_id';
        WHEN 'run_wait_condition' THEN
            event_table := 'company_wait_condition_events'; aggregate_column := 'run_id';
        WHEN 'workflow_frame' THEN
            event_table := 'company_workflow_frame_events'; aggregate_column := 'frame_id';
        WHEN 'run_fork' THEN
            event_table := 'company_run_fork_events'; aggregate_column := 'fork_id';
        WHEN 'run_fork_branch' THEN
            event_table := 'company_run_fork_branch_events'; aggregate_column := 'branch_id';
        WHEN 'run_fork_branch_execution_intent' THEN
            event_table := 'company_run_fork_branch_execution_intent_events'; aggregate_column := 'intent_id';
        WHEN 'active_model' THEN
            event_table := 'company_active_model_events'; aggregate_column := 'company_id';
        WHEN 'tool_execution' THEN
            event_table := 'company_tool_execution_events'; aggregate_column := 'execution_id';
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

REVOKE ALL ON FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID) FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_tool_execution_append_transition(
    p_company_id UUID,
    p_execution_id UUID,
    p_from_snapshot JSONB,
    p_to_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    previous_event RECORD;
BEGIN
    IF public.company_projection_rebuild_authorized('tool_execution') THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION 'tool execution transition is missing its predecessor'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_to_snapshot IS NOT DISTINCT FROM p_from_snapshot THEN
        RETURN;
    END IF;

    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_tool_execution_events AS event
     WHERE event.company_id = p_company_id
       AND event.execution_id = p_execution_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'tool execution history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'tool_execution_deleted.v1' THEN
        RAISE EXCEPTION 'deleted tool execution history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM p_from_snapshot THEN
        RAISE EXCEPTION
            'tool execution projection drift: event version % does not match the projection',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;

    INSERT INTO public.company_tool_execution_events(
        company_id, execution_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id,
        p_execution_id,
        previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL
             THEN 'tool_execution_deleted.v1'
             ELSE 'tool_execution_changed.v1'
        END,
        1,
        p_from_snapshot,
        p_to_snapshot,
        COALESCE(NULLIF(current_setting('hsm.tool_execution_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.tool_execution_event_reason', true), ''),
        NULLIF(current_setting('hsm.tool_execution_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_tool_execution_baseline_after_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('tool_execution') THEN
        RETURN NULL;
    END IF;
    INSERT INTO public.company_tool_execution_events(
        company_id, execution_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        NEW.company_id,
        NEW.id,
        1,
        'tool_execution_baseline.v1',
        1,
        NULL,
        public.company_tool_execution_snapshot_from_values(
            NEW.id, NEW.company_id, NEW.tool_key, NEW.status, NEW.args, NEW.flow,
            NEW.result, NEW.error, NEW.resume_token, NEW.resumed_from,
            NEW.created_at, NEW.updated_at, NEW.resume_claimed_by,
            NEW.resume_lease_expires_at, NEW.resume_claim_generation,
            NEW.encrypted_args, NEW.idempotency_key
        ),
        COALESCE(NULLIF(current_setting('hsm.tool_execution_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.tool_execution_event_reason', true), ''),
        NULLIF(current_setting('hsm.tool_execution_event_source_revision', true), '')
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_tool_execution_before_update()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('tool_execution') THEN
        RETURN NEW;
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.tool_key IS DISTINCT FROM OLD.tool_key
       OR NEW.idempotency_key IS DISTINCT FROM OLD.idempotency_key
       OR NEW.resumed_from IS DISTINCT FROM OLD.resumed_from
       OR NEW.created_at IS DISTINCT FROM OLD.created_at THEN
        RAISE EXCEPTION 'tool execution identity is immutable; append a new execution instead'
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_tool_execution_append_transition(
        OLD.company_id,
        OLD.id,
        public.company_tool_execution_snapshot_from_values(
            OLD.id, OLD.company_id, OLD.tool_key, OLD.status, OLD.args, OLD.flow,
            OLD.result, OLD.error, OLD.resume_token, OLD.resumed_from,
            OLD.created_at, OLD.updated_at, OLD.resume_claimed_by,
            OLD.resume_lease_expires_at, OLD.resume_claim_generation,
            OLD.encrypted_args, OLD.idempotency_key
        ),
        public.company_tool_execution_snapshot_from_values(
            NEW.id, NEW.company_id, NEW.tool_key, NEW.status, NEW.args, NEW.flow,
            NEW.result, NEW.error, NEW.resume_token, NEW.resumed_from,
            NEW.created_at, NEW.updated_at, NEW.resume_claimed_by,
            NEW.resume_lease_expires_at, NEW.resume_claim_generation,
            NEW.encrypted_args, NEW.idempotency_key
        )
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_tool_execution_before_delete()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('tool_execution') THEN
        RETURN OLD;
    END IF;
    -- Physical tenant erasure is the only ordinary deletion exception.  The
    -- parent company is gone before PostgreSQL cascades to this child row.
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_tool_execution_append_transition(
        OLD.company_id,
        OLD.id,
        public.company_tool_execution_snapshot_from_values(
            OLD.id, OLD.company_id, OLD.tool_key, OLD.status, OLD.args, OLD.flow,
            OLD.result, OLD.error, OLD.resume_token, OLD.resumed_from,
            OLD.created_at, OLD.updated_at, OLD.resume_claimed_by,
            OLD.resume_lease_expires_at, OLD.resume_claim_generation,
            OLD.encrypted_args, OLD.idempotency_key
        ),
        NULL
    );
    RETURN OLD;
END
$$;

CREATE OR REPLACE FUNCTION public.company_tool_execution_events_forbid_mutation()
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
    RAISE EXCEPTION 'company_tool_execution_events are append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

REVOKE ALL ON FUNCTION public.company_tool_execution_snapshot_from_values(
    UUID, UUID, TEXT, TEXT, JSONB, JSONB, JSONB, TEXT, TEXT, UUID,
    TIMESTAMPTZ, TIMESTAMPTZ, TEXT, TIMESTAMPTZ, BIGINT, TEXT, TEXT
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_tool_execution_current_snapshot(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_tool_execution_event_provenance_before_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_tool_execution_append_transition(UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_tool_execution_baseline_after_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_tool_execution_before_update() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_tool_execution_before_delete() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_tool_execution_events_forbid_mutation() FROM PUBLIC;

DROP TRIGGER IF EXISTS company_tool_execution_events_provenance_before_insert
    ON public.company_tool_execution_events;
CREATE TRIGGER company_tool_execution_events_provenance_before_insert
    BEFORE INSERT ON public.company_tool_execution_events
    FOR EACH ROW EXECUTE FUNCTION public.company_tool_execution_event_provenance_before_insert();

DROP TRIGGER IF EXISTS company_tool_executions_baseline_after_insert
    ON public.company_tool_executions;
CREATE TRIGGER company_tool_executions_baseline_after_insert
    AFTER INSERT ON public.company_tool_executions
    FOR EACH ROW EXECUTE FUNCTION public.company_tool_execution_baseline_after_insert();

DROP TRIGGER IF EXISTS company_tool_executions_before_update
    ON public.company_tool_executions;
CREATE TRIGGER company_tool_executions_before_update
    BEFORE UPDATE ON public.company_tool_executions
    FOR EACH ROW EXECUTE FUNCTION public.company_tool_execution_before_update();

DROP TRIGGER IF EXISTS company_tool_executions_before_delete
    ON public.company_tool_executions;
CREATE TRIGGER company_tool_executions_before_delete
    BEFORE DELETE ON public.company_tool_executions
    FOR EACH ROW EXECUTE FUNCTION public.company_tool_execution_before_delete();

DROP TRIGGER IF EXISTS company_tool_execution_events_append_only
    ON public.company_tool_execution_events;
CREATE TRIGGER company_tool_execution_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_tool_execution_events
    FOR EACH ROW EXECUTE FUNCTION public.company_tool_execution_events_forbid_mutation();

ALTER TABLE public.company_tool_execution_events ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_tool_execution_events;
CREATE POLICY company_isolation ON public.company_tool_execution_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

CREATE OR REPLACE FUNCTION public.company_replay_tool_execution(
    p_company_id UUID,
    p_execution_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_row RECORD;
    expected_version BIGINT := 1;
    accumulated_snapshot JSONB := NULL;
    saw_event BOOLEAN := FALSE;
    saw_tombstone BOOLEAN := FALSE;
BEGIN
    FOR event_row IN
        SELECT event.aggregate_version,
               event.event_type,
               event.from_snapshot,
               event.snapshot
          FROM public.company_tool_execution_events AS event
         WHERE event.company_id = p_company_id
           AND event.execution_id = p_execution_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION
                'tool execution event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF event_row.from_snapshot IS NOT NULL
           AND (event_row.from_snapshot ->> 'id' IS DISTINCT FROM p_execution_id::TEXT
                OR event_row.from_snapshot ->> 'company_id' IS DISTINCT FROM p_company_id::TEXT) THEN
            RAISE EXCEPTION 'tool execution predecessor identity does not match aggregate'
                USING ERRCODE = 'check_violation';
        END IF;
        IF event_row.snapshot IS NOT NULL
           AND (event_row.snapshot ->> 'id' IS DISTINCT FROM p_execution_id::TEXT
                OR event_row.snapshot ->> 'company_id' IS DISTINCT FROM p_company_id::TEXT) THEN
            RAISE EXCEPTION 'tool execution event identity does not match aggregate'
                USING ERRCODE = 'check_violation';
        END IF;

        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'tool_execution_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'tool execution version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'tool execution history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION
                    'tool execution predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'tool_execution_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'tool_execution_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION
                    'unsupported tool execution event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;

    IF NOT saw_event THEN
        RAISE EXCEPTION 'tool execution history not found'
            USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_tool_execution_projection_drift(
    p_company_id UUID,
    p_execution_id UUID
) RETURNS TABLE(
    company_id UUID,
    execution_id UUID,
    projected_snapshot JSONB,
    replayed_snapshot JSONB,
    aggregate_version BIGINT,
    has_drift BOOLEAN,
    drift_kind TEXT
)
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    replay_row RECORD;
    projection_snapshot JSONB;
BEGIN
    SELECT replay.snapshot, replay.aggregate_version, replay.deleted
      INTO replay_row
      FROM public.company_replay_tool_execution(p_company_id, p_execution_id) AS replay;
    projection_snapshot := public.company_tool_execution_current_snapshot(
        p_company_id, p_execution_id
    );

    company_id := p_company_id;
    execution_id := p_execution_id;
    projected_snapshot := projection_snapshot;
    replayed_snapshot := replay_row.snapshot;
    aggregate_version := replay_row.aggregate_version;
    has_drift := CASE
        WHEN replay_row.deleted AND projection_snapshot IS NULL THEN FALSE
        WHEN NOT replay_row.deleted
             AND projection_snapshot IS NOT NULL
             AND projection_snapshot IS NOT DISTINCT FROM replay_row.snapshot THEN FALSE
        ELSE TRUE
    END;
    drift_kind := CASE
        WHEN replay_row.deleted AND projection_snapshot IS NULL THEN 'deleted_in_sync'
        WHEN replay_row.deleted AND projection_snapshot IS NOT NULL THEN 'deleted_projection_present'
        WHEN projection_snapshot IS NULL THEN 'projection_missing'
        WHEN projection_snapshot IS DISTINCT FROM replay_row.snapshot THEN 'snapshot_mismatch'
        ELSE 'in_sync'
    END;
    RETURN NEXT;
END
$$;

REVOKE ALL ON FUNCTION public.company_replay_tool_execution(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_tool_execution_projection_drift(UUID, UUID) FROM PUBLIC;

-- Explicit checkpoint helpers keep the encrypted operand boundary visible to
-- callers.  The shared checkpoint table stores only the safe replay snapshot.
CREATE OR REPLACE FUNCTION public.company_record_tool_execution_replay_checkpoint(
    p_company_id UUID,
    p_execution_id UUID,
    p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing RECORD;
    replay_snapshot JSONB;
    replay_version BIGINT;
    replay_deleted BOOLEAN;
    source_event_id UUID;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'recording replay checkpoints requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('tool_execution:' || p_execution_id::TEXT)
    );

    SELECT checkpoint.*
      INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'tool_execution'
       AND checkpoint.aggregate_id = p_execution_id
       AND checkpoint.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'checkpoint_id', existing.id,
            'aggregate_kind', existing.aggregate_kind,
            'aggregate_id', existing.aggregate_id,
            'aggregate_version', existing.aggregate_version,
            'deleted', existing.deleted,
            'snapshot', existing.snapshot,
            'idempotent', TRUE
        );
    END IF;

    SELECT replay.snapshot, replay.aggregate_version, replay.deleted
      INTO replay_snapshot, replay_version, replay_deleted
      FROM public.company_replay_tool_execution(p_company_id, p_execution_id) AS replay;
    SELECT event.id
      INTO source_event_id
      FROM public.company_tool_execution_events AS event
     WHERE event.company_id = p_company_id
       AND event.execution_id = p_execution_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint tool execution without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;

    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (
        p_company_id, 'tool_execution', p_execution_id, replay_version,
        source_event_id, replay_snapshot, replay_deleted,
        p_request_id, session_user
    ) ON CONFLICT DO NOTHING;

    SELECT checkpoint.*
      INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'tool_execution'
       AND checkpoint.aggregate_id = p_execution_id
       AND checkpoint.request_id = p_request_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'tool execution checkpoint insert was not observable'
            USING ERRCODE = 'check_violation';
    END IF;
    IF existing.aggregate_version IS DISTINCT FROM replay_version
       OR existing.snapshot IS DISTINCT FROM replay_snapshot
       OR existing.deleted IS DISTINCT FROM replay_deleted THEN
        RAISE EXCEPTION 'tool execution checkpoint request is bound to different replay'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN jsonb_build_object(
        'checkpoint_id', existing.id,
        'aggregate_kind', existing.aggregate_kind,
        'aggregate_id', existing.aggregate_id,
        'aggregate_version', existing.aggregate_version,
        'deleted', existing.deleted,
        'snapshot', existing.snapshot,
        'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_current_tool_execution_replay_checkpoint(
    p_company_id UUID,
    p_execution_id UUID
) RETURNS TABLE(
    checkpoint_id UUID,
    snapshot JSONB,
    aggregate_version BIGINT,
    deleted BOOLEAN,
    source_event_id UUID
)
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    checkpoint RECORD;
    head RECORD;
BEGIN
    SELECT candidate.id, candidate.snapshot, candidate.aggregate_version,
           candidate.deleted, candidate.source_event_id
      INTO checkpoint
      FROM public.company_aggregate_replay_checkpoints AS candidate
     WHERE candidate.company_id = p_company_id
       AND candidate.aggregate_kind = 'tool_execution'
       AND candidate.aggregate_id = p_execution_id
     ORDER BY candidate.aggregate_version DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RETURN;
    END IF;

    SELECT event.aggregate_version, event.id
      INTO head
      FROM public.company_tool_execution_events AS event
     WHERE event.company_id = p_company_id
       AND event.execution_id = p_execution_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF head.aggregate_version IS NULL
       OR checkpoint.aggregate_version IS DISTINCT FROM head.aggregate_version
       OR checkpoint.source_event_id IS DISTINCT FROM head.id THEN
        RETURN;
    END IF;
    checkpoint_id := checkpoint.id;
    snapshot := checkpoint.snapshot;
    aggregate_version := checkpoint.aggregate_version;
    deleted := checkpoint.deleted;
    source_event_id := checkpoint.source_event_id;
    RETURN NEXT;
END
$$;

REVOKE ALL ON FUNCTION public.company_record_tool_execution_replay_checkpoint(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_tool_execution_replay_checkpoint(UUID, UUID) FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_rebuild_tool_execution_projection(
    p_company_id UUID,
    p_execution_id UUID,
    p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing_receipt RECORD;
    replay_snapshot JSONB;
    replay_version BIGINT;
    replay_deleted BOOLEAN;
    source_event_id UUID;
    projection_exists BOOLEAN;
    current_encrypted_digest TEXT;
    replay_encrypted_digest TEXT;
    result JSONB;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'tool execution projection repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'projection repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;

    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('tool_execution:' || p_execution_id::TEXT)
    );
    SELECT receipt.*
      INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'tool_execution'
       AND receipt.aggregate_id = p_execution_id
       AND receipt.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'receipt_id', existing_receipt.id,
            'aggregate_kind', existing_receipt.aggregate_kind,
            'aggregate_id', existing_receipt.aggregate_id,
            'aggregate_version', existing_receipt.aggregate_version,
            'deleted', existing_receipt.deleted,
            'result', existing_receipt.result,
            'idempotent', TRUE
        );
    END IF;

    SELECT replay.snapshot, replay.aggregate_version, replay.deleted
      INTO replay_snapshot, replay_version, replay_deleted
      FROM public.company_replay_tool_execution(p_company_id, p_execution_id) AS replay;
    SELECT event.id
      INTO source_event_id
      FROM public.company_tool_execution_events AS event
     WHERE event.company_id = p_company_id
       AND event.execution_id = p_execution_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair tool execution without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;

    SELECT EXISTS (
        SELECT 1
          FROM public.company_tool_executions AS execution
         WHERE execution.company_id = p_company_id
           AND execution.id = p_execution_id
    ) INTO projection_exists;

    IF replay_deleted THEN
        -- Do not turn an admin repair into an operational delete.  A present
        -- row needs the ordinary tenant/run erasure workflow; an absent row is
        -- already the correct projection of a tombstone.
        IF projection_exists THEN
            RAISE EXCEPTION
                'deleted tool execution projection cannot be repaired in place; use execution erasure workflow'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        replay_encrypted_digest := replay_snapshot ->> 'encrypted_args_sha256';
        IF replay_encrypted_digest IS NOT NULL
           AND NOT projection_exists THEN
            RAISE EXCEPTION
                'tool execution escrow is encrypted and cannot be recreated from public history'
                USING ERRCODE = 'check_violation';
        END IF;
        IF (replay_snapshot ->> 'status') IN ('paused_auth', 'paused_approval')
           AND replay_encrypted_digest IS NULL THEN
            RAISE EXCEPTION
                'paused tool execution history has no encrypted operand escrow'
                USING ERRCODE = 'check_violation';
        END IF;

        IF projection_exists THEN
            SELECT CASE
                       WHEN execution.encrypted_args IS NULL THEN NULL
                       ELSE encode(sha256(convert_to(execution.encrypted_args, 'UTF8')), 'hex')
                   END,
                   execution.idempotency_key
              INTO current_encrypted_digest, replay_encrypted_digest
              FROM public.company_tool_executions AS execution
             WHERE execution.company_id = p_company_id
               AND execution.id = p_execution_id;
            replay_encrypted_digest := replay_snapshot ->> 'encrypted_args_sha256';
            IF current_encrypted_digest IS DISTINCT FROM replay_encrypted_digest THEN
                RAISE EXCEPTION
                    'tool execution encrypted operand escrow drift cannot be repaired from public history'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF (SELECT execution.idempotency_key
                  FROM public.company_tool_executions AS execution
                 WHERE execution.company_id = p_company_id
                   AND execution.id = p_execution_id)
               IS DISTINCT FROM (replay_snapshot ->> 'idempotency_key') THEN
                RAISE EXCEPTION 'tool execution idempotency identity drift cannot be repaired'
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;

        PERFORM set_config('hsm.projection_rebuild_kind', 'tool_execution', TRUE);
        IF projection_exists THEN
            UPDATE public.company_tool_executions AS execution
               SET status = replay_snapshot ->> 'status',
                   args = replay_snapshot -> 'args',
                   flow = replay_snapshot -> 'flow',
                   result = replay_snapshot -> 'result',
                   error = replay_snapshot ->> 'error',
                   resume_token = replay_snapshot ->> 'resume_token',
                   resume_claimed_by = replay_snapshot ->> 'resume_claimed_by',
                   resume_lease_expires_at = (replay_snapshot ->> 'resume_lease_expires_at')::TIMESTAMPTZ,
                   resume_claim_generation = COALESCE((replay_snapshot ->> 'resume_claim_generation')::BIGINT, 0),
                   encrypted_args = CASE
                       WHEN replay_snapshot ->> 'encrypted_args_sha256' IS NULL THEN NULL
                       ELSE execution.encrypted_args
                   END,
                   updated_at = (replay_snapshot ->> 'updated_at')::TIMESTAMPTZ
             WHERE execution.company_id = p_company_id
               AND execution.id = p_execution_id;
        ELSE
            INSERT INTO public.company_tool_executions(
                id, company_id, tool_key, status, args, flow, result, error,
                resume_token, resumed_from, created_at, updated_at,
                resume_claimed_by, resume_lease_expires_at,
                resume_claim_generation, encrypted_args, idempotency_key
            ) VALUES (
                p_execution_id,
                p_company_id,
                replay_snapshot ->> 'tool_key',
                replay_snapshot ->> 'status',
                replay_snapshot -> 'args',
                replay_snapshot -> 'flow',
                replay_snapshot -> 'result',
                replay_snapshot ->> 'error',
                replay_snapshot ->> 'resume_token',
                (replay_snapshot ->> 'resumed_from')::UUID,
                (replay_snapshot ->> 'created_at')::TIMESTAMPTZ,
                (replay_snapshot ->> 'updated_at')::TIMESTAMPTZ,
                replay_snapshot ->> 'resume_claimed_by',
                (replay_snapshot ->> 'resume_lease_expires_at')::TIMESTAMPTZ,
                COALESCE((replay_snapshot ->> 'resume_claim_generation')::BIGINT, 0),
                NULL,
                replay_snapshot ->> 'idempotency_key'
            );
        END IF;
    END IF;

    result := jsonb_build_object(
        'projection_exists_before', projection_exists,
        'repaired', TRUE,
        'deleted', replay_deleted,
        'aggregate_version', replay_version,
        'source_event_id', source_event_id,
        'encrypted_operand_escrow', CASE
            WHEN replay_deleted THEN 'not_applicable'
            WHEN replay_snapshot ->> 'encrypted_args_sha256' IS NULL THEN 'absent'
            ELSE 'preserved_by_digest'
        END
    );
    INSERT INTO public.company_projection_repair_receipts(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, request_id, deleted, result, created_by
    ) VALUES (
        p_company_id, 'tool_execution', p_execution_id, replay_version,
        source_event_id, p_request_id, replay_deleted, result, session_user
    );
    SELECT receipt.*
      INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'tool_execution'
       AND receipt.aggregate_id = p_execution_id
       AND receipt.request_id = p_request_id;
    RETURN jsonb_build_object(
        'receipt_id', existing_receipt.id,
        'aggregate_kind', existing_receipt.aggregate_kind,
        'aggregate_id', existing_receipt.aggregate_id,
        'aggregate_version', existing_receipt.aggregate_version,
        'deleted', existing_receipt.deleted,
        'result', existing_receipt.result,
        'idempotent', FALSE
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_rebuild_tool_execution_projection(UUID, UUID, UUID) FROM PUBLIC;

-- Keep the shared checkpoint API stable while adding the tool-execution lane.
-- The previous wrapper is retained under a versioned legacy name so older
-- aggregate branches remain callable and their behavior is not rewritten.
ALTER FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID)
    RENAME TO company_current_replay_checkpoint_memory_legacy_v5;
ALTER FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID)
    RENAME TO company_record_replay_checkpoint_memory_legacy_v5;
ALTER FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
    RENAME TO company_rebuild_projection_memory_legacy_v5;

CREATE OR REPLACE FUNCTION public.company_current_replay_checkpoint(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID
) RETURNS TABLE(
    checkpoint_id UUID,
    snapshot JSONB,
    aggregate_version BIGINT,
    deleted BOOLEAN,
    source_event_id UUID
)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind = 'tool_execution' THEN
        RETURN QUERY
        SELECT current_tool.checkpoint_id, current_tool.snapshot,
               current_tool.aggregate_version, current_tool.deleted,
               current_tool.source_event_id
          FROM public.company_current_tool_execution_replay_checkpoint(
              p_company_id, p_aggregate_id
          ) AS current_tool;
        RETURN;
    END IF;
    RETURN QUERY
    SELECT legacy.checkpoint_id, legacy.snapshot,
           legacy.aggregate_version, legacy.deleted,
           legacy.source_event_id
      FROM public.company_current_replay_checkpoint_memory_legacy_v5(
          p_company_id, p_aggregate_kind, p_aggregate_id
      ) AS legacy;
END
$$;

CREATE OR REPLACE FUNCTION public.company_record_replay_checkpoint(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID,
    p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind = 'tool_execution' THEN
        RETURN public.company_record_tool_execution_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_record_replay_checkpoint_memory_legacy_v5(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_projection(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID,
    p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind = 'tool_execution' THEN
        RETURN public.company_rebuild_tool_execution_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_rebuild_projection_memory_legacy_v5(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_record_tool_execution_replay_checkpoint(UUID, UUID, UUID),
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_tool_execution_projection(UUID, UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_replay_tool_execution(UUID, UUID),
            public.company_tool_execution_projection_drift(UUID, UUID),
            public.company_current_tool_execution_replay_checkpoint(UUID, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_replay_tool_execution(UUID, UUID),
            public.company_tool_execution_projection_drift(UUID, UUID),
            public.company_current_tool_execution_replay_checkpoint(UUID, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_tool_execution_events TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_tool_execution_events TO hsm_company_runtime;
    END IF;
END
$$;
