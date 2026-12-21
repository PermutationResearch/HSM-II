-- Continue one run's wait-condition history after a prior wait was resumed.
--
-- A run may park more than once. The live projection has one row per run, but
-- its immutable stream is also keyed by run_id. After the first wait is
-- deleted, the next INSERT must continue that stream rather than attempt a
-- second version-1 baseline.
--
-- Reactivation deliberately uses run_wait_condition_changed.v1. The replay
-- registry closes event families to baseline/changed/deleted, and a transition
-- from no live projection (NULL) to a new complete snapshot is a changed
-- aggregate state. Replay below accepts that NULL predecessor only immediately
-- after a canonical deletion tombstone.

ALTER TABLE public.company_wait_condition_events
    DROP CONSTRAINT company_wait_condition_events_shape_chk;
ALTER TABLE public.company_wait_condition_events
    ADD CONSTRAINT company_wait_condition_events_shape_chk
        CHECK (
            (event_type = 'run_wait_condition_baseline.v1'
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL)
            OR
            (event_type = 'run_wait_condition_changed.v1'
                AND aggregate_version > 1
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot)
            OR
            (event_type = 'run_wait_condition_deleted.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL)
        );

-- CREATE OR REPLACE retains the existing function owner and ACL. Keep this
-- SECURITY DEFINER function's fixed search_path and projection-rebuild bypass.
CREATE OR REPLACE FUNCTION public.company_wait_condition_baseline_after_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    previous_event RECORD;
BEGIN
    IF public.company_projection_rebuild_authorized('run_wait_condition') THEN
        RETURN NULL;
    END IF;

    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_wait_condition_events AS event
     WHERE event.company_id = NEW.company_id
       AND event.run_id = NEW.run_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;

    IF NOT FOUND THEN
        INSERT INTO public.company_wait_condition_events(
            company_id, run_id, aggregate_version, event_type, schema_version,
            from_snapshot, snapshot, actor, reason, source_revision
        ) VALUES (
            NEW.company_id, NEW.run_id, 1,
            'run_wait_condition_baseline.v1', 1, NULL, to_jsonb(NEW),
            COALESCE(NULLIF(current_setting('hsm.wait_condition_event_actor', true), ''), session_user),
            NULLIF(current_setting('hsm.wait_condition_event_reason', true), ''),
            NULLIF(current_setting('hsm.wait_condition_event_source_revision', true), '')
        );
        RETURN NULL;
    END IF;

    IF previous_event.event_type IS DISTINCT FROM 'run_wait_condition_deleted.v1'
       OR previous_event.snapshot IS NOT NULL THEN
        RAISE EXCEPTION
            'wait condition history is live while its projection is being inserted'
            USING ERRCODE = 'check_violation';
    END IF;

    INSERT INTO public.company_wait_condition_events(
        company_id, run_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        NEW.company_id, NEW.run_id, previous_event.aggregate_version + 1,
        'run_wait_condition_changed.v1', 1, NULL, to_jsonb(NEW),
        COALESCE(NULLIF(current_setting('hsm.wait_condition_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.wait_condition_event_reason', true), ''),
        NULLIF(current_setting('hsm.wait_condition_event_source_revision', true), '')
    );
    RETURN NULL;
END
$$;

-- This is the latest identity-aware body from
-- 20260810370000__wait_condition_snapshot_identity.sql with one narrowly
-- bounded reactivation branch. It remains SECURITY INVOKER and preserves both
-- snapshot identity assertions.
CREATE OR REPLACE FUNCTION public.company_replay_wait_condition(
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
          FROM public.company_wait_condition_events AS event
         WHERE event.company_id = p_company_id
           AND event.run_id = p_run_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.from_snapshot, p_company_id, p_run_id, 'run_id',
            'wait condition predecessor'
        );
        PERFORM public.company_assert_replay_snapshot_identity(
            event_row.snapshot, p_company_id, p_run_id, 'run_id',
            'wait condition'
        );
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'wait condition event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'run_wait_condition_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'wait condition version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                IF event_row.event_type = 'run_wait_condition_changed.v1'
                   AND event_row.from_snapshot IS NULL
                   AND event_row.snapshot IS NOT NULL THEN
                    accumulated_snapshot := event_row.snapshot;
                    saw_tombstone := FALSE;
                ELSE
                    RAISE EXCEPTION 'wait condition history after deletion must reactivate from a null predecessor'
                        USING ERRCODE = 'check_violation';
                END IF;
            ELSE
                IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                    RAISE EXCEPTION
                        'wait condition predecessor mismatch at version %',
                        event_row.aggregate_version
                        USING ERRCODE = 'check_violation';
                END IF;
                IF event_row.event_type = 'run_wait_condition_changed.v1'
                   AND event_row.snapshot IS NOT NULL THEN
                    accumulated_snapshot := event_row.snapshot;
                ELSIF event_row.event_type = 'run_wait_condition_deleted.v1'
                      AND event_row.snapshot IS NULL THEN
                    accumulated_snapshot := NULL;
                    saw_tombstone := TRUE;
                ELSE
                    RAISE EXCEPTION 'unsupported wait condition event shape at version %',
                        event_row.aggregate_version
                        USING ERRCODE = 'check_violation';
                END IF;
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'wait condition history not found' USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

-- No event-kind constraint, schema-registry row, owner, ACL, trigger binding,
-- or grant change is required. Reactivation remains the registered
-- run_wait_condition_changed.v1 family and CREATE OR REPLACE preserves the
-- functions' existing ownership and grants.
