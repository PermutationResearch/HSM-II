-- Task metadata event sourcing.
--
-- The task row remains a disposable read projection.  This ledger stores a
-- complete versioned metadata snapshot for every task insert, metadata
-- transition, dependency-edge change, and deletion.  A full snapshot is
-- intentional here: it makes replay deterministic while the task aggregate is
-- still small enough that a per-change JSON document is cheaper than a second
-- family of field-specific event reducers.

CREATE OR REPLACE FUNCTION public.company_task_metadata_snapshot_from_values(
    p_title TEXT,
    p_specification TEXT,
    p_owner_persona TEXT,
    p_assignee_agent_id TEXT,
    p_checked_out_by TEXT,
    p_checked_out_until TIMESTAMPTZ,
    p_blocked_by_task_id UUID,
    p_workspace_attachment_paths JSONB,
    p_capability_refs JSONB,
    p_dependencies JSONB
) RETURNS JSONB
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_build_object(
        'title', p_title,
        'specification', p_specification,
        'owner_persona', p_owner_persona,
        'assignee_agent_id', p_assignee_agent_id,
        'checked_out_by', p_checked_out_by,
        'checked_out_until', p_checked_out_until,
        'blocked_by_task_id', p_blocked_by_task_id,
        'workspace_attachment_paths',
            COALESCE(p_workspace_attachment_paths, '[]'::jsonb),
        'capability_refs', COALESCE(p_capability_refs, '[]'::jsonb),
        'dependencies', COALESCE(p_dependencies, '[]'::jsonb)
    )
$$;

CREATE OR REPLACE FUNCTION public.company_task_metadata_current_snapshot(
    p_company_id UUID,
    p_task_id UUID
) RETURNS JSONB
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_task_metadata_snapshot_from_values(
        task.title,
        task.specification,
        task.owner_persona,
        task.assignee_agent_id,
        task.checked_out_by,
        task.checked_out_until,
        task.blocked_by_task_id,
        task.workspace_attachment_paths,
        task.capability_refs,
        COALESCE(
            (
                SELECT jsonb_agg(edge.depends_on_task_id::TEXT ORDER BY edge.depends_on_task_id)
                  FROM public.task_dependencies AS edge
                 WHERE edge.company_id = task.company_id
                   AND edge.task_id = task.id
            ),
            '[]'::jsonb
        )
    )
      FROM public.tasks AS task
     WHERE task.company_id = p_company_id
       AND task.id = p_task_id
$$;

