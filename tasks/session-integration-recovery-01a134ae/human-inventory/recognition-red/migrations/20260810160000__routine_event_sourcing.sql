-- Immutable routine-definition and routine-run history.
--
-- Routine definitions have a `secrets` JSONB column.  The event ledger never
-- stores that value.  It stores a deterministic redacted digest instead, so
-- replay can prove configuration lineage without becoming a credential vault.
-- Repairs preserve an existing secret projection and refuse to synthesize one
-- when the projection is missing; operators must rehydrate it from the
-- configured secret provider.  Routine-run environment/receipt JSON is
-- recursively redacted for common credential-shaped keys.

ALTER TABLE public.company_event_schema_registry
    DROP CONSTRAINT company_event_schema_registry_kind_chk;
ALTER TABLE public.company_event_schema_registry
    ADD CONSTRAINT company_event_schema_registry_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'workflow_frame',
            'run_fork', 'run_fork_branch',
            'run_fork_branch_execution_intent', 'active_model',
            'tool_execution', 'automation_job', 'runtime_daemon',
            'trigger_subscription', 'review_annotation',
            'dri_assignment', 'agent_squad', 'agent_squad_member',
            'connector_session', 'routine', 'routine_run'
        ));

ALTER TABLE public.company_event_stream_anchors
    DROP CONSTRAINT company_event_stream_anchors_kind_chk;
ALTER TABLE public.company_event_stream_anchors
    ADD CONSTRAINT company_event_stream_anchors_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'workflow_frame',
            'run_fork', 'run_fork_branch',
            'run_fork_branch_execution_intent', 'active_model',
            'tool_execution', 'automation_job', 'runtime_daemon',
            'trigger_subscription', 'review_annotation',
            'dri_assignment', 'agent_squad', 'agent_squad_member',
            'connector_session', 'routine', 'routine_run'
        ));

ALTER TABLE public.company_aggregate_replay_checkpoints
    DROP CONSTRAINT company_aggregate_replay_checkpoints_kind_chk;
ALTER TABLE public.company_aggregate_replay_checkpoints
    ADD CONSTRAINT company_aggregate_replay_checkpoints_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'workflow_frame',
            'run_fork', 'run_fork_branch',
            'run_fork_branch_execution_intent', 'active_model',
            'tool_execution', 'automation_job', 'runtime_daemon',
            'trigger_subscription', 'review_annotation',
            'dri_assignment', 'agent_squad', 'agent_squad_member',
            'connector_session', 'routine', 'routine_run'
        ));

ALTER TABLE public.company_projection_repair_receipts
    DROP CONSTRAINT company_projection_repair_receipts_kind_chk;
