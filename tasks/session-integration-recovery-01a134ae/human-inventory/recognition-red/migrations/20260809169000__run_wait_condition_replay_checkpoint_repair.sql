-- Replay checkpoints and privileged projection repair for run_wait_conditions.
-- The wait-condition row is only a replay cache: the immutable event stream
-- remains the source of truth, and repair never appends a synthetic event.

ALTER TABLE public.company_aggregate_replay_checkpoints
    DROP CONSTRAINT company_aggregate_replay_checkpoints_kind_chk;
ALTER TABLE public.company_aggregate_replay_checkpoints
    ADD CONSTRAINT company_aggregate_replay_checkpoints_kind_chk
    CHECK (aggregate_kind IN (
        'task_state', 'task_metadata', 'goal', 'project', 'agent',
        'memory_entry', 'memory_edge', 'company', 'run',
        'task_run_snapshot', 'run_wait_condition'
    ));

ALTER TABLE public.company_projection_repair_receipts
    DROP CONSTRAINT company_projection_repair_receipts_kind_chk;
ALTER TABLE public.company_projection_repair_receipts
    ADD CONSTRAINT company_projection_repair_receipts_kind_chk
    CHECK (aggregate_kind IN (
        'task_state', 'task_metadata', 'goal', 'project', 'agent',
        'memory_entry', 'memory_edge', 'company', 'run',
        'task_run_snapshot', 'run_wait_condition'
    ));

CREATE OR REPLACE FUNCTION public.company_record_wait_condition_replay_checkpoint(
    p_company_id UUID,
    p_run_id UUID,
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
        hashtext('run_wait_condition:' || p_run_id::TEXT)
    );
    SELECT checkpoint.*
      INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'run_wait_condition'
       AND checkpoint.aggregate_id = p_run_id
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
      FROM public.company_replay_wait_condition(p_company_id, p_run_id) AS replay;
    SELECT event.id
      INTO source_event_id
      FROM public.company_wait_condition_events AS event
     WHERE event.company_id = p_company_id
       AND event.run_id = p_run_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint wait condition without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;

    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (
        p_company_id, 'run_wait_condition', p_run_id, replay_version,
        source_event_id, replay_snapshot, replay_deleted,
        p_request_id, session_user
    ) ON CONFLICT DO NOTHING;

    SELECT checkpoint.*
      INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'run_wait_condition'
       AND checkpoint.aggregate_id = p_run_id
       AND checkpoint.request_id = p_request_id;
    IF NOT FOUND THEN
        SELECT checkpoint.*
          INTO existing
          FROM public.company_aggregate_replay_checkpoints AS checkpoint
         WHERE checkpoint.company_id = p_company_id
           AND checkpoint.aggregate_kind = 'run_wait_condition'
           AND checkpoint.aggregate_id = p_run_id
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

CREATE OR REPLACE FUNCTION public.company_current_wait_condition_replay_checkpoint(
    p_company_id UUID,
    p_run_id UUID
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
    SELECT checkpoint.id, checkpoint.snapshot,
           checkpoint.aggregate_version, checkpoint.deleted,
           checkpoint.source_event_id
      INTO v_checkpoint
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'run_wait_condition'
       AND checkpoint.aggregate_id = p_run_id
     ORDER BY checkpoint.aggregate_version DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RETURN;
    END IF;

    SELECT event.aggregate_version, event.id
      INTO head_version, head_event_id
      FROM public.company_wait_condition_events AS event
     WHERE event.company_id = p_company_id
       AND event.run_id = p_run_id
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

CREATE OR REPLACE FUNCTION public.company_rebuild_wait_condition_projection(
    p_company_id UUID,
    p_run_id UUID,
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
    set_clause TEXT;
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
        hashtext('run_wait_condition:' || p_run_id::TEXT)
    );
    SELECT receipt.*
      INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'run_wait_condition'
       AND receipt.aggregate_id = p_run_id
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
      FROM public.company_replay_wait_condition(p_company_id, p_run_id) AS replay;
    SELECT event.id
      INTO source_event_id
      FROM public.company_wait_condition_events AS event
     WHERE event.company_id = p_company_id
       AND event.run_id = p_run_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair wait condition without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;

    IF NOT replay_deleted
       AND (replay_snapshot ->> 'company_id')::UUID IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'wait condition replay company_id does not match repair target'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NOT replay_deleted
       AND (replay_snapshot ->> 'run_id')::UUID IS DISTINCT FROM p_run_id THEN
        RAISE EXCEPTION 'wait condition replay run_id does not match repair target'
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT EXISTS (
        SELECT 1
          FROM public.run_wait_conditions
         WHERE company_id = p_company_id
           AND run_id = p_run_id
    ) INTO projection_exists;
    PERFORM set_config('hsm.projection_rebuild_kind', 'run_wait_condition', TRUE);
    IF replay_deleted THEN
        IF projection_exists THEN
            DELETE FROM public.run_wait_conditions
             WHERE company_id = p_company_id
               AND run_id = p_run_id;
        END IF;
    ELSE
        SELECT string_agg(
                   format('%1$I = repaired.%1$I', attribute.attname),
                   ', ' ORDER BY attribute.attnum
               )
          INTO set_clause
          FROM pg_attribute AS attribute
         WHERE attribute.attrelid = 'public.run_wait_conditions'::regclass
           AND attribute.attnum > 0
           AND NOT attribute.attisdropped
           AND attribute.attgenerated = ''
           AND attribute.attname NOT IN ('id', 'company_id', 'run_id');
        IF projection_exists THEN
            EXECUTE format(
                'UPDATE public.run_wait_conditions AS target SET %s '
                'FROM jsonb_populate_record(NULL::public.run_wait_conditions, $1) AS repaired '
                'WHERE target.company_id = $2 AND target.run_id = $3',
                set_clause
            ) USING replay_snapshot, p_company_id, p_run_id;
        ELSE
            EXECUTE
                'INSERT INTO public.run_wait_conditions '
                'SELECT repaired.* FROM jsonb_populate_record('
                'NULL::public.run_wait_conditions, $1) AS repaired'
                USING replay_snapshot;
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
        p_company_id, 'run_wait_condition', p_run_id, replay_version,
        source_event_id, p_request_id, replay_deleted, result, session_user
    );
    SELECT receipt.*
      INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'run_wait_condition'
       AND receipt.aggregate_id = p_run_id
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

