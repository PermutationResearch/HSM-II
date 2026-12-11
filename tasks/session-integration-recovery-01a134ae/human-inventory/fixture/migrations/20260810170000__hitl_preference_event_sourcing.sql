-- Immutable history for the non-secret HITL preference projection.
--
-- `hitl_override_events` is already an append-only learning feed, but the
-- learned `hitl_preferences` row was still a mutable cache.  This migration
-- makes each preference a complete-snapshot aggregate while preserving the
-- existing governed writers and the natural `(company_id,user_ref,action_kind)`
-- uniqueness contract.  No bearer credential is present in this row or its
-- event snapshots.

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
            'connector_session', 'routine', 'routine_run',
            'hitl_preference'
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
            'connector_session', 'routine', 'routine_run',
            'hitl_preference'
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
            'connector_session', 'routine', 'routine_run',
            'hitl_preference'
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
            'connector_session', 'routine', 'routine_run',
            'hitl_preference'
        ));

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref,
    migration_ref
)
VALUES
    ('hitl_preference', 'hitl_preference_baseline.v1', 1,
        'company_replay_hitl_preference', 'baseline', NULL, NULL,
        'migration:20260810170000'),
    ('hitl_preference', 'hitl_preference_changed.v1', 1,
        'company_replay_hitl_preference', 'baseline', NULL, NULL,
        'migration:20260810170000'),
    ('hitl_preference', 'hitl_preference_deleted.v1', 1,
        'company_replay_hitl_preference', 'baseline', NULL, NULL,
        'migration:20260810170000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

CREATE OR REPLACE FUNCTION public.company_hitl_preference_snapshot_normalize(
    p_snapshot JSONB
) RETURNS JSONB
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_build_object(
        'id', p_snapshot -> 'id',
        'company_id', p_snapshot -> 'company_id',
        'user_ref', p_snapshot -> 'user_ref',
        'action_kind', p_snapshot -> 'action_kind',
        'mode', p_snapshot -> 'mode',
        'risk_threshold', p_snapshot -> 'risk_threshold',
        'override_count', p_snapshot -> 'override_count',
        'last_override_direction', p_snapshot -> 'last_override_direction',
        'confidence', p_snapshot -> 'confidence',
        'created_at', p_snapshot -> 'created_at',
        'updated_at', p_snapshot -> 'updated_at'
    )
$$;

CREATE OR REPLACE FUNCTION public.company_hitl_preference_snapshot_is_valid(
    p_snapshot JSONB
) RETURNS BOOLEAN
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_typeof(p_snapshot) = 'object'
       AND p_snapshot ?& ARRAY[
           'id', 'company_id', 'user_ref', 'action_kind', 'mode',
           'risk_threshold', 'override_count', 'last_override_direction',
           'confidence', 'created_at', 'updated_at'
       ]
       AND jsonb_typeof(p_snapshot -> 'id') = 'string'
       AND jsonb_typeof(p_snapshot -> 'company_id') = 'string'
       AND jsonb_typeof(p_snapshot -> 'user_ref') = 'string'
       AND jsonb_typeof(p_snapshot -> 'action_kind') = 'string'
       AND jsonb_typeof(p_snapshot -> 'mode') = 'string'
       AND jsonb_typeof(p_snapshot -> 'risk_threshold') = 'number'
       AND jsonb_typeof(p_snapshot -> 'override_count') = 'number'
       AND COALESCE(jsonb_typeof(p_snapshot -> 'last_override_direction') IN ('string', 'null'), FALSE)
       AND jsonb_typeof(p_snapshot -> 'confidence') = 'number'
       AND jsonb_typeof(p_snapshot -> 'created_at') = 'string'
       AND jsonb_typeof(p_snapshot -> 'updated_at') = 'string'
$$;

CREATE TABLE public.company_hitl_preference_events (
    id                       UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id               UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    hitl_preference_id       UUID NOT NULL,
    aggregate_version        BIGINT NOT NULL,
    event_type               TEXT NOT NULL,
    schema_version           SMALLINT NOT NULL DEFAULT 1,
    from_snapshot             JSONB,
    snapshot                  JSONB,
    actor                     TEXT NOT NULL,
    reason                    TEXT,
    source_revision            TEXT,
    causation_id              UUID,
    correlation_id            UUID,
    idempotency_key           TEXT,
    created_at                TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_hitl_preference_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_hitl_preference_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_hitl_preference_events_kind_chk
        CHECK (event_type IN (
            'hitl_preference_baseline.v1',
            'hitl_preference_changed.v1',
            'hitl_preference_deleted.v1'
        )),
    CONSTRAINT company_hitl_preference_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 256),
    CONSTRAINT company_hitl_preference_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_hitl_preference_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_hitl_preference_events_idempotency_key_chk
        CHECK (idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )),
    CONSTRAINT company_hitl_preference_events_shape_chk
        CHECK (
            (event_type = 'hitl_preference_baseline.v1'
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL)
            OR
            (event_type = 'hitl_preference_changed.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot)
            OR
            (event_type = 'hitl_preference_deleted.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL)
        ),
    CONSTRAINT company_hitl_preference_events_snapshot_chk
        CHECK (
            (from_snapshot IS NULL OR public.company_hitl_preference_snapshot_is_valid(from_snapshot))
            AND (snapshot IS NULL OR public.company_hitl_preference_snapshot_is_valid(snapshot))
        ),
    CONSTRAINT company_hitl_preference_events_identity_chk
        CHECK (
            public.company_replay_snapshot_identity_matches(
                from_snapshot, company_id, hitl_preference_id, 'id'
            )
            AND public.company_replay_snapshot_identity_matches(
                snapshot, company_id, hitl_preference_id, 'id'
            )
        ),
    CONSTRAINT company_hitl_preference_events_version_uq
        UNIQUE (company_id, hitl_preference_id, aggregate_version)
);

CREATE INDEX company_hitl_preference_events_replay_idx
    ON public.company_hitl_preference_events(
        company_id, hitl_preference_id, aggregate_version
    );
CREATE UNIQUE INDEX company_hitl_preference_events_idempotency_uq
    ON public.company_hitl_preference_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_hitl_preference_events IS
    'Canonical immutable complete snapshots for learned HITL preferences. The mutable preference row is only a replay cache.';

INSERT INTO public.company_hitl_preference_events(
    company_id, hitl_preference_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT preference.company_id,
       preference.id,
       1,
       'hitl_preference_baseline.v1',
       1,
       NULL,
       public.company_hitl_preference_snapshot_normalize(to_jsonb(preference)),
       'migration:20260810170000',
       'migration boundary baseline',
       '20260810170000'
  FROM public.hitl_preferences AS preference
 ORDER BY preference.company_id, preference.id;

CREATE OR REPLACE FUNCTION public.company_hitl_preference_event_provenance_before_insert()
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
         WHERE schema.aggregate_kind = 'hitl_preference'
           AND schema.event_type = NEW.event_type
           AND schema.schema_version = NEW.schema_version
    ) THEN
        RAISE EXCEPTION
            'unsupported HITL preference event schema: %, version %',
            NEW.event_type, NEW.schema_version
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_hitl_preference_events_forbid_mutation()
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
    RAISE EXCEPTION
        'company_hitl_preference_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE OR REPLACE FUNCTION public.company_hitl_preference_append_baseline(
    p_company_id UUID,
    p_hitl_preference_id UUID,
    p_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE normalized JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('hitl_preference') THEN
        RETURN;
    END IF;
    normalized := public.company_hitl_preference_snapshot_normalize(p_snapshot);
    IF NOT public.company_hitl_preference_snapshot_is_valid(normalized)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized, p_company_id, p_hitl_preference_id, 'id'
       ) THEN
        RAISE EXCEPTION 'HITL preference baseline identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_hitl_preference_events(
        company_id, hitl_preference_id, aggregate_version, event_type,
        schema_version, from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id,
        p_hitl_preference_id,
        1,
        'hitl_preference_baseline.v1',
        1,
        NULL,
        normalized,
        COALESCE(
            NULLIF(current_setting('hsm.hitl_preference_event_actor', true), ''),
            NULLIF(current_setting('hsm.event_actor', true), ''),
            session_user
        ),
        NULLIF(current_setting('hsm.hitl_preference_event_reason', true), ''),
        NULLIF(current_setting('hsm.hitl_preference_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_hitl_preference_append_transition(
    p_company_id UUID,
    p_hitl_preference_id UUID,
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
    next_event_type TEXT;
BEGIN
    IF public.company_projection_rebuild_authorized('hitl_preference') THEN
        RETURN;
    END IF;
    normalized_from := public.company_hitl_preference_snapshot_normalize(p_from_snapshot);
    normalized_to := public.company_hitl_preference_snapshot_normalize(p_to_snapshot);
    IF normalized_to IS NOT DISTINCT FROM normalized_from THEN
        RETURN;
    END IF;
    IF NOT public.company_hitl_preference_snapshot_is_valid(normalized_from)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized_from, p_company_id, p_hitl_preference_id, 'id'
       )
       OR (
           p_to_snapshot IS NOT NULL
           AND (
               NOT public.company_hitl_preference_snapshot_is_valid(normalized_to)
               OR NOT public.company_replay_snapshot_identity_matches(
                   normalized_to, p_company_id, p_hitl_preference_id, 'id'
               )
           )
       ) THEN
        RAISE EXCEPTION 'HITL preference transition identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_hitl_preference_events AS event
     WHERE event.company_id = p_company_id
       AND event.hitl_preference_id = p_hitl_preference_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'HITL preference history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'hitl_preference_deleted.v1' THEN
        RAISE EXCEPTION 'deleted HITL preference history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM normalized_from THEN
        RAISE EXCEPTION
            'HITL preference projection drift: event version % does not match projection',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;
    next_event_type := CASE
        WHEN p_to_snapshot IS NULL THEN 'hitl_preference_deleted.v1'
        ELSE 'hitl_preference_changed.v1'
    END;
    INSERT INTO public.company_hitl_preference_events(
        company_id, hitl_preference_id, aggregate_version, event_type,
        schema_version, from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id,
        p_hitl_preference_id,
        previous_event.aggregate_version + 1,
        next_event_type,
        1,
        normalized_from,
        CASE WHEN p_to_snapshot IS NULL THEN NULL ELSE normalized_to END,
        COALESCE(
            NULLIF(current_setting('hsm.hitl_preference_event_actor', true), ''),
            NULLIF(current_setting('hsm.event_actor', true), ''),
            session_user
        ),
        NULLIF(current_setting('hsm.hitl_preference_event_reason', true), ''),
        NULLIF(current_setting('hsm.hitl_preference_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_hitl_preference_after_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_hitl_preference_append_baseline(
        NEW.company_id, NEW.id, to_jsonb(NEW)
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_hitl_preference_before_update()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('hitl_preference') THEN
        RETURN NEW;
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.user_ref IS DISTINCT FROM OLD.user_ref
       OR NEW.action_kind IS DISTINCT FROM OLD.action_kind THEN
        RAISE EXCEPTION 'HITL preference aggregate identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_hitl_preference_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), to_jsonb(NEW)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_hitl_preference_before_delete()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('hitl_preference') THEN
        RETURN OLD;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_hitl_preference_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), NULL
    );
    RETURN OLD;
END
$$;

DROP TRIGGER IF EXISTS company_hitl_preference_events_provenance_before_insert
    ON public.company_hitl_preference_events;
CREATE TRIGGER company_hitl_preference_events_provenance_before_insert
    BEFORE INSERT ON public.company_hitl_preference_events
    FOR EACH ROW
    EXECUTE FUNCTION public.company_hitl_preference_event_provenance_before_insert();
DROP TRIGGER IF EXISTS company_hitl_preference_events_append_only
    ON public.company_hitl_preference_events;
CREATE TRIGGER company_hitl_preference_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_hitl_preference_events
    FOR EACH ROW
    EXECUTE FUNCTION public.company_hitl_preference_events_forbid_mutation();
DROP TRIGGER IF EXISTS hitl_preferences_after_insert
    ON public.hitl_preferences;
CREATE TRIGGER hitl_preferences_after_insert
    AFTER INSERT ON public.hitl_preferences
    FOR EACH ROW
    EXECUTE FUNCTION public.company_hitl_preference_after_insert();
DROP TRIGGER IF EXISTS hitl_preferences_before_update
    ON public.hitl_preferences;
CREATE TRIGGER hitl_preferences_before_update
    BEFORE UPDATE ON public.hitl_preferences
    FOR EACH ROW
    EXECUTE FUNCTION public.company_hitl_preference_before_update();
DROP TRIGGER IF EXISTS hitl_preferences_before_delete
    ON public.hitl_preferences;
CREATE TRIGGER hitl_preferences_before_delete
    BEFORE DELETE ON public.hitl_preferences
    FOR EACH ROW
    EXECUTE FUNCTION public.company_hitl_preference_before_delete();

ALTER TABLE public.company_hitl_preference_events ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_hitl_preference_events;
CREATE POLICY company_isolation ON public.company_hitl_preference_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
REVOKE INSERT, UPDATE, DELETE ON public.company_hitl_preference_events FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_replay_hitl_preference(
    p_company_id UUID,
    p_hitl_preference_id UUID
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
        SELECT event.aggregate_version, event.event_type,
               event.from_snapshot, event.snapshot
          FROM public.company_hitl_preference_events AS event
         WHERE event.company_id = p_company_id
           AND event.hitl_preference_id = p_hitl_preference_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.from_snapshot IS NOT NULL
           AND NOT public.company_hitl_preference_snapshot_is_valid(event_row.from_snapshot) THEN
            RAISE EXCEPTION 'HITL preference predecessor shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        IF event_row.snapshot IS NOT NULL
           AND NOT public.company_hitl_preference_snapshot_is_valid(event_row.snapshot) THEN
            RAISE EXCEPTION 'HITL preference snapshot shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.from_snapshot, p_company_id, p_hitl_preference_id, 'id',
            'HITL preference predecessor'
        );
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.snapshot, p_company_id, p_hitl_preference_id, 'id',
            'HITL preference'
        );
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION
                'HITL preference event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'hitl_preference_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'HITL preference version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'HITL preference history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'HITL preference predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'hitl_preference_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'hitl_preference_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported HITL preference event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'HITL preference history not found'
            USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_hitl_preference_projection_drift(
    p_company_id UUID,
    p_hitl_preference_id UUID
) RETURNS TABLE(
    company_id UUID,
    hitl_preference_id UUID,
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
BEGIN
    SELECT replay.snapshot, replay.aggregate_version, replay.deleted
      INTO replay_row
      FROM public.company_replay_hitl_preference(
          p_company_id, p_hitl_preference_id
      ) AS replay;
    SELECT public.company_hitl_preference_snapshot_normalize(to_jsonb(preference))
      INTO projected_snapshot
      FROM public.hitl_preferences AS preference
     WHERE preference.company_id = p_company_id
       AND preference.id = p_hitl_preference_id;
    company_id := p_company_id;
    hitl_preference_id := p_hitl_preference_id;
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

CREATE OR REPLACE FUNCTION public.company_current_hitl_preference_replay_checkpoint(
    p_company_id UUID,
    p_hitl_preference_id UUID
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
DECLARE checkpoint RECORD; head RECORD;
BEGIN
    SELECT candidate.id, candidate.snapshot, candidate.aggregate_version,
           candidate.deleted, candidate.source_event_id
      INTO checkpoint
      FROM public.company_aggregate_replay_checkpoints AS candidate
     WHERE candidate.company_id = p_company_id
       AND candidate.aggregate_kind = 'hitl_preference'
       AND candidate.aggregate_id = p_hitl_preference_id
     ORDER BY candidate.aggregate_version DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RETURN;
    END IF;
    SELECT event.aggregate_version, event.id
      INTO head
      FROM public.company_hitl_preference_events AS event
     WHERE event.company_id = p_company_id
       AND event.hitl_preference_id = p_hitl_preference_id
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

CREATE OR REPLACE FUNCTION public.company_record_hitl_preference_replay_checkpoint(
    p_company_id UUID,
    p_hitl_preference_id UUID,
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
    locked_row RECORD;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'recording HITL preference replay checkpoints requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'HITL preference checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('hitl_preference:' || p_hitl_preference_id::TEXT)
    );
    SELECT 1 INTO locked_row
      FROM public.hitl_preferences AS projection
     WHERE projection.company_id = p_company_id
       AND projection.id = p_hitl_preference_id
     FOR UPDATE;
    SELECT 1 INTO locked_row
      FROM public.company_hitl_preference_events AS event
     WHERE event.company_id = p_company_id
       AND event.hitl_preference_id = p_hitl_preference_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'hitl_preference'
       AND checkpoint.aggregate_id = p_hitl_preference_id
       AND checkpoint.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
            'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
            'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', TRUE
        );
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_hitl_preference(
          p_company_id, p_hitl_preference_id
      ) AS replay;
    SELECT event.id INTO source_event_id
      FROM public.company_hitl_preference_events AS event
     WHERE event.company_id = p_company_id
       AND event.hitl_preference_id = p_hitl_preference_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint HITL preference without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (
        p_company_id, 'hitl_preference', p_hitl_preference_id,
        replay_row.aggregate_version, source_event_id, replay_row.snapshot,
        replay_row.deleted, p_request_id, session_user
    ) ON CONFLICT DO NOTHING;
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'hitl_preference'
       AND checkpoint.aggregate_id = p_hitl_preference_id
       AND checkpoint.request_id = p_request_id;
    IF existing.aggregate_version IS DISTINCT FROM replay_row.aggregate_version
       OR existing.snapshot IS DISTINCT FROM replay_row.snapshot
       OR existing.deleted IS DISTINCT FROM replay_row.deleted THEN
        RAISE EXCEPTION 'HITL preference checkpoint request is bound to a different replay'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN jsonb_build_object(
        'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
        'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
        'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_hitl_preference_projection(
    p_company_id UUID,
    p_hitl_preference_id UUID,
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
    repaired public.hitl_preferences%ROWTYPE;
    source_event_id UUID;
    projection_exists BOOLEAN;
    locked_row RECORD;
    result JSONB;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'HITL preference projection repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'HITL preference projection repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('hitl_preference:' || p_hitl_preference_id::TEXT)
    );
    SELECT 1 INTO locked_row
      FROM public.hitl_preferences AS projection
     WHERE projection.company_id = p_company_id
       AND projection.id = p_hitl_preference_id
     FOR UPDATE;
    SELECT 1 INTO locked_row
      FROM public.company_hitl_preference_events AS event
     WHERE event.company_id = p_company_id
       AND event.hitl_preference_id = p_hitl_preference_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'hitl_preference'
       AND receipt.aggregate_id = p_hitl_preference_id
       AND receipt.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
            'aggregate_id', existing_receipt.aggregate_id, 'aggregate_version', existing_receipt.aggregate_version,
            'deleted', existing_receipt.deleted, 'result', existing_receipt.result, 'idempotent', TRUE
        );
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_hitl_preference(
          p_company_id, p_hitl_preference_id
      ) AS replay;
    SELECT EXISTS (
        SELECT 1 FROM public.hitl_preferences AS projection
         WHERE projection.company_id = p_company_id
           AND projection.id = p_hitl_preference_id
    ) INTO projection_exists;
    SELECT event.id INTO source_event_id
      FROM public.company_hitl_preference_events AS event
     WHERE event.company_id = p_company_id
       AND event.hitl_preference_id = p_hitl_preference_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair HITL preference without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    PERFORM set_config('hsm.projection_rebuild_kind', 'hitl_preference', TRUE);
    IF replay_row.deleted THEN
        DELETE FROM public.hitl_preferences
         WHERE company_id = p_company_id AND id = p_hitl_preference_id;
    ELSE
        SELECT * INTO repaired
          FROM jsonb_populate_record(NULL::public.hitl_preferences, replay_row.snapshot);
        IF repaired.id IS DISTINCT FROM p_hitl_preference_id
           OR repaired.company_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'HITL preference replay snapshot identity mismatch'
                USING ERRCODE = 'check_violation';
        END IF;
        IF projection_exists THEN
            UPDATE public.hitl_preferences AS target
               SET mode = repaired.mode,
                   risk_threshold = repaired.risk_threshold,
                   override_count = repaired.override_count,
                   last_override_direction = repaired.last_override_direction,
                   confidence = repaired.confidence,
                   created_at = repaired.created_at,
                   updated_at = repaired.updated_at
             WHERE target.company_id = p_company_id
               AND target.id = p_hitl_preference_id;
        ELSE
            INSERT INTO public.hitl_preferences VALUES (repaired.*);
        END IF;
    END IF;
    result := jsonb_build_object(
        'projection_exists_before', projection_exists,
        'repaired', TRUE,
        'deleted', replay_row.deleted,
        'aggregate_version', replay_row.aggregate_version,
        'source_event_id', source_event_id
    );
    INSERT INTO public.company_projection_repair_receipts(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, request_id, deleted, result, created_by
    ) VALUES (
        p_company_id, 'hitl_preference', p_hitl_preference_id,
        replay_row.aggregate_version, source_event_id, p_request_id,
        replay_row.deleted, result, session_user
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'hitl_preference'
       AND receipt.aggregate_id = p_hitl_preference_id
       AND receipt.request_id = p_request_id;
    RETURN jsonb_build_object(
        'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
        'aggregate_id', existing_receipt.aggregate_id, 'aggregate_version', existing_receipt.aggregate_version,
        'deleted', existing_receipt.deleted, 'result', existing_receipt.result, 'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_export_hitl_preference_event_stream_head(
    p_company_id UUID,
    p_hitl_preference_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_row RECORD;
    expected_version BIGINT := 1;
    event_count BIGINT := 0;
    source_event_id UUID;
    head_hash TEXT := repeat('0', 64);
    frame JSONB;
BEGIN
    FOR event_row IN
        SELECT event.id AS event_id, event.aggregate_version,
               to_jsonb(event) AS event_json
          FROM public.company_hitl_preference_events AS event
         WHERE event.company_id = p_company_id
           AND event.hitl_preference_id = p_hitl_preference_id
         ORDER BY event.aggregate_version
    LOOP
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION
                'HITL preference event-stream version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        frame := jsonb_build_array(
            'company_os.event_stream_head.v1',
            'hitl_preference',
            p_hitl_preference_id::TEXT,
            head_hash,
            event_row.event_json
        );
        head_hash := encode(sha256(convert_to(frame::TEXT, 'UTF8')), 'hex');
        source_event_id := event_row.event_id;
        expected_version := expected_version + 1;
        event_count := event_count + 1;
    END LOOP;
    IF event_count = 0 THEN
        RAISE EXCEPTION 'HITL preference event-stream history not found'
            USING ERRCODE = 'no_data_found';
    END IF;
    RETURN jsonb_build_object(
        'schema', 'company_os.event_stream_head.v1',
        'company_id', p_company_id,
        'aggregate_kind', 'hitl_preference',
        'aggregate_id', p_hitl_preference_id,
        'aggregate_version', expected_version - 1,
        'event_count', event_count,
        'source_event_id', source_event_id,
        'head_hash', head_hash
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_register_hitl_preference_event_schema(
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
    normalized_decoder TEXT := btrim(p_decoder_ref);
    normalized_mode TEXT := lower(btrim(p_compatibility_mode));
    normalized_upcaster TEXT := NULLIF(btrim(p_upcaster_ref), '');
    normalized_migration TEXT := btrim(p_migration_ref);
BEGIN
    IF p_aggregate_kind <> 'hitl_preference' THEN
        RAISE EXCEPTION 'unsupported HITL preference schema aggregate kind %', p_aggregate_kind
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
       OR normalized_mode IS NULL
       OR normalized_mode NOT IN ('baseline', 'compatible', 'upcast', 'breaking') THEN
        RAISE EXCEPTION 'HITL preference schema identity or compatibility is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT schema.* INTO existing
      FROM public.company_event_schema_registry AS schema
     WHERE schema.aggregate_kind = 'hitl_preference'
       AND schema.event_type = normalized_event_type
       AND schema.schema_version = p_schema_version;
    IF FOUND THEN
        IF existing.decoder_ref IS DISTINCT FROM normalized_decoder
           OR existing.compatibility_mode IS DISTINCT FROM normalized_mode
           OR existing.predecessor_schema_version IS DISTINCT FROM p_predecessor_schema_version
           OR existing.upcaster_ref IS DISTINCT FROM normalized_upcaster
           OR existing.migration_ref IS DISTINCT FROM normalized_migration THEN
            RAISE EXCEPTION 'HITL preference schema identity is already bound to different evidence'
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
           OR normalized_upcaster IS NOT NULL THEN
            RAISE EXCEPTION 'HITL preference schema version 1 must be a baseline'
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
                WHERE predecessor.aggregate_kind = 'hitl_preference'
                  AND regexp_replace(predecessor.event_type, E'\\.v[0-9]+$', '') =
                      regexp_replace(normalized_event_type, E'\\.v[0-9]+$', '')
                  AND predecessor.schema_version = p_predecessor_schema_version
           ) THEN
            RAISE EXCEPTION 'HITL preference schema predecessor or upcaster is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    INSERT INTO public.company_event_schema_registry(
        aggregate_kind, event_type, schema_version, decoder_ref,
        compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
    ) VALUES (
        'hitl_preference', normalized_event_type, p_schema_version::SMALLINT,
        normalized_decoder, normalized_mode,
        p_predecessor_schema_version::SMALLINT, normalized_upcaster,
        normalized_migration
    );
    RETURN jsonb_build_object(
        'aggregate_kind', 'hitl_preference', 'event_type', normalized_event_type,
        'schema_version', p_schema_version, 'decoder_ref', normalized_decoder,
        'compatibility_mode', normalized_mode,
        'predecessor_schema_version', p_predecessor_schema_version,
        'upcaster_ref', normalized_upcaster, 'migration_ref', normalized_migration,
        'idempotent', FALSE
    );
END
$$;

-- Preserve the current shared routers behind explicit aliases, then add one
-- closed dispatch branch for this aggregate.  No previous branch is removed.
ALTER FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID)
    RENAME TO company_export_event_stream_head_legacy_v8;
ALTER FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID)
    RENAME TO company_current_replay_checkpoint_legacy_v8;
