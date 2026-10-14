-- Task state event-sourcing foundation.
--
-- Existing task rows define the honest migration boundary: their current state
-- becomes version 1. History before this migration is not invented. New task
-- rows append their version-1 baseline before the mutable projection is stored.

CREATE TABLE public.company_task_state_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    task_id           UUID NOT NULL,
    aggregate_version BIGINT NOT NULL,
    event_type        TEXT NOT NULL,
    schema_version    SMALLINT NOT NULL DEFAULT 1,
    from_state        TEXT,
    to_state          TEXT,
    actor             TEXT NOT NULL,
    reason            TEXT,
    source_revision   TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_task_state_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_task_state_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_task_state_events_kind_chk
        CHECK (event_type IN (
            'task_state_baseline.v1',
            'task_state_changed.v1',
            'task_deleted.v1'
        )),
    CONSTRAINT company_task_state_events_state_bounds_chk
        CHECK (
            (from_state IS NULL OR (btrim(from_state) <> '' AND char_length(from_state) <= 64))
            AND (to_state IS NULL OR (btrim(to_state) <> '' AND char_length(to_state) <= 64))
        ),
    CONSTRAINT company_task_state_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 200),
    CONSTRAINT company_task_state_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_task_state_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_task_state_events_shape_chk
        CHECK (
            (event_type = 'task_state_baseline.v1'
                AND aggregate_version = 1
                AND from_state IS NULL
                AND to_state IS NOT NULL)
            OR
            (event_type = 'task_state_changed.v1'
                AND aggregate_version > 1
                AND from_state IS NOT NULL
                AND to_state IS NOT NULL
                AND from_state IS DISTINCT FROM to_state)
            OR
            (event_type = 'task_deleted.v1'
                AND aggregate_version > 1
                AND from_state IS NOT NULL
                AND to_state IS NULL)
        ),
    CONSTRAINT company_task_state_events_aggregate_version_uq
        UNIQUE (company_id, task_id, aggregate_version)
);

CREATE INDEX company_task_state_events_replay_idx
    ON public.company_task_state_events(company_id, task_id, aggregate_version);

COMMENT ON TABLE public.company_task_state_events IS
    'Canonical immutable task-state history. Version 1 is the explicit migration/create baseline; later versions are transitions or a deletion tombstone.';

INSERT INTO public.company_task_state_events(
    company_id,
    task_id,
    aggregate_version,
    event_type,
    schema_version,
    from_state,
    to_state,
    actor
)
SELECT task.company_id,
       task.id,
       1,
       'task_state_baseline.v1',
       1,
       NULL,
       task.state,
       'migration:20260809100000'
  FROM public.tasks AS task
 ORDER BY task.company_id, task.id;

CREATE OR REPLACE FUNCTION public.company_task_state_baseline_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    INSERT INTO public.company_task_state_events(
        company_id,
        task_id,
        aggregate_version,
        event_type,
        schema_version,
        from_state,
        to_state,
        actor
    ) VALUES (
        NEW.company_id,
        NEW.id,
        1,
        'task_state_baseline.v1',
        1,
        NULL,
        NEW.state,
        COALESCE(NULLIF(current_setting('hsm.task_event_actor', true), ''), session_user)
    );
    RETURN NEW;
END
$$;

REVOKE ALL ON FUNCTION public.company_task_state_baseline_before_insert() FROM PUBLIC;