CREATE TABLE public.company_task_metadata_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    task_id           UUID NOT NULL,
    aggregate_version BIGINT NOT NULL,
    event_type        TEXT NOT NULL,
    schema_version    SMALLINT NOT NULL DEFAULT 1,
    from_metadata     JSONB,
    metadata          JSONB,
    actor             TEXT NOT NULL,
    reason            TEXT,
    source_revision   TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_task_metadata_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_task_metadata_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_task_metadata_events_kind_chk
        CHECK (event_type IN (
            'task_metadata_baseline.v1',
            'task_metadata_changed.v1',
            'task_deleted.v1'
        )),
    CONSTRAINT company_task_metadata_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 200),
    CONSTRAINT company_task_metadata_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_task_metadata_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_task_metadata_events_shape_chk
        CHECK (
            (event_type = 'task_metadata_baseline.v1'
                AND aggregate_version = 1
                AND from_metadata IS NULL
                AND metadata IS NOT NULL)
            OR
            (event_type = 'task_metadata_changed.v1'
                AND aggregate_version > 1
                AND from_metadata IS NOT NULL
                AND metadata IS NOT NULL
                AND from_metadata IS DISTINCT FROM metadata)
            OR
            (event_type = 'task_deleted.v1'
                AND aggregate_version > 1
                AND from_metadata IS NOT NULL
                AND metadata IS NULL)
        ),
    CONSTRAINT company_task_metadata_events_payload_chk
        CHECK (
            (
                metadata IS NULL
                OR (
                    jsonb_typeof(metadata) = 'object'
                    AND metadata ?& ARRAY[
                        'title', 'specification', 'owner_persona',
                        'assignee_agent_id', 'checked_out_by',
                        'checked_out_until', 'blocked_by_task_id',
                        'workspace_attachment_paths', 'capability_refs',
                        'dependencies'
                    ]
                    AND jsonb_typeof(metadata -> 'title') = 'string'
                    AND jsonb_typeof(metadata -> 'workspace_attachment_paths') = 'array'
                    AND jsonb_typeof(metadata -> 'capability_refs') = 'array'
                    AND jsonb_typeof(metadata -> 'dependencies') = 'array'
                    AND jsonb_typeof(metadata -> 'specification') IN ('string', 'null')
                    AND jsonb_typeof(metadata -> 'owner_persona') IN ('string', 'null')
                    AND jsonb_typeof(metadata -> 'assignee_agent_id') IN ('string', 'null')
                    AND jsonb_typeof(metadata -> 'checked_out_by') IN ('string', 'null')
                    AND jsonb_typeof(metadata -> 'checked_out_until') IN ('string', 'null')
                    AND jsonb_typeof(metadata -> 'blocked_by_task_id') IN ('string', 'null')
                )
            )
            AND (
                from_metadata IS NULL
                OR (
                    jsonb_typeof(from_metadata) = 'object'
                    AND from_metadata ?& ARRAY[
                        'title', 'specification', 'owner_persona',
                        'assignee_agent_id', 'checked_out_by',
                        'checked_out_until', 'blocked_by_task_id',
                        'workspace_attachment_paths', 'capability_refs',
                        'dependencies'
                    ]
                    AND jsonb_typeof(from_metadata -> 'title') = 'string'
                    AND jsonb_typeof(from_metadata -> 'workspace_attachment_paths') = 'array'
                    AND jsonb_typeof(from_metadata -> 'capability_refs') = 'array'
                    AND jsonb_typeof(from_metadata -> 'dependencies') = 'array'
                    AND jsonb_typeof(from_metadata -> 'specification') IN ('string', 'null')
                    AND jsonb_typeof(from_metadata -> 'owner_persona') IN ('string', 'null')
                    AND jsonb_typeof(from_metadata -> 'assignee_agent_id') IN ('string', 'null')
                    AND jsonb_typeof(from_metadata -> 'checked_out_by') IN ('string', 'null')
                    AND jsonb_typeof(from_metadata -> 'checked_out_until') IN ('string', 'null')
                    AND jsonb_typeof(from_metadata -> 'blocked_by_task_id') IN ('string', 'null')
                )
            )
        ),
    CONSTRAINT company_task_metadata_events_aggregate_version_uq
        UNIQUE (company_id, task_id, aggregate_version)
);

CREATE INDEX company_task_metadata_events_replay_idx
    ON public.company_task_metadata_events(company_id, task_id, aggregate_version);

COMMENT ON TABLE public.company_task_metadata_events IS
    'Canonical immutable task metadata snapshots. Version 1 is the explicit migration/create baseline; later versions are metadata transitions or a deletion tombstone.';

INSERT INTO public.company_task_metadata_events(
    company_id,
    task_id,
    aggregate_version,
    event_type,
    schema_version,
    from_metadata,
    metadata,
    actor
)
SELECT task.company_id,
       task.id,
       1,
       'task_metadata_baseline.v1',
       1,
       NULL,
       public.company_task_metadata_current_snapshot(task.company_id, task.id),
       'migration:20260809110000'
  FROM public.tasks AS task
 ORDER BY task.company_id, task.id;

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
        company_id,
        task_id,
        aggregate_version,
        event_type,
        schema_version,
        from_metadata,
        metadata,
        actor,
        reason,
        source_revision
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

CREATE OR REPLACE FUNCTION public.company_task_metadata_baseline_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    INSERT INTO public.company_task_metadata_events(
        company_id,
        task_id,
        aggregate_version,
        event_type,
        schema_version,
        from_metadata,
        metadata,
        actor
    ) VALUES (
        NEW.company_id,
        NEW.id,
        1,
        'task_metadata_baseline.v1',
        1,
        NULL,
        public.company_task_metadata_snapshot_from_values(
            NEW.title,
            NEW.specification,
            NEW.owner_persona,
            NEW.assignee_agent_id,
            NEW.checked_out_by,
            NEW.checked_out_until,
            NEW.blocked_by_task_id,
            NEW.workspace_attachment_paths,
            NEW.capability_refs,
            '[]'::jsonb
        ),
        COALESCE(NULLIF(current_setting('hsm.task_event_actor', true), ''), session_user)
    );
    RETURN NEW;
END
$$;

REVOKE ALL ON FUNCTION public.company_task_metadata_baseline_before_insert() FROM PUBLIC;