ALTER TABLE public.company_projection_repair_receipts
    ADD CONSTRAINT company_projection_repair_receipts_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project', 'agent',
            'memory_entry', 'memory_edge', 'company', 'run',
            'task_run_snapshot', 'run_wait_condition', 'workflow_frame',
            'run_fork', 'run_fork_branch',
            'run_fork_branch_execution_intent', 'active_model',
            'tool_execution', 'automation_job', 'runtime_daemon',
            'trigger_subscription', 'review_annotation',
            'dri_assignment', 'agent_squad', 'agent_squad_member',
            'connector_session', 'routine', 'routine_run'
        ));

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref,
    migration_ref
)
VALUES
    ('routine', 'routine_baseline.v1', 1,
        'company_replay_routine', 'baseline', NULL, NULL,
        'migration:20260810160000'),
    ('routine', 'routine_changed.v1', 1,
        'company_replay_routine', 'baseline', NULL, NULL,
        'migration:20260810160000'),
    ('routine', 'routine_deleted.v1', 1,
        'company_replay_routine', 'baseline', NULL, NULL,
        'migration:20260810160000'),
    ('routine_run', 'routine_run_baseline.v1', 1,
        'company_replay_routine_run', 'baseline', NULL, NULL,
        'migration:20260810160000'),
    ('routine_run', 'routine_run_changed.v1', 1,
        'company_replay_routine_run', 'baseline', NULL, NULL,
        'migration:20260810160000'),
    ('routine_run', 'routine_run_deleted.v1', 1,
        'company_replay_routine_run', 'baseline', NULL, NULL,
        'migration:20260810160000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

CREATE OR REPLACE FUNCTION public.company_routine_redacted_digest_is_valid(
    p_value JSONB
) RETURNS BOOLEAN
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_typeof(p_value) = 'object'
       AND (SELECT count(*) FROM jsonb_object_keys(p_value)) = 2
       AND jsonb_typeof(p_value -> '_redacted') = 'boolean'
       AND p_value -> '_redacted' = 'true'::JSONB
       AND jsonb_typeof(p_value -> 'sha256') = 'string'
       AND (p_value ->> 'sha256') ~ '^[0-9a-f]{64}$';
$$;

-- Redact sensitive object keys while preserving non-sensitive run context.
CREATE OR REPLACE FUNCTION public.company_routine_redact_json(
    p_value JSONB
) RETURNS JSONB
LANGUAGE plpgsql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
DECLARE
    result JSONB;
    key TEXT;
    value JSONB;
BEGIN
    IF p_value IS NULL THEN
        RETURN NULL;
    END IF;
    CASE jsonb_typeof(p_value)
        WHEN 'object' THEN
            result := '{}'::JSONB;
            FOR key, value IN SELECT object.key, object.value FROM jsonb_each(p_value) AS object LOOP
                IF lower(key) ~ '(secret|token|password|api[_-]?key|access[_-]?key|refresh[_-]?token|oauth|credential|authorization|private[_-]?key)' THEN
                    result := result || jsonb_build_object(
                        key,
                        CASE
                            WHEN public.company_routine_redacted_digest_is_valid(value) THEN value
                            ELSE jsonb_build_object(
                                '_redacted', TRUE,
                                'sha256', encode(sha256(convert_to(value::TEXT, 'UTF8')), 'hex')
                            )
                        END
                    );
                ELSE
                    result := result || jsonb_build_object(
                        key, public.company_routine_redact_json(value)
                    );
                END IF;
            END LOOP;
            RETURN result;
        WHEN 'array' THEN
            SELECT COALESCE(jsonb_agg(public.company_routine_redact_json(item)), '[]'::JSONB)
              INTO result
              FROM jsonb_array_elements(p_value) AS items(item);
            RETURN result;
        ELSE
            RETURN p_value;
    END CASE;
END
$$;

CREATE OR REPLACE FUNCTION public.company_routine_snapshot_normalize(
    p_aggregate_kind TEXT,
    p_snapshot JSONB
) RETURNS JSONB
LANGUAGE plpgsql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
DECLARE
    normalized JSONB;
    secret_value JSONB;
BEGIN
    IF p_snapshot IS NULL THEN
        RETURN NULL;
    END IF;
    normalized := p_snapshot;
    IF p_aggregate_kind = 'routine' THEN
        secret_value := COALESCE(p_snapshot -> 'secrets', '{}'::JSONB);
        normalized := jsonb_set(
            normalized,
            '{secrets}',
            CASE
                WHEN public.company_routine_redacted_digest_is_valid(secret_value) THEN secret_value
                ELSE jsonb_build_object(
                    '_redacted', TRUE,
                    'sha256', encode(sha256(convert_to(secret_value::TEXT, 'UTF8')), 'hex')
                )
            END,
            TRUE
        );
    ELSIF p_aggregate_kind = 'routine_run' THEN
        normalized := jsonb_set(
            normalized, '{env_snapshot}',
            public.company_routine_redact_json(p_snapshot -> 'env_snapshot'), TRUE
        );
        normalized := jsonb_set(
            normalized, '{receipt}',
            public.company_routine_redact_json(p_snapshot -> 'receipt'), TRUE
        );
    ELSE
        RAISE EXCEPTION 'unsupported routine aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN normalized;
END
$$;

CREATE OR REPLACE FUNCTION public.company_routine_snapshot_is_valid(
    p_aggregate_kind TEXT,
    p_snapshot JSONB
) RETURNS BOOLEAN
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT CASE
        WHEN p_snapshot IS NULL OR jsonb_typeof(p_snapshot) <> 'object' THEN FALSE
        WHEN p_aggregate_kind = 'routine' THEN
            p_snapshot ?& ARRAY[
                'id', 'company_id', 'slug', 'name', 'description',
                'owner_agent_id', 'schedule', 'trigger_config', 'env',
                'secrets', 'coalescing', 'actions', 'status',
                'created_at', 'updated_at'
            ]
            AND jsonb_typeof(p_snapshot -> 'id') = 'string'
            AND jsonb_typeof(p_snapshot -> 'company_id') = 'string'
            AND jsonb_typeof(p_snapshot -> 'slug') = 'string'
            AND btrim(p_snapshot ->> 'slug') <> ''
            AND jsonb_typeof(p_snapshot -> 'name') = 'string'
            AND jsonb_typeof(p_snapshot -> 'description') = 'string'
            AND jsonb_typeof(p_snapshot -> 'owner_agent_id') IN ('string', 'null')
            AND jsonb_typeof(p_snapshot -> 'schedule') = 'object'
            AND jsonb_typeof(p_snapshot -> 'trigger_config') = 'object'
            AND jsonb_typeof(p_snapshot -> 'env') = 'object'
            AND jsonb_typeof(p_snapshot -> 'secrets') = 'object'
            AND (p_snapshot -> 'secrets') ? '_redacted'
            AND (p_snapshot -> 'secrets' ->> '_redacted') = 'true'
            AND jsonb_typeof(p_snapshot -> 'secrets' -> 'sha256') = 'string'
            AND (p_snapshot -> 'secrets' ->> 'sha256') ~ '^[0-9a-f]{64}$'
            AND jsonb_typeof(p_snapshot -> 'coalescing') = 'object'
            AND jsonb_typeof(p_snapshot -> 'actions') = 'array'
            AND jsonb_typeof(p_snapshot -> 'status') = 'string'
            AND jsonb_typeof(p_snapshot -> 'created_at') = 'string'
            AND jsonb_typeof(p_snapshot -> 'updated_at') = 'string'
        WHEN p_aggregate_kind = 'routine_run' THEN
            p_snapshot ?& ARRAY[
                'id', 'company_id', 'routine_id', 'task_id', 'agent_run_id',
                'status', 'env_snapshot', 'coalescing_key', 'receipt',
                'started_at', 'finished_at', 'created_at'
            ]
            AND jsonb_typeof(p_snapshot -> 'id') = 'string'
            AND jsonb_typeof(p_snapshot -> 'company_id') = 'string'
            AND jsonb_typeof(p_snapshot -> 'routine_id') = 'string'
            AND jsonb_typeof(p_snapshot -> 'task_id') IN ('string', 'null')
            AND jsonb_typeof(p_snapshot -> 'agent_run_id') IN ('string', 'null')
            AND jsonb_typeof(p_snapshot -> 'status') = 'string'
            AND jsonb_typeof(p_snapshot -> 'env_snapshot') IN ('object', 'array', 'string', 'number', 'boolean', 'null')
            AND jsonb_typeof(p_snapshot -> 'coalescing_key') IN ('string', 'null')
            AND jsonb_typeof(p_snapshot -> 'receipt') IN ('object', 'array', 'string', 'number', 'boolean', 'null')
            AND jsonb_typeof(p_snapshot -> 'started_at') IN ('string', 'null')
            AND jsonb_typeof(p_snapshot -> 'finished_at') IN ('string', 'null')
            AND jsonb_typeof(p_snapshot -> 'created_at') = 'string'
        ELSE FALSE
    END;
$$;

CREATE OR REPLACE FUNCTION public.company_routine_event_mapping(
    p_aggregate_kind TEXT,
    OUT event_table TEXT,
    OUT aggregate_column TEXT,
    OUT projection_table TEXT,
    OUT event_prefix TEXT
) RETURNS RECORD
LANGUAGE plpgsql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
BEGIN
    CASE p_aggregate_kind
        WHEN 'routine' THEN
            event_table := 'company_routine_events';
            aggregate_column := 'routine_id';
            projection_table := 'company_routines';
            event_prefix := 'routine';
        WHEN 'routine_run' THEN
            event_table := 'company_routine_run_events';
            aggregate_column := 'routine_run_id';
            projection_table := 'company_routine_runs';
            event_prefix := 'routine_run';
        ELSE
            RAISE EXCEPTION 'unsupported routine aggregate kind %', p_aggregate_kind
                USING ERRCODE = 'check_violation';
    END CASE;
END
$$;

CREATE TABLE public.company_routine_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    routine_id        UUID NOT NULL,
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
    CONSTRAINT company_routine_events_version_chk CHECK (aggregate_version > 0),
    CONSTRAINT company_routine_events_schema_chk CHECK (schema_version = 1),
    CONSTRAINT company_routine_events_kind_chk CHECK (event_type IN (
        'routine_baseline.v1', 'routine_changed.v1', 'routine_deleted.v1'
    )),
    CONSTRAINT company_routine_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 256),
    CONSTRAINT company_routine_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_routine_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_routine_events_idempotency_key_chk CHECK (
        idempotency_key IS NULL OR (btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512)
    ),
    CONSTRAINT company_routine_events_shape_chk CHECK (
        (event_type = 'routine_baseline.v1' AND aggregate_version = 1
            AND from_snapshot IS NULL AND snapshot IS NOT NULL)
        OR
        (event_type = 'routine_changed.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NOT NULL
            AND from_snapshot IS DISTINCT FROM snapshot)
        OR
        (event_type = 'routine_deleted.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NULL)
    ),
    CONSTRAINT company_routine_events_snapshot_chk CHECK (
        (from_snapshot IS NULL OR public.company_routine_snapshot_is_valid('routine', from_snapshot))
        AND (snapshot IS NULL OR public.company_routine_snapshot_is_valid('routine', snapshot))
    ),
    CONSTRAINT company_routine_events_identity_chk CHECK (
        public.company_replay_snapshot_identity_matches(from_snapshot, company_id, routine_id, 'id')
        AND public.company_replay_snapshot_identity_matches(snapshot, company_id, routine_id, 'id')
    ),
    CONSTRAINT company_routine_events_version_uq UNIQUE (company_id, routine_id, aggregate_version)
);

CREATE TABLE public.company_routine_run_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    routine_run_id    UUID NOT NULL,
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
    CONSTRAINT company_routine_run_events_version_chk CHECK (aggregate_version > 0),
    CONSTRAINT company_routine_run_events_schema_chk CHECK (schema_version = 1),
    CONSTRAINT company_routine_run_events_kind_chk CHECK (event_type IN (
        'routine_run_baseline.v1', 'routine_run_changed.v1', 'routine_run_deleted.v1'
    )),
    CONSTRAINT company_routine_run_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 256),
    CONSTRAINT company_routine_run_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_routine_run_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_routine_run_events_idempotency_key_chk CHECK (
        idempotency_key IS NULL OR (btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512)
    ),
    CONSTRAINT company_routine_run_events_shape_chk CHECK (
        (event_type = 'routine_run_baseline.v1' AND aggregate_version = 1
            AND from_snapshot IS NULL AND snapshot IS NOT NULL)
        OR
        (event_type = 'routine_run_changed.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NOT NULL
            AND from_snapshot IS DISTINCT FROM snapshot)
        OR
        (event_type = 'routine_run_deleted.v1' AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NULL)
    ),
    CONSTRAINT company_routine_run_events_snapshot_chk CHECK (
        (from_snapshot IS NULL OR public.company_routine_snapshot_is_valid('routine_run', from_snapshot))
        AND (snapshot IS NULL OR public.company_routine_snapshot_is_valid('routine_run', snapshot))
    ),
    CONSTRAINT company_routine_run_events_identity_chk CHECK (
        public.company_replay_snapshot_identity_matches(from_snapshot, company_id, routine_run_id, 'id')
        AND public.company_replay_snapshot_identity_matches(snapshot, company_id, routine_run_id, 'id')
    ),
    CONSTRAINT company_routine_run_events_version_uq UNIQUE (company_id, routine_run_id, aggregate_version)
);