CREATE TRIGGER company_tasks_state_baseline_before_insert
    BEFORE INSERT ON public.tasks
    FOR EACH ROW
    EXECUTE FUNCTION public.company_task_state_baseline_before_insert();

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
    IF NEW.state IS NOT DISTINCT FROM OLD.state THEN
        RETURN NEW;
    END IF;

    SELECT event.aggregate_version,
           event.event_type,
           event.to_state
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
            previous_event.aggregate_version,
            previous_event.to_state,
            OLD.state
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_task_state_events(
        company_id,
        task_id,
        aggregate_version,
        event_type,
        schema_version,
        from_state,
        to_state,
        actor,
        reason,
        source_revision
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

REVOKE ALL ON FUNCTION public.company_task_state_event_before_update() FROM PUBLIC;

CREATE TRIGGER company_tasks_state_event_before_update
    BEFORE UPDATE OF state ON public.tasks
    FOR EACH ROW
    EXECUTE FUNCTION public.company_task_state_event_before_update();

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
    -- Company erasure is the supported physical-retention boundary. The
    -- company row is already invisible when its FK cascade reaches tasks, so
    -- do not append a tombstone that the same cascade would immediately erase.
    IF NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;

    SELECT event.aggregate_version,
           event.event_type,
           event.to_state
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
            previous_event.aggregate_version,
            previous_event.to_state,
            OLD.state
            USING ERRCODE = 'check_violation';
    END IF;

    INSERT INTO public.company_task_state_events(
        company_id,
        task_id,
        aggregate_version,
        event_type,
        schema_version,
        from_state,
        to_state,
        actor,
        reason,
        source_revision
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

REVOKE ALL ON FUNCTION public.company_task_state_tombstone_before_delete() FROM PUBLIC;

CREATE TRIGGER company_tasks_state_tombstone_before_delete
    BEFORE DELETE ON public.tasks
    FOR EACH ROW
    EXECUTE FUNCTION public.company_task_state_tombstone_before_delete();

CREATE OR REPLACE FUNCTION public.company_task_state_events_forbid_mutation()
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
    RAISE EXCEPTION 'company_task_state_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

REVOKE ALL ON FUNCTION public.company_task_state_events_forbid_mutation() FROM PUBLIC;

CREATE TRIGGER company_task_state_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_task_state_events
    FOR EACH ROW
    EXECUTE FUNCTION public.company_task_state_events_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_replay_task_state(
    p_company_id UUID,
    p_task_id UUID
) RETURNS TABLE(state TEXT, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_row RECORD;
    expected_version BIGINT := 1;
    accumulated_state TEXT := NULL;
    saw_event BOOLEAN := FALSE;
    saw_tombstone BOOLEAN := FALSE;
BEGIN
    FOR event_row IN
        SELECT event.aggregate_version,
               event.event_type,
               event.from_state,
               event.to_state
          FROM public.company_task_state_events AS event
         WHERE event.company_id = p_company_id
           AND event.task_id = p_task_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION
                'task state event version gap: expected %, found %',
                expected_version,
                event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;

        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'task_state_baseline.v1'
               OR event_row.from_state IS NOT NULL
               OR event_row.to_state IS NULL THEN
                RAISE EXCEPTION 'task state version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_state := event_row.to_state;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'task state history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_state IS DISTINCT FROM accumulated_state THEN
                RAISE EXCEPTION
                    'task state event predecessor mismatch at version %: expected %, found %',
                    event_row.aggregate_version,
                    accumulated_state,
                    event_row.from_state
                    USING ERRCODE = 'check_violation';
            END IF;

            IF event_row.event_type = 'task_state_changed.v1'
               AND event_row.to_state IS NOT NULL THEN
                accumulated_state := event_row.to_state;
            ELSIF event_row.event_type = 'task_deleted.v1'
                  AND event_row.to_state IS NULL THEN
                accumulated_state := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported task state event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;

    IF NOT saw_event THEN
        RAISE EXCEPTION 'task state history not found'
            USING ERRCODE = 'no_data_found';
    END IF;

    state := accumulated_state;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

REVOKE ALL ON FUNCTION public.company_replay_task_state(UUID, UUID) FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_task_state_projection_drift(
    p_company_id UUID
) RETURNS TABLE(
    task_id UUID,
    projected_state TEXT,
    replayed_state TEXT,
    aggregate_version BIGINT,
    has_drift BOOLEAN,
    drift_kind TEXT
)
LANGUAGE sql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
    WITH aggregate_ids AS (
        SELECT task.id AS task_id
          FROM public.tasks AS task
         WHERE task.company_id = p_company_id
        UNION
        SELECT event.task_id
          FROM public.company_task_state_events AS event
         WHERE event.company_id = p_company_id
    ), replayed AS (
        SELECT aggregate_ids.task_id,
               replay.state AS replayed_state,
               replay.aggregate_version,
               replay.deleted
          FROM aggregate_ids
          CROSS JOIN LATERAL public.company_replay_task_state(
              p_company_id,
              aggregate_ids.task_id
          ) AS replay
    )
    SELECT replayed.task_id,
           task.state AS projected_state,
           replayed.replayed_state,
           replayed.aggregate_version,
           CASE
               WHEN replayed.deleted AND task.id IS NULL THEN FALSE
               WHEN NOT replayed.deleted
                    AND task.id IS NOT NULL
                    AND task.state IS NOT DISTINCT FROM replayed.replayed_state THEN FALSE
               ELSE TRUE
           END AS has_drift,
           CASE
               WHEN replayed.deleted AND task.id IS NULL THEN 'deleted_in_sync'
               WHEN replayed.deleted AND task.id IS NOT NULL THEN 'deleted_projection_present'
               WHEN task.id IS NULL THEN 'projection_missing'
               WHEN task.state IS DISTINCT FROM replayed.replayed_state THEN 'state_mismatch'
               ELSE 'in_sync'
           END AS drift_kind
      FROM replayed
      LEFT JOIN public.tasks AS task
        ON task.company_id = p_company_id
       AND task.id = replayed.task_id
     ORDER BY replayed.task_id
$$;

REVOKE ALL ON FUNCTION public.company_task_state_projection_drift(UUID) FROM PUBLIC;

REVOKE INSERT, UPDATE, DELETE ON public.company_task_state_events FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_task_state_events TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_task_state(UUID, UUID),
            public.company_task_state_projection_drift(UUID)
            TO hsm_company_runtime;
        REVOKE INSERT, UPDATE, DELETE ON public.company_task_state_events
            FROM hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_task_state_events TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_task_state(UUID, UUID),
            public.company_task_state_projection_drift(UUID)
            TO hsm_company_readonly;
    END IF;
END
$$;