CREATE TRIGGER company_tasks_metadata_baseline_before_insert
    BEFORE INSERT ON public.tasks
    FOR EACH ROW
    EXECUTE FUNCTION public.company_task_metadata_baseline_before_insert();

CREATE OR REPLACE FUNCTION public.company_task_metadata_event_before_update()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    dependencies JSONB;
    from_metadata JSONB;
    to_metadata JSONB;
BEGIN
    IF NEW.title IS NOT DISTINCT FROM OLD.title
       AND NEW.specification IS NOT DISTINCT FROM OLD.specification
       AND NEW.owner_persona IS NOT DISTINCT FROM OLD.owner_persona
       AND NEW.assignee_agent_id IS NOT DISTINCT FROM OLD.assignee_agent_id
       AND NEW.checked_out_by IS NOT DISTINCT FROM OLD.checked_out_by
       AND NEW.checked_out_until IS NOT DISTINCT FROM OLD.checked_out_until
       AND NEW.blocked_by_task_id IS NOT DISTINCT FROM OLD.blocked_by_task_id
       AND NEW.workspace_attachment_paths IS NOT DISTINCT FROM OLD.workspace_attachment_paths
       AND NEW.capability_refs IS NOT DISTINCT FROM OLD.capability_refs THEN
        RETURN NEW;
    END IF;

    SELECT COALESCE(
               jsonb_agg(edge.depends_on_task_id::TEXT ORDER BY edge.depends_on_task_id),
               '[]'::jsonb
           )
      INTO dependencies
      FROM public.task_dependencies AS edge
     WHERE edge.company_id = OLD.company_id
       AND edge.task_id = OLD.id;

    from_metadata := public.company_task_metadata_snapshot_from_values(
        OLD.title,
        OLD.specification,
        OLD.owner_persona,
        OLD.assignee_agent_id,
        OLD.checked_out_by,
        OLD.checked_out_until,
        OLD.blocked_by_task_id,
        OLD.workspace_attachment_paths,
        OLD.capability_refs,
        dependencies
    );
    to_metadata := public.company_task_metadata_snapshot_from_values(
        NEW.title,
        NEW.specification,
        NEW.owner_persona,
        NEW.assignee_agent_id,
        NEW.checked_out_by,
        NEW.checked_out_until,
        NEW.blocked_by_task_id,
        NEW.workspace_attachment_paths,
        NEW.capability_refs,
        dependencies
    );
    PERFORM public.company_task_metadata_append_transition(
        OLD.company_id,
        OLD.id,
        from_metadata,
        to_metadata
    );
    RETURN NEW;
END
$$;

REVOKE ALL ON FUNCTION public.company_task_metadata_event_before_update() FROM PUBLIC;

CREATE TRIGGER company_tasks_metadata_event_before_update
    BEFORE UPDATE OF title, specification, owner_persona, assignee_agent_id,
        checked_out_by, checked_out_until, blocked_by_task_id,
        workspace_attachment_paths, capability_refs ON public.tasks
    FOR EACH ROW
    EXECUTE FUNCTION public.company_task_metadata_event_before_update();

CREATE OR REPLACE FUNCTION public.company_task_metadata_tombstone_before_delete()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    from_metadata JSONB;
BEGIN
    -- Company erasure is the supported physical-retention boundary. The
    -- company row is already invisible when its FK cascade reaches tasks, so
    -- do not append a tombstone that the same cascade would immediately erase.
    IF NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;

    from_metadata := public.company_task_metadata_current_snapshot(
        OLD.company_id,
        OLD.id
    );
    PERFORM public.company_task_metadata_append_transition(
        OLD.company_id,
        OLD.id,
        from_metadata,
        NULL
    );
    RETURN OLD;
END
$$;

REVOKE ALL ON FUNCTION public.company_task_metadata_tombstone_before_delete() FROM PUBLIC;

CREATE TRIGGER company_tasks_metadata_tombstone_before_delete
    BEFORE DELETE ON public.tasks
    FOR EACH ROW
    EXECUTE FUNCTION public.company_task_metadata_tombstone_before_delete();

CREATE OR REPLACE FUNCTION public.company_task_metadata_dependency_before_change()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_company_id UUID;
    v_task_id UUID;
    current_metadata JSONB;
    desired_dependencies JSONB;
    desired_metadata JSONB;
