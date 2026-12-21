-- Immutable tool-capability catalog history.
--
-- `company_tool_catalog` is a disposable projection.  Tool source auth/config
-- is intentionally outside this ledger; snapshots contain the catalog row,
-- the JSON Schema verbatim, and a credential-safe metadata projection.

ALTER TABLE public.company_event_schema_registry
    DROP CONSTRAINT company_event_schema_registry_kind_chk;
ALTER TABLE public.company_event_schema_registry
    ADD CONSTRAINT company_event_schema_registry_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'task_operational', 'task_context',
            'goal', 'project', 'agent', 'memory_entry', 'memory_edge',
            'company', 'run', 'task_run_snapshot', 'run_wait_condition',
            'workflow_frame', 'run_fork', 'run_fork_branch',
            'run_fork_branch_execution_intent', 'active_model',
            'tool_execution', 'automation_job', 'runtime_daemon',
            'trigger_subscription', 'review_annotation', 'dri_assignment',
            'agent_squad', 'agent_squad_member', 'connector_session',
            'routine', 'routine_run', 'hitl_preference', 'context_policy',
            'shared_thread_session', 'agent_channel_membership',
            'connector_account', 'connector_oauth_state', 'principal_token',
            'delegation', 'tool_catalog'
        ));

ALTER TABLE public.company_event_stream_anchors
    DROP CONSTRAINT company_event_stream_anchors_kind_chk;
ALTER TABLE public.company_event_stream_anchors
    ADD CONSTRAINT company_event_stream_anchors_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'task_operational', 'task_context',
            'goal', 'project', 'agent', 'memory_entry', 'memory_edge',
            'company', 'run', 'task_run_snapshot', 'run_wait_condition',
            'workflow_frame', 'run_fork', 'run_fork_branch',
            'run_fork_branch_execution_intent', 'active_model',
            'tool_execution', 'automation_job', 'runtime_daemon',
            'trigger_subscription', 'review_annotation', 'dri_assignment',
            'agent_squad', 'agent_squad_member', 'connector_session',
            'routine', 'routine_run', 'hitl_preference', 'context_policy',
            'shared_thread_session', 'agent_channel_membership',
            'task_operational', 'task_context', 'connector_account',
            'connector_oauth_state', 'principal_token', 'delegation',
            'tool_catalog'
        ));

ALTER TABLE public.company_aggregate_replay_checkpoints
    DROP CONSTRAINT company_aggregate_replay_checkpoints_kind_chk;
ALTER TABLE public.company_aggregate_replay_checkpoints
    ADD CONSTRAINT company_aggregate_replay_checkpoints_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'task_operational', 'task_context',
            'goal', 'project', 'agent', 'memory_entry', 'memory_edge',
            'company', 'run', 'task_run_snapshot', 'run_wait_condition',
            'workflow_frame', 'run_fork', 'run_fork_branch',
            'run_fork_branch_execution_intent', 'active_model',
            'tool_execution', 'automation_job', 'runtime_daemon',
            'trigger_subscription', 'review_annotation', 'dri_assignment',
            'agent_squad', 'agent_squad_member', 'connector_session',
            'routine', 'routine_run', 'hitl_preference', 'context_policy',
            'shared_thread_session', 'agent_channel_membership',
            'connector_account', 'connector_oauth_state', 'principal_token',
            'delegation', 'tool_catalog'
        ));

ALTER TABLE public.company_projection_repair_receipts
    DROP CONSTRAINT company_projection_repair_receipts_kind_chk;
