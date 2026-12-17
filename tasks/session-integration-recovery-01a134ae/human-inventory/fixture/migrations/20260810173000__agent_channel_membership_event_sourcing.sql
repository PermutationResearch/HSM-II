-- Immutable replay history for coordination-channel membership.
--
-- `agent_channel_members` remains the read-optimized access projection.  The
-- channel-scoped event stream captures the complete member set after every
-- membership change, so access checks can continue to use the existing table
-- while operators can replay, detect drift, and repair it without rewriting
-- canonical history.  Message bodies, credentials, and principal authority
-- remain outside this aggregate.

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
            'hitl_preference', 'context_policy', 'shared_thread_session',
            'agent_channel_membership'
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
            'hitl_preference', 'context_policy', 'shared_thread_session',
            'agent_channel_membership'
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
            'hitl_preference', 'context_policy', 'shared_thread_session',
            'agent_channel_membership'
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
            'hitl_preference', 'context_policy', 'shared_thread_session',
            'agent_channel_membership'
        ));

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref,
    migration_ref
)
VALUES
    ('agent_channel_membership', 'agent_channel_membership_baseline.v1', 1,
        'company_replay_agent_channel_membership', 'baseline', NULL, NULL,
        'migration:20260810173000'),
    ('agent_channel_membership', 'agent_channel_membership_changed.v1', 1,
        'company_replay_agent_channel_membership', 'baseline', NULL, NULL,
        'migration:20260810173000'),
    ('agent_channel_membership', 'agent_channel_membership_deleted.v1', 1,
        'company_replay_agent_channel_membership', 'baseline', NULL, NULL,
        'migration:20260810173000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

CREATE OR REPLACE FUNCTION public.company_agent_channel_membership_snapshot_normalize(
    p_snapshot JSONB
) RETURNS JSONB
LANGUAGE sql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT CASE WHEN p_snapshot IS NULL THEN NULL ELSE jsonb_build_object(
        'company_id', p_snapshot -> 'company_id',
        'channel_id', p_snapshot -> 'channel_id',
        'members', COALESCE((
            SELECT jsonb_agg(
                jsonb_build_object(
                    'principal', member -> 'principal',
                    'principal_kind', member -> 'principal_kind',
                    'added_by', member -> 'added_by',
                    'created_at', member -> 'created_at'
                )
                ORDER BY member ->> 'principal',
                         member ->> 'principal_kind',
                         member ->> 'added_by',
                         member ->> 'created_at'
            )
              FROM jsonb_array_elements(
                  COALESCE(p_snapshot -> 'members', '[]'::jsonb)
              ) AS member
        ), '[]'::jsonb)
    ) END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_channel_membership_snapshot_is_valid(
    p_snapshot JSONB
) RETURNS BOOLEAN
LANGUAGE plpgsql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
DECLARE
    member JSONB;
    principal TEXT;
    seen JSONB := '{}'::jsonb;
BEGIN
    IF p_snapshot IS NULL
       OR jsonb_typeof(p_snapshot) IS DISTINCT FROM 'object'
       OR NOT (p_snapshot ?& ARRAY['company_id', 'channel_id', 'members'])
       OR jsonb_typeof(p_snapshot -> 'company_id') IS DISTINCT FROM 'string'
       OR jsonb_typeof(p_snapshot -> 'channel_id') IS DISTINCT FROM 'string'
       OR jsonb_typeof(p_snapshot -> 'members') IS DISTINCT FROM 'array'
       OR jsonb_array_length(p_snapshot -> 'members') > 4096 THEN
        RETURN FALSE;
    END IF;

    FOR member IN SELECT value FROM jsonb_array_elements(p_snapshot -> 'members') AS value
    LOOP
        IF jsonb_typeof(member) IS DISTINCT FROM 'object'
           OR NOT (member ?& ARRAY['principal', 'principal_kind', 'added_by', 'created_at'])
           OR jsonb_typeof(member -> 'principal') IS DISTINCT FROM 'string'
           OR jsonb_typeof(member -> 'principal_kind') IS DISTINCT FROM 'string'
           OR jsonb_typeof(member -> 'added_by') IS DISTINCT FROM 'string'
           OR jsonb_typeof(member -> 'created_at') IS DISTINCT FROM 'string' THEN
            RETURN FALSE;
        END IF;
        principal := btrim(member ->> 'principal');
        IF principal = '' OR char_length(principal) > 512
           OR btrim(member ->> 'added_by') = ''
           OR char_length(member ->> 'added_by') > 512
           OR member ->> 'principal_kind' NOT IN ('company_agent', 'human', 'service')
           OR seen ? principal THEN
            RETURN FALSE;
        END IF;
        seen := seen || jsonb_build_object(principal, TRUE);
    END LOOP;
    RETURN TRUE;
END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_channel_membership_current_snapshot(
    p_company_id UUID, p_channel_id UUID
) RETURNS JSONB
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_build_object(
        'company_id', p_company_id,
        'channel_id', p_channel_id,
        'members', COALESCE((
            SELECT jsonb_agg(
                jsonb_build_object(
                    'principal', member.principal,
                    'principal_kind', member.principal_kind,
                    'added_by', member.added_by,
                    'created_at', member.created_at
                )
                ORDER BY member.principal,
                         member.principal_kind,
                         member.added_by,
                         member.created_at
            )
              FROM public.agent_channel_members AS member
             WHERE member.company_id = p_company_id
               AND member.channel_id = p_channel_id
        ), '[]'::jsonb)
    )
$$;

CREATE TABLE public.company_agent_channel_membership_events (
    id                 UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id         UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    channel_id         UUID NOT NULL,
    aggregate_version  BIGINT NOT NULL,
    event_type         TEXT NOT NULL,
    schema_version     SMALLINT NOT NULL DEFAULT 1,
    from_snapshot      JSONB,
    snapshot           JSONB,
    actor              TEXT NOT NULL,
    reason             TEXT,
    source_revision     TEXT,
    causation_id       UUID,
    correlation_id     UUID,
    idempotency_key     TEXT,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_agent_channel_membership_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_agent_channel_membership_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_agent_channel_membership_events_kind_chk CHECK (event_type IN (
        'agent_channel_membership_baseline.v1',
        'agent_channel_membership_changed.v1',
        'agent_channel_membership_deleted.v1'
    )),
    CONSTRAINT company_agent_channel_membership_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 512),
    CONSTRAINT company_agent_channel_membership_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_agent_channel_membership_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_agent_channel_membership_events_idempotency_key_chk CHECK (
        idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )
    ),
    CONSTRAINT company_agent_channel_membership_events_shape_chk CHECK (
        (event_type = 'agent_channel_membership_baseline.v1'
            AND aggregate_version = 1
            AND from_snapshot IS NULL AND snapshot IS NOT NULL)
        OR
        (event_type = 'agent_channel_membership_changed.v1'
            AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NOT NULL
            AND from_snapshot IS DISTINCT FROM snapshot)
        OR
        (event_type = 'agent_channel_membership_deleted.v1'
            AND aggregate_version > 1
            AND from_snapshot IS NOT NULL AND snapshot IS NULL)
    ),
    CONSTRAINT company_agent_channel_membership_events_snapshot_chk CHECK (
        (from_snapshot IS NULL OR
            public.company_agent_channel_membership_snapshot_is_valid(from_snapshot))
        AND (snapshot IS NULL OR
            public.company_agent_channel_membership_snapshot_is_valid(snapshot))
    ),
    CONSTRAINT company_agent_channel_membership_events_identity_chk CHECK (
        public.company_replay_snapshot_identity_matches(
            from_snapshot, company_id, channel_id, 'channel_id'
        )
        AND public.company_replay_snapshot_identity_matches(
            snapshot, company_id, channel_id, 'channel_id'
        )
    ),
    CONSTRAINT company_agent_channel_membership_events_version_uq
        UNIQUE (company_id, channel_id, aggregate_version)
);