-- Preserve every earlier generic branch while adding the wait-condition lane.
ALTER FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID)
    RENAME TO company_current_replay_checkpoint_memory_legacy_v4;
ALTER FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID)
    RENAME TO company_record_replay_checkpoint_memory_legacy_v4;
ALTER FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
    RENAME TO company_rebuild_projection_memory_legacy_v4;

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
    IF p_aggregate_kind = 'run_wait_condition' THEN
        RETURN QUERY
        SELECT current_wait.checkpoint_id, current_wait.snapshot,
               current_wait.aggregate_version, current_wait.deleted,
               current_wait.source_event_id
          FROM public.company_current_wait_condition_replay_checkpoint(
              p_company_id, p_aggregate_id
          ) AS current_wait;
        RETURN;
    ELSIF p_aggregate_kind = 'task_run_snapshot' THEN
        RETURN QUERY
        SELECT current_snapshot.checkpoint_id, current_snapshot.snapshot,
               current_snapshot.aggregate_version, current_snapshot.deleted,
               current_snapshot.source_event_id
          FROM public.company_current_task_run_snapshot_replay_checkpoint(
              p_company_id, p_aggregate_id
          ) AS current_snapshot;
        RETURN;
    ELSIF p_aggregate_kind = 'run' THEN
        RETURN QUERY
        SELECT current_run.checkpoint_id, current_run.snapshot,
               current_run.aggregate_version, current_run.deleted,
               current_run.source_event_id
          FROM public.company_current_run_replay_checkpoint(
              p_company_id, p_aggregate_id
          ) AS current_run;
        RETURN;
    ELSIF p_aggregate_kind = 'company' THEN
        RETURN QUERY
        SELECT current_company.checkpoint_id, current_company.snapshot,
               current_company.aggregate_version, current_company.deleted,
               current_company.source_event_id
          FROM public.company_current_company_replay_checkpoint(
              p_company_id
          ) AS current_company;
        RETURN;
    END IF;
    RETURN QUERY
    SELECT legacy.checkpoint_id, legacy.snapshot,
           legacy.aggregate_version, legacy.deleted,
           legacy.source_event_id
      FROM public.company_current_replay_checkpoint_memory_legacy_v4(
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
    IF p_aggregate_kind = 'run_wait_condition' THEN
        RETURN public.company_record_wait_condition_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'task_run_snapshot' THEN
        RETURN public.company_record_task_run_snapshot_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'run' THEN
        RETURN public.company_record_run_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'company' THEN
        IF p_aggregate_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'company checkpoint aggregate_id must equal company_id'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN public.company_record_company_replay_checkpoint(
            p_company_id, p_request_id
        );
    END IF;
    RETURN public.company_record_replay_checkpoint_memory_legacy_v4(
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
    IF p_aggregate_kind = 'run_wait_condition' THEN
        RETURN public.company_rebuild_wait_condition_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'task_run_snapshot' THEN
        RETURN public.company_rebuild_task_run_snapshot_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'run' THEN
        RETURN public.company_rebuild_run_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    ELSIF p_aggregate_kind = 'company' THEN
        IF p_aggregate_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'company repair aggregate_id must equal company_id'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN public.company_rebuild_company_projection(
            p_company_id, p_request_id
        );
    END IF;
    RETURN public.company_rebuild_projection_memory_legacy_v4(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_record_wait_condition_replay_checkpoint(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_wait_condition_replay_checkpoint(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_wait_condition_projection(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_record_wait_condition_replay_checkpoint(UUID, UUID, UUID),
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_wait_condition_projection(UUID, UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_current_wait_condition_replay_checkpoint(UUID, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_current_replay_checkpoint_memory_legacy_v4(UUID, TEXT, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_current_wait_condition_replay_checkpoint(UUID, UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_current_replay_checkpoint_memory_legacy_v4(UUID, TEXT, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_rebuild_wait_condition_projection(UUID, UUID, UUID) IS
    'Admin-only, idempotent run_wait_conditions projection rebuild from canonical wait-condition replay; it never appends a synthetic event.';