BEGIN
    IF TG_OP = 'DELETE' THEN
        v_company_id := OLD.company_id;
        v_task_id := OLD.task_id;
    ELSE
        v_company_id := NEW.company_id;
        v_task_id := NEW.task_id;
    END IF;

    IF TG_OP = 'UPDATE'
       AND (NEW.company_id IS DISTINCT FROM OLD.company_id
            OR NEW.task_id IS DISTINCT FROM OLD.task_id) THEN
        RAISE EXCEPTION 'task dependency identity is immutable; delete and append a new edge'
            USING ERRCODE = 'check_violation';
    END IF;

    -- Cascading task/company erasure reaches this trigger after the aggregate
    -- is no longer a live projection. There is no metadata command to append.
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = v_company_id)
       OR NOT EXISTS (
           SELECT 1 FROM public.tasks
            WHERE company_id = v_company_id AND id = v_task_id
       ) THEN
        IF TG_OP = 'DELETE' THEN
            RETURN OLD;
        END IF;
        RETURN NEW;
    END IF;

    -- Serialize dependency changes with ordinary task metadata writers. The
    -- task row is the aggregate lock used by the state and metadata triggers.
    PERFORM 1
      FROM public.tasks
     WHERE company_id = v_company_id
       AND id = v_task_id
     FOR UPDATE;

    current_metadata := public.company_task_metadata_current_snapshot(
        v_company_id,
        v_task_id
    );

    IF TG_OP = 'INSERT' THEN
        SELECT COALESCE(
                   jsonb_agg(edge.depends_on_task_id::TEXT ORDER BY edge.depends_on_task_id),
                   '[]'::jsonb
               )
          INTO desired_dependencies
          FROM (
              SELECT edge.depends_on_task_id
                FROM public.task_dependencies AS edge
               WHERE edge.company_id = v_company_id
                 AND edge.task_id = v_task_id
              UNION
              SELECT NEW.depends_on_task_id
          ) AS edge;
    ELSIF TG_OP = 'DELETE' THEN
        SELECT COALESCE(
                   jsonb_agg(edge.depends_on_task_id::TEXT ORDER BY edge.depends_on_task_id),
                   '[]'::jsonb
               )
          INTO desired_dependencies
          FROM public.task_dependencies AS edge
         WHERE edge.company_id = v_company_id
           AND edge.task_id = v_task_id
           AND edge.depends_on_task_id IS DISTINCT FROM OLD.depends_on_task_id;
    ELSE
        SELECT COALESCE(
                   jsonb_agg(edge.depends_on_task_id::TEXT ORDER BY edge.depends_on_task_id),
                   '[]'::jsonb
               )
          INTO desired_dependencies
          FROM (
              SELECT edge.depends_on_task_id
                FROM public.task_dependencies AS edge
               WHERE edge.company_id = v_company_id
                 AND edge.task_id = v_task_id
                 AND edge.depends_on_task_id IS DISTINCT FROM OLD.depends_on_task_id
              UNION
              SELECT NEW.depends_on_task_id
          ) AS edge;
    END IF;

    desired_metadata := jsonb_set(
        current_metadata,
        '{dependencies}',
        desired_dependencies,
        TRUE
    );
    PERFORM public.company_task_metadata_append_transition(
        v_company_id,
        v_task_id,
        current_metadata,
        desired_metadata
    );

    IF TG_OP = 'DELETE' THEN
        RETURN OLD;
    END IF;
    RETURN NEW;
END
$$;

REVOKE ALL ON FUNCTION public.company_task_metadata_dependency_before_change() FROM PUBLIC;

CREATE TRIGGER company_task_metadata_dependency_before_change
    BEFORE INSERT OR UPDATE OR DELETE ON public.task_dependencies
    FOR EACH ROW
    EXECUTE FUNCTION public.company_task_metadata_dependency_before_change();

CREATE OR REPLACE FUNCTION public.company_task_metadata_events_forbid_mutation()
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
    RAISE EXCEPTION 'company_task_metadata_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

REVOKE ALL ON FUNCTION public.company_task_metadata_events_forbid_mutation() FROM PUBLIC;