CREATE INDEX company_routine_events_replay_idx
    ON public.company_routine_events(company_id, routine_id, aggregate_version);
CREATE INDEX company_routine_run_events_replay_idx
    ON public.company_routine_run_events(company_id, routine_run_id, aggregate_version);
CREATE UNIQUE INDEX company_routine_events_idempotency_uq
    ON public.company_routine_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;
CREATE UNIQUE INDEX company_routine_run_events_idempotency_uq
    ON public.company_routine_run_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_routine_events IS
    'Canonical immutable routine-definition row snapshots with a redacted secrets digest.';
COMMENT ON TABLE public.company_routine_run_events IS
    'Canonical immutable routine-run row snapshots with credential-shaped environment/receipt values redacted.';

-- Truthful migration-boundary baselines precede projection triggers.
INSERT INTO public.company_routine_events(
    company_id, routine_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT routine.company_id, routine.id, 1, 'routine_baseline.v1', 1, NULL,
       public.company_routine_snapshot_normalize('routine', to_jsonb(routine)),
       'migration:20260810160000', 'migration boundary baseline', '20260810160000'
  FROM public.company_routines AS routine
 ORDER BY routine.company_id, routine.id;

INSERT INTO public.company_routine_run_events(
    company_id, routine_run_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT run.company_id, run.id, 1, 'routine_run_baseline.v1', 1, NULL,
       public.company_routine_snapshot_normalize('routine_run', to_jsonb(run)),
       'migration:20260810160000', 'migration boundary baseline', '20260810160000'
  FROM public.company_routine_runs AS run
 ORDER BY run.company_id, run.id;

CREATE OR REPLACE FUNCTION public.company_routine_event_provenance_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    raw_causation TEXT := NULLIF(current_setting('hsm.event_causation_id', true), '');
    raw_correlation TEXT := NULLIF(current_setting('hsm.event_correlation_id', true), '');
    raw_idempotency TEXT := NULLIF(btrim(current_setting('hsm.event_idempotency_key', true)), '');
    event_aggregate_kind TEXT;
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
    event_aggregate_kind := CASE TG_TABLE_NAME
        WHEN 'company_routine_events' THEN 'routine'
        WHEN 'company_routine_run_events' THEN 'routine_run'
        ELSE NULL
    END;
    IF event_aggregate_kind IS NULL
       OR NOT EXISTS (
           SELECT 1 FROM public.company_event_schema_registry AS schema
            WHERE schema.aggregate_kind = event_aggregate_kind
              AND schema.event_type = NEW.event_type
              AND schema.schema_version = NEW.schema_version
       ) THEN
        RAISE EXCEPTION 'unsupported routine event schema: table %, type %, version %',
            TG_TABLE_NAME, NEW.event_type, NEW.schema_version
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_routine_append_baseline(
    p_aggregate_kind TEXT,
    p_company_id UUID,
    p_aggregate_id UUID,
    p_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    mapping RECORD;
    normalized JSONB;
BEGIN
    SELECT * INTO mapping FROM public.company_routine_event_mapping(p_aggregate_kind);
    IF public.company_projection_rebuild_authorized(p_aggregate_kind) THEN
        RETURN;
    END IF;
    normalized := public.company_routine_snapshot_normalize(p_aggregate_kind, p_snapshot);
    IF NOT public.company_routine_snapshot_is_valid(p_aggregate_kind, normalized)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized, p_company_id, p_aggregate_id, 'id'
       ) THEN
        RAISE EXCEPTION '% baseline identity or shape is invalid', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    EXECUTE format(
        'INSERT INTO public.%I(
             company_id, %I, aggregate_version, event_type, schema_version,
             from_snapshot, snapshot, actor, reason, source_revision
         ) VALUES ($1,$2,1,$3,1,NULL,$4,
             COALESCE(NULLIF(current_setting($5,true),''''),session_user),
             NULLIF(current_setting($6,true),''''),
             NULLIF(current_setting($7,true),''''))',
        mapping.event_table, mapping.aggregate_column
    ) USING
        p_company_id,
        p_aggregate_id,
        mapping.event_prefix || '_baseline.v1',
        normalized,
        'hsm.' || p_aggregate_kind || '_event_actor',
        'hsm.' || p_aggregate_kind || '_event_reason',
        'hsm.' || p_aggregate_kind || '_event_source_revision';
END
$$;

CREATE OR REPLACE FUNCTION public.company_routine_append_transition(
    p_aggregate_kind TEXT,
    p_company_id UUID,
    p_aggregate_id UUID,
    p_from_snapshot JSONB,
    p_to_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    mapping RECORD;
    previous_event RECORD;
    normalized_from JSONB;
    normalized_to JSONB;
    next_event_type TEXT;
BEGIN
    SELECT * INTO mapping FROM public.company_routine_event_mapping(p_aggregate_kind);
    IF public.company_projection_rebuild_authorized(p_aggregate_kind)
       OR (p_aggregate_kind = 'routine_run'
           AND public.company_projection_rebuild_authorized('routine')) THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION '% transition is missing its predecessor', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    normalized_from := public.company_routine_snapshot_normalize(p_aggregate_kind, p_from_snapshot);
    normalized_to := public.company_routine_snapshot_normalize(p_aggregate_kind, p_to_snapshot);
    IF normalized_to IS NOT DISTINCT FROM normalized_from THEN
        RETURN;
    END IF;
    -- The dynamic SELECT below is intentionally kept separate from the
    -- mapping lookup: routine and routine-run ledgers use different key names.
    EXECUTE format(
        'SELECT event.aggregate_version, event.event_type, event.snapshot
           FROM public.%I AS event
          WHERE event.company_id=$1 AND event.%I=$2
          ORDER BY event.aggregate_version DESC LIMIT 1 FOR UPDATE',
        mapping.event_table, mapping.aggregate_column
    ) INTO previous_event USING p_company_id, p_aggregate_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION '% history has no baseline', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = mapping.event_prefix || '_deleted.v1' THEN
        RAISE EXCEPTION 'deleted % history cannot be extended', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM normalized_from THEN
        RAISE EXCEPTION
            '% projection drift: event version % does not match projection',
            p_aggregate_kind, previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;
    next_event_type := CASE WHEN normalized_to IS NULL
        THEN mapping.event_prefix || '_deleted.v1'
        ELSE mapping.event_prefix || '_changed.v1' END;
    EXECUTE format(
        'INSERT INTO public.%I(
             company_id, %I, aggregate_version, event_type, schema_version,
             from_snapshot, snapshot, actor, reason, source_revision
         ) VALUES ($1,$2,$3,$4,1,$5,$6,
             COALESCE(NULLIF(current_setting($7,true),''''),session_user),
             NULLIF(current_setting($8,true),''''),
             NULLIF(current_setting($9,true),''''))',
        mapping.event_table, mapping.aggregate_column
    ) USING
        p_company_id,
        p_aggregate_id,
        previous_event.aggregate_version + 1,
        next_event_type,
        normalized_from,
        normalized_to,
        'hsm.' || p_aggregate_kind || '_event_actor',
        'hsm.' || p_aggregate_kind || '_event_reason',
        'hsm.' || p_aggregate_kind || '_event_source_revision';
END
$$;

CREATE OR REPLACE FUNCTION public.company_routine_projection_baseline_after_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE aggregate_kind TEXT;
BEGIN
    aggregate_kind := CASE TG_TABLE_NAME
        WHEN 'company_routines' THEN 'routine'
        WHEN 'company_routine_runs' THEN 'routine_run'
        ELSE NULL
    END;
    IF aggregate_kind IS NULL THEN
        RAISE EXCEPTION 'unsupported routine projection table %', TG_TABLE_NAME
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_routine_append_baseline(
        aggregate_kind, NEW.company_id, NEW.id, to_jsonb(NEW)
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_routine_projection_before_update()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    aggregate_kind TEXT;
    old_snapshot JSONB;
    new_snapshot JSONB;
BEGIN
    aggregate_kind := CASE TG_TABLE_NAME
        WHEN 'company_routines' THEN 'routine'
        WHEN 'company_routine_runs' THEN 'routine_run'
        ELSE NULL
    END;
    IF aggregate_kind IS NULL THEN
        RAISE EXCEPTION 'unsupported routine projection table %', TG_TABLE_NAME
            USING ERRCODE = 'check_violation';
    END IF;
    IF public.company_projection_rebuild_authorized(aggregate_kind)
       OR (aggregate_kind = 'routine_run'
           AND public.company_projection_rebuild_authorized('routine')) THEN
        RETURN NEW;
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id OR NEW.company_id IS DISTINCT FROM OLD.company_id THEN
        RAISE EXCEPTION '% aggregate identity is immutable', aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF aggregate_kind = 'routine' AND (to_jsonb(NEW) ->> 'slug') IS DISTINCT FROM (to_jsonb(OLD) ->> 'slug') THEN
        RAISE EXCEPTION 'routine slug is immutable' USING ERRCODE = 'check_violation';
    ELSIF aggregate_kind = 'routine_run'
          AND (to_jsonb(NEW) ->> 'routine_id') IS DISTINCT FROM (to_jsonb(OLD) ->> 'routine_id') THEN
        RAISE EXCEPTION 'routine-run routine_id is immutable' USING ERRCODE = 'check_violation';
    END IF;
    old_snapshot := public.company_routine_snapshot_normalize(aggregate_kind, to_jsonb(OLD));
    new_snapshot := public.company_routine_snapshot_normalize(aggregate_kind, to_jsonb(NEW));
    PERFORM public.company_routine_append_transition(
        aggregate_kind, OLD.company_id, OLD.id, old_snapshot, new_snapshot
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_routine_projection_before_delete()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE aggregate_kind TEXT;
BEGIN
    aggregate_kind := CASE TG_TABLE_NAME
        WHEN 'company_routines' THEN 'routine'
        WHEN 'company_routine_runs' THEN 'routine_run'
        ELSE NULL
    END;
    IF aggregate_kind IS NULL THEN
        RAISE EXCEPTION 'unsupported routine projection table %', TG_TABLE_NAME
            USING ERRCODE = 'check_violation';
    END IF;
    IF public.company_projection_rebuild_authorized(aggregate_kind)
       OR (aggregate_kind = 'routine_run'
           AND public.company_projection_rebuild_authorized('routine')) THEN
        RETURN OLD;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_routine_append_transition(
        aggregate_kind, OLD.company_id, OLD.id,
        public.company_routine_snapshot_normalize(aggregate_kind, to_jsonb(OLD)), NULL
    );
    RETURN OLD;
END
$$;

CREATE OR REPLACE FUNCTION public.company_routine_events_forbid_mutation()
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
    RAISE EXCEPTION '% is append-only; % is forbidden', TG_TABLE_NAME, TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE OR REPLACE FUNCTION public.company_routine_tenant_guard()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NEW.owner_agent_id IS NOT NULL
       AND NOT EXISTS (
           SELECT 1 FROM public.company_agents AS agent
            WHERE agent.company_id = NEW.company_id
              AND agent.id = NEW.owner_agent_id
       ) THEN
        RAISE EXCEPTION 'routine owner agent must belong to the same company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_routine_run_tenant_guard()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM public.company_routines AS routine
         WHERE routine.company_id = NEW.company_id AND routine.id = NEW.routine_id
    ) THEN
        RAISE EXCEPTION 'routine-run routine must belong to the same company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    IF NEW.task_id IS NOT NULL
       AND NOT EXISTS (
           SELECT 1 FROM public.tasks AS task
            WHERE task.company_id = NEW.company_id AND task.id = NEW.task_id
       ) THEN
        RAISE EXCEPTION 'routine-run task must belong to the same company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    IF NEW.agent_run_id IS NOT NULL
       AND NOT EXISTS (
           SELECT 1 FROM public.agent_runs AS run
            WHERE run.company_id = NEW.company_id AND run.id = NEW.agent_run_id
       ) THEN
        RAISE EXCEPTION 'routine-run agent run must belong to the same company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS company_routine_events_provenance_before_insert
    ON public.company_routine_events;
CREATE TRIGGER company_routine_events_provenance_before_insert
    BEFORE INSERT ON public.company_routine_events
    FOR EACH ROW EXECUTE FUNCTION public.company_routine_event_provenance_before_insert();
DROP TRIGGER IF EXISTS company_routine_events_append_only ON public.company_routine_events;
CREATE TRIGGER company_routine_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_routine_events
    FOR EACH ROW EXECUTE FUNCTION public.company_routine_events_forbid_mutation();
DROP TRIGGER IF EXISTS company_routine_run_events_provenance_before_insert
    ON public.company_routine_run_events;
CREATE TRIGGER company_routine_run_events_provenance_before_insert
    BEFORE INSERT ON public.company_routine_run_events
    FOR EACH ROW EXECUTE FUNCTION public.company_routine_event_provenance_before_insert();
DROP TRIGGER IF EXISTS company_routine_run_events_append_only ON public.company_routine_run_events;
CREATE TRIGGER company_routine_run_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_routine_run_events
    FOR EACH ROW EXECUTE FUNCTION public.company_routine_events_forbid_mutation();

DROP TRIGGER IF EXISTS company_routines_baseline_after_insert ON public.company_routines;
CREATE TRIGGER company_routines_baseline_after_insert
    AFTER INSERT ON public.company_routines
    FOR EACH ROW EXECUTE FUNCTION public.company_routine_projection_baseline_after_insert();
DROP TRIGGER IF EXISTS company_routines_before_update ON public.company_routines;
CREATE TRIGGER company_routines_before_update
    BEFORE UPDATE ON public.company_routines
    FOR EACH ROW EXECUTE FUNCTION public.company_routine_projection_before_update();
DROP TRIGGER IF EXISTS company_routines_before_delete ON public.company_routines;
CREATE TRIGGER company_routines_before_delete
    BEFORE DELETE ON public.company_routines
    FOR EACH ROW EXECUTE FUNCTION public.company_routine_projection_before_delete();
DROP TRIGGER IF EXISTS company_routines_tenant_guard ON public.company_routines;
CREATE TRIGGER company_routines_tenant_guard
    BEFORE INSERT OR UPDATE OF company_id, owner_agent_id ON public.company_routines
    FOR EACH ROW EXECUTE FUNCTION public.company_routine_tenant_guard();

DROP TRIGGER IF EXISTS company_routine_runs_baseline_after_insert ON public.company_routine_runs;
CREATE TRIGGER company_routine_runs_baseline_after_insert
    AFTER INSERT ON public.company_routine_runs
    FOR EACH ROW EXECUTE FUNCTION public.company_routine_projection_baseline_after_insert();
DROP TRIGGER IF EXISTS company_routine_runs_before_update ON public.company_routine_runs;
CREATE TRIGGER company_routine_runs_before_update
    BEFORE UPDATE ON public.company_routine_runs
    FOR EACH ROW EXECUTE FUNCTION public.company_routine_projection_before_update();
DROP TRIGGER IF EXISTS company_routine_runs_before_delete ON public.company_routine_runs;
CREATE TRIGGER company_routine_runs_before_delete
    BEFORE DELETE ON public.company_routine_runs
    FOR EACH ROW EXECUTE FUNCTION public.company_routine_projection_before_delete();
DROP TRIGGER IF EXISTS company_routine_runs_tenant_guard ON public.company_routine_runs;
CREATE TRIGGER company_routine_runs_tenant_guard
    BEFORE INSERT OR UPDATE OF company_id, routine_id, task_id, agent_run_id
    ON public.company_routine_runs
    FOR EACH ROW EXECUTE FUNCTION public.company_routine_run_tenant_guard();

ALTER TABLE public.company_routine_events ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_routine_events;
CREATE POLICY company_isolation ON public.company_routine_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
ALTER TABLE public.company_routine_run_events ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_routine_run_events;
CREATE POLICY company_isolation ON public.company_routine_run_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

REVOKE INSERT, UPDATE, DELETE ON public.company_routine_events FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_routine_run_events FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_replay_routine_aggregate(
    p_aggregate_kind TEXT,
    p_company_id UUID,
    p_aggregate_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    mapping RECORD;
    event_row RECORD;
    expected_version BIGINT := 1;
    accumulated_snapshot JSONB := NULL;
    saw_event BOOLEAN := FALSE;
    saw_tombstone BOOLEAN := FALSE;
BEGIN
    SELECT * INTO mapping FROM public.company_routine_event_mapping(p_aggregate_kind);
    FOR event_row IN EXECUTE format(
        'SELECT event.aggregate_version, event.event_type,
                event.from_snapshot, event.snapshot
           FROM public.%I AS event
          WHERE event.company_id=$1 AND event.%I=$2
          ORDER BY event.aggregate_version',
        mapping.event_table, mapping.aggregate_column
    ) USING p_company_id, p_aggregate_id LOOP
        saw_event := TRUE;
        IF event_row.from_snapshot IS NOT NULL
           AND NOT public.company_routine_snapshot_is_valid(
               p_aggregate_kind, event_row.from_snapshot
           ) THEN
            RAISE EXCEPTION '% predecessor shape is invalid', p_aggregate_kind
                USING ERRCODE = 'check_violation';
        END IF;
        IF event_row.snapshot IS NOT NULL
           AND NOT public.company_routine_snapshot_is_valid(
               p_aggregate_kind, event_row.snapshot
           ) THEN
            RAISE EXCEPTION '% snapshot shape is invalid', p_aggregate_kind
                USING ERRCODE = 'check_violation';
        END IF;
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.from_snapshot, p_company_id, p_aggregate_id, 'id',
            p_aggregate_kind || ' predecessor'
        );
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.snapshot, p_company_id, p_aggregate_id, 'id',
            p_aggregate_kind
        );
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION '% event version gap: expected %, found %',
                p_aggregate_kind, expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM mapping.event_prefix || '_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION '% version 1 must be a complete baseline', p_aggregate_kind
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION '% history continues after deletion tombstone', p_aggregate_kind
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION '% predecessor mismatch at version %',
                    p_aggregate_kind, event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = mapping.event_prefix || '_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = mapping.event_prefix || '_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported % event shape at version %',
                    p_aggregate_kind, event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION '% history not found', p_aggregate_kind
            USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_replay_routine(
    p_company_id UUID, p_routine_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE sql STABLE SECURITY INVOKER SET search_path = pg_catalog, public
AS $$ SELECT * FROM public.company_replay_routine_aggregate('routine', $1, $2) $$;

CREATE OR REPLACE FUNCTION public.company_replay_routine_run(
    p_company_id UUID, p_routine_run_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE sql STABLE SECURITY INVOKER SET search_path = pg_catalog, public
AS $$ SELECT * FROM public.company_replay_routine_aggregate('routine_run', $1, $2) $$;

CREATE OR REPLACE FUNCTION public.company_routine_projection_snapshot(
    p_aggregate_kind TEXT,
    p_company_id UUID,
    p_aggregate_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    mapping RECORD;
    snapshot JSONB;
BEGIN
    SELECT * INTO mapping FROM public.company_routine_event_mapping(p_aggregate_kind);
    EXECUTE format(
        'SELECT public.company_routine_snapshot_normalize($1,to_jsonb(projection))
           FROM public.%I AS projection
          WHERE projection.company_id=$2 AND projection.id=$3',
        mapping.projection_table
    ) INTO snapshot USING p_aggregate_kind, p_company_id, p_aggregate_id;
    RETURN snapshot;
END
$$;

CREATE OR REPLACE FUNCTION public.company_routine_projection_drift(
    p_aggregate_kind TEXT,
    p_company_id UUID,
    p_aggregate_id UUID
) RETURNS TABLE(
    aggregate_kind TEXT,
    company_id UUID,
    aggregate_id UUID,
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
DECLARE replay_row RECORD;
BEGIN
    SELECT replay.snapshot, replay.aggregate_version, replay.deleted
      INTO replay_row
      FROM public.company_replay_routine_aggregate(
          p_aggregate_kind, p_company_id, p_aggregate_id
      ) AS replay;
    aggregate_kind := p_aggregate_kind;
    company_id := p_company_id;
    aggregate_id := p_aggregate_id;
    projected_snapshot := public.company_routine_projection_snapshot(
        p_aggregate_kind, p_company_id, p_aggregate_id
    );
    replayed_snapshot := replay_row.snapshot;
    aggregate_version := replay_row.aggregate_version;
    has_drift := CASE
        WHEN replay_row.deleted AND projected_snapshot IS NULL THEN FALSE
        WHEN NOT replay_row.deleted
             AND projected_snapshot IS NOT NULL
             AND projected_snapshot IS NOT DISTINCT FROM replay_row.snapshot THEN FALSE
        ELSE TRUE
    END;
    drift_kind := CASE
        WHEN replay_row.deleted AND projected_snapshot IS NULL THEN 'deleted_in_sync'
        WHEN replay_row.deleted THEN 'deleted_projection_present'
        WHEN projected_snapshot IS NULL THEN 'projection_missing'
        WHEN projected_snapshot IS DISTINCT FROM replay_row.snapshot THEN 'snapshot_mismatch'
        ELSE 'in_sync'
    END;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_routine_projection_drift(
    p_company_id UUID, p_routine_id UUID
) RETURNS TABLE(
    company_id UUID, routine_id UUID, projected_snapshot JSONB,
    replayed_snapshot JSONB, aggregate_version BIGINT,
    has_drift BOOLEAN, drift_kind TEXT
)
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path = pg_catalog, public
AS $$
DECLARE row_data RECORD;
BEGIN
    SELECT drift.company_id, drift.aggregate_id, drift.projected_snapshot,
           drift.replayed_snapshot, drift.aggregate_version,
           drift.has_drift, drift.drift_kind
      INTO row_data
      FROM public.company_routine_projection_drift('routine', p_company_id, p_routine_id) AS drift;
    company_id := row_data.company_id;
    routine_id := row_data.aggregate_id;
    projected_snapshot := row_data.projected_snapshot;
    replayed_snapshot := row_data.replayed_snapshot;
    aggregate_version := row_data.aggregate_version;
    has_drift := row_data.has_drift;
    drift_kind := row_data.drift_kind;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_current_routine_replay_checkpoint(
    p_aggregate_kind TEXT,
    p_company_id UUID,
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
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    mapping RECORD;
    checkpoint RECORD;
    head RECORD;
BEGIN
    SELECT * INTO mapping FROM public.company_routine_event_mapping(p_aggregate_kind);
    SELECT candidate.id, candidate.snapshot, candidate.aggregate_version,
           candidate.deleted, candidate.source_event_id
      INTO checkpoint
      FROM public.company_aggregate_replay_checkpoints AS candidate
     WHERE candidate.company_id = p_company_id
       AND candidate.aggregate_kind = p_aggregate_kind
       AND candidate.aggregate_id = p_aggregate_id
     ORDER BY candidate.aggregate_version DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RETURN;
    END IF;
    EXECUTE format(
        'SELECT event.aggregate_version, event.id
           FROM public.%I AS event
          WHERE event.company_id=$1 AND event.%I=$2
          ORDER BY event.aggregate_version DESC LIMIT 1',
        mapping.event_table, mapping.aggregate_column
    ) INTO head USING p_company_id, p_aggregate_id;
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

CREATE OR REPLACE FUNCTION public.company_record_routine_replay_checkpoint(
    p_aggregate_kind TEXT,
    p_company_id UUID,
    p_aggregate_id UUID,
    p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    mapping RECORD;
    existing RECORD;
    replay_row RECORD;
    source_event_id UUID;
    locked_row RECORD;
BEGIN
    SELECT * INTO mapping FROM public.company_routine_event_mapping(p_aggregate_kind);
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'recording routine replay checkpoints requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext(p_aggregate_kind || ':' || p_aggregate_id::TEXT)
    );
    EXECUTE format(
        'SELECT 1 FROM public.%I AS projection
          WHERE projection.company_id=$1 AND projection.id=$2 FOR UPDATE',
        mapping.projection_table
    ) INTO locked_row USING p_company_id, p_aggregate_id;
    EXECUTE format(
        'SELECT 1 FROM public.%I AS event
          WHERE event.company_id=$1 AND event.%I=$2
          ORDER BY event.aggregate_version DESC LIMIT 1 FOR UPDATE',
        mapping.event_table, mapping.aggregate_column
    ) INTO locked_row USING p_company_id, p_aggregate_id;
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = p_aggregate_kind
       AND checkpoint.aggregate_id = p_aggregate_id
       AND checkpoint.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
            'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
            'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', TRUE
        );
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_routine_aggregate(
          p_aggregate_kind, p_company_id, p_aggregate_id
      ) AS replay;
    EXECUTE format(
        'SELECT event.id FROM public.%I AS event
          WHERE event.company_id=$1 AND event.%I=$2
          ORDER BY event.aggregate_version DESC LIMIT 1',
        mapping.event_table, mapping.aggregate_column
    ) INTO source_event_id USING p_company_id, p_aggregate_id;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint % without canonical history', p_aggregate_kind
            USING ERRCODE = 'no_data_found';
    END IF;
    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (
        p_company_id, p_aggregate_kind, p_aggregate_id, replay_row.aggregate_version,
        source_event_id, replay_row.snapshot, replay_row.deleted, p_request_id, session_user
    ) ON CONFLICT DO NOTHING;
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = p_aggregate_kind
       AND checkpoint.aggregate_id = p_aggregate_id
       AND checkpoint.request_id = p_request_id;
    IF existing.aggregate_version IS DISTINCT FROM replay_row.aggregate_version
       OR existing.snapshot IS DISTINCT FROM replay_row.snapshot
       OR existing.deleted IS DISTINCT FROM replay_row.deleted THEN
        RAISE EXCEPTION '% checkpoint request is bound to a different replay', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN jsonb_build_object(
        'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
        'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
        'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_routine_projection(
    p_aggregate_kind TEXT,
    p_company_id UUID,
    p_aggregate_id UUID,
    p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    mapping RECORD;
    existing_receipt RECORD;
    replay_row RECORD;
    source_event_id UUID;
    projection_exists BOOLEAN;
    locked_row RECORD;
    repaired_routine public.company_routines%ROWTYPE;
    repaired_run public.company_routine_runs%ROWTYPE;
    result JSONB;
BEGIN
    SELECT * INTO mapping FROM public.company_routine_event_mapping(p_aggregate_kind);
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'routine projection repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'projection repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext(p_aggregate_kind || ':' || p_aggregate_id::TEXT)
    );
    EXECUTE format(
        'SELECT 1 FROM public.%I AS projection
          WHERE projection.company_id=$1 AND projection.id=$2 FOR UPDATE',
        mapping.projection_table
    ) INTO locked_row USING p_company_id, p_aggregate_id;
    EXECUTE format(
        'SELECT 1 FROM public.%I AS event
          WHERE event.company_id=$1 AND event.%I=$2
          ORDER BY event.aggregate_version DESC LIMIT 1 FOR UPDATE',
        mapping.event_table, mapping.aggregate_column
    ) INTO locked_row USING p_company_id, p_aggregate_id;
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = p_aggregate_kind
       AND receipt.aggregate_id = p_aggregate_id
       AND receipt.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
            'aggregate_id', existing_receipt.aggregate_id, 'aggregate_version', existing_receipt.aggregate_version,
            'deleted', existing_receipt.deleted, 'result', existing_receipt.result, 'idempotent', TRUE
        );
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_routine_aggregate(
          p_aggregate_kind, p_company_id, p_aggregate_id
      ) AS replay;
    EXECUTE format(
        'SELECT EXISTS(SELECT 1 FROM public.%I AS projection
           WHERE projection.company_id=$1 AND projection.id=$2)',
        mapping.projection_table
    ) INTO projection_exists USING p_company_id, p_aggregate_id;
    EXECUTE format(
        'SELECT event.id FROM public.%I AS event
          WHERE event.company_id=$1 AND event.%I=$2
          ORDER BY event.aggregate_version DESC LIMIT 1',
        mapping.event_table, mapping.aggregate_column
    ) INTO source_event_id USING p_company_id, p_aggregate_id;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair % without canonical history', p_aggregate_kind
            USING ERRCODE = 'no_data_found';
    END IF;
    PERFORM set_config('hsm.projection_rebuild_kind', p_aggregate_kind, TRUE);
    IF replay_row.deleted THEN
        EXECUTE format(
            'DELETE FROM public.%I WHERE company_id=$1 AND id=$2',
            mapping.projection_table
        ) USING p_company_id, p_aggregate_id;
    ELSIF p_aggregate_kind = 'routine' THEN
        SELECT * INTO repaired_routine
          FROM jsonb_populate_record(NULL::public.company_routines, replay_row.snapshot);
        IF repaired_routine.id IS DISTINCT FROM p_aggregate_id
           OR repaired_routine.company_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'routine replay snapshot identity mismatch'
                USING ERRCODE = 'check_violation';
        END IF;
        IF NOT projection_exists THEN
            RAISE EXCEPTION
                'routine projection is missing; replay contains only a secrets digest and requires external secret rehydration'
                USING ERRCODE = 'check_violation';
        END IF;
        UPDATE public.company_routines AS target
           SET name = repaired_routine.name,
               description = repaired_routine.description,
               owner_agent_id = repaired_routine.owner_agent_id,
               schedule = repaired_routine.schedule,
               trigger_config = repaired_routine.trigger_config,
               env = repaired_routine.env,
               coalescing = repaired_routine.coalescing,
               actions = repaired_routine.actions,
               status = repaired_routine.status,
               created_at = repaired_routine.created_at,
               updated_at = repaired_routine.updated_at
         WHERE target.company_id = p_company_id AND target.id = p_aggregate_id;
    ELSE
        SELECT * INTO repaired_run
          FROM jsonb_populate_record(NULL::public.company_routine_runs, replay_row.snapshot);
        IF repaired_run.id IS DISTINCT FROM p_aggregate_id
           OR repaired_run.company_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'routine-run replay snapshot identity mismatch'
                USING ERRCODE = 'check_violation';
        END IF;
        IF projection_exists THEN
            UPDATE public.company_routine_runs AS target
               SET routine_id = repaired_run.routine_id,
                   task_id = repaired_run.task_id,
                   agent_run_id = repaired_run.agent_run_id,
                   status = repaired_run.status,
                   env_snapshot = repaired_run.env_snapshot,
                   coalescing_key = repaired_run.coalescing_key,
                   receipt = repaired_run.receipt,
                   started_at = repaired_run.started_at,
                   finished_at = repaired_run.finished_at,
                   created_at = repaired_run.created_at
             WHERE target.company_id = p_company_id AND target.id = p_aggregate_id;
        ELSE
            INSERT INTO public.company_routine_runs VALUES (repaired_run.*);
        END IF;
    END IF;
    result := jsonb_build_object(
        'projection_exists_before', projection_exists, 'repaired', TRUE,
        'deleted', replay_row.deleted, 'aggregate_version', replay_row.aggregate_version,
        'source_event_id', source_event_id,
        'secret_projection_preserved', p_aggregate_kind = 'routine'
    );
    INSERT INTO public.company_projection_repair_receipts(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, request_id, deleted, result, created_by
    ) VALUES (
        p_company_id, p_aggregate_kind, p_aggregate_id, replay_row.aggregate_version,
        source_event_id, p_request_id, replay_row.deleted, result, session_user
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = p_aggregate_kind
       AND receipt.aggregate_id = p_aggregate_id
       AND receipt.request_id = p_request_id;
    RETURN jsonb_build_object(
        'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
        'aggregate_id', existing_receipt.aggregate_id, 'aggregate_version', existing_receipt.aggregate_version,
        'deleted', existing_receipt.deleted, 'result', existing_receipt.result, 'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_export_routine_event_stream_head(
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
    mapping RECORD;
    event_row RECORD;
    expected_version BIGINT := 1;
    event_count BIGINT := 0;
    head_hash TEXT := repeat('0', 64);
    source_event_id UUID;
    frame JSONB;
BEGIN
    SELECT * INTO mapping FROM public.company_routine_event_mapping(p_aggregate_kind);
    FOR event_row IN EXECUTE format(
        'SELECT event.id AS event_id, event.aggregate_version,
                to_jsonb(event) AS event_json
           FROM public.%I AS event
          WHERE event.company_id=$1 AND event.%I=$2
          ORDER BY event.aggregate_version',
        mapping.event_table, mapping.aggregate_column
    ) USING p_company_id, p_aggregate_id LOOP
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION '% event-stream version gap: expected %, found %',
                p_aggregate_kind, expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        frame := jsonb_build_array(
            'company_os.event_stream_head.v1', p_aggregate_kind,
            p_aggregate_id::TEXT, head_hash, event_row.event_json
        );
        head_hash := encode(sha256(convert_to(frame::TEXT, 'UTF8')), 'hex');
        source_event_id := event_row.event_id;
        expected_version := expected_version + 1;
        event_count := event_count + 1;
    END LOOP;
    IF event_count = 0 THEN
        RAISE EXCEPTION '% event-stream history not found', p_aggregate_kind
            USING ERRCODE = 'no_data_found';
    END IF;
    RETURN jsonb_build_object(
        'schema', 'company_os.event_stream_head.v1', 'company_id', p_company_id,
        'aggregate_kind', p_aggregate_kind, 'aggregate_id', p_aggregate_id,
        'aggregate_version', expected_version - 1, 'event_count', event_count,
        'source_event_id', source_event_id, 'head_hash', head_hash
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_register_routine_event_schema(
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
    normalized_family TEXT := regexp_replace(btrim(p_event_type), E'\\.v[0-9]+$', '');
    normalized_decoder TEXT := btrim(p_decoder_ref);
    normalized_mode TEXT := lower(btrim(p_compatibility_mode));
    normalized_upcaster TEXT := NULLIF(btrim(p_upcaster_ref), '');
    normalized_migration TEXT := btrim(p_migration_ref);
BEGIN
    IF p_aggregate_kind NOT IN ('routine', 'routine_run') THEN
        RAISE EXCEPTION 'unsupported routine schema aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'registering event schemas requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_schema_version IS NULL OR p_schema_version <= 0
       OR COALESCE(normalized_event_type, '') = ''
       OR COALESCE(normalized_decoder, '') = ''
       OR COALESCE(normalized_migration, '') = ''
       OR char_length(normalized_event_type) > 256
       OR char_length(normalized_decoder) > 512
       OR char_length(normalized_migration) > 512
       OR normalized_mode IS NULL
       OR normalized_mode NOT IN ('baseline', 'compatible', 'upcast', 'breaking') THEN
        RAISE EXCEPTION 'routine event schema identity or compatibility is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT schema.* INTO existing
      FROM public.company_event_schema_registry AS schema
     WHERE schema.aggregate_kind = p_aggregate_kind
       AND schema.event_type = normalized_event_type
       AND schema.schema_version = p_schema_version;
    IF FOUND THEN
        IF existing.decoder_ref IS DISTINCT FROM normalized_decoder
           OR existing.compatibility_mode IS DISTINCT FROM normalized_mode
           OR existing.predecessor_schema_version IS DISTINCT FROM p_predecessor_schema_version
           OR existing.upcaster_ref IS DISTINCT FROM normalized_upcaster
           OR existing.migration_ref IS DISTINCT FROM normalized_migration THEN
            RAISE EXCEPTION 'routine schema identity is already bound to different evidence'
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
           OR normalized_upcaster IS NOT NULL THEN
            RAISE EXCEPTION 'routine schema version 1 must be a baseline'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        IF normalized_mode = 'baseline'
           OR p_predecessor_schema_version IS NULL
           OR p_predecessor_schema_version <= 0
           OR p_predecessor_schema_version >= p_schema_version
           OR (normalized_mode = 'upcast' AND normalized_upcaster IS NULL)
           OR (normalized_mode <> 'upcast' AND normalized_upcaster IS NOT NULL)
           OR NOT EXISTS (
               SELECT 1 FROM public.company_event_schema_registry AS predecessor
                WHERE predecessor.aggregate_kind = p_aggregate_kind
                  AND regexp_replace(predecessor.event_type, E'\\.v[0-9]+$', '') = normalized_family
                  AND predecessor.schema_version = p_predecessor_schema_version
           ) THEN
            RAISE EXCEPTION 'routine schema predecessor or upcaster is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    INSERT INTO public.company_event_schema_registry(
        aggregate_kind, event_type, schema_version, decoder_ref,
        compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
    ) VALUES (
        p_aggregate_kind, normalized_event_type, p_schema_version::SMALLINT,
        normalized_decoder, normalized_mode, p_predecessor_schema_version::SMALLINT,
        normalized_upcaster, normalized_migration
    );
    RETURN jsonb_build_object(
        'aggregate_kind', p_aggregate_kind, 'event_type', normalized_event_type,
        'schema_version', p_schema_version, 'decoder_ref', normalized_decoder,
        'compatibility_mode', normalized_mode,
        'predecessor_schema_version', p_predecessor_schema_version,
        'upcaster_ref', normalized_upcaster, 'migration_ref', normalized_migration,
        'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_export_event_stream_head(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN ('routine', 'routine_run') THEN
        RETURN public.company_export_routine_event_stream_head(
            p_company_id, p_aggregate_kind, p_aggregate_id
        );
    END IF;
    IF p_aggregate_kind = 'connector_session' THEN
        RETURN public.company_export_connector_session_event_stream_head(
            p_company_id, p_aggregate_id
        );
    END IF;
    IF p_aggregate_kind IN (
        'automation_job', 'runtime_daemon', 'trigger_subscription',
        'review_annotation', 'dri_assignment', 'agent_squad',
        'agent_squad_member'
    ) THEN
        RETURN public.company_export_scheduler_event_stream_head(
            p_company_id, p_aggregate_kind, p_aggregate_id
        );
    END IF;
    RETURN public.company_export_event_stream_head_legacy_v7(
        p_company_id, p_aggregate_kind, p_aggregate_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_current_replay_checkpoint(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID
) RETURNS TABLE(
    checkpoint_id UUID, snapshot JSONB, aggregate_version BIGINT,
    deleted BOOLEAN, source_event_id UUID
)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN ('routine', 'routine_run') THEN
        RETURN QUERY SELECT * FROM public.company_current_routine_replay_checkpoint(
            p_aggregate_kind, p_company_id, p_aggregate_id
        );
        RETURN;
    END IF;
    IF p_aggregate_kind = 'connector_session' THEN
        RETURN QUERY SELECT * FROM public.company_current_connector_session_replay_checkpoint(
            p_company_id, p_aggregate_id
        );
        RETURN;
    END IF;
    IF p_aggregate_kind = 'tool_execution' THEN
        RETURN QUERY SELECT current_tool.checkpoint_id, current_tool.snapshot,
               current_tool.aggregate_version, current_tool.deleted, current_tool.source_event_id
          FROM public.company_current_tool_execution_replay_checkpoint(
              p_company_id, p_aggregate_id
          ) AS current_tool;
        RETURN;
    END IF;
    IF p_aggregate_kind IN (
        'automation_job', 'runtime_daemon', 'trigger_subscription',
        'review_annotation', 'dri_assignment', 'agent_squad',
        'agent_squad_member'
    ) THEN
        RETURN QUERY SELECT current_scheduler.checkpoint_id, current_scheduler.snapshot,
               current_scheduler.aggregate_version, current_scheduler.deleted, current_scheduler.source_event_id
          FROM public.company_current_scheduler_replay_checkpoint(
              p_aggregate_kind, p_company_id, p_aggregate_id
          ) AS current_scheduler;
        RETURN;
    END IF;
    RETURN QUERY SELECT legacy.checkpoint_id, legacy.snapshot,
           legacy.aggregate_version, legacy.deleted, legacy.source_event_id
      FROM public.company_current_replay_checkpoint_memory_legacy_v5(
          p_company_id, p_aggregate_kind, p_aggregate_id
      ) AS legacy;
END
$$;

CREATE OR REPLACE FUNCTION public.company_record_replay_checkpoint(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN ('routine', 'routine_run') THEN
        RETURN public.company_record_routine_replay_checkpoint(
            p_aggregate_kind, p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    IF p_aggregate_kind = 'connector_session' THEN
        RETURN public.company_record_connector_session_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    IF p_aggregate_kind = 'tool_execution' THEN
        RETURN public.company_record_tool_execution_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    IF p_aggregate_kind IN (
        'automation_job', 'runtime_daemon', 'trigger_subscription',
        'review_annotation', 'dri_assignment', 'agent_squad',
        'agent_squad_member'
    ) THEN
        RETURN public.company_record_scheduler_replay_checkpoint(
            p_aggregate_kind, p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_record_replay_checkpoint_memory_legacy_v5(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_projection(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN ('routine', 'routine_run') THEN
        RETURN public.company_rebuild_routine_projection(
            p_aggregate_kind, p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    IF p_aggregate_kind = 'connector_session' THEN
        RETURN public.company_rebuild_connector_session_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    IF p_aggregate_kind = 'tool_execution' THEN
        RETURN public.company_rebuild_tool_execution_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    IF p_aggregate_kind = 'review_annotation' THEN
        RETURN public.company_rebuild_review_annotation_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    IF p_aggregate_kind IN (
        'automation_job', 'runtime_daemon', 'trigger_subscription',
        'dri_assignment', 'agent_squad', 'agent_squad_member'
    ) THEN
        RETURN public.company_rebuild_scheduler_projection(
            p_aggregate_kind, p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_rebuild_projection_memory_legacy_v5(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_register_event_schema(
    p_aggregate_kind TEXT, p_event_type TEXT, p_schema_version INTEGER,
    p_decoder_ref TEXT, p_compatibility_mode TEXT,
    p_predecessor_schema_version INTEGER, p_upcaster_ref TEXT, p_migration_ref TEXT
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind IN ('routine', 'routine_run') THEN
        RETURN public.company_register_routine_event_schema(
            p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
            p_compatibility_mode, p_predecessor_schema_version,
            p_upcaster_ref, p_migration_ref
        );
    END IF;
    IF p_aggregate_kind = 'connector_session' THEN
        RETURN public.company_register_connector_session_event_schema(
            p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
            p_compatibility_mode, p_predecessor_schema_version,
            p_upcaster_ref, p_migration_ref
        );
    END IF;
    IF p_aggregate_kind = 'review_annotation' THEN
        RETURN public.company_register_review_annotation_event_schema(
            p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
            p_compatibility_mode, p_predecessor_schema_version,
            p_upcaster_ref, p_migration_ref
        );
    END IF;
    IF p_aggregate_kind IN (
        'automation_job', 'runtime_daemon', 'trigger_subscription',
        'dri_assignment', 'agent_squad', 'agent_squad_member'
    ) THEN
        RETURN public.company_register_scheduler_event_schema(
            p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
            p_compatibility_mode, p_predecessor_schema_version,
            p_upcaster_ref, p_migration_ref
        );
    END IF;
    RETURN public.company_register_event_schema_legacy_v7(
        p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
        p_compatibility_mode, p_predecessor_schema_version,
        p_upcaster_ref, p_migration_ref
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_routine_run_projection_drift(
    p_company_id UUID, p_routine_run_id UUID
) RETURNS TABLE(
    company_id UUID, routine_run_id UUID, projected_snapshot JSONB,
    replayed_snapshot JSONB, aggregate_version BIGINT,
    has_drift BOOLEAN, drift_kind TEXT
)
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path = pg_catalog, public
AS $$
DECLARE row_data RECORD;
BEGIN
    SELECT drift.company_id, drift.aggregate_id, drift.projected_snapshot,
           drift.replayed_snapshot, drift.aggregate_version,
           drift.has_drift, drift.drift_kind
      INTO row_data
      FROM public.company_routine_projection_drift('routine_run', p_company_id, p_routine_run_id) AS drift;
    company_id := row_data.company_id;
    routine_run_id := row_data.aggregate_id;
    projected_snapshot := row_data.projected_snapshot;
    replayed_snapshot := row_data.replayed_snapshot;
    aggregate_version := row_data.aggregate_version;
    has_drift := row_data.has_drift;
    drift_kind := row_data.drift_kind;
    RETURN NEXT;
END
$$;

REVOKE ALL ON FUNCTION public.company_routine_redact_json(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_routine_redacted_digest_is_valid(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_routine_snapshot_normalize(TEXT, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_routine_snapshot_is_valid(TEXT, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_routine_event_mapping(TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_routine_event_provenance_before_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_routine_append_baseline(TEXT, UUID, UUID, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_routine_append_transition(TEXT, UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_routine_projection_baseline_after_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_routine_projection_before_update() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_routine_projection_before_delete() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_routine_events_forbid_mutation() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_routine_tenant_guard() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_routine_run_tenant_guard() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_routine_aggregate(TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_routine(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_routine_run(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_routine_projection_snapshot(TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_routine_projection_drift(TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_routine_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_routine_run_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_routine_replay_checkpoint(TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_routine_replay_checkpoint(TEXT, UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_routine_projection(TEXT, UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_export_routine_event_stream_head(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_routine_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_record_routine_replay_checkpoint(TEXT, UUID, UUID, UUID),
            public.company_rebuild_routine_projection(TEXT, UUID, UUID, UUID),
            public.company_register_routine_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT),
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID),
            public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_replay_routine(UUID, UUID),
            public.company_replay_routine_run(UUID, UUID),
            public.company_routine_projection_drift(TEXT, UUID, UUID),
            public.company_routine_projection_drift(UUID, UUID),
            public.company_routine_run_projection_drift(UUID, UUID),
            public.company_current_routine_replay_checkpoint(TEXT, UUID, UUID),
            public.company_export_routine_event_stream_head(UUID, TEXT, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_event_stream_head(UUID, TEXT, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_current_routine_replay_checkpoint(TEXT, UUID, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_routine_snapshot_normalize(TEXT, JSONB) IS
    'Deterministically removes routine secrets from replay snapshots and recursively redacts credential-shaped routine-run JSON.';
COMMENT ON FUNCTION public.company_rebuild_routine_projection(TEXT, UUID, UUID, UUID) IS
    'Admin-only routine/routine-run projection repair. Routine secrets are preserved, never replayed from the ledger, and missing secret projections fail closed.';
