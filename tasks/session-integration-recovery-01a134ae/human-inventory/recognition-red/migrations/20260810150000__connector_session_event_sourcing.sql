-- Immutable connector-session history.
--
-- Connector accounts and OAuth state intentionally remain outside this lane:
-- they contain credential material and token lifecycle state.  A connector
-- session contains only tenant-scoped routing/context state, so its complete
-- row image can be replayed without copying secrets into the event ledger.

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
            'connector_session'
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
            'connector_session'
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
            'connector_session'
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
            'connector_session'
        ));

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref,
    migration_ref
)
VALUES
    ('connector_session', 'connector_session_baseline.v1', 1,
        'company_replay_connector_session', 'baseline', NULL, NULL,
        'migration:20260810150000'),
    ('connector_session', 'connector_session_changed.v1', 1,
        'company_replay_connector_session', 'baseline', NULL, NULL,
        'migration:20260810150000'),
    ('connector_session', 'connector_session_deleted.v1', 1,
        'company_replay_connector_session', 'baseline', NULL, NULL,
        'migration:20260810150000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

CREATE OR REPLACE FUNCTION public.company_connector_session_snapshot_is_valid(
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
           'id', 'company_id', 'session_key', 'user_ref', 'thread_id',
           'linked_accounts', 'preferred_connectors', 'allowed_toolkits',
           'context_meta', 'status', 'last_active_at', 'created_at',
           'updated_at'
       ]
       AND jsonb_typeof(p_snapshot -> 'id') = 'string'
       AND jsonb_typeof(p_snapshot -> 'company_id') = 'string'
       AND jsonb_typeof(p_snapshot -> 'session_key') = 'string'
       AND jsonb_typeof(p_snapshot -> 'user_ref') IN ('string', 'null')
       AND jsonb_typeof(p_snapshot -> 'thread_id') IN ('string', 'null')
       AND jsonb_typeof(p_snapshot -> 'linked_accounts') = 'array'
       AND jsonb_typeof(p_snapshot -> 'preferred_connectors') = 'array'
       AND jsonb_typeof(p_snapshot -> 'allowed_toolkits') = 'array'
       AND jsonb_typeof(p_snapshot -> 'context_meta') = 'object'
       AND jsonb_typeof(p_snapshot -> 'status') = 'string'
       AND jsonb_typeof(p_snapshot -> 'last_active_at') = 'string'
       AND jsonb_typeof(p_snapshot -> 'created_at') = 'string'
       AND jsonb_typeof(p_snapshot -> 'updated_at') = 'string'
       AND btrim(p_snapshot ->> 'session_key') <> '';
$$;

CREATE TABLE public.company_connector_session_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    session_id        UUID NOT NULL,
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
    CONSTRAINT company_connector_session_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_connector_session_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_connector_session_events_kind_chk
        CHECK (event_type IN (
            'connector_session_baseline.v1',
            'connector_session_changed.v1',
            'connector_session_deleted.v1'
        )),
    CONSTRAINT company_connector_session_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 256),
    CONSTRAINT company_connector_session_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_connector_session_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_connector_session_events_idempotency_key_chk
        CHECK (idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )),
    CONSTRAINT company_connector_session_events_shape_chk
        CHECK (
            (event_type = 'connector_session_baseline.v1'
                AND aggregate_version = 1 AND from_snapshot IS NULL
                AND snapshot IS NOT NULL)
            OR
            (event_type = 'connector_session_changed.v1'
                AND aggregate_version > 1 AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL AND from_snapshot IS DISTINCT FROM snapshot)
            OR
            (event_type = 'connector_session_deleted.v1'
                AND aggregate_version > 1 AND from_snapshot IS NOT NULL
                AND snapshot IS NULL)
        ),
    CONSTRAINT company_connector_session_events_snapshot_chk
        CHECK (
            (from_snapshot IS NULL OR public.company_connector_session_snapshot_is_valid(from_snapshot))
            AND (snapshot IS NULL OR public.company_connector_session_snapshot_is_valid(snapshot))
        ),
    CONSTRAINT company_connector_session_events_identity_chk
        CHECK (
            public.company_replay_snapshot_identity_matches(
                from_snapshot, company_id, session_id, 'id'
            )
            AND public.company_replay_snapshot_identity_matches(
                snapshot, company_id, session_id, 'id'
            )
        ),
    CONSTRAINT company_connector_session_events_version_uq
        UNIQUE (company_id, session_id, aggregate_version)
);