ALTER FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID)
    RENAME TO company_record_replay_checkpoint_legacy_v8;
ALTER FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
    RENAME TO company_rebuild_projection_legacy_v8;
ALTER FUNCTION public.company_register_event_schema(
    TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT
) RENAME TO company_register_event_schema_legacy_v8;

CREATE OR REPLACE FUNCTION public.company_export_event_stream_head(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID
) RETURNS JSONB
LANGUAGE plpgsql STABLE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind = 'hitl_preference' THEN
        RETURN public.company_export_hitl_preference_event_stream_head(
            p_company_id, p_aggregate_id
        );
    END IF;
    RETURN public.company_export_event_stream_head_legacy_v8(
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
LANGUAGE plpgsql STABLE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind = 'hitl_preference' THEN
        RETURN QUERY SELECT *
          FROM public.company_current_hitl_preference_replay_checkpoint(
              p_company_id, p_aggregate_id
          );
        RETURN;
    END IF;
    RETURN QUERY SELECT legacy.checkpoint_id, legacy.snapshot,
           legacy.aggregate_version, legacy.deleted, legacy.source_event_id
      FROM public.company_current_replay_checkpoint_legacy_v8(
          p_company_id, p_aggregate_kind, p_aggregate_id
      ) AS legacy;
END
$$;

CREATE OR REPLACE FUNCTION public.company_record_replay_checkpoint(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind = 'hitl_preference' THEN
        RETURN public.company_record_hitl_preference_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_record_replay_checkpoint_legacy_v8(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_projection(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind = 'hitl_preference' THEN
        RETURN public.company_rebuild_hitl_preference_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_rebuild_projection_legacy_v8(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_register_event_schema(
    p_aggregate_kind TEXT, p_event_type TEXT, p_schema_version INTEGER,
    p_decoder_ref TEXT, p_compatibility_mode TEXT,
    p_predecessor_schema_version INTEGER, p_upcaster_ref TEXT,
    p_migration_ref TEXT
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind = 'hitl_preference' THEN
        RETURN public.company_register_hitl_preference_event_schema(
            p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
            p_compatibility_mode, p_predecessor_schema_version,
            p_upcaster_ref, p_migration_ref
        );
    END IF;
    RETURN public.company_register_event_schema_legacy_v8(
        p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
        p_compatibility_mode, p_predecessor_schema_version,
        p_upcaster_ref, p_migration_ref
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_hitl_preference_snapshot_normalize(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_hitl_preference_snapshot_is_valid(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_hitl_preference_event_provenance_before_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_hitl_preference_events_forbid_mutation() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_hitl_preference_append_baseline(UUID, UUID, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_hitl_preference_append_transition(UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_hitl_preference_after_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_hitl_preference_before_update() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_hitl_preference_before_delete() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_hitl_preference(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_hitl_preference_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_hitl_preference_replay_checkpoint(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_hitl_preference_replay_checkpoint(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_hitl_preference_projection(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_export_hitl_preference_event_stream_head(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_hitl_preference_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_record_hitl_preference_replay_checkpoint(UUID, UUID, UUID),
            public.company_rebuild_hitl_preference_projection(UUID, UUID, UUID),
            public.company_register_hitl_preference_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT),
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID),
            public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_hitl_preference_events TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_hitl_preference(UUID, UUID),
            public.company_hitl_preference_projection_drift(UUID, UUID),
            public.company_current_hitl_preference_replay_checkpoint(UUID, UUID),
            public.company_export_hitl_preference_event_stream_head(UUID, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_event_stream_head(UUID, TEXT, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_hitl_preference_events TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_hitl_preference(UUID, UUID),
            public.company_hitl_preference_projection_drift(UUID, UUID),
            public.company_current_hitl_preference_replay_checkpoint(UUID, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_hitl_preference_event_stream_head(UUID, UUID),
            public.company_export_event_stream_head(UUID, TEXT, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_replay_hitl_preference(UUID, UUID) IS
    'Deterministic replay of the complete non-secret HITL preference event stream.';
COMMENT ON FUNCTION public.company_rebuild_hitl_preference_projection(UUID, UUID, UUID) IS
    'Admin-only projection repair from canonical HITL preference history; repair never appends a business event.';
COMMENT ON FUNCTION public.company_export_hitl_preference_event_stream_head(UUID, UUID) IS
    'Deterministic SHA-256 head over the complete HITL preference event stream for external anchoring.';
