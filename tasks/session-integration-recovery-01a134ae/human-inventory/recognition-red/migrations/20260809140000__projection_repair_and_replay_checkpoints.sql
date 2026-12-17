-- Privileged projection repair and replay checkpoints.
--
-- Canonical event rows remain immutable.  The tables named `tasks`, `goals`,
-- and `projects` are caches/projections and may be rebuilt from their event
-- streams by a narrowly-authorized repair function.  Repair mode is bound to
-- the database session's authenticated admin role and to a transaction-local
-- capability setting; ordinary runtime callers cannot turn it on merely by
-- setting a GUC.

CREATE OR REPLACE FUNCTION public.company_projection_rebuild_authorized(
    p_kind TEXT
) RETURNS BOOLEAN
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF current_setting('hsm.projection_rebuild_kind', true) IS DISTINCT FROM p_kind THEN
        RETURN FALSE;
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin'
    ) THEN
        RETURN FALSE;
    END IF;
    RETURN pg_has_role(session_user, 'hsm_admin', 'MEMBER');
END
$$;

REVOKE ALL ON FUNCTION public.company_projection_rebuild_authorized(TEXT) FROM PUBLIC;

-- The existing transition helpers are the common path for ordinary updates,
-- dependency-edge writes, and goal/project deletes.  A repair transaction
-- returns before an event append; the repair receipt below is the evidence for
-- the projection-only mutation.

