-- Extend replay caches and privileged projection repair to the agent/org
-- aggregate.  The original checkpoint/repair functions are retained under a
-- legacy name and wrapped so existing task/goal/project behavior is unchanged.

ALTER TABLE public.company_aggregate_replay_checkpoints
    DROP CONSTRAINT company_aggregate_replay_checkpoints_kind_chk;
ALTER TABLE public.company_aggregate_replay_checkpoints
    ADD CONSTRAINT company_aggregate_replay_checkpoints_kind_chk
    CHECK (aggregate_kind IN ('task_state', 'task_metadata', 'goal', 'project', 'agent'));

ALTER TABLE public.company_projection_repair_receipts
    DROP CONSTRAINT company_projection_repair_receipts_kind_chk;
ALTER TABLE public.company_projection_repair_receipts
    ADD CONSTRAINT company_projection_repair_receipts_kind_chk
    CHECK (aggregate_kind IN ('task_state', 'task_metadata', 'goal', 'project', 'agent'));

CREATE OR REPLACE FUNCTION public.company_record_agent_replay_checkpoint(
    p_company_id UUID,
    p_agent_id UUID,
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
        hashtext('agent:' || p_agent_id::TEXT)
    );

    SELECT checkpoint.*
      INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'agent'
       AND checkpoint.aggregate_id = p_agent_id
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
      FROM public.company_replay_agent(p_company_id, p_agent_id) AS replay;
    SELECT event.id
      INTO source_event_id
      FROM public.company_agent_events AS event
     WHERE event.company_id = p_company_id
       AND event.agent_id = p_agent_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint agent without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;

    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (
        p_company_id, 'agent', p_agent_id, replay_version,
        source_event_id, replay_snapshot, replay_deleted,
        p_request_id, session_user
    ) ON CONFLICT DO NOTHING;

    SELECT checkpoint.*
      INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'agent'
       AND checkpoint.aggregate_id = p_agent_id
       AND checkpoint.request_id = p_request_id;
    IF NOT FOUND THEN
        SELECT checkpoint.*
          INTO existing
          FROM public.company_aggregate_replay_checkpoints AS checkpoint
         WHERE checkpoint.company_id = p_company_id
           AND checkpoint.aggregate_kind = 'agent'
           AND checkpoint.aggregate_id = p_agent_id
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

ALTER FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID)
    RENAME TO company_current_replay_checkpoint_legacy;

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
    IF p_aggregate_kind <> 'agent' THEN
        RETURN QUERY
        SELECT legacy.checkpoint_id,
               legacy.snapshot,
               legacy.aggregate_version,
               legacy.deleted,
               legacy.source_event_id
          FROM public.company_current_replay_checkpoint_legacy(
              p_company_id, p_aggregate_kind, p_aggregate_id
          ) AS legacy;
        RETURN;
    END IF;

    SELECT checkpoint.id,
           checkpoint.snapshot,
           checkpoint.aggregate_version,
           checkpoint.deleted,
           checkpoint.source_event_id
      INTO v_checkpoint
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'agent'
       AND checkpoint.aggregate_id = p_aggregate_id
     ORDER BY checkpoint.aggregate_version DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RETURN;
    END IF;

    SELECT event.aggregate_version, event.id
      INTO head_version, head_event_id
      FROM public.company_agent_events AS event
     WHERE event.company_id = p_company_id
       AND event.agent_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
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

ALTER FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID)
    RENAME TO company_record_replay_checkpoint_legacy;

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
    IF p_aggregate_kind = 'agent' THEN
        RETURN public.company_record_agent_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_record_replay_checkpoint_legacy(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_agent_projection(
    p_company_id UUID,
    p_agent_id UUID,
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

    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext('agent:' || p_agent_id::TEXT)
    );

    SELECT receipt.*
      INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'agent'
       AND receipt.aggregate_id = p_agent_id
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
      FROM public.company_replay_agent(p_company_id, p_agent_id) AS replay;
    SELECT event.id
      INTO source_event_id
      FROM public.company_agent_events AS event
     WHERE event.company_id = p_company_id
       AND event.agent_id = p_agent_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair agent without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;

    SELECT EXISTS (
        SELECT 1 FROM public.company_agents
         WHERE company_id = p_company_id
           AND id = p_agent_id
    ) INTO projection_exists;
    PERFORM set_config('hsm.projection_rebuild_kind', 'agent', TRUE);

    IF replay_deleted THEN
        DELETE FROM public.company_agents
         WHERE company_id = p_company_id
           AND id = p_agent_id;
    ELSIF projection_exists THEN
        UPDATE public.company_agents
           SET name = replay_snapshot ->> 'name',
               role = replay_snapshot ->> 'role',
               title = replay_snapshot ->> 'title',
               capabilities = replay_snapshot ->> 'capabilities',
               reports_to = (replay_snapshot ->> 'reports_to')::UUID,
               adapter_type = replay_snapshot ->> 'adapter_type',
               adapter_config = replay_snapshot -> 'adapter_config',
               budget_monthly_cents = (replay_snapshot ->> 'budget_monthly_cents')::INTEGER,
               briefing = replay_snapshot ->> 'briefing',
               status = replay_snapshot ->> 'status',
               sort_order = (replay_snapshot ->> 'sort_order')::INTEGER,
               updated_at = clock_timestamp()
         WHERE company_id = p_company_id
           AND id = p_agent_id;
    ELSE
        INSERT INTO public.company_agents(
            id, company_id, name, role, title, capabilities, reports_to,
            adapter_type, adapter_config, budget_monthly_cents, briefing,
            status, sort_order
        ) VALUES (
            p_agent_id,
            p_company_id,
            replay_snapshot ->> 'name',
            replay_snapshot ->> 'role',
            replay_snapshot ->> 'title',
            replay_snapshot ->> 'capabilities',
            (replay_snapshot ->> 'reports_to')::UUID,
            replay_snapshot ->> 'adapter_type',
            replay_snapshot -> 'adapter_config',
            (replay_snapshot ->> 'budget_monthly_cents')::INTEGER,
            replay_snapshot ->> 'briefing',
            replay_snapshot ->> 'status',
            (replay_snapshot ->> 'sort_order')::INTEGER
        );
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
        p_company_id, 'agent', p_agent_id, replay_version,
        source_event_id, p_request_id, replay_deleted, result, session_user
    );

    SELECT receipt.*
      INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'agent'
       AND receipt.aggregate_id = p_agent_id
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

ALTER FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
    RENAME TO company_rebuild_projection_legacy;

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
    IF p_aggregate_kind = 'agent' THEN
        RETURN public.company_rebuild_agent_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_rebuild_projection_legacy(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_record_agent_replay_checkpoint(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_current_snapshot(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_agent_projection(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_record_agent_replay_checkpoint(UUID, UUID, UUID),
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_agent_projection(UUID, UUID, UUID),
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

COMMENT ON FUNCTION public.company_rebuild_agent_projection(UUID, UUID, UUID) IS
    'Admin-only, idempotent agent/org projection rebuild from canonical replay. It never mutates an agent event row; the append-only repair receipt is committed with the cache repair.';