CREATE INDEX company_agent_channel_membership_events_replay_idx
    ON public.company_agent_channel_membership_events(company_id, channel_id, aggregate_version);
CREATE UNIQUE INDEX company_agent_channel_membership_events_idempotency_uq
    ON public.company_agent_channel_membership_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_agent_channel_membership_events IS
    'Canonical immutable channel-scoped membership snapshots; agent_channel_members remains the access projection.';

INSERT INTO public.company_agent_channel_membership_events(
    company_id, channel_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason, source_revision
)
SELECT channel.company_id,
       channel.id,
       1,
       'agent_channel_membership_baseline.v1',
       1,
       NULL,
       public.company_agent_channel_membership_current_snapshot(channel.company_id, channel.id),
       'migration:20260810173000',
       'migration boundary baseline',
       '20260810173000'
  FROM public.agent_channels AS channel
 ORDER BY channel.company_id, channel.id;

CREATE OR REPLACE FUNCTION public.company_agent_channel_membership_event_provenance_before_insert()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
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
         WHERE schema.aggregate_kind = 'agent_channel_membership'
           AND schema.event_type = NEW.event_type
           AND schema.schema_version = NEW.schema_version
    ) THEN
        RAISE EXCEPTION 'unsupported channel-membership event schema: %, version %',
            NEW.event_type, NEW.schema_version USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_channel_membership_events_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_agent_channel_membership_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_channel_membership_append_baseline(
    p_company_id UUID, p_channel_id UUID, p_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE normalized JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('agent_channel_membership') THEN
        RETURN;
    END IF;
    normalized := public.company_agent_channel_membership_snapshot_normalize(p_snapshot);
    IF NOT public.company_agent_channel_membership_snapshot_is_valid(normalized)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized, p_company_id, p_channel_id, 'channel_id'
       ) THEN
        RAISE EXCEPTION 'channel-membership baseline identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_agent_channel_membership_events(
        company_id, channel_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_channel_id, 1,
        'agent_channel_membership_baseline.v1', 1, NULL, normalized,
        COALESCE(
            NULLIF(current_setting('hsm.agent_channel_membership_event_actor', true), ''),
            NULLIF(current_setting('hsm.event_actor', true), ''), session_user
        ),
        NULLIF(current_setting('hsm.agent_channel_membership_event_reason', true), ''),
        NULLIF(current_setting('hsm.agent_channel_membership_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_channel_membership_append_transition(
    p_company_id UUID, p_channel_id UUID, p_from_snapshot JSONB, p_to_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    previous_event RECORD;
    normalized_from JSONB;
    normalized_to JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('agent_channel_membership') THEN
        RETURN;
    END IF;
    normalized_from := public.company_agent_channel_membership_snapshot_normalize(p_from_snapshot);
    normalized_to := public.company_agent_channel_membership_snapshot_normalize(p_to_snapshot);
    IF p_to_snapshot IS NOT NULL AND normalized_to IS NOT DISTINCT FROM normalized_from THEN
        RETURN;
    END IF;
    IF NOT public.company_agent_channel_membership_snapshot_is_valid(normalized_from)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized_from, p_company_id, p_channel_id, 'channel_id'
       )
       OR (p_to_snapshot IS NOT NULL AND (
           NOT public.company_agent_channel_membership_snapshot_is_valid(normalized_to)
           OR NOT public.company_replay_snapshot_identity_matches(
               normalized_to, p_company_id, p_channel_id, 'channel_id'
           )
       )) THEN
        RAISE EXCEPTION 'channel-membership transition identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_agent_channel_membership_events AS event
     WHERE event.company_id = p_company_id AND event.channel_id = p_channel_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1 FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'channel-membership history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'agent_channel_membership_deleted.v1' THEN
        RAISE EXCEPTION 'deleted channel-membership history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM normalized_from THEN
        RAISE EXCEPTION 'channel-membership projection drift at event version %',
            previous_event.aggregate_version USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_agent_channel_membership_events(
        company_id, channel_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_channel_id, previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL
             THEN 'agent_channel_membership_deleted.v1'
             ELSE 'agent_channel_membership_changed.v1' END,
        1, normalized_from,
        CASE WHEN p_to_snapshot IS NULL THEN NULL ELSE normalized_to END,
        COALESCE(
            NULLIF(current_setting('hsm.agent_channel_membership_event_actor', true), ''),
            NULLIF(current_setting('hsm.event_actor', true), ''), session_user
        ),
        NULLIF(current_setting('hsm.agent_channel_membership_event_reason', true), ''),
        NULLIF(current_setting('hsm.agent_channel_membership_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_channel_membership_sync_after_change()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    current_snapshot JSONB;
    previous_event RECORD;
BEGIN
    IF public.company_projection_rebuild_authorized('agent_channel_membership') THEN
        RETURN NULL;
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM public.agent_channels AS channel
         WHERE channel.company_id = COALESCE(NEW.company_id, OLD.company_id)
           AND channel.id = COALESCE(NEW.channel_id, OLD.channel_id)
    ) THEN
        RETURN NULL;
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(COALESCE(NEW.company_id, OLD.company_id)::TEXT),
        hashtext('agent_channel_membership:' || COALESCE(NEW.channel_id, OLD.channel_id)::TEXT)
    );
    current_snapshot := public.company_agent_channel_membership_current_snapshot(
        COALESCE(NEW.company_id, OLD.company_id),
        COALESCE(NEW.channel_id, OLD.channel_id)
    );
    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_agent_channel_membership_events AS event
     WHERE event.company_id = COALESCE(NEW.company_id, OLD.company_id)
       AND event.channel_id = COALESCE(NEW.channel_id, OLD.channel_id)
     ORDER BY event.aggregate_version DESC
     LIMIT 1 FOR UPDATE;
    IF NOT FOUND THEN
        PERFORM public.company_agent_channel_membership_append_baseline(
            COALESCE(NEW.company_id, OLD.company_id),
            COALESCE(NEW.channel_id, OLD.channel_id),
            current_snapshot
        );
    ELSIF previous_event.event_type = 'agent_channel_membership_deleted.v1' THEN
        RAISE EXCEPTION 'deleted channel-membership history cannot be extended'
            USING ERRCODE = 'check_violation';
    ELSIF previous_event.snapshot IS DISTINCT FROM current_snapshot THEN
        PERFORM public.company_agent_channel_membership_append_transition(
            COALESCE(NEW.company_id, OLD.company_id),
            COALESCE(NEW.channel_id, OLD.channel_id),
            previous_event.snapshot,
            current_snapshot
        );
    END IF;
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_channel_membership_after_channel_insert()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('agent_channel_membership') THEN
        RETURN NULL;
    END IF;
    PERFORM public.company_agent_channel_membership_append_baseline(
        NEW.company_id,
        NEW.id,
        public.company_agent_channel_membership_current_snapshot(NEW.company_id, NEW.id)
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_channel_membership_before_update()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('agent_channel_membership') THEN
        RETURN NEW;
    END IF;
    IF NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.channel_id IS DISTINCT FROM OLD.channel_id
       OR NEW.principal IS DISTINCT FROM OLD.principal THEN
        RAISE EXCEPTION 'channel-membership aggregate identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_channel_membership_before_channel_delete()
RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE current_snapshot JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('agent_channel_membership') THEN
        RETURN OLD;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    current_snapshot := public.company_agent_channel_membership_current_snapshot(
        OLD.company_id, OLD.id
    );
    PERFORM public.company_agent_channel_membership_append_transition(
        OLD.company_id, OLD.id, current_snapshot, NULL
    );
    RETURN OLD;
END
$$;

DROP TRIGGER IF EXISTS company_agent_channel_membership_events_provenance_before_insert
    ON public.company_agent_channel_membership_events;
CREATE TRIGGER company_agent_channel_membership_events_provenance_before_insert
    BEFORE INSERT ON public.company_agent_channel_membership_events
    FOR EACH ROW EXECUTE FUNCTION public.company_agent_channel_membership_event_provenance_before_insert();
DROP TRIGGER IF EXISTS company_agent_channel_membership_events_append_only
    ON public.company_agent_channel_membership_events;
CREATE TRIGGER company_agent_channel_membership_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_agent_channel_membership_events
    FOR EACH ROW EXECUTE FUNCTION public.company_agent_channel_membership_events_forbid_mutation();

DROP TRIGGER IF EXISTS agent_channels_membership_after_insert ON public.agent_channels;
CREATE TRIGGER agent_channels_membership_after_insert
    AFTER INSERT ON public.agent_channels
    FOR EACH ROW EXECUTE FUNCTION public.company_agent_channel_membership_after_channel_insert();
DROP TRIGGER IF EXISTS agent_channels_membership_before_delete ON public.agent_channels;
CREATE TRIGGER agent_channels_membership_before_delete
    BEFORE DELETE ON public.agent_channels
    FOR EACH ROW EXECUTE FUNCTION public.company_agent_channel_membership_before_channel_delete();
DROP TRIGGER IF EXISTS agent_channel_membership_before_update ON public.agent_channel_members;
CREATE TRIGGER agent_channel_membership_before_update
    BEFORE UPDATE ON public.agent_channel_members
    FOR EACH ROW EXECUTE FUNCTION public.company_agent_channel_membership_before_update();
DROP TRIGGER IF EXISTS agent_channel_membership_after_insert ON public.agent_channel_members;
CREATE TRIGGER agent_channel_membership_after_insert
    AFTER INSERT ON public.agent_channel_members
    FOR EACH ROW EXECUTE FUNCTION public.company_agent_channel_membership_sync_after_change();
DROP TRIGGER IF EXISTS agent_channel_membership_after_update ON public.agent_channel_members;
CREATE TRIGGER agent_channel_membership_after_update
    AFTER UPDATE ON public.agent_channel_members
    FOR EACH ROW EXECUTE FUNCTION public.company_agent_channel_membership_sync_after_change();
DROP TRIGGER IF EXISTS agent_channel_membership_after_delete ON public.agent_channel_members;
CREATE TRIGGER agent_channel_membership_after_delete
    AFTER DELETE ON public.agent_channel_members
    FOR EACH ROW EXECUTE FUNCTION public.company_agent_channel_membership_sync_after_change();

ALTER TABLE public.company_agent_channel_membership_events ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_agent_channel_membership_events;
CREATE POLICY company_isolation ON public.company_agent_channel_membership_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
REVOKE INSERT, UPDATE, DELETE ON public.company_agent_channel_membership_events FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_replay_agent_channel_membership(
    p_company_id UUID, p_channel_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql STABLE SECURITY INVOKER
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
          FROM public.company_agent_channel_membership_events AS event
         WHERE event.company_id = p_company_id AND event.channel_id = p_channel_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.from_snapshot IS NOT NULL
           AND NOT public.company_agent_channel_membership_snapshot_is_valid(event_row.from_snapshot) THEN
            RAISE EXCEPTION 'channel-membership predecessor shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        IF event_row.snapshot IS NOT NULL
           AND NOT public.company_agent_channel_membership_snapshot_is_valid(event_row.snapshot) THEN
            RAISE EXCEPTION 'channel-membership snapshot shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.from_snapshot, p_company_id, p_channel_id, 'channel_id',
            'channel-membership predecessor'
        );
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.snapshot, p_company_id, p_channel_id, 'channel_id',
            'channel-membership snapshot'
        );
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'channel-membership event version gap: expected %, found %',
                expected_version, event_row.aggregate_version USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'agent_channel_membership_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'channel-membership version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'channel-membership history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'channel-membership predecessor mismatch at version %',
                    event_row.aggregate_version USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'agent_channel_membership_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'agent_channel_membership_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported channel-membership event shape at version %',
                    event_row.aggregate_version USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'channel-membership history not found' USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_channel_membership_projection_drift(
    p_company_id UUID, p_channel_id UUID
) RETURNS TABLE(
    company_id UUID, channel_id UUID, projected_snapshot JSONB,
    replayed_snapshot JSONB, aggregate_version BIGINT, has_drift BOOLEAN,
    drift_kind TEXT
)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE replay_row RECORD;
BEGIN
    SELECT replay.snapshot, replay.aggregate_version, replay.deleted INTO replay_row
      FROM public.company_replay_agent_channel_membership(p_company_id, p_channel_id) AS replay;
    SELECT public.company_agent_channel_membership_current_snapshot(p_company_id, p_channel_id)
      INTO projected_snapshot
      FROM public.agent_channels AS channel
     WHERE channel.company_id = p_company_id AND channel.id = p_channel_id;
    company_id := p_company_id;
    channel_id := p_channel_id;
    replayed_snapshot := replay_row.snapshot;
    aggregate_version := replay_row.aggregate_version;
    has_drift := CASE
        WHEN replay_row.deleted AND projected_snapshot IS NULL THEN FALSE
        WHEN NOT replay_row.deleted AND projected_snapshot IS NOT NULL
             AND projected_snapshot IS NOT DISTINCT FROM replay_row.snapshot THEN FALSE
        ELSE TRUE END;
    drift_kind := CASE
        WHEN replay_row.deleted AND projected_snapshot IS NULL THEN 'deleted_in_sync'
        WHEN replay_row.deleted THEN 'deleted_projection_present'
        WHEN projected_snapshot IS NULL THEN 'projection_missing'
        WHEN projected_snapshot IS DISTINCT FROM replay_row.snapshot THEN 'snapshot_mismatch'
        ELSE 'in_sync' END;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_current_agent_channel_membership_replay_checkpoint(
    p_company_id UUID, p_channel_id UUID
) RETURNS TABLE(
    checkpoint_id UUID, snapshot JSONB, aggregate_version BIGINT,
    deleted BOOLEAN, source_event_id UUID
)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE checkpoint RECORD; head RECORD;
BEGIN
    SELECT candidate.id, candidate.snapshot, candidate.aggregate_version,
           candidate.deleted, candidate.source_event_id INTO checkpoint
      FROM public.company_aggregate_replay_checkpoints AS candidate
     WHERE candidate.company_id = p_company_id
       AND candidate.aggregate_kind = 'agent_channel_membership'
       AND candidate.aggregate_id = p_channel_id
     ORDER BY candidate.aggregate_version DESC LIMIT 1;
    IF NOT FOUND THEN RETURN; END IF;
    SELECT event.aggregate_version, event.id INTO head
      FROM public.company_agent_channel_membership_events AS event
     WHERE event.company_id = p_company_id AND event.channel_id = p_channel_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF head.aggregate_version IS NULL
       OR checkpoint.aggregate_version IS DISTINCT FROM head.aggregate_version
       OR checkpoint.source_event_id IS DISTINCT FROM head.id THEN RETURN; END IF;
    checkpoint_id := checkpoint.id;
    snapshot := checkpoint.snapshot;
    aggregate_version := checkpoint.aggregate_version;
    deleted := checkpoint.deleted;
    source_event_id := checkpoint.source_event_id;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_record_agent_channel_membership_replay_checkpoint(
    p_company_id UUID, p_channel_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE existing RECORD; replay_row RECORD; source_event_id UUID;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'recording channel-membership checkpoints requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'channel-membership checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('agent_channel_membership:' || p_channel_id::TEXT)
    );
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'agent_channel_membership'
       AND checkpoint.aggregate_id = p_channel_id
       AND checkpoint.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
            'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
            'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', TRUE
        );
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_agent_channel_membership(p_company_id, p_channel_id) AS replay;
    SELECT event.id INTO source_event_id
      FROM public.company_agent_channel_membership_events AS event
     WHERE event.company_id = p_company_id AND event.channel_id = p_channel_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint channel membership without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (
        p_company_id, 'agent_channel_membership', p_channel_id,
        replay_row.aggregate_version, source_event_id, replay_row.snapshot,
        replay_row.deleted, p_request_id, session_user
    ) ON CONFLICT DO NOTHING;
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'agent_channel_membership'
       AND checkpoint.aggregate_id = p_channel_id
       AND checkpoint.request_id = p_request_id;
    IF existing.aggregate_version IS DISTINCT FROM replay_row.aggregate_version
       OR existing.snapshot IS DISTINCT FROM replay_row.snapshot
       OR existing.deleted IS DISTINCT FROM replay_row.deleted THEN
        RAISE EXCEPTION 'channel-membership checkpoint request is bound to a different replay'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN jsonb_build_object(
        'checkpoint_id', existing.id, 'aggregate_kind', existing.aggregate_kind,
        'aggregate_id', existing.aggregate_id, 'aggregate_version', existing.aggregate_version,
        'deleted', existing.deleted, 'snapshot', existing.snapshot, 'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_agent_channel_membership_projection(
    p_company_id UUID, p_channel_id UUID, p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing_receipt RECORD;
    replay_row RECORD;
    projection_exists BOOLEAN;
    source_event_id UUID;
    result JSONB;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'channel-membership projection repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'channel-membership repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('agent_channel_membership:' || p_channel_id::TEXT)
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'agent_channel_membership'
       AND receipt.aggregate_id = p_channel_id
       AND receipt.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
            'aggregate_id', existing_receipt.aggregate_id,
            'aggregate_version', existing_receipt.aggregate_version,
            'deleted', existing_receipt.deleted, 'result', existing_receipt.result,
            'idempotent', TRUE
        );
    END IF;
    SELECT replay.* INTO replay_row
      FROM public.company_replay_agent_channel_membership(p_company_id, p_channel_id) AS replay;
    SELECT EXISTS (
        SELECT 1 FROM public.agent_channels AS channel
         WHERE channel.company_id = p_company_id AND channel.id = p_channel_id
    ) INTO projection_exists;
    SELECT event.id INTO source_event_id
      FROM public.company_agent_channel_membership_events AS event
     WHERE event.company_id = p_company_id AND event.channel_id = p_channel_id
     ORDER BY event.aggregate_version DESC LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair channel membership without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;
    IF replay_row.deleted THEN
        IF projection_exists THEN
            RAISE EXCEPTION 'deleted channel-membership history still has a channel projection'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        IF NOT projection_exists THEN
            RAISE EXCEPTION 'channel-membership channel projection is missing'
                USING ERRCODE = 'no_data_found';
        END IF;
        PERFORM set_config('hsm.projection_rebuild_kind', 'agent_channel_membership', TRUE);
        DELETE FROM public.agent_channel_members
         WHERE company_id = p_company_id AND channel_id = p_channel_id;
        INSERT INTO public.agent_channel_members(
            company_id, channel_id, principal, principal_kind, added_by, created_at
        )
        SELECT p_company_id,
               p_channel_id,
               member ->> 'principal',
               member ->> 'principal_kind',
               member ->> 'added_by',
               (member ->> 'created_at')::TIMESTAMPTZ
          FROM jsonb_array_elements(replay_row.snapshot -> 'members') AS member;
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
        p_company_id, 'agent_channel_membership', p_channel_id,
        replay_row.aggregate_version, source_event_id, p_request_id,
        replay_row.deleted, result, session_user
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'agent_channel_membership'
       AND receipt.aggregate_id = p_channel_id
       AND receipt.request_id = p_request_id;
    RETURN jsonb_build_object(
        'receipt_id', existing_receipt.id, 'aggregate_kind', existing_receipt.aggregate_kind,
        'aggregate_id', existing_receipt.aggregate_id,
        'aggregate_version', existing_receipt.aggregate_version,
        'deleted', existing_receipt.deleted, 'result', existing_receipt.result,
        'idempotent', FALSE
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_export_agent_channel_membership_event_stream_head(
    p_company_id UUID, p_channel_id UUID
) RETURNS JSONB
LANGUAGE plpgsql STABLE SECURITY INVOKER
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
        SELECT event.id AS event_id, event.aggregate_version, to_jsonb(event) AS event_json
          FROM public.company_agent_channel_membership_events AS event
         WHERE event.company_id = p_company_id AND event.channel_id = p_channel_id
         ORDER BY event.aggregate_version
    LOOP
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'channel-membership event-stream version gap: expected %, found %',
                expected_version, event_row.aggregate_version USING ERRCODE = 'check_violation';
        END IF;
        frame := jsonb_build_array(
            'company_os.event_stream_head.v1', 'agent_channel_membership',
            p_channel_id::TEXT, head_hash, event_row.event_json
        );
        head_hash := encode(sha256(convert_to(frame::TEXT, 'UTF8')), 'hex');
        source_event_id := event_row.event_id;
        expected_version := expected_version + 1;
        event_count := event_count + 1;
    END LOOP;
    IF event_count = 0 THEN
        RAISE EXCEPTION 'channel-membership event-stream history not found'
            USING ERRCODE = 'no_data_found';
    END IF;
    RETURN jsonb_build_object(
        'schema', 'company_os.event_stream_head.v1',
        'company_id', p_company_id,
        'aggregate_kind', 'agent_channel_membership',
        'aggregate_id', p_channel_id,
        'aggregate_version', expected_version - 1,
        'event_count', event_count,
        'source_event_id', source_event_id,
        'head_hash', head_hash
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_register_agent_channel_membership_event_schema(
    p_aggregate_kind TEXT, p_event_type TEXT, p_schema_version INTEGER,
    p_decoder_ref TEXT, p_compatibility_mode TEXT,
    p_predecessor_schema_version INTEGER, p_upcaster_ref TEXT,
    p_migration_ref TEXT
) RETURNS JSONB
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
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
    IF p_aggregate_kind <> 'agent_channel_membership' THEN
        RAISE EXCEPTION 'unsupported channel-membership schema aggregate kind %', p_aggregate_kind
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
        RAISE EXCEPTION 'channel-membership schema identity or compatibility is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT schema.* INTO existing
      FROM public.company_event_schema_registry AS schema
     WHERE schema.aggregate_kind = 'agent_channel_membership'
       AND schema.event_type = normalized_event_type
       AND schema.schema_version = p_schema_version;
    IF FOUND THEN
        IF existing.decoder_ref IS DISTINCT FROM normalized_decoder
           OR existing.compatibility_mode IS DISTINCT FROM normalized_mode
           OR existing.predecessor_schema_version IS DISTINCT FROM p_predecessor_schema_version
           OR existing.upcaster_ref IS DISTINCT FROM normalized_upcaster
           OR existing.migration_ref IS DISTINCT FROM normalized_migration THEN
            RAISE EXCEPTION 'channel-membership schema identity is already bound to different evidence'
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
            RAISE EXCEPTION 'channel-membership schema version 1 must be a baseline'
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
                WHERE predecessor.aggregate_kind = 'agent_channel_membership'
                  AND regexp_replace(predecessor.event_type, E'\\.v[0-9]+$', '') =
                      regexp_replace(normalized_event_type, E'\\.v[0-9]+$', '')
                  AND predecessor.schema_version = p_predecessor_schema_version
           ) THEN
            RAISE EXCEPTION 'channel-membership schema predecessor or upcaster is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;
    INSERT INTO public.company_event_schema_registry(
        aggregate_kind, event_type, schema_version, decoder_ref,
        compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
    ) VALUES (
        'agent_channel_membership', normalized_event_type, p_schema_version::SMALLINT,
        normalized_decoder, normalized_mode, p_predecessor_schema_version::SMALLINT,
        normalized_upcaster, normalized_migration
    );
    RETURN jsonb_build_object(
        'aggregate_kind', 'agent_channel_membership', 'event_type', normalized_event_type,
        'schema_version', p_schema_version, 'decoder_ref', normalized_decoder,
        'compatibility_mode', normalized_mode,
        'predecessor_schema_version', p_predecessor_schema_version,
        'upcaster_ref', normalized_upcaster, 'migration_ref', normalized_migration,
        'idempotent', FALSE
    );
END
$$;

ALTER FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID)
    RENAME TO company_export_event_stream_head_legacy_v11;
ALTER FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID)
    RENAME TO company_current_replay_checkpoint_legacy_v11;