ALTER TABLE public.company_projection_repair_receipts
    ADD CONSTRAINT company_projection_repair_receipts_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'task_operational', 'task_context',
            'goal', 'project', 'agent', 'memory_entry', 'memory_edge',
            'company', 'run', 'task_run_snapshot', 'run_wait_condition',
            'workflow_frame', 'run_fork', 'run_fork_branch',
            'run_fork_branch_execution_intent', 'active_model',
            'tool_execution', 'automation_job', 'runtime_daemon',
            'trigger_subscription', 'review_annotation', 'dri_assignment',
            'agent_squad', 'agent_squad_member', 'connector_session',
            'routine', 'routine_run', 'hitl_preference', 'context_policy',
            'shared_thread_session', 'agent_channel_membership',
            'connector_account', 'connector_oauth_state', 'principal_token',
            'delegation', 'tool_catalog'
        ));

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref,
    migration_ref
)
VALUES
    ('tool_catalog', 'tool_catalog_baseline.v1', 1,
        'company_replay_tool_catalog', 'baseline', NULL, NULL,
        'migration:20260810500000'),
    ('tool_catalog', 'tool_catalog_changed.v1', 1,
        'company_replay_tool_catalog', 'baseline', NULL, NULL,
        'migration:20260810500000'),
    ('tool_catalog', 'tool_catalog_deleted.v1', 1,
        'company_replay_tool_catalog', 'baseline', NULL, NULL,
        'migration:20260810500000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

-- Redact only credential-shaped metadata keys.  JSON Schema is never passed
-- through this function: property names such as `api_key` remain intact.
CREATE OR REPLACE FUNCTION public.company_tool_catalog_redacted_digest_is_valid(
    p_value JSONB
) RETURNS BOOLEAN
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_typeof(p_value) = 'object'
       AND (SELECT count(*) FROM jsonb_object_keys(p_value)) = 2
       AND p_value -> '_redacted' = 'true'::JSONB
       AND jsonb_typeof(p_value -> 'sha256') = 'string'
       AND (p_value ->> 'sha256') ~ '^[0-9a-f]{64}$'
$$;

CREATE OR REPLACE FUNCTION public.company_tool_catalog_redact_meta(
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
            FOR key, value IN
                SELECT object.key, object.value
                  FROM jsonb_each(p_value) AS object
            LOOP
                IF lower(key) ~ '(^|_)(secret|password|token|authorization|private[_-]?key|api[_-]?key)$'
                THEN
                    result := result || jsonb_build_object(
                        key,
                        CASE WHEN public.company_tool_catalog_redacted_digest_is_valid(value)
                             THEN value
                             ELSE jsonb_build_object(
                                 '_redacted', TRUE,
                                 'sha256', encode(
                                     sha256(convert_to(value::TEXT, 'UTF8')), 'hex'
                                 )
                             )
                        END
                    );
                ELSE
                    result := result || jsonb_build_object(
                        key, public.company_tool_catalog_redact_meta(value)
                    );
                END IF;
            END LOOP;
            RETURN result;
        WHEN 'array' THEN
            SELECT COALESCE(
                jsonb_agg(public.company_tool_catalog_redact_meta(item)),
                '[]'::JSONB
            )
              INTO result
              FROM jsonb_array_elements(p_value) AS items(item);
            RETURN result;
        ELSE
            RETURN p_value;
    END CASE;
END
$$;

CREATE OR REPLACE FUNCTION public.company_tool_catalog_snapshot_normalize(
    p_snapshot JSONB
) RETURNS JSONB
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT CASE WHEN p_snapshot IS NULL THEN NULL ELSE jsonb_build_object(
        'id', p_snapshot -> 'id',
        'company_id', p_snapshot -> 'company_id',
        'source_id', p_snapshot -> 'source_id',
        'tool_key', p_snapshot -> 'tool_key',
        'display_name', p_snapshot -> 'display_name',
        'description', p_snapshot -> 'description',
        'schema', p_snapshot -> 'schema',
        'meta', public.company_tool_catalog_redact_meta(p_snapshot -> 'meta'),
        'active', p_snapshot -> 'active',
        'created_at', p_snapshot -> 'created_at',
        'updated_at', p_snapshot -> 'updated_at'
    ) END
$$;

CREATE OR REPLACE FUNCTION public.company_tool_catalog_snapshot_is_valid(
    p_snapshot JSONB
) RETURNS BOOLEAN
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT p_snapshot IS NOT NULL
       AND jsonb_typeof(p_snapshot) = 'object'
       AND p_snapshot ?& ARRAY[
           'id', 'company_id', 'source_id', 'tool_key', 'display_name',
           'description', 'schema', 'meta', 'active', 'created_at',
           'updated_at'
       ]
       AND jsonb_typeof(p_snapshot -> 'id') = 'string'
       AND jsonb_typeof(p_snapshot -> 'company_id') = 'string'
       AND jsonb_typeof(p_snapshot -> 'source_id') IN ('string', 'null')
       AND jsonb_typeof(p_snapshot -> 'tool_key') = 'string'
       AND btrim(p_snapshot ->> 'tool_key') <> ''
       AND jsonb_typeof(p_snapshot -> 'display_name') = 'string'
       AND btrim(p_snapshot ->> 'display_name') <> ''
       AND jsonb_typeof(p_snapshot -> 'description') IN ('string', 'null')
       AND jsonb_typeof(p_snapshot -> 'schema') = 'object'
       AND jsonb_typeof(p_snapshot -> 'meta') = 'object'
       AND (p_snapshot -> 'meta') IS NOT DISTINCT FROM
           public.company_tool_catalog_redact_meta(p_snapshot -> 'meta')
       AND jsonb_typeof(p_snapshot -> 'active') = 'boolean'
       AND jsonb_typeof(p_snapshot -> 'created_at') = 'string'
       AND jsonb_typeof(p_snapshot -> 'updated_at') = 'string'
$$;

CREATE OR REPLACE FUNCTION public.company_tool_catalog_current_snapshot(
    p_company_id UUID,
    p_tool_id UUID
) RETURNS JSONB
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_tool_catalog_snapshot_normalize(to_jsonb(tool))
      FROM public.company_tool_catalog AS tool
     WHERE tool.company_id = p_company_id
       AND tool.id = p_tool_id
$$;

CREATE TABLE public.company_tool_catalog_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    tool_id           UUID NOT NULL,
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
    CONSTRAINT company_tool_catalog_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_tool_catalog_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_tool_catalog_events_kind_chk CHECK (event_type IN (
        'tool_catalog_baseline.v1',
        'tool_catalog_changed.v1',
        'tool_catalog_deleted.v1'
    )),
    CONSTRAINT company_tool_catalog_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 512),
    CONSTRAINT company_tool_catalog_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_tool_catalog_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_tool_catalog_events_idempotency_key_chk CHECK (
        idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )
    ),
    CONSTRAINT company_tool_catalog_events_shape_chk CHECK (
        (event_type = 'tool_catalog_baseline.v1'
            AND aggregate_version = 1
            AND from_snapshot IS NULL
            AND snapshot IS NOT NULL)
        OR
        (event_type = 'tool_catalog_changed.v1'
            AND aggregate_version > 1
            AND from_snapshot IS NOT NULL
            AND snapshot IS NOT NULL
            AND from_snapshot IS DISTINCT FROM snapshot)
        OR
        (event_type = 'tool_catalog_deleted.v1'
            AND aggregate_version > 1
            AND from_snapshot IS NOT NULL
            AND snapshot IS NULL)
    ),
    CONSTRAINT company_tool_catalog_events_snapshot_chk CHECK (
        (from_snapshot IS NULL OR
            public.company_tool_catalog_snapshot_is_valid(from_snapshot))
        AND (snapshot IS NULL OR
            public.company_tool_catalog_snapshot_is_valid(snapshot))
    ),
    CONSTRAINT company_tool_catalog_events_identity_chk CHECK (
        public.company_replay_snapshot_identity_matches(
            from_snapshot, company_id, tool_id, 'id'
        )
        AND public.company_replay_snapshot_identity_matches(
            snapshot, company_id, tool_id, 'id'
        )
    ),
    CONSTRAINT company_tool_catalog_events_version_uq
        UNIQUE (company_id, tool_id, aggregate_version)
);

