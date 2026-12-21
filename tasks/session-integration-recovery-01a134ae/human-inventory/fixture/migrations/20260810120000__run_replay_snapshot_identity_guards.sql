-- Fail closed when immutable run or task-run-snapshot history carries an
-- identity different from the aggregate key used to replay or repair it.
-- Event rows are the authority; projection rows remain disposable caches.

CREATE OR REPLACE FUNCTION public.company_replay_snapshot_identity_matches(
    p_snapshot JSONB,
    p_company_id UUID,
    p_aggregate_id UUID,
    p_aggregate_key TEXT
) RETURNS BOOLEAN
LANGUAGE plpgsql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
DECLARE
    snapshot_company_id UUID;
    snapshot_aggregate_id UUID;
BEGIN
    IF p_snapshot IS NULL THEN
        RETURN TRUE;
    END IF;
    IF jsonb_typeof(p_snapshot) IS DISTINCT FROM 'object'
       OR NOT (p_snapshot ? 'company_id')
       OR NOT (p_snapshot ? p_aggregate_key) THEN
        RETURN FALSE;
    END IF;
    BEGIN
        snapshot_company_id := (p_snapshot ->> 'company_id')::UUID;
        snapshot_aggregate_id := (p_snapshot ->> p_aggregate_key)::UUID;
    EXCEPTION
        WHEN invalid_text_representation THEN
            RETURN FALSE;
    END;
    RETURN snapshot_company_id IS NOT DISTINCT FROM p_company_id
       AND snapshot_aggregate_id IS NOT DISTINCT FROM p_aggregate_id;
END
$$;

CREATE OR REPLACE FUNCTION public.company_assert_replay_snapshot_identity(
    p_snapshot JSONB,
    p_company_id UUID,
    p_aggregate_id UUID,
    p_aggregate_key TEXT,
    p_label TEXT
) RETURNS VOID
LANGUAGE plpgsql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NOT public.company_replay_snapshot_identity_matches(
        p_snapshot, p_company_id, p_aggregate_id, p_aggregate_key
    ) THEN
        RAISE EXCEPTION '% replay snapshot identity mismatch', p_label
            USING ERRCODE = 'check_violation';
    END IF;
END
$$;

ALTER TABLE public.company_run_lifecycle_events
    ADD CONSTRAINT company_run_lifecycle_events_snapshot_identity_chk
    CHECK (
        public.company_replay_snapshot_identity_matches(
            snapshot, company_id, run_id, 'id'
        )
        AND public.company_replay_snapshot_identity_matches(
            from_snapshot, company_id, run_id, 'id'
        )
    );

ALTER TABLE public.company_task_run_snapshot_events
    ADD CONSTRAINT company_task_run_snapshot_events_snapshot_identity_chk
    CHECK (
        public.company_replay_snapshot_identity_matches(
            snapshot, company_id, task_id, 'task_id'
        )
        AND public.company_replay_snapshot_identity_matches(
            from_snapshot, company_id, task_id, 'task_id'
        )
    );

CREATE OR REPLACE FUNCTION public.company_replay_run(
    p_company_id UUID,
    p_run_id UUID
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
          FROM public.company_run_lifecycle_events AS event
         WHERE event.company_id = p_company_id
           AND event.run_id = p_run_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.from_snapshot, p_company_id, p_run_id, 'id',
            'run lifecycle predecessor'
        );
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.snapshot, p_company_id, p_run_id, 'id',
            'run lifecycle'
        );
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'run lifecycle event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'run_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'run lifecycle version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'run lifecycle history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'run lifecycle predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'run_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'run_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported run lifecycle event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'run lifecycle history not found' USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_replay_task_run_snapshot(
    p_company_id UUID,
    p_task_id UUID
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
          FROM public.company_task_run_snapshot_events AS event
         WHERE event.company_id = p_company_id
           AND event.task_id = p_task_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.from_snapshot, p_company_id, p_task_id, 'task_id',
            'task-run snapshot predecessor'
        );
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.snapshot, p_company_id, p_task_id, 'task_id',
            'task-run snapshot'
        );
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'task-run snapshot event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'task_run_snapshot_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'task-run snapshot version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'task-run snapshot history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'task-run snapshot predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'task_run_snapshot_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'task_run_snapshot_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported task-run snapshot event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'task-run snapshot history not found' USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_run_projection(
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
    repaired_run public.agent_runs_stored%ROWTYPE;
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
        hashtext(p_company_id::TEXT), hashtext('run:' || p_run_id::TEXT)
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'run'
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
      FROM public.company_replay_run(p_company_id, p_run_id) AS replay;
    SELECT event.id INTO source_event_id
      FROM public.company_run_lifecycle_events AS event
     WHERE event.company_id = p_company_id
       AND event.run_id = p_run_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair run without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;

    SELECT EXISTS (
        SELECT 1 FROM public.agent_runs_stored
         WHERE company_id = p_company_id AND id = p_run_id
    ) INTO projection_exists;
    PERFORM set_config('hsm.projection_rebuild_kind', 'run', TRUE);
    IF replay_deleted THEN
        IF projection_exists THEN
            RAISE EXCEPTION
                'deleted run projection cannot be repaired in place; use run erasure workflow'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        SELECT * INTO repaired_run
          FROM jsonb_populate_record(NULL::public.agent_runs_stored, replay_snapshot);
        IF repaired_run.id IS DISTINCT FROM p_run_id
           OR repaired_run.company_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'run replay snapshot identity mismatch'
                USING ERRCODE = 'check_violation';
        END IF;
        SELECT string_agg(
                   format('%1$I = repaired.%1$I', attribute.attname),
                   ', ' ORDER BY attribute.attnum
               )
          INTO set_clause
          FROM pg_attribute AS attribute
         WHERE attribute.attrelid = 'public.agent_runs_stored'::regclass
           AND attribute.attnum > 0
           AND NOT attribute.attisdropped
           AND attribute.attgenerated = '';
        IF projection_exists THEN
            EXECUTE format(
                'UPDATE public.agent_runs_stored AS target SET %s '
                'FROM jsonb_populate_record(NULL::public.agent_runs_stored, $1) AS repaired '
                'WHERE target.company_id = $2 AND target.id = $3',
                set_clause
            ) USING replay_snapshot, p_company_id, p_run_id;
        ELSE
            EXECUTE
                'INSERT INTO public.agent_runs_stored '
                'SELECT repaired.* FROM jsonb_populate_record('
                'NULL::public.agent_runs_stored, $1) AS repaired'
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
        p_company_id, 'run', p_run_id, replay_version,
        source_event_id, p_request_id, replay_deleted, result, session_user
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'run'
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