ALTER FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID)
    RENAME TO company_record_replay_checkpoint_legacy_v11;
ALTER FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
    RENAME TO company_rebuild_projection_legacy_v11;
ALTER FUNCTION public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT)
    RENAME TO company_register_event_schema_legacy_v11;

CREATE OR REPLACE FUNCTION public.company_export_event_stream_head(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID
) RETURNS JSONB LANGUAGE plpgsql STABLE SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind = 'agent_channel_membership' THEN
        RETURN public.company_export_agent_channel_membership_event_stream_head(
            p_company_id, p_aggregate_id
        );
    END IF;
    RETURN public.company_export_event_stream_head_legacy_v11(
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
    IF p_aggregate_kind = 'agent_channel_membership' THEN
        RETURN QUERY SELECT * FROM public.company_current_agent_channel_membership_replay_checkpoint(
            p_company_id, p_aggregate_id
        );
        RETURN;
    END IF;
    RETURN QUERY SELECT legacy.checkpoint_id, legacy.snapshot, legacy.aggregate_version,
           legacy.deleted, legacy.source_event_id
      FROM public.company_current_replay_checkpoint_legacy_v11(
          p_company_id, p_aggregate_kind, p_aggregate_id
      ) AS legacy;
END
$$;

CREATE OR REPLACE FUNCTION public.company_record_replay_checkpoint(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind = 'agent_channel_membership' THEN
        RETURN public.company_record_agent_channel_membership_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_record_replay_checkpoint_legacy_v11(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_projection(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind = 'agent_channel_membership' THEN
        RETURN public.company_rebuild_agent_channel_membership_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_rebuild_projection_legacy_v11(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_register_event_schema(
    p_aggregate_kind TEXT, p_event_type TEXT, p_schema_version INTEGER,
    p_decoder_ref TEXT, p_compatibility_mode TEXT,
    p_predecessor_schema_version INTEGER, p_upcaster_ref TEXT,
    p_migration_ref TEXT
) RETURNS JSONB LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind = 'agent_channel_membership' THEN
        RETURN public.company_register_agent_channel_membership_event_schema(
            p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
            p_compatibility_mode, p_predecessor_schema_version,
            p_upcaster_ref, p_migration_ref
        );
    END IF;
    RETURN public.company_register_event_schema_legacy_v11(
        p_aggregate_kind, p_event_type, p_schema_version, p_decoder_ref,
        p_compatibility_mode, p_predecessor_schema_version,
        p_upcaster_ref, p_migration_ref
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_agent_channel_membership_snapshot_normalize(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_channel_membership_snapshot_is_valid(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_channel_membership_current_snapshot(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_channel_membership_event_provenance_before_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_channel_membership_events_forbid_mutation() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_channel_membership_append_baseline(UUID, UUID, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_channel_membership_append_transition(UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_channel_membership_sync_after_change() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_channel_membership_after_channel_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_channel_membership_before_update() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_channel_membership_before_channel_delete() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_agent_channel_membership(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_channel_membership_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_agent_channel_membership_replay_checkpoint(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_agent_channel_membership_replay_checkpoint(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_agent_channel_membership_projection(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_export_agent_channel_membership_event_stream_head(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_agent_channel_membership_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_record_agent_channel_membership_replay_checkpoint(UUID, UUID, UUID),
            public.company_rebuild_agent_channel_membership_projection(UUID, UUID, UUID),
            public.company_register_agent_channel_membership_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT),
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID),
            public.company_register_event_schema(TEXT, TEXT, INTEGER, TEXT, TEXT, INTEGER, TEXT, TEXT)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_agent_channel_membership_events TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_agent_channel_membership(UUID, UUID),
            public.company_agent_channel_membership_projection_drift(UUID, UUID),
            public.company_current_agent_channel_membership_replay_checkpoint(UUID, UUID),
            public.company_export_agent_channel_membership_event_stream_head(UUID, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_event_stream_head(UUID, TEXT, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_agent_channel_membership_events TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_agent_channel_membership(UUID, UUID),
            public.company_agent_channel_membership_projection_drift(UUID, UUID),
            public.company_current_agent_channel_membership_replay_checkpoint(UUID, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_export_agent_channel_membership_event_stream_head(UUID, UUID),
            public.company_export_event_stream_head(UUID, TEXT, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_replay_agent_channel_membership(UUID, UUID) IS
    'Deterministic replay of a channel membership set and its tombstone.';
COMMENT ON FUNCTION public.company_rebuild_agent_channel_membership_projection(UUID, UUID, UUID) IS
    'Admin-only repair of agent_channel_members from immutable channel membership history.';