CREATE INDEX company_tool_catalog_events_replay_idx
    ON public.company_tool_catalog_events(company_id, tool_id, aggregate_version);
CREATE UNIQUE INDEX company_tool_catalog_events_idempotency_uq
    ON public.company_tool_catalog_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_tool_catalog_events IS
    'Canonical immutable tool catalog row snapshots. Tool source auth/config is never copied into this ledger.';

INSERT INTO public.company_tool_catalog_events(
    company_id, tool_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT tool.company_id,
       tool.id,
       1,
       'tool_catalog_baseline.v1',
       1,
       NULL,
       public.company_tool_catalog_snapshot_normalize(to_jsonb(tool)),
       'migration:20260810500000',
       'migration boundary baseline',
       '20260810500000'
  FROM public.company_tool_catalog AS tool
 ORDER BY tool.company_id, tool.id;

CREATE OR REPLACE FUNCTION public.company_tool_catalog_event_provenance_before_insert()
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
         WHERE schema.aggregate_kind = 'tool_catalog'
           AND schema.event_type = NEW.event_type
           AND schema.schema_version = NEW.schema_version
    ) THEN
        RAISE EXCEPTION 'unsupported tool-catalog event schema: %, version %',
            NEW.event_type, NEW.schema_version
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_tool_catalog_append_baseline(
    p_company_id UUID,
    p_tool_id UUID,
    p_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE normalized JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('tool_catalog') THEN
        RETURN;
    END IF;
    normalized := public.company_tool_catalog_snapshot_normalize(p_snapshot);
    IF NOT public.company_tool_catalog_snapshot_is_valid(normalized)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized, p_company_id, p_tool_id, 'id'
       ) THEN
        RAISE EXCEPTION 'tool-catalog baseline identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_tool_catalog_events(
        company_id, tool_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_tool_id, 1, 'tool_catalog_baseline.v1', 1,
        NULL, normalized,
        COALESCE(NULLIF(current_setting('hsm.tool_catalog_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.tool_catalog_event_reason', true), ''),
        NULLIF(current_setting('hsm.tool_catalog_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_tool_catalog_append_transition(
    p_company_id UUID,
    p_tool_id UUID,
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
    normalized_from JSONB;
    normalized_to JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('tool_catalog') THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION 'tool-catalog transition is missing its predecessor'
            USING ERRCODE = 'check_violation';
    END IF;
    normalized_from := public.company_tool_catalog_snapshot_normalize(p_from_snapshot);
    normalized_to := public.company_tool_catalog_snapshot_normalize(p_to_snapshot);
    IF normalized_to IS NOT DISTINCT FROM normalized_from THEN
        RETURN;
    END IF;
    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_tool_catalog_events AS event
     WHERE event.company_id = p_company_id
       AND event.tool_id = p_tool_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'tool-catalog history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'tool_catalog_deleted.v1' THEN
        RAISE EXCEPTION 'deleted tool-catalog history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM normalized_from THEN
        RAISE EXCEPTION
            'tool-catalog projection drift: event version % does not match projection',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_tool_catalog_events(
        company_id, tool_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id,
        p_tool_id,
        previous_event.aggregate_version + 1,
        CASE WHEN normalized_to IS NULL
             THEN 'tool_catalog_deleted.v1'
             ELSE 'tool_catalog_changed.v1' END,
        1,
        normalized_from,
        normalized_to,
        COALESCE(NULLIF(current_setting('hsm.tool_catalog_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.tool_catalog_event_reason', true), ''),
        NULLIF(current_setting('hsm.tool_catalog_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_tool_catalog_source_tenant_guard()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NEW.source_id IS NOT NULL
       AND NOT EXISTS (
           SELECT 1
             FROM public.company_tool_sources AS source
            WHERE source.id = NEW.source_id
              AND source.company_id = NEW.company_id
       ) THEN
        RAISE EXCEPTION 'tool catalog source must belong to the same company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_tool_catalog_projection_baseline_after_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_tool_catalog_append_baseline(
        NEW.company_id, NEW.id, to_jsonb(NEW)
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_tool_catalog_projection_before_update()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('tool_catalog') THEN
        RETURN NEW;
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id THEN
        RAISE EXCEPTION 'tool-catalog aggregate identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.tool_key IS DISTINCT FROM OLD.tool_key THEN
        RAISE EXCEPTION 'tool-catalog tool_key is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_tool_catalog_append_transition(
        OLD.company_id,
        OLD.id,
        to_jsonb(OLD),
        to_jsonb(NEW)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_tool_catalog_projection_before_delete()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('tool_catalog') THEN
        RETURN OLD;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_tool_catalog_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), NULL
    );
    RETURN OLD;
END
$$;

CREATE OR REPLACE FUNCTION public.company_tool_catalog_events_forbid_mutation()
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
    RAISE EXCEPTION 'company_tool_catalog_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

DROP TRIGGER IF EXISTS company_tool_catalog_events_provenance_before_insert
    ON public.company_tool_catalog_events;
CREATE TRIGGER company_tool_catalog_events_provenance_before_insert
    BEFORE INSERT ON public.company_tool_catalog_events
    FOR EACH ROW EXECUTE FUNCTION public.company_tool_catalog_event_provenance_before_insert();
DROP TRIGGER IF EXISTS company_tool_catalog_events_append_only
    ON public.company_tool_catalog_events;
CREATE TRIGGER company_tool_catalog_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_tool_catalog_events
    FOR EACH ROW EXECUTE FUNCTION public.company_tool_catalog_events_forbid_mutation();

DROP TRIGGER IF EXISTS company_tool_catalog_source_tenant_guard
    ON public.company_tool_catalog;
CREATE TRIGGER company_tool_catalog_source_tenant_guard
    BEFORE INSERT OR UPDATE OF company_id, source_id
    ON public.company_tool_catalog
    FOR EACH ROW EXECUTE FUNCTION public.company_tool_catalog_source_tenant_guard();
DROP TRIGGER IF EXISTS company_tool_catalog_baseline_after_insert
    ON public.company_tool_catalog;
CREATE TRIGGER company_tool_catalog_baseline_after_insert
    AFTER INSERT ON public.company_tool_catalog
    FOR EACH ROW EXECUTE FUNCTION public.company_tool_catalog_projection_baseline_after_insert();
DROP TRIGGER IF EXISTS company_tool_catalog_before_update
    ON public.company_tool_catalog;
CREATE TRIGGER company_tool_catalog_before_update
    BEFORE UPDATE ON public.company_tool_catalog
    FOR EACH ROW EXECUTE FUNCTION public.company_tool_catalog_projection_before_update();
DROP TRIGGER IF EXISTS company_tool_catalog_before_delete
    ON public.company_tool_catalog;
CREATE TRIGGER company_tool_catalog_before_delete
    BEFORE DELETE ON public.company_tool_catalog
    FOR EACH ROW EXECUTE FUNCTION public.company_tool_catalog_projection_before_delete();

ALTER TABLE public.company_tool_catalog_events ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_tool_catalog_events;
CREATE POLICY company_isolation ON public.company_tool_catalog_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

REVOKE INSERT, UPDATE, DELETE ON public.company_tool_catalog_events FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_replay_tool_catalog(
    p_company_id UUID,
    p_tool_id UUID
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
    PERFORM public.company_replay_registry_assert_history(
        'tool_catalog', p_company_id, p_tool_id
    );
    FOR event_row IN
        SELECT event.aggregate_version,
               event.event_type,
               event.schema_version,
               event.from_snapshot,
               event.snapshot
          FROM public.company_tool_catalog_events AS event
         WHERE event.company_id = p_company_id
           AND event.tool_id = p_tool_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        PERFORM public.company_replay_registry_assert_event(
            'tool_catalog', event_row.event_type, event_row.schema_version
        );
        IF event_row.from_snapshot IS NOT NULL
           AND NOT public.company_tool_catalog_snapshot_is_valid(event_row.from_snapshot)
        THEN
            RAISE EXCEPTION 'tool-catalog predecessor shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        IF event_row.snapshot IS NOT NULL
           AND NOT public.company_tool_catalog_snapshot_is_valid(event_row.snapshot)
        THEN
            RAISE EXCEPTION 'tool-catalog snapshot shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.from_snapshot, p_company_id, p_tool_id, 'id',
            'tool-catalog predecessor'
        );
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.snapshot, p_company_id, p_tool_id, 'id',
            'tool-catalog snapshot'
        );
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'tool-catalog event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'tool_catalog_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'tool-catalog version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'tool-catalog history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'tool-catalog predecessor mismatch at version %',
                    event_row.aggregate_version USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'tool_catalog_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'tool_catalog_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported tool-catalog event shape at version %',
                    event_row.aggregate_version USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'tool-catalog history not found' USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_tool_catalog_projection_drift(
    p_company_id UUID,
    p_tool_id UUID
) RETURNS TABLE(
    company_id UUID,
    tool_id UUID,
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
      FROM public.company_replay_tool_catalog(p_company_id, p_tool_id) AS replay;
    projected_snapshot := public.company_tool_catalog_current_snapshot(
        p_company_id, p_tool_id
    );
    company_id := p_company_id;
    tool_id := p_tool_id;
    replayed_snapshot := replay_row.snapshot;
    aggregate_version := replay_row.aggregate_version;
    has_drift := CASE
        WHEN replay_row.deleted AND projected_snapshot IS NULL THEN FALSE
        WHEN NOT replay_row.deleted AND projected_snapshot IS NOT NULL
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

CREATE OR REPLACE FUNCTION public.company_current_tool_catalog_replay_checkpoint(
    p_company_id UUID,
    p_tool_id UUID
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
    replay RECORD;
BEGIN
    SELECT candidate.*
      INTO checkpoint
      FROM public.company_aggregate_replay_checkpoints AS candidate
     WHERE candidate.company_id = p_company_id
       AND candidate.aggregate_kind = 'tool_catalog'
       AND candidate.aggregate_id = p_tool_id
     ORDER BY candidate.aggregate_version DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RETURN;
    END IF;
    SELECT event.aggregate_version, event.id
      INTO head
      FROM public.company_tool_catalog_events AS event
     WHERE event.company_id = p_company_id
       AND event.tool_id = p_tool_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF head.aggregate_version IS NULL
       OR checkpoint.aggregate_version IS DISTINCT FROM head.aggregate_version
       OR checkpoint.source_event_id IS DISTINCT FROM head.id THEN
        RETURN;
    END IF;
    SELECT replay_row.*
      INTO replay
      FROM public.company_replay_tool_catalog(p_company_id, p_tool_id) AS replay_row;
    IF replay.aggregate_version IS DISTINCT FROM checkpoint.aggregate_version
       OR replay.deleted IS DISTINCT FROM checkpoint.deleted
       OR replay.snapshot IS DISTINCT FROM checkpoint.snapshot THEN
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

CREATE OR REPLACE FUNCTION public.company_record_tool_catalog_replay_checkpoint(
    p_company_id UUID,
    p_tool_id UUID,
    p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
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
        RAISE EXCEPTION 'recording replay checkpoints requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'tool-catalog checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT), hashtext('tool_catalog:' || p_tool_id::TEXT)
    );
    SELECT checkpoint.*
      INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'tool_catalog'
       AND checkpoint.aggregate_id = p_tool_id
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
    SELECT replay.* INTO replay_row
      FROM public.company_replay_tool_catalog(p_company_id, p_tool_id) AS replay;
    SELECT event.id INTO source_event_id
      FROM public.company_tool_catalog_events AS event
     WHERE event.company_id = p_company_id
       AND event.tool_id = p_tool_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint tool catalog without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (
        p_company_id, 'tool_catalog', p_tool_id, replay_row.aggregate_version,
        source_event_id, replay_row.snapshot, replay_row.deleted,
        p_request_id, session_user
    ) ON CONFLICT DO NOTHING;
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'tool_catalog'
       AND checkpoint.aggregate_id = p_tool_id
       AND checkpoint.request_id = p_request_id;
    IF NOT FOUND THEN
        SELECT checkpoint.* INTO existing
          FROM public.company_aggregate_replay_checkpoints AS checkpoint
         WHERE checkpoint.company_id = p_company_id
           AND checkpoint.aggregate_kind = 'tool_catalog'
           AND checkpoint.aggregate_id = p_tool_id
           AND checkpoint.aggregate_version = replay_row.aggregate_version;
        IF NOT FOUND OR existing.snapshot IS DISTINCT FROM replay_row.snapshot
           OR existing.deleted IS DISTINCT FROM replay_row.deleted THEN
            RAISE EXCEPTION 'tool-catalog checkpoint version already belongs to a different replay'
                USING ERRCODE = 'check_violation';
        END IF;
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

CREATE OR REPLACE FUNCTION public.company_rebuild_tool_catalog_projection(
    p_company_id UUID,
    p_tool_id UUID,
    p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing_receipt RECORD;
    replay_row RECORD;
    source_event_id UUID;
    result JSONB;
    current_snapshot JSONB;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'projection repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'tool-catalog repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT), hashtext('tool_catalog:' || p_tool_id::TEXT)
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'tool_catalog'
       AND receipt.aggregate_id = p_tool_id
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
    SELECT replay.* INTO replay_row
      FROM public.company_replay_tool_catalog(p_company_id, p_tool_id) AS replay;
    SELECT event.id INTO source_event_id
      FROM public.company_tool_catalog_events AS event
     WHERE event.company_id = p_company_id
       AND event.tool_id = p_tool_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair tool catalog without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;

    PERFORM set_config('hsm.projection_rebuild_kind', 'tool_catalog', TRUE);
    IF replay_row.deleted THEN
        DELETE FROM public.company_tool_catalog
         WHERE company_id = p_company_id
           AND (id = p_tool_id OR id = (replay_row.snapshot ->> 'id')::UUID);
        current_snapshot := NULL;
    ELSE
        DELETE FROM public.company_tool_catalog
         WHERE company_id = p_company_id
           AND (id = p_tool_id OR tool_key = replay_row.snapshot ->> 'tool_key');
        INSERT INTO public.company_tool_catalog(
            id, company_id, source_id, tool_key, display_name, description,
            schema, meta, active, created_at, updated_at
        ) VALUES (
            (replay_row.snapshot ->> 'id')::UUID,
            (replay_row.snapshot ->> 'company_id')::UUID,
            NULLIF(replay_row.snapshot ->> 'source_id', '')::UUID,
            replay_row.snapshot ->> 'tool_key',
            replay_row.snapshot ->> 'display_name',
            replay_row.snapshot ->> 'description',
            replay_row.snapshot -> 'schema',
            replay_row.snapshot -> 'meta',
            (replay_row.snapshot ->> 'active')::BOOLEAN,
            (replay_row.snapshot ->> 'created_at')::TIMESTAMPTZ,
            (replay_row.snapshot ->> 'updated_at')::TIMESTAMPTZ
        );
        current_snapshot := public.company_tool_catalog_current_snapshot(
            p_company_id, p_tool_id
        );
    END IF;
    result := jsonb_build_object(
        'schema', 'company_os.tool_catalog_projection_repair.v1',
        'projection', 'company_tool_catalog',
        'drift_repaired', current_snapshot IS DISTINCT FROM replay_row.snapshot,
        'snapshot', current_snapshot
    );
    INSERT INTO public.company_projection_repair_receipts(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, request_id, deleted, result, created_by
    ) VALUES (
        p_company_id, 'tool_catalog', p_tool_id, replay_row.aggregate_version,
        source_event_id, p_request_id, replay_row.deleted, result, session_user
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'tool_catalog'
       AND receipt.aggregate_id = p_tool_id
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

COMMENT ON FUNCTION public.company_replay_tool_catalog(UUID, UUID) IS
    'Deterministically replays the immutable tool catalog stream; source auth/config is never part of the result.';
COMMENT ON FUNCTION public.company_tool_catalog_projection_drift(UUID, UUID) IS
    'Compares the disposable tool catalog row with canonical replay.';
COMMENT ON FUNCTION public.company_current_tool_catalog_replay_checkpoint(UUID, UUID) IS
    'Returns a tool catalog checkpoint only when its source event is the current canonical head and its snapshot matches replay.';
COMMENT ON FUNCTION public.company_record_tool_catalog_replay_checkpoint(UUID, UUID, UUID) IS
    'Admin-only append of a tool catalog replay checkpoint.';
COMMENT ON FUNCTION public.company_rebuild_tool_catalog_projection(UUID, UUID, UUID) IS
    'Admin-only repair of the disposable tool catalog projection from canonical history.';

REVOKE ALL ON FUNCTION public.company_tool_catalog_redact_meta(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_tool_catalog_redacted_digest_is_valid(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_tool_catalog_snapshot_normalize(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_tool_catalog_snapshot_is_valid(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_tool_catalog_current_snapshot(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_tool_catalog(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_tool_catalog_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_tool_catalog_replay_checkpoint(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_tool_catalog_replay_checkpoint(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_tool_catalog_projection(UUID, UUID, UUID) FROM PUBLIC;

DO $$
DECLARE role_name TEXT;
BEGIN
    FOREACH role_name IN ARRAY ARRAY[
        'hsm_admin', 'hsm_company_runtime', 'hsm_company_readonly',
        'hsm_company_executor', 'hsm_company_reconciler'
    ] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = role_name) THEN
            EXECUTE format(
                'GRANT EXECUTE ON FUNCTION public.company_tool_catalog_current_snapshot(UUID,UUID), public.company_replay_tool_catalog(UUID,UUID), public.company_tool_catalog_projection_drift(UUID,UUID) TO %I',
                role_name
            );
        END IF;
    END LOOP;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_record_tool_catalog_replay_checkpoint(UUID, UUID, UUID),
            public.company_rebuild_tool_catalog_projection(UUID, UUID, UUID)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_current_tool_catalog_replay_checkpoint(UUID, UUID)
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_current_tool_catalog_replay_checkpoint(UUID, UUID)
            TO hsm_company_readonly;
    END IF;
END
$$;

-- Keep the registry-aware replay boundary closed over the new decoder and
-- event table.  These are additive edits to the already-installed dispatch
-- functions, so later migrations do not get overwritten wholesale.
DO $do$
DECLARE
    definition TEXT;
    marker TEXT;
    insertion TEXT;
BEGIN
    SELECT pg_get_functiondef(
        'public.company_replay_registry_assert_event(text,text,integer)'::regprocedure
    ) INTO definition;
    IF definition NOT LIKE '%company_replay_tool_catalog%' THEN
        marker := $marker$              ('connector_oauth_state', 'company_replay_connector_oauth_state'),$marker$;
        insertion := $insertion$              ('tool_catalog', 'company_replay_tool_catalog'),
$insertion$;
        IF strpos(definition, marker) = 0 THEN
            RAISE EXCEPTION 'cannot locate replay decoder allowlist insertion point';
        END IF;
        EXECUTE replace(definition, marker, insertion || marker);
    END IF;

    SELECT pg_get_functiondef(
        'public.company_replay_registry_assert_history(text,uuid,uuid)'::regprocedure
    ) INTO definition;
    IF definition NOT LIKE '%WHEN ''tool_catalog'' THEN%' THEN
        marker := $marker$            WHEN 'connector_oauth_state' THEN$marker$;
        insertion := $insertion$            WHEN 'tool_catalog' THEN
                event_table := 'company_tool_catalog_events';
                aggregate_column := 'tool_id';
$insertion$;
        IF strpos(definition, marker) = 0 THEN
            RAISE EXCEPTION 'cannot locate replay history mapping insertion point';
        END IF;
        EXECUTE replace(definition, marker, insertion || marker);
    END IF;
END
$do$;

-- Reassert the complete public wrapper definitions.  This keeps the route
-- stable even when a prior wrapper has a slightly different indentation or
-- guard shape, which is common after forward-only repair migrations.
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
    IF p_aggregate_kind = 'tool_catalog' THEN
        RETURN QUERY
        SELECT current_tool.checkpoint_id,
               current_tool.snapshot,
               current_tool.aggregate_version,
               current_tool.deleted,
               current_tool.source_event_id
          FROM public.company_current_tool_catalog_replay_checkpoint(
              p_company_id, p_aggregate_id
          ) AS current_tool;
        RETURN;
    ELSIF p_aggregate_kind = 'workflow_frame' THEN
        RETURN QUERY
        SELECT current_frame.checkpoint_id,
               current_frame.snapshot,
               current_frame.aggregate_version,
               FALSE::BOOLEAN,
               current_frame.source_event_id
          FROM public.company_current_workflow_frame_replay_checkpoint(
              p_company_id, p_aggregate_id
          ) AS current_frame;
        RETURN;
    ELSIF p_aggregate_kind IN (
        'run_fork', 'run_fork_branch',
        'run_fork_branch_execution_intent', 'active_model'
    ) THEN
        IF p_aggregate_kind = 'active_model'
           AND p_aggregate_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'active-model checkpoint aggregate_id must equal company_id'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN QUERY
        SELECT current_fork.checkpoint_id,
               current_fork.snapshot,
               current_fork.aggregate_version,
               FALSE::BOOLEAN,
               current_fork.source_event_id
          FROM public.company_current_run_fork_replay_checkpoint(
              p_company_id, p_aggregate_kind, p_aggregate_id
          ) AS current_fork;
        RETURN;
    END IF;

    RETURN QUERY
    SELECT legacy.checkpoint_id,
           legacy.snapshot,
           legacy.aggregate_version,
           legacy.deleted,
           legacy.source_event_id
      FROM public.company_current_replay_checkpoint_legacy_v16(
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
DECLARE
    current_checkpoint RECORD;
BEGIN
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    IF p_aggregate_kind = 'tool_catalog' THEN
        RETURN public.company_record_tool_catalog_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'workflow_frame' THEN
        SELECT typed_current.*
          INTO current_checkpoint
          FROM public.company_current_replay_checkpoint(
              p_company_id, p_aggregate_kind, p_aggregate_id
          ) AS typed_current;
        IF FOUND THEN
            RETURN jsonb_build_object(
                'checkpoint_id', current_checkpoint.checkpoint_id,
                'aggregate_version', current_checkpoint.aggregate_version,
                'snapshot', current_checkpoint.snapshot,
                'deleted', current_checkpoint.deleted,
                'idempotent', FALSE
            );
        END IF;
        RETURN public.company_record_workflow_frame_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind IN (
        'run_fork', 'run_fork_branch',
        'run_fork_branch_execution_intent', 'active_model'
    ) THEN
        IF p_aggregate_kind = 'active_model'
           AND p_aggregate_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'active-model checkpoint aggregate_id must equal company_id'
                USING ERRCODE = 'check_violation';
        END IF;
        SELECT typed_current.*
          INTO current_checkpoint
          FROM public.company_current_replay_checkpoint(
              p_company_id, p_aggregate_kind, p_aggregate_id
          ) AS typed_current;
        IF FOUND THEN
            RETURN jsonb_build_object(
                'checkpoint_id', current_checkpoint.checkpoint_id,
                'aggregate_version', current_checkpoint.aggregate_version,
                'snapshot', current_checkpoint.snapshot,
                'deleted', current_checkpoint.deleted,
                'idempotent', FALSE
            );
        END IF;
        RETURN public.company_record_run_fork_replay_checkpoint(
            p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
        );
    END IF;

    RETURN public.company_record_replay_checkpoint_legacy_v16(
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
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'projection repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    IF p_aggregate_kind = 'tool_catalog' THEN
        RETURN public.company_rebuild_tool_catalog_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'workflow_frame' THEN
        RETURN public.company_rebuild_workflow_frame(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'run_fork' THEN
        RETURN public.company_rebuild_run_fork(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'run_fork_branch' THEN
        RETURN public.company_rebuild_run_fork_branch(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'run_fork_branch_execution_intent' THEN
        RETURN public.company_rebuild_run_fork_branch_execution_intent(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'active_model' THEN
        IF p_aggregate_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'active-model repair aggregate_id must equal company_id'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN public.company_rebuild_active_model(p_company_id, p_request_id);
    END IF;

    RETURN public.company_rebuild_projection_legacy_v16(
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
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_current_replay_checkpoint(UUID, TEXT, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_current_replay_checkpoint(UUID, TEXT, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;

-- Cross-ledger command envelopes must recognize and bind this event table
-- whenever a complete causation/correlation/idempotency envelope is used.
DO $do$
DECLARE
    definition TEXT;
    marker TEXT;
    insertion TEXT;
BEGIN
    SELECT pg_get_functiondef(
        'public.company_event_command_aggregate_kind(text)'::regprocedure
    ) INTO definition;
    IF definition NOT LIKE '%company_tool_catalog_events%' THEN
        marker := $marker$        WHEN 'company_connector_oauth_state_events' THEN 'connector_oauth_state'$marker$;
        insertion := $insertion$        WHEN 'company_tool_catalog_events' THEN 'tool_catalog'
        $insertion$;
        IF strpos(definition, marker) = 0 THEN
            RAISE EXCEPTION 'cannot locate command aggregate mapping insertion point';
        END IF;
        EXECUTE replace(definition, marker, insertion || E'\n' || marker);
    END IF;
END
$do$;

DROP TRIGGER IF EXISTS company_event_command_after_insert
    ON public.company_tool_catalog_events;
CREATE TRIGGER company_event_command_after_insert
    AFTER INSERT ON public.company_tool_catalog_events
    FOR EACH ROW EXECUTE FUNCTION public.company_event_command_after_insert();

-- Extend the external head exporter behind the tenant-bound public wrapper.
DO $do$
DECLARE
    definition TEXT;
    marker TEXT;
    insertion TEXT;
BEGIN
    SELECT pg_get_functiondef(
        'public.company_export_event_stream_head_unbound_v17(uuid,text,uuid)'::regprocedure
    ) INTO definition;
    IF definition NOT LIKE '%company_tool_catalog_events%' THEN
        marker := $marker$        WHEN 'connector_oauth_state' THEN$marker$;
        insertion := $insertion$        WHEN 'tool_catalog' THEN
            event_table := 'company_tool_catalog_events';
            aggregate_column := 'tool_id';
$insertion$;
        IF strpos(definition, marker) = 0 THEN
            RAISE EXCEPTION 'cannot locate external head mapping insertion point';
        END IF;
        EXECUTE replace(definition, marker, insertion || marker);
    END IF;
END
$do$;

-- The public checkpoint/repair APIs are wrapper chains.  Add the typed tool
-- catalog route before the legacy fallback, preserving the existing role and
-- tenant boundaries.
DO $do$
DECLARE
    definition TEXT;
    marker TEXT;
    insertion TEXT;
BEGIN
    SELECT pg_get_functiondef(
        'public.company_current_replay_checkpoint(uuid,text,uuid)'::regprocedure
    ) INTO definition;
    IF definition NOT LIKE '%company_current_tool_catalog_replay_checkpoint%' THEN
        marker := $marker$BEGIN
    IF p_aggregate_kind = 'workflow_frame' THEN$marker$;
        insertion := $insertion$BEGIN
    IF p_aggregate_kind = 'tool_catalog' THEN
        RETURN QUERY
        SELECT current_tool.checkpoint_id,
               current_tool.snapshot,
               current_tool.aggregate_version,
               current_tool.deleted,
               current_tool.source_event_id
          FROM public.company_current_tool_catalog_replay_checkpoint(
              p_company_id, p_aggregate_id
          ) AS current_tool;
        RETURN;
    ELSIF p_aggregate_kind = 'workflow_frame' THEN$insertion$;
        IF strpos(definition, marker) > 0 THEN
            EXECUTE replace(definition, marker, insertion);
        END IF;
    END IF;

    SELECT pg_get_functiondef(
        'public.company_record_replay_checkpoint(uuid,text,uuid,uuid)'::regprocedure
    ) INTO definition;
    IF definition NOT LIKE '%company_record_tool_catalog_replay_checkpoint%' THEN
        marker := $marker$    IF p_aggregate_kind = 'workflow_frame' THEN$marker$;
        insertion := $insertion$    IF p_aggregate_kind = 'tool_catalog' THEN
        RETURN public.company_record_tool_catalog_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    IF p_aggregate_kind = 'workflow_frame' THEN$insertion$;
        IF strpos(definition, marker) > 0 THEN
            EXECUTE replace(definition, marker, insertion);
        END IF;
    END IF;

    SELECT pg_get_functiondef(
        'public.company_rebuild_projection(uuid,text,uuid,uuid)'::regprocedure
    ) INTO definition;
    IF definition NOT LIKE '%company_rebuild_tool_catalog_projection%' THEN
        marker := $marker$BEGIN
    IF p_aggregate_kind = 'workflow_frame' THEN$marker$;
        insertion := $insertion$BEGIN
    IF p_aggregate_kind = 'tool_catalog' THEN
        RETURN public.company_rebuild_tool_catalog_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'workflow_frame' THEN$insertion$;
        IF strpos(definition, marker) > 0 THEN
            EXECUTE replace(definition, marker, insertion);
        END IF;
    END IF;
END
$do$;