CREATE OR REPLACE FUNCTION public.company_rebuild_task_run_snapshot_projection(
    p_company_id UUID,
    p_task_id UUID,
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
    repaired_snapshot public.task_run_snapshots%ROWTYPE;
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
        hashtext(p_company_id::TEXT), hashtext('task_run_snapshot:' || p_task_id::TEXT)
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'task_run_snapshot'
       AND receipt.aggregate_id = p_task_id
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
      FROM public.company_replay_task_run_snapshot(p_company_id, p_task_id) AS replay;
    SELECT event.id INTO source_event_id
      FROM public.company_task_run_snapshot_events AS event
     WHERE event.company_id = p_company_id
       AND event.task_id = p_task_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair task-run snapshot without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;

    SELECT EXISTS (
        SELECT 1 FROM public.task_run_snapshots
         WHERE company_id = p_company_id AND task_id = p_task_id
    ) INTO projection_exists;
    PERFORM set_config('hsm.projection_rebuild_kind', 'task_run_snapshot', TRUE);
    IF replay_deleted THEN
        IF projection_exists THEN
            RAISE EXCEPTION
                'deleted task-run snapshot projection cannot be repaired in place; use task erasure workflow'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        SELECT * INTO repaired_snapshot
          FROM jsonb_populate_record(NULL::public.task_run_snapshots, replay_snapshot);
        IF repaired_snapshot.task_id IS DISTINCT FROM p_task_id
           OR repaired_snapshot.company_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'task-run snapshot replay identity mismatch'
                USING ERRCODE = 'check_violation';
        END IF;
        SELECT string_agg(
                   format('%1$I = repaired.%1$I', attribute.attname),
                   ', ' ORDER BY attribute.attnum
               )
          INTO set_clause
          FROM pg_attribute AS attribute
         WHERE attribute.attrelid = 'public.task_run_snapshots'::regclass
           AND attribute.attnum > 0
           AND NOT attribute.attisdropped
           AND attribute.attgenerated = '';
        IF projection_exists THEN
            EXECUTE format(
                'UPDATE public.task_run_snapshots AS target SET %s '
                'FROM jsonb_populate_record(NULL::public.task_run_snapshots, $1) AS repaired '
                'WHERE target.company_id = $2 AND target.task_id = $3',
                set_clause
            ) USING replay_snapshot, p_company_id, p_task_id;
        ELSE
            EXECUTE
                'INSERT INTO public.task_run_snapshots '
                'SELECT repaired.* FROM jsonb_populate_record('
                'NULL::public.task_run_snapshots, $1) AS repaired'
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
        p_company_id, 'task_run_snapshot', p_task_id, replay_version,
        source_event_id, p_request_id, replay_deleted, result, session_user
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'task_run_snapshot'
       AND receipt.aggregate_id = p_task_id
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

COMMENT ON FUNCTION public.company_replay_snapshot_identity_matches(JSONB, UUID, UUID, TEXT) IS
    'Returns true only when a replay snapshot is null or carries the requested tenant and aggregate identity.';
COMMENT ON FUNCTION public.company_assert_replay_snapshot_identity(JSONB, UUID, UUID, TEXT, TEXT) IS
    'Raises check_violation when immutable replay snapshot identity does not match the aggregate target.';