CREATE TRIGGER company_task_metadata_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_task_metadata_events
    FOR EACH ROW
    EXECUTE FUNCTION public.company_task_metadata_events_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_replay_task_metadata(
    p_company_id UUID,
    p_task_id UUID
) RETURNS TABLE(metadata JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_row RECORD;
    expected_version BIGINT := 1;
    accumulated_metadata JSONB := NULL;
    saw_event BOOLEAN := FALSE;
    saw_tombstone BOOLEAN := FALSE;
BEGIN
    FOR event_row IN
        SELECT event.aggregate_version,
               event.event_type,
               event.from_metadata,
               event.metadata
          FROM public.company_task_metadata_events AS event
         WHERE event.company_id = p_company_id
           AND event.task_id = p_task_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION
                'task metadata event version gap: expected %, found %',
                expected_version,
                event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;

        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'task_metadata_baseline.v1'
               OR event_row.from_metadata IS NOT NULL
               OR event_row.metadata IS NULL THEN
                RAISE EXCEPTION 'task metadata version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_metadata := event_row.metadata;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'task metadata history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_metadata IS DISTINCT FROM accumulated_metadata THEN
                RAISE EXCEPTION
                    'task metadata event predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;

            IF event_row.event_type = 'task_metadata_changed.v1'
               AND event_row.metadata IS NOT NULL THEN
                accumulated_metadata := event_row.metadata;
            ELSIF event_row.event_type = 'task_deleted.v1'
                  AND event_row.metadata IS NULL THEN
                accumulated_metadata := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported task metadata event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;

    IF NOT saw_event THEN
        RAISE EXCEPTION 'task metadata history not found'
            USING ERRCODE = 'no_data_found';
    END IF;

    metadata := accumulated_metadata;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

REVOKE ALL ON FUNCTION public.company_replay_task_metadata(UUID, UUID) FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_task_metadata_projection_drift(
    p_company_id UUID
) RETURNS TABLE(
    task_id UUID,
    projected_metadata JSONB,
    replayed_metadata JSONB,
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
          FROM public.company_task_metadata_events AS event
         WHERE event.company_id = p_company_id
    ), replayed AS (
        SELECT aggregate_ids.task_id,
               replay.metadata AS replayed_metadata,
               replay.aggregate_version,
               replay.deleted
          FROM aggregate_ids
          CROSS JOIN LATERAL public.company_replay_task_metadata(
              p_company_id,
              aggregate_ids.task_id
          ) AS replay
    )
    SELECT replayed.task_id,
           current_projection.projected_metadata,
           replayed.replayed_metadata,
           replayed.aggregate_version,
           CASE
               WHEN replayed.deleted AND task.id IS NULL THEN FALSE
               WHEN NOT replayed.deleted
                    AND task.id IS NOT NULL
                    AND current_projection.projected_metadata
                        IS NOT DISTINCT FROM replayed.replayed_metadata THEN FALSE
               ELSE TRUE
           END AS has_drift,
           CASE
               WHEN replayed.deleted AND task.id IS NULL THEN 'deleted_in_sync'
               WHEN replayed.deleted AND task.id IS NOT NULL THEN 'deleted_projection_present'
               WHEN task.id IS NULL THEN 'projection_missing'
               WHEN current_projection.projected_metadata
                    IS DISTINCT FROM replayed.replayed_metadata THEN 'metadata_mismatch'
               ELSE 'in_sync'
           END AS drift_kind
      FROM replayed
      LEFT JOIN public.tasks AS task
        ON task.company_id = p_company_id
       AND task.id = replayed.task_id
      LEFT JOIN LATERAL (
          SELECT public.company_task_metadata_current_snapshot(
              p_company_id,
              replayed.task_id
          ) AS projected_metadata
      ) AS current_projection ON TRUE
     ORDER BY replayed.task_id
$$;

REVOKE ALL ON FUNCTION public.company_task_metadata_projection_drift(UUID) FROM PUBLIC;

REVOKE ALL ON FUNCTION public.company_task_metadata_snapshot_from_values(
    TEXT, TEXT, TEXT, TEXT, TEXT, TIMESTAMPTZ, UUID, JSONB, JSONB, JSONB
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_task_metadata_current_snapshot(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_task_metadata_append_transition(UUID, UUID, JSONB, JSONB) FROM PUBLIC;

REVOKE INSERT, UPDATE, DELETE ON public.company_task_metadata_events FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_task_metadata_events TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_task_metadata_current_snapshot(UUID, UUID),
            public.company_replay_task_metadata(UUID, UUID),
            public.company_task_metadata_projection_drift(UUID)
            TO hsm_company_runtime;
        REVOKE INSERT, UPDATE, DELETE ON public.company_task_metadata_events
            FROM hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_task_metadata_events TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION
            public.company_task_metadata_current_snapshot(UUID, UUID),
            public.company_replay_task_metadata(UUID, UUID),
            public.company_task_metadata_projection_drift(UUID)
            TO hsm_company_readonly;
    END IF;
END
$$;