CREATE INDEX company_connector_session_events_replay_idx
    ON public.company_connector_session_events(company_id, session_id, aggregate_version);
CREATE UNIQUE INDEX company_connector_session_events_idempotency_uq
    ON public.company_connector_session_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_connector_session_events IS
    'Canonical immutable complete connector-session row snapshots. Connector accounts and OAuth secrets are deliberately not part of this ledger.';

-- Existing sessions receive one truthful migration-boundary baseline before
-- projection triggers are installed.
INSERT INTO public.company_connector_session_events(
    company_id, session_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT session.company_id, session.id, 1,
       'connector_session_baseline.v1', 1, NULL, to_jsonb(session),
       'migration:20260810150000', 'migration boundary baseline',
       '20260810150000'
  FROM public.company_connector_sessions AS session
 ORDER BY session.company_id, session.id;

CREATE OR REPLACE FUNCTION public.company_connector_session_event_provenance_before_insert()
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
        SELECT 1 FROM public.company_event_schema_registry AS schema
         WHERE schema.aggregate_kind = 'connector_session'
           AND schema.event_type = NEW.event_type
           AND schema.schema_version = NEW.schema_version
    ) THEN
        RAISE EXCEPTION
            'unsupported connector-session event schema: type %, version %',
            NEW.event_type, NEW.schema_version
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;
CREATE OR REPLACE FUNCTION public.company_connector_session_append_baseline(
    p_company_id UUID,
    p_session_id UUID,
    p_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('connector_session') THEN
        RETURN;
    END IF;
    IF NOT public.company_connector_session_snapshot_is_valid(p_snapshot)
       OR NOT public.company_replay_snapshot_identity_matches(
           p_snapshot, p_company_id, p_session_id, 'id'
       ) THEN
        RAISE EXCEPTION 'connector-session baseline identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_connector_session_events(
        company_id, session_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_session_id, 1, 'connector_session_baseline.v1', 1,
        NULL, p_snapshot,
        COALESCE(NULLIF(current_setting('hsm.connector_session_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.connector_session_event_reason', true), ''),
        NULLIF(current_setting('hsm.connector_session_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_session_append_transition(
    p_company_id UUID,
    p_session_id UUID,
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
    IF public.company_projection_rebuild_authorized('connector_session') THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION 'connector-session transition is missing its predecessor'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_to_snapshot IS NOT DISTINCT FROM p_from_snapshot THEN
        RETURN;
    END IF;
    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_connector_session_events AS event
     WHERE event.company_id = p_company_id
       AND event.session_id = p_session_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'connector-session history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'connector_session_deleted.v1' THEN
        RAISE EXCEPTION 'deleted connector-session history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM p_from_snapshot THEN
        RAISE EXCEPTION
            'connector-session projection drift: event version % does not match projection',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_connector_session_events(
        company_id, session_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_session_id, previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL
             THEN 'connector_session_deleted.v1'
             ELSE 'connector_session_changed.v1'
        END,
        1, p_from_snapshot, p_to_snapshot,
        COALESCE(NULLIF(current_setting('hsm.connector_session_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.connector_session_event_reason', true), ''),
        NULLIF(current_setting('hsm.connector_session_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_session_projection_baseline_after_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    PERFORM public.company_connector_session_append_baseline(
        NEW.company_id, NEW.id, to_jsonb(NEW)
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_session_projection_before_update()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('connector_session') THEN
        RETURN NEW;
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id THEN
        RAISE EXCEPTION 'connector-session aggregate identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.session_key IS DISTINCT FROM OLD.session_key THEN
        RAISE EXCEPTION 'connector-session session_key is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_connector_session_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), to_jsonb(NEW)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_session_projection_before_delete()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('connector_session') THEN
        RETURN OLD;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_connector_session_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), NULL
    );
    RETURN OLD;
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_session_events_forbid_mutation()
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
    RAISE EXCEPTION 'connector-session events are append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

DROP TRIGGER IF EXISTS company_connector_session_events_provenance_before_insert
    ON public.company_connector_session_events;
CREATE TRIGGER company_connector_session_events_provenance_before_insert
    BEFORE INSERT ON public.company_connector_session_events
    FOR EACH ROW EXECUTE FUNCTION public.company_connector_session_event_provenance_before_insert();
DROP TRIGGER IF EXISTS company_connector_session_events_append_only
    ON public.company_connector_session_events;
CREATE TRIGGER company_connector_session_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_connector_session_events
    FOR EACH ROW EXECUTE FUNCTION public.company_connector_session_events_forbid_mutation();

DROP TRIGGER IF EXISTS company_connector_sessions_baseline_after_insert
    ON public.company_connector_sessions;
CREATE TRIGGER company_connector_sessions_baseline_after_insert
    AFTER INSERT ON public.company_connector_sessions
    FOR EACH ROW EXECUTE FUNCTION public.company_connector_session_projection_baseline_after_insert();
DROP TRIGGER IF EXISTS company_connector_sessions_before_update
    ON public.company_connector_sessions;
CREATE TRIGGER company_connector_sessions_before_update
    BEFORE UPDATE ON public.company_connector_sessions
    FOR EACH ROW EXECUTE FUNCTION public.company_connector_session_projection_before_update();
DROP TRIGGER IF EXISTS company_connector_sessions_before_delete
    ON public.company_connector_sessions;
CREATE TRIGGER company_connector_sessions_before_delete
    BEFORE DELETE ON public.company_connector_sessions
    FOR EACH ROW EXECUTE FUNCTION public.company_connector_session_projection_before_delete();

ALTER TABLE public.company_connector_sessions
    ADD CONSTRAINT company_connector_sessions_session_key_chk
        CHECK (btrim(session_key) <> '');

ALTER TABLE public.company_connector_session_events ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_connector_session_events;
CREATE POLICY company_isolation ON public.company_connector_session_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

REVOKE INSERT, UPDATE, DELETE ON public.company_connector_session_events FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_replay_connector_session(
    p_company_id UUID,
    p_session_id UUID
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
          FROM public.company_connector_session_events AS event
         WHERE event.company_id = p_company_id
           AND event.session_id = p_session_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF NOT public.company_connector_session_snapshot_is_valid(event_row.from_snapshot)
           AND event_row.from_snapshot IS NOT NULL THEN
            RAISE EXCEPTION 'connector-session predecessor shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        IF NOT public.company_connector_session_snapshot_is_valid(event_row.snapshot)
           AND event_row.snapshot IS NOT NULL THEN
            RAISE EXCEPTION 'connector-session snapshot shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.from_snapshot, p_company_id, p_session_id, 'id',
            'connector-session predecessor'
        );
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.snapshot, p_company_id, p_session_id, 'id',
            'connector-session'
        );
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'connector-session event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'connector_session_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'connector-session version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'connector-session history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'connector-session predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'connector_session_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'connector_session_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported connector-session event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'connector-session history not found' USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_connector_session_projection_drift(
    p_company_id UUID,
    p_session_id UUID
) RETURNS TABLE(
    company_id UUID,
    session_id UUID,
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
      FROM public.company_replay_connector_session(p_company_id, p_session_id) AS replay;
    SELECT to_jsonb(session)
      INTO projected_snapshot
      FROM public.company_connector_sessions AS session
     WHERE session.company_id = p_company_id AND session.id = p_session_id;
    company_id := p_company_id;
    session_id := p_session_id;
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

CREATE OR REPLACE FUNCTION public.company_current_connector_session_replay_checkpoint(
    p_company_id UUID,
    p_session_id UUID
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
       AND candidate.aggregate_kind = 'connector_session'
       AND candidate.aggregate_id = p_session_id
     ORDER BY candidate.aggregate_version DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RETURN;
    END IF;
    SELECT event.aggregate_version, event.id
      INTO head
      FROM public.company_connector_session_events AS event
     WHERE event.company_id = p_company_id AND event.session_id = p_session_id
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

CREATE OR REPLACE FUNCTION public.company_record_connector_session_replay_checkpoint(
    p_company_id UUID,
    p_session_id UUID,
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
        RAISE EXCEPTION 'checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT), hashtext('connector_session:' || p_session_id::TEXT)
    );
    PERFORM 1 FROM public.company_connector_sessions AS session
     WHERE session.company_id = p_company_id AND session.id = p_session_id
     FOR UPDATE;
    PERFORM 1 FROM public.company_connector_session_events AS event
     WHERE event.company_id = p_company_id AND event.session_id = p_session_id
     ORDER BY event.aggregate_version DESC LIMIT 1
     FOR UPDATE;
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'connector_session'
       AND checkpoint.aggregate_id = p_session_id
       AND checkpoint.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
            'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
            'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', TRUE
        );
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_connector_session(p_company_id, p_session_id) AS replay;
    SELECT event.id INTO source_event_id
      FROM public.company_connector_session_events AS event
     WHERE event.company_id = p_company_id AND event.session_id = p_session_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint connector-session without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (
        p_company_id, 'connector_session', p_session_id, replay_row.aggregate_version,
        source_event_id, replay_row.snapshot, replay_row.deleted, p_request_id, session_user
    ) ON CONFLICT DO NOTHING;
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'connector_session'
       AND checkpoint.aggregate_id = p_session_id
       AND checkpoint.request_id = p_request_id;
    IF existing.aggregate_version IS DISTINCT FROM replay_row.aggregate_version
       OR existing.snapshot IS DISTINCT FROM replay_row.snapshot
       OR existing.deleted IS DISTINCT FROM replay_row.deleted THEN
        RAISE EXCEPTION 'connector-session checkpoint request is bound to a different replay'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN jsonb_build_object(
        'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
        'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
        'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_connector_session_projection(
    p_company_id UUID,
    p_session_id UUID,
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
    projection_exists BOOLEAN;
    repaired public.company_connector_sessions%ROWTYPE;
    result JSONB;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'connector-session projection repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'projection repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT), hashtext('connector_session:' || p_session_id::TEXT)
    );
    PERFORM 1 FROM public.company_connector_sessions AS session
     WHERE session.company_id = p_company_id AND session.id = p_session_id
     FOR UPDATE;
    PERFORM 1 FROM public.company_connector_session_events AS event
     WHERE event.company_id = p_company_id AND event.session_id = p_session_id
     ORDER BY event.aggregate_version DESC LIMIT 1
     FOR UPDATE;
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'connector_session'
       AND receipt.aggregate_id = p_session_id
       AND receipt.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
            'aggregate_id', existing_receipt.aggregate_id, 'aggregate_version', existing_receipt.aggregate_version,
            'deleted', existing_receipt.deleted, 'result', existing_receipt.result, 'idempotent', TRUE
        );
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_connector_session(p_company_id, p_session_id) AS replay;
    SELECT event.id INTO source_event_id
      FROM public.company_connector_session_events AS event
     WHERE event.company_id = p_company_id AND event.session_id = p_session_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair connector-session without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    SELECT EXISTS (
        SELECT 1 FROM public.company_connector_sessions AS session
         WHERE session.company_id = p_company_id AND session.id = p_session_id
    ) INTO projection_exists;
    PERFORM set_config('hsm.projection_rebuild_kind', 'connector_session', TRUE);
    IF replay_row.deleted THEN
        IF projection_exists THEN
            DELETE FROM public.company_connector_sessions
             WHERE company_id = p_company_id AND id = p_session_id;
        END IF;
    ELSE
        SELECT * INTO repaired
          FROM jsonb_populate_record(NULL::public.company_connector_sessions, replay_row.snapshot);
        IF repaired.id IS DISTINCT FROM p_session_id
           OR repaired.company_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'connector-session replay snapshot identity mismatch'
                USING ERRCODE = 'check_violation';
        END IF;
        IF projection_exists THEN
            UPDATE public.company_connector_sessions AS target
               SET session_key = repaired.session_key,
                   user_ref = repaired.user_ref,
                   thread_id = repaired.thread_id,
                   linked_accounts = repaired.linked_accounts,
                   preferred_connectors = repaired.preferred_connectors,
                   allowed_toolkits = repaired.allowed_toolkits,
                   context_meta = repaired.context_meta,
                   status = repaired.status,
                   last_active_at = repaired.last_active_at,
                   created_at = repaired.created_at,
                   updated_at = repaired.updated_at
             WHERE target.company_id = p_company_id AND target.id = p_session_id;
        ELSE
            INSERT INTO public.company_connector_sessions
            VALUES (repaired.*);
        END IF;
    END IF;
    result := jsonb_build_object(
        'projection_exists_before', projection_exists, 'repaired', TRUE,
        'deleted', replay_row.deleted, 'aggregate_version', replay_row.aggregate_version,
        'source_event_id', source_event_id
    );
    INSERT INTO public.company_projection_repair_receipts(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, request_id, deleted, result, created_by
    ) VALUES (
        p_company_id, 'connector_session', p_session_id, replay_row.aggregate_version,
        source_event_id, p_request_id, replay_row.deleted, result, session_user
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'connector_session'
       AND receipt.aggregate_id = p_session_id
       AND receipt.request_id = p_request_id;
    RETURN jsonb_build_object(
        'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
        'aggregate_id', existing_receipt.aggregate_id, 'aggregate_version', existing_receipt.aggregate_version,
        'deleted', existing_receipt.deleted, 'result', existing_receipt.result, 'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_export_connector_session_event_stream_head(
    p_company_id UUID,
    p_session_id UUID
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
    head_hash TEXT := repeat('0', 64);
    source_event_id UUID;
    frame JSONB;
BEGIN
    FOR event_row IN
        SELECT event.id AS event_id, event.aggregate_version,
               to_jsonb(event) AS event_json
          FROM public.company_connector_session_events AS event
         WHERE event.company_id = p_company_id AND event.session_id = p_session_id
         ORDER BY event.aggregate_version
    LOOP
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'connector-session event-stream version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        frame := jsonb_build_array(
            'company_os.event_stream_head.v1', 'connector_session',
            p_session_id::TEXT, head_hash, event_row.event_json
        );
        head_hash := encode(sha256(convert_to(frame::TEXT, 'UTF8')), 'hex');
        source_event_id := event_row.event_id;
        expected_version := expected_version + 1;
        event_count := event_count + 1;
    END LOOP;
    IF event_count = 0 THEN
        RAISE EXCEPTION 'connector-session event-stream history not found'
            USING ERRCODE = 'no_data_found';
    END IF;
    RETURN jsonb_build_object(
        'schema', 'company_os.event_stream_head.v1', 'company_id', p_company_id,
        'aggregate_kind', 'connector_session', 'aggregate_id', p_session_id,
        'aggregate_version', expected_version - 1, 'event_count', event_count,
        'source_event_id', source_event_id, 'head_hash', head_hash
    );
END
$$;

-- The generic replay/checkpoint/repair/head APIs retain every prior branch;
-- connector-session is an additive branch with its own typed implementation.
CREATE OR REPLACE FUNCTION public.company_export_event_stream_head(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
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

CREATE OR REPLACE FUNCTION public.company_register_connector_session_event_schema(
    p_aggregate_kind TEXT, p_event_type TEXT, p_schema_version INTEGER,
    p_decoder_ref TEXT, p_compatibility_mode TEXT,
    p_predecessor_schema_version INTEGER, p_upcaster_ref TEXT, p_migration_ref TEXT
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing RECORD;
    normalized_event_type TEXT := btrim(p_event_type);
    normalized_mode TEXT := lower(btrim(p_compatibility_mode));
    normalized_decoder TEXT := btrim(p_decoder_ref);
    normalized_upcaster TEXT := NULLIF(btrim(p_upcaster_ref), '');
    normalized_migration TEXT := btrim(p_migration_ref);
BEGIN
    IF p_aggregate_kind <> 'connector_session' THEN
        RAISE EXCEPTION 'unsupported connector-session schema aggregate kind %', p_aggregate_kind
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
        RAISE EXCEPTION 'connector-session event schema identity or compatibility is invalid'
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
            RAISE EXCEPTION 'connector-session schema identity is already bound to different evidence'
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
            RAISE EXCEPTION 'connector-session schema version 1 must be a baseline'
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
                  AND regexp_replace(predecessor.event_type, E'\\.v[0-9]+$', '') = regexp_replace(normalized_event_type, E'\\.v[0-9]+$', '')
                  AND predecessor.schema_version = p_predecessor_schema_version
           ) THEN
            RAISE EXCEPTION 'connector-session schema predecessor or upcaster is invalid'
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

REVOKE ALL ON FUNCTION public.company_connector_session_snapshot_is_valid(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_session_event_provenance_before_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_session_append_baseline(UUID, UUID, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_session_append_transition(UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_session_projection_baseline_after_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_session_projection_before_update() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_session_projection_before_delete() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_session_events_forbid_mutation() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_connector_session(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_connector_session_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_connector_session_replay_checkpoint(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_connector_session_replay_checkpoint(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_connector_session_projection(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_export_connector_session_event_stream_head(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_connector_session_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_record_connector_session_replay_checkpoint(UUID, UUID, UUID),
            public.company_rebuild_connector_session_projection(UUID, UUID, UUID),
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID),
            public.company_register_connector_session_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT),
            public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_replay_connector_session(UUID, UUID),
            public.company_connector_session_projection_drift(UUID, UUID),
            public.company_current_connector_session_replay_checkpoint(UUID, UUID),
            public.company_export_connector_session_event_stream_head(UUID, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_event_stream_head(UUID, TEXT, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_current_connector_session_replay_checkpoint(UUID, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;