CREATE OR REPLACE FUNCTION public.company_task_metadata_append_transition(
    p_company_id UUID,
    p_task_id UUID,
    p_from_metadata JSONB,
    p_to_metadata JSONB
) RETURNS VOID
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    previous_event RECORD;
BEGIN
    IF public.company_projection_rebuild_authorized('task') THEN
        RETURN;
    END IF;
    IF p_from_metadata IS NULL THEN
        RAISE EXCEPTION 'task metadata transition is missing its predecessor'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_to_metadata IS NOT DISTINCT FROM p_from_metadata THEN
        RETURN;
    END IF;

    SELECT event.aggregate_version,
           event.event_type,
           event.metadata
      INTO previous_event
      FROM public.company_task_metadata_events AS event
     WHERE event.company_id = p_company_id
       AND event.task_id = p_task_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;

    IF NOT FOUND THEN
        RAISE EXCEPTION 'task metadata history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'task_deleted.v1' THEN
        RAISE EXCEPTION 'deleted task metadata history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.metadata IS DISTINCT FROM p_from_metadata THEN
        RAISE EXCEPTION
            'task metadata projection drift: event version % does not match the projection',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;

    INSERT INTO public.company_task_metadata_events(
        company_id, task_id, aggregate_version, event_type, schema_version,
        from_metadata, metadata, actor, reason, source_revision
    ) VALUES (
        p_company_id,
        p_task_id,
        previous_event.aggregate_version + 1,
        CASE WHEN p_to_metadata IS NULL
             THEN 'task_deleted.v1'
             ELSE 'task_metadata_changed.v1'
        END,
        1,
        p_from_metadata,
        p_to_metadata,
        COALESCE(NULLIF(current_setting('hsm.task_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.task_event_reason', true), ''),
        NULLIF(current_setting('hsm.task_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_goal_append_transition(
    p_company_id UUID,
    p_goal_id UUID,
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
    IF public.company_projection_rebuild_authorized('goal') THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION 'goal transition is missing its predecessor'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_to_snapshot IS NOT DISTINCT FROM p_from_snapshot THEN
        RETURN;
    END IF;

    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_goal_events AS event
     WHERE event.company_id = p_company_id
       AND event.goal_id = p_goal_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;

    IF NOT FOUND THEN
        RAISE EXCEPTION 'goal history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'goal_deleted.v1' THEN
        RAISE EXCEPTION 'deleted goal history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM p_from_snapshot THEN
        RAISE EXCEPTION
            'goal projection drift: event version % does not match the projection',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;

    INSERT INTO public.company_goal_events(
        company_id, goal_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id,
        p_goal_id,
        previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL
             THEN 'goal_deleted.v1'
             ELSE 'goal_changed.v1'
        END,
        1,
        p_from_snapshot,
        p_to_snapshot,
        COALESCE(NULLIF(current_setting('hsm.goal_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.goal_event_reason', true), ''),
        NULLIF(current_setting('hsm.goal_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_project_append_transition(
    p_company_id UUID,
    p_project_id UUID,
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
    IF public.company_projection_rebuild_authorized('project') THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION 'project transition is missing its predecessor'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_to_snapshot IS NOT DISTINCT FROM p_from_snapshot THEN
        RETURN;
    END IF;

    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_project_events AS event
     WHERE event.company_id = p_company_id
       AND event.project_id = p_project_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;

    IF NOT FOUND THEN
        RAISE EXCEPTION 'project history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'project_deleted.v1' THEN
        RAISE EXCEPTION 'deleted project history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM p_from_snapshot THEN
        RAISE EXCEPTION
            'project projection drift: event version % does not match the projection',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;

    INSERT INTO public.company_project_events(
        company_id, project_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id,
        p_project_id,
        previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL
             THEN 'project_deleted.v1'
             ELSE 'project_changed.v1'
        END,
        1,
        p_from_snapshot,
        p_to_snapshot,
        COALESCE(NULLIF(current_setting('hsm.project_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.project_event_reason', true), ''),
        NULLIF(current_setting('hsm.project_event_source_revision', true), '')
    );
END
$$;

-- Task state writes append directly in the original migration, so these two
-- triggers need the same repair capability check.

CREATE OR REPLACE FUNCTION public.company_task_state_event_before_update()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    previous_event RECORD;
BEGIN
    IF public.company_projection_rebuild_authorized('task') THEN
        RETURN NEW;
    END IF;
    IF NEW.state IS NOT DISTINCT FROM OLD.state THEN
        RETURN NEW;
    END IF;

    SELECT event.aggregate_version, event.event_type, event.to_state
      INTO previous_event
      FROM public.company_task_state_events AS event
     WHERE event.company_id = OLD.company_id
       AND event.task_id = OLD.id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;

    IF NOT FOUND THEN
        RAISE EXCEPTION 'task state history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'task_deleted.v1' THEN
        RAISE EXCEPTION 'deleted task state history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.to_state IS DISTINCT FROM OLD.state THEN
        RAISE EXCEPTION
            'task state projection drift: event version % ends at %, projection is %',
            previous_event.aggregate_version, previous_event.to_state, OLD.state
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_task_state_events(
        company_id, task_id, aggregate_version, event_type, schema_version,
        from_state, to_state, actor, reason, source_revision
    ) VALUES (
        OLD.company_id,
        OLD.id,
        previous_event.aggregate_version + 1,
        'task_state_changed.v1',
        1,
        OLD.state,
        NEW.state,
        COALESCE(NULLIF(current_setting('hsm.task_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.task_event_reason', true), ''),
        NULLIF(current_setting('hsm.task_event_source_revision', true), '')
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_task_state_tombstone_before_delete()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    previous_event RECORD;
BEGIN
    IF public.company_projection_rebuild_authorized('task') THEN
        RETURN OLD;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    SELECT event.aggregate_version, event.event_type, event.to_state
      INTO previous_event
      FROM public.company_task_state_events AS event
     WHERE event.company_id = OLD.company_id
       AND event.task_id = OLD.id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'task state history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'task_deleted.v1' THEN
        RAISE EXCEPTION 'task state history is already deleted'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.to_state IS DISTINCT FROM OLD.state THEN
        RAISE EXCEPTION
            'task deletion projection drift: event version % ends at %, projection is %',
            previous_event.aggregate_version, previous_event.to_state, OLD.state
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_task_state_events(
        company_id, task_id, aggregate_version, event_type, schema_version,
        from_state, to_state, actor, reason, source_revision
    ) VALUES (
        OLD.company_id,
        OLD.id,
        previous_event.aggregate_version + 1,
        'task_deleted.v1',
        1,
        OLD.state,
        NULL,
        COALESCE(NULLIF(current_setting('hsm.task_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.task_event_reason', true), ''),
        NULLIF(current_setting('hsm.task_event_source_revision', true), '')
    );
    RETURN OLD;
END
$$;

-- Goal/project creates are the only repair path that may need a missing
-- projection row.  Their baseline events must therefore be bypassed only in
-- the same admin-bound repair transaction.

CREATE OR REPLACE FUNCTION public.company_goal_baseline_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('goal') THEN
        RETURN NEW;
    END IF;
    INSERT INTO public.company_goal_events(
        company_id, goal_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor
    ) VALUES (
        NEW.company_id, NEW.id, 1, 'goal_baseline.v1', 1, NULL,
        public.company_goal_snapshot_from_values(
            NEW.title, NEW.description, NEW.status, NEW.parent_goal_id,
            NEW.sort_order, NEW.paperclip_goal_id, NEW.paperclip_snapshot
        ),
        COALESCE(NULLIF(current_setting('hsm.goal_event_actor', true), ''), session_user)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_project_baseline_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('project') THEN
        RETURN NEW;
    END IF;
    INSERT INTO public.company_project_events(
        company_id, project_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor
    ) VALUES (
        NEW.company_id, NEW.id, 1, 'project_baseline.v1', 1, NULL,
        public.company_project_snapshot_from_values(
            NEW.title, NEW.description, NEW.status, NEW.sort_order,
            NEW.parent_project_id, NEW.kind
        ),
        COALESCE(NULLIF(current_setting('hsm.project_event_actor', true), ''), session_user)
    );
    RETURN NEW;
END
$$;

-- ── Replay checkpoints ──────────────────────────────────────────────────────

CREATE TABLE public.company_aggregate_replay_checkpoints (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    aggregate_kind    TEXT NOT NULL,
    aggregate_id      UUID NOT NULL,
    aggregate_version BIGINT NOT NULL,
    source_event_id   UUID NOT NULL,
    snapshot          JSONB,
    deleted           BOOLEAN NOT NULL,
    request_id        UUID NOT NULL,
    created_by        TEXT NOT NULL,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_aggregate_replay_checkpoints_kind_chk
        CHECK (aggregate_kind IN ('task_state', 'task_metadata', 'goal', 'project')),
    CONSTRAINT company_aggregate_replay_checkpoints_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_aggregate_replay_checkpoints_snapshot_chk
        CHECK (
            (deleted AND snapshot IS NULL)
            OR (NOT deleted AND snapshot IS NOT NULL AND jsonb_typeof(snapshot) = 'object')
        ),
    CONSTRAINT company_aggregate_replay_checkpoints_created_by_chk
        CHECK (btrim(created_by) <> '' AND char_length(created_by) <= 200),
    CONSTRAINT company_aggregate_replay_checkpoints_version_uq
        UNIQUE (company_id, aggregate_kind, aggregate_id, aggregate_version),
    CONSTRAINT company_aggregate_replay_checkpoints_request_uq
        UNIQUE (company_id, aggregate_kind, aggregate_id, request_id)
);

CREATE INDEX company_aggregate_replay_checkpoints_latest_idx
    ON public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version DESC
    );

CREATE OR REPLACE FUNCTION public.company_aggregate_replay_checkpoint_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    previous_version BIGINT;
BEGIN
    PERFORM pg_advisory_xact_lock(
        hashtext(NEW.company_id::TEXT),
        hashtext(NEW.aggregate_kind || ':' || NEW.aggregate_id::TEXT)
    );
    SELECT checkpoint.aggregate_version
      INTO previous_version
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = NEW.company_id
       AND checkpoint.aggregate_kind = NEW.aggregate_kind
       AND checkpoint.aggregate_id = NEW.aggregate_id
     ORDER BY checkpoint.aggregate_version DESC
     LIMIT 1;
    IF previous_version IS NOT NULL AND NEW.aggregate_version < previous_version THEN
        RAISE EXCEPTION
            'replay checkpoint would move backwards: % after %',
            NEW.aggregate_version, previous_version
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER company_aggregate_replay_checkpoints_forward_only
    BEFORE INSERT ON public.company_aggregate_replay_checkpoints
    FOR EACH ROW
    EXECUTE FUNCTION public.company_aggregate_replay_checkpoint_before_insert();

CREATE OR REPLACE FUNCTION public.company_aggregate_replay_checkpoints_forbid_mutation()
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
    RAISE EXCEPTION 'aggregate replay checkpoints are append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_aggregate_replay_checkpoints_append_only
    BEFORE UPDATE OR DELETE ON public.company_aggregate_replay_checkpoints
    FOR EACH ROW
    EXECUTE FUNCTION public.company_aggregate_replay_checkpoints_forbid_mutation();

COMMENT ON TABLE public.company_aggregate_replay_checkpoints IS
    'Append-only cache of a complete canonical aggregate replay at a source event version. It is usable only when its source event is still the aggregate head.';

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
DECLARE
    v_checkpoint RECORD;
    head_version BIGINT;
    head_event_id UUID;
BEGIN
    SELECT checkpoint.id,
           checkpoint.snapshot,
           checkpoint.aggregate_version,
           checkpoint.deleted,
           checkpoint.source_event_id
      INTO v_checkpoint
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = p_aggregate_kind
       AND checkpoint.aggregate_id = p_aggregate_id
     ORDER BY checkpoint.aggregate_version DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RETURN;
    END IF;

    IF p_aggregate_kind = 'task_state' THEN
        SELECT event.aggregate_version, event.id INTO head_version, head_event_id
          FROM public.company_task_state_events AS event
         WHERE event.company_id = p_company_id AND event.task_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    ELSIF p_aggregate_kind = 'task_metadata' THEN
        SELECT event.aggregate_version, event.id INTO head_version, head_event_id
          FROM public.company_task_metadata_events AS event
         WHERE event.company_id = p_company_id AND event.task_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    ELSIF p_aggregate_kind = 'goal' THEN
        SELECT event.aggregate_version, event.id INTO head_version, head_event_id
          FROM public.company_goal_events AS event
         WHERE event.company_id = p_company_id AND event.goal_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    ELSIF p_aggregate_kind = 'project' THEN
        SELECT event.aggregate_version, event.id INTO head_version, head_event_id
          FROM public.company_project_events AS event
         WHERE event.company_id = p_company_id AND event.project_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    ELSE
        RAISE EXCEPTION 'unsupported replay checkpoint kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;

    IF head_version IS NULL
       OR v_checkpoint.aggregate_version IS DISTINCT FROM head_version
       OR v_checkpoint.source_event_id IS DISTINCT FROM head_event_id THEN
        RETURN;
    END IF;

    checkpoint_id := v_checkpoint.id;
    snapshot := v_checkpoint.snapshot;
    aggregate_version := v_checkpoint.aggregate_version;
    deleted := v_checkpoint.deleted;
    source_event_id := v_checkpoint.source_event_id;
    RETURN NEXT;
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
    existing RECORD;
    replay_state TEXT;
    replay_snapshot JSONB;
    replay_version BIGINT;
    replay_deleted BOOLEAN;
    source_event_id UUID;
    source_snapshot JSONB;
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
    IF p_aggregate_kind NOT IN ('task_state', 'task_metadata', 'goal', 'project') THEN
        RAISE EXCEPTION 'unsupported replay checkpoint kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;

    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext(p_aggregate_kind || ':' || p_aggregate_id::TEXT)
    );

    SELECT checkpoint.*
      INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = p_aggregate_kind
       AND checkpoint.aggregate_id = p_aggregate_id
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

    IF p_aggregate_kind = 'task_state' THEN
        SELECT replay.state, replay.aggregate_version, replay.deleted
          INTO replay_state, replay_version, replay_deleted
          FROM public.company_replay_task_state(p_company_id, p_aggregate_id) AS replay;
        replay_snapshot := CASE WHEN replay_deleted
                                THEN NULL
                                ELSE jsonb_build_object('state', replay_state)
                           END;
        SELECT event.id INTO source_event_id
          FROM public.company_task_state_events AS event
         WHERE event.company_id = p_company_id AND event.task_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    ELSIF p_aggregate_kind = 'task_metadata' THEN
        SELECT replay.metadata, replay.aggregate_version, replay.deleted
          INTO replay_snapshot, replay_version, replay_deleted
          FROM public.company_replay_task_metadata(p_company_id, p_aggregate_id) AS replay;
        SELECT event.id INTO source_event_id
          FROM public.company_task_metadata_events AS event
         WHERE event.company_id = p_company_id AND event.task_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    ELSIF p_aggregate_kind = 'goal' THEN
        SELECT replay.snapshot, replay.aggregate_version, replay.deleted
          INTO replay_snapshot, replay_version, replay_deleted
          FROM public.company_replay_goal(p_company_id, p_aggregate_id) AS replay;
        SELECT event.id INTO source_event_id
          FROM public.company_goal_events AS event
         WHERE event.company_id = p_company_id AND event.goal_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    ELSE
        SELECT replay.snapshot, replay.aggregate_version, replay.deleted
          INTO replay_snapshot, replay_version, replay_deleted
          FROM public.company_replay_project(p_company_id, p_aggregate_id) AS replay;
        SELECT event.id INTO source_event_id
          FROM public.company_project_events AS event
         WHERE event.company_id = p_company_id AND event.project_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    END IF;

    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint aggregate without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;

    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (
        p_company_id,
        p_aggregate_kind,
        p_aggregate_id,
        replay_version,
        source_event_id,
        replay_snapshot,
        replay_deleted,
        p_request_id,
        session_user
    ) ON CONFLICT DO NOTHING;

    SELECT checkpoint.*
      INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = p_aggregate_kind
       AND checkpoint.aggregate_id = p_aggregate_id
       AND checkpoint.request_id = p_request_id;
    IF NOT FOUND THEN
        SELECT checkpoint.*
          INTO existing
          FROM public.company_aggregate_replay_checkpoints AS checkpoint
         WHERE checkpoint.company_id = p_company_id
           AND checkpoint.aggregate_kind = p_aggregate_kind
           AND checkpoint.aggregate_id = p_aggregate_id
           AND checkpoint.aggregate_version = replay_version;
        IF NOT FOUND OR existing.snapshot IS DISTINCT FROM replay_snapshot
           OR existing.deleted IS DISTINCT FROM replay_deleted THEN
            RAISE EXCEPTION 'checkpoint version already belongs to a different replay'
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

REVOKE ALL ON FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;

-- ── Projection repair receipts ──────────────────────────────────────────────

CREATE TABLE public.company_projection_repair_receipts (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    aggregate_kind    TEXT NOT NULL,
    aggregate_id      UUID NOT NULL,
    aggregate_version BIGINT NOT NULL,
    source_event_id   UUID NOT NULL,
    request_id        UUID NOT NULL,
    deleted           BOOLEAN NOT NULL,
    result            JSONB NOT NULL,
    created_by        TEXT NOT NULL,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_projection_repair_receipts_kind_chk
        CHECK (aggregate_kind IN ('task_state', 'task_metadata', 'goal', 'project')),
    CONSTRAINT company_projection_repair_receipts_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_projection_repair_receipts_result_chk
        CHECK (jsonb_typeof(result) = 'object'),
    CONSTRAINT company_projection_repair_receipts_created_by_chk
        CHECK (btrim(created_by) <> '' AND char_length(created_by) <= 200),
    CONSTRAINT company_projection_repair_receipts_request_uq
        UNIQUE (company_id, aggregate_kind, aggregate_id, request_id)
);

CREATE INDEX company_projection_repair_receipts_latest_idx
    ON public.company_projection_repair_receipts(
        company_id, aggregate_kind, aggregate_id, aggregate_version DESC
    );

CREATE OR REPLACE FUNCTION public.company_projection_repair_receipts_forbid_mutation()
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
    RAISE EXCEPTION 'projection repair receipts are append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_projection_repair_receipts_append_only
    BEFORE UPDATE OR DELETE ON public.company_projection_repair_receipts
    FOR EACH ROW
    EXECUTE FUNCTION public.company_projection_repair_receipts_forbid_mutation();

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
DECLARE
    existing_receipt RECORD;
    replay_state TEXT;
    replay_snapshot JSONB;
    replay_version BIGINT;
    replay_deleted BOOLEAN;
    source_event_id UUID;
    projection_exists BOOLEAN;
    state_deleted BOOLEAN;
    metadata_deleted BOOLEAN;
    result JSONB;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'projection repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'projection repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    IF p_aggregate_kind NOT IN ('task_state', 'task_metadata', 'goal', 'project') THEN
        RAISE EXCEPTION 'unsupported projection repair kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;

    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext(p_aggregate_kind || ':' || p_aggregate_id::TEXT)
    );

    SELECT receipt.*
      INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = p_aggregate_kind
       AND receipt.aggregate_id = p_aggregate_id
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

    IF p_aggregate_kind = 'task_state' THEN
        SELECT replay.state, replay.aggregate_version, replay.deleted
          INTO replay_state, replay_version, replay_deleted
          FROM public.company_replay_task_state(p_company_id, p_aggregate_id) AS replay;
        replay_snapshot := CASE WHEN replay_deleted
                                THEN NULL
                                ELSE jsonb_build_object('state', replay_state)
                           END;
        SELECT event.id INTO source_event_id
          FROM public.company_task_state_events AS event
         WHERE event.company_id = p_company_id AND event.task_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    ELSIF p_aggregate_kind = 'task_metadata' THEN
        SELECT replay.metadata, replay.aggregate_version, replay.deleted
          INTO replay_snapshot, replay_version, replay_deleted
          FROM public.company_replay_task_metadata(p_company_id, p_aggregate_id) AS replay;
        SELECT event.id INTO source_event_id
          FROM public.company_task_metadata_events AS event
         WHERE event.company_id = p_company_id AND event.task_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    ELSIF p_aggregate_kind = 'goal' THEN
        SELECT replay.snapshot, replay.aggregate_version, replay.deleted
          INTO replay_snapshot, replay_version, replay_deleted
          FROM public.company_replay_goal(p_company_id, p_aggregate_id) AS replay;
        SELECT event.id INTO source_event_id
          FROM public.company_goal_events AS event
         WHERE event.company_id = p_company_id AND event.goal_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    ELSE
        SELECT replay.snapshot, replay.aggregate_version, replay.deleted
          INTO replay_snapshot, replay_version, replay_deleted
          FROM public.company_replay_project(p_company_id, p_aggregate_id) AS replay;
        SELECT event.id INTO source_event_id
          FROM public.company_project_events AS event
         WHERE event.company_id = p_company_id AND event.project_id = p_aggregate_id
         ORDER BY event.aggregate_version DESC LIMIT 1;
    END IF;

    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair aggregate without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;

    -- A task has two coupled canonical projections.  Physical deletion is
    -- safe only when both histories already contain their tombstone.
    IF p_aggregate_kind IN ('task_state', 'task_metadata') AND replay_deleted THEN
        IF p_aggregate_kind = 'task_state' THEN
            SELECT replay.deleted INTO metadata_deleted
              FROM public.company_replay_task_metadata(p_company_id, p_aggregate_id) AS replay;
            IF NOT metadata_deleted THEN
                RAISE EXCEPTION 'task metadata history is not deleted; repair both task ledgers first'
                    USING ERRCODE = 'check_violation';
            END IF;
        ELSE
            SELECT replay.deleted INTO state_deleted
              FROM public.company_replay_task_state(p_company_id, p_aggregate_id) AS replay;
            IF NOT state_deleted THEN
                RAISE EXCEPTION 'task state history is not deleted; repair both task ledgers first'
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
    END IF;

    IF p_aggregate_kind = 'task_state' THEN
        SELECT EXISTS (
            SELECT 1 FROM public.tasks
             WHERE company_id = p_company_id AND id = p_aggregate_id
        ) INTO projection_exists;
        PERFORM set_config('hsm.projection_rebuild_kind', 'task', TRUE);
        IF replay_deleted THEN
            DELETE FROM public.tasks
             WHERE company_id = p_company_id AND id = p_aggregate_id;
        ELSIF NOT projection_exists THEN
            RAISE EXCEPTION 'task state repair cannot recreate a task without its metadata projection'
                USING ERRCODE = 'check_violation';
        ELSE
            UPDATE public.tasks
               SET state = replay_snapshot ->> 'state', updated_at = clock_timestamp()
             WHERE company_id = p_company_id AND id = p_aggregate_id;
        END IF;
    ELSIF p_aggregate_kind = 'task_metadata' THEN
        SELECT EXISTS (
            SELECT 1 FROM public.tasks
             WHERE company_id = p_company_id AND id = p_aggregate_id
        ) INTO projection_exists;
        PERFORM set_config('hsm.projection_rebuild_kind', 'task', TRUE);
        IF replay_deleted THEN
            DELETE FROM public.tasks
             WHERE company_id = p_company_id AND id = p_aggregate_id;
        ELSIF NOT projection_exists THEN
            RAISE EXCEPTION 'task metadata repair cannot recreate a task without its state projection'
                USING ERRCODE = 'check_violation';
        ELSE
            UPDATE public.tasks
               SET title = replay_snapshot ->> 'title',
                   specification = replay_snapshot ->> 'specification',
                   owner_persona = replay_snapshot ->> 'owner_persona',
                   assignee_agent_id = replay_snapshot ->> 'assignee_agent_id',
                   checked_out_by = replay_snapshot ->> 'checked_out_by',
                   checked_out_until = (replay_snapshot ->> 'checked_out_until')::TIMESTAMPTZ,
                   blocked_by_task_id = (replay_snapshot ->> 'blocked_by_task_id')::UUID,
                   workspace_attachment_paths = replay_snapshot -> 'workspace_attachment_paths',
                   capability_refs = replay_snapshot -> 'capability_refs',
                   updated_at = clock_timestamp()
             WHERE company_id = p_company_id AND id = p_aggregate_id;
            DELETE FROM public.task_dependencies
             WHERE company_id = p_company_id AND task_id = p_aggregate_id;
            INSERT INTO public.task_dependencies(
                company_id, task_id, depends_on_task_id, created_by
            )
            SELECT p_company_id,
                   p_aggregate_id,
                   dependency::UUID,
                   'projection_repair'
              FROM jsonb_array_elements_text(replay_snapshot -> 'dependencies') AS dependency;
        END IF;
    ELSIF p_aggregate_kind = 'goal' THEN
        PERFORM set_config('hsm.projection_rebuild_kind', 'goal', TRUE);
        SELECT EXISTS (
            SELECT 1 FROM public.goals
             WHERE company_id = p_company_id AND id = p_aggregate_id
        ) INTO projection_exists;
        IF replay_deleted THEN
            DELETE FROM public.goals
             WHERE company_id = p_company_id AND id = p_aggregate_id;
        ELSIF projection_exists THEN
            UPDATE public.goals
               SET title = replay_snapshot ->> 'title',
                   description = replay_snapshot ->> 'description',
                   status = replay_snapshot ->> 'status',
                   parent_goal_id = (replay_snapshot ->> 'parent_goal_id')::UUID,
                   sort_order = (replay_snapshot ->> 'sort_order')::INTEGER,
                   paperclip_goal_id = replay_snapshot ->> 'paperclip_goal_id',
                   paperclip_snapshot = replay_snapshot -> 'paperclip_snapshot',
                   updated_at = clock_timestamp()
             WHERE company_id = p_company_id AND id = p_aggregate_id;
        ELSE
            INSERT INTO public.goals(
                id, company_id, title, description, status, parent_goal_id,
                sort_order, paperclip_goal_id, paperclip_snapshot
            ) VALUES (
                p_aggregate_id, p_company_id,
                replay_snapshot ->> 'title',
                replay_snapshot ->> 'description',
                replay_snapshot ->> 'status',
                (replay_snapshot ->> 'parent_goal_id')::UUID,
                (replay_snapshot ->> 'sort_order')::INTEGER,
                replay_snapshot ->> 'paperclip_goal_id',
                replay_snapshot -> 'paperclip_snapshot'
            );
        END IF;
    ELSE
        PERFORM set_config('hsm.projection_rebuild_kind', 'project', TRUE);
        SELECT EXISTS (
            SELECT 1 FROM public.projects
             WHERE company_id = p_company_id AND id = p_aggregate_id
        ) INTO projection_exists;
        IF replay_deleted THEN
            DELETE FROM public.projects
             WHERE company_id = p_company_id AND id = p_aggregate_id;
        ELSIF projection_exists THEN
            UPDATE public.projects
               SET title = replay_snapshot ->> 'title',
                   description = replay_snapshot ->> 'description',
                   status = replay_snapshot ->> 'status',
                   sort_order = (replay_snapshot ->> 'sort_order')::INTEGER,
                   parent_project_id = (replay_snapshot ->> 'parent_project_id')::UUID,
                   kind = replay_snapshot ->> 'kind',
                   updated_at = clock_timestamp()
             WHERE company_id = p_company_id AND id = p_aggregate_id;
        ELSE
            INSERT INTO public.projects(
                id, company_id, title, description, status, sort_order,
                parent_project_id, kind
            ) VALUES (
                p_aggregate_id, p_company_id,
                replay_snapshot ->> 'title',
                replay_snapshot ->> 'description',
                replay_snapshot ->> 'status',
                (replay_snapshot ->> 'sort_order')::INTEGER,
                (replay_snapshot ->> 'parent_project_id')::UUID,
                replay_snapshot ->> 'kind'
            );
        END IF;
    END IF;

    result := jsonb_build_object(
        'projection_exists_before', projection_exists,
        'repaired', TRUE,
        'deleted', replay_deleted,
        'aggregate_version', replay_version,
        'source_event_id', source_event_id
    );

    INSERT INTO public.company_projection_repair_receipts(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, request_id, deleted, result, created_by
    ) VALUES (
        p_company_id, p_aggregate_kind, p_aggregate_id, replay_version,
        source_event_id, p_request_id, replay_deleted, result, session_user
    );

    SELECT receipt.*
      INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = p_aggregate_kind
       AND receipt.aggregate_id = p_aggregate_id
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

REVOKE ALL ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;

REVOKE INSERT, UPDATE, DELETE ON public.company_aggregate_replay_checkpoints FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_projection_repair_receipts FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT SELECT ON public.company_aggregate_replay_checkpoints,
            public.company_projection_repair_receipts TO hsm_admin;
        GRANT EXECUTE ON FUNCTION
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_aggregate_replay_checkpoints,
            public.company_projection_repair_receipts TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION
            public.company_current_replay_checkpoint(UUID, TEXT, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_aggregate_replay_checkpoints,
            public.company_projection_repair_receipts TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_current_replay_checkpoint(UUID, TEXT, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) IS
    'Admin-only, idempotent projection rebuild from canonical replay. It never mutates an event row; the append-only receipt is committed with the projection repair.';
COMMENT ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) IS
    'Admin-only append of a complete replay cache at the current canonical event head. Stale checkpoints are never returned by company_current_replay_checkpoint.';
