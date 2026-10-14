-- Run lifecycle snapshots contain timestamptz values.  JSON conversion uses
-- the session timezone, so a restored baseline can otherwise compare unequal
-- to the same instant written by a UTC runtime pool.  Historical event rows
-- stay immutable; every comparison and new event uses one canonical shape.

CREATE OR REPLACE FUNCTION public.company_run_snapshot_normalize(
    p_snapshot JSONB
) RETURNS JSONB
LANGUAGE plpgsql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
DECLARE
    normalized JSONB;
    field_name TEXT;
BEGIN
    IF p_snapshot IS NULL OR p_snapshot = 'null'::JSONB THEN
        RETURN p_snapshot;
    END IF;
    IF jsonb_typeof(p_snapshot) IS DISTINCT FROM 'object' THEN
        RETURN p_snapshot;
    END IF;

    normalized := p_snapshot;
    FOREACH field_name IN ARRAY ARRAY[
        'started_at', 'finished_at', 'worker_lease_expires_at',
        'worker_lease_heartbeat_at'
    ] LOOP
        IF p_snapshot ? field_name THEN
            normalized := jsonb_set(
                normalized,
                ARRAY[field_name],
                public.company_authority_snapshot_timestamp_normalize(
                    p_snapshot -> field_name
                ),
                TRUE
            );
        END IF;
    END LOOP;
    RETURN normalized;
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_lifecycle_append_transition(
    p_company_id UUID,
    p_run_id UUID,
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
    previous_snapshot JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('run') THEN
        RETURN;
    END IF;
    normalized_from := public.company_run_snapshot_normalize(p_from_snapshot);
    normalized_to := public.company_run_snapshot_normalize(p_to_snapshot);
    IF normalized_from IS NULL THEN
        RAISE EXCEPTION 'run lifecycle transition is missing its predecessor'
            USING ERRCODE = 'check_violation';
    END IF;
    IF normalized_to IS NOT DISTINCT FROM normalized_from THEN
        RETURN;
    END IF;

    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_run_lifecycle_events AS event
     WHERE event.company_id = p_company_id
       AND event.run_id = p_run_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'run lifecycle history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'run_deleted.v1' THEN
        RAISE EXCEPTION 'deleted run history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    previous_snapshot := public.company_run_snapshot_normalize(
        previous_event.snapshot
    );
    IF previous_snapshot IS DISTINCT FROM normalized_from THEN
        RAISE EXCEPTION
            'run projection drift: event version % does not match the projection',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;

    INSERT INTO public.company_run_lifecycle_events(
        company_id, run_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id,
        p_run_id,
        previous_event.aggregate_version + 1,
        CASE WHEN normalized_to IS NULL
             THEN 'run_deleted.v1'
             ELSE 'run_changed.v1'
        END,
        1,
        normalized_from,
        normalized_to,
        COALESCE(NULLIF(current_setting('hsm.run_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.run_event_reason', true), ''),
        NULLIF(current_setting('hsm.run_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_lifecycle_baseline_after_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('run') THEN
        RETURN NULL;
    END IF;
    INSERT INTO public.company_run_lifecycle_events(
        company_id, run_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        NEW.company_id, NEW.id, 1, 'run_baseline.v1', 1, NULL,
        public.company_run_snapshot_normalize(to_jsonb(NEW)),
        COALESCE(NULLIF(current_setting('hsm.run_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.run_event_reason', true), ''),
        NULLIF(current_setting('hsm.run_event_source_revision', true), '')
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_lifecycle_baseline_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('run') THEN
        RETURN NEW;
    END IF;
    INSERT INTO public.company_run_lifecycle_events(
        company_id, run_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        NEW.company_id, NEW.id, 1, 'run_baseline.v1', 1, NULL,
        public.company_run_snapshot_normalize(to_jsonb(NEW)),
        COALESCE(NULLIF(current_setting('hsm.run_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.run_event_reason', true), ''),
        NULLIF(current_setting('hsm.run_event_source_revision', true), '')
    );
    RETURN NEW;
END
$$;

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
    normalized_from JSONB;
    normalized_snapshot JSONB;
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
        normalized_from := public.company_run_snapshot_normalize(
            event_row.from_snapshot
        );
        normalized_snapshot := public.company_run_snapshot_normalize(
            event_row.snapshot
        );
        PERFORM public.company_assert_replay_snapshot_identity(
            normalized_from, p_company_id, p_run_id, 'id',
            'run lifecycle predecessor'
        );
        PERFORM public.company_assert_replay_snapshot_identity(
            normalized_snapshot, p_company_id, p_run_id, 'id',
            'run lifecycle'
        );
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'run lifecycle event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'run_baseline.v1'
               OR normalized_from IS NOT NULL
               OR normalized_snapshot IS NULL THEN
                RAISE EXCEPTION 'run lifecycle version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := normalized_snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'run lifecycle history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF normalized_from IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'run lifecycle predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'run_changed.v1'
               AND normalized_snapshot IS NOT NULL THEN
                accumulated_snapshot := normalized_snapshot;
            ELSIF event_row.event_type = 'run_deleted.v1'
                  AND normalized_snapshot IS NULL THEN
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

CREATE OR REPLACE FUNCTION public.company_run_lifecycle_projection_drift(
    p_company_id UUID,
    p_run_id UUID
) RETURNS TABLE(
    company_id UUID,
    run_id UUID,
    projected_snapshot JSONB,
    replayed_snapshot JSONB,
    aggregate_version BIGINT,
    has_drift BOOLEAN,
    drift_kind TEXT
)
LANGUAGE sql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
    SELECT replayed.company_id,
           replayed.run_id,
           public.company_run_snapshot_normalize(to_jsonb(run)),
           replayed.replayed_snapshot,
           replayed.aggregate_version,
           CASE
               WHEN replayed.deleted AND run.id IS NULL THEN FALSE
               WHEN NOT replayed.deleted AND run.id IS NOT NULL
                    AND public.company_run_snapshot_normalize(to_jsonb(run))
                        IS NOT DISTINCT FROM replayed.replayed_snapshot THEN FALSE
               ELSE TRUE
           END,
           CASE
               WHEN replayed.deleted AND run.id IS NULL THEN 'deleted_in_sync'
               WHEN replayed.deleted AND run.id IS NOT NULL THEN 'deleted_projection_present'
               WHEN run.id IS NULL THEN 'projection_missing'
               WHEN public.company_run_snapshot_normalize(to_jsonb(run))
                    IS DISTINCT FROM replayed.replayed_snapshot THEN 'snapshot_mismatch'
               ELSE 'in_sync'
           END
      FROM (
          SELECT $1::UUID AS company_id,
                 $2::UUID AS run_id,
                 replay.snapshot AS replayed_snapshot,
                 replay.aggregate_version,
                 replay.deleted
            FROM public.company_replay_run($1, $2) AS replay
      ) AS replayed
      LEFT JOIN public.agent_runs_stored AS run
        ON run.company_id = replayed.company_id
       AND run.id = replayed.run_id
$$;

REVOKE ALL ON FUNCTION public.company_run_snapshot_normalize(JSONB) FROM PUBLIC;
DO $$
DECLARE role_name TEXT;
BEGIN
    FOREACH role_name IN ARRAY ARRAY[
        'hsm_admin', 'hsm_company_migration_owner', 'hsm_company_runtime',
        'hsm_company_readonly', 'hsm_company_executor', 'hsm_company_reconciler'
    ] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = role_name) THEN
            EXECUTE format(
                'GRANT EXECUTE ON FUNCTION public.company_run_snapshot_normalize(JSONB) TO %I',
                role_name
            );
        END IF;
    END LOOP;
END
$$;

COMMENT ON FUNCTION public.company_run_snapshot_normalize(JSONB) IS
    'Canonicalizes run lifecycle timestamptz fields to UTC Z while preserving immutable historical payloads.';
