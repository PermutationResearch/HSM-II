-- Immutable goal and project aggregates.
--
-- `goals` and `projects` remain deliberately boring read projections for the
-- existing HTTP and worker code.  Their complete mutable business state is
-- appended to one canonical history per aggregate, so a reader can reconstruct
-- the state without trusting the projection.  The migration rows are explicit
-- version-one baselines: history before this boundary is not fabricated.

-- ── Snapshot helpers ────────────────────────────────────────────────────────

CREATE OR REPLACE FUNCTION public.company_goal_snapshot_from_values(
    p_title TEXT,
    p_description TEXT,
    p_status TEXT,
    p_parent_goal_id UUID,
    p_sort_order INTEGER,
    p_paperclip_goal_id TEXT,
    p_paperclip_snapshot JSONB
) RETURNS JSONB
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_build_object(
        'title', p_title,
        'description', p_description,
        'status', p_status,
        'parent_goal_id', p_parent_goal_id,
        'sort_order', p_sort_order,
        'paperclip_goal_id', p_paperclip_goal_id,
        'paperclip_snapshot', COALESCE(p_paperclip_snapshot, '{}'::jsonb)
    )
$$;

CREATE OR REPLACE FUNCTION public.company_project_snapshot_from_values(
    p_title TEXT,
    p_description TEXT,
    p_status TEXT,
    p_sort_order INTEGER,
    p_parent_project_id UUID,
    p_kind TEXT
) RETURNS JSONB
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_build_object(
        'title', p_title,
        'description', p_description,
        'status', p_status,
        'sort_order', p_sort_order,
        'parent_project_id', p_parent_project_id,
        'kind', p_kind
    )
$$;

-- ── Goal history ────────────────────────────────────────────────────────────

CREATE TABLE public.company_goal_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    goal_id           UUID NOT NULL,
    aggregate_version BIGINT NOT NULL,
    event_type        TEXT NOT NULL,
    schema_version    SMALLINT NOT NULL DEFAULT 1,
    from_snapshot     JSONB,
    snapshot          JSONB,
    actor             TEXT NOT NULL,
    reason            TEXT,
    source_revision   TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_goal_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_goal_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_goal_events_kind_chk
        CHECK (event_type IN (
            'goal_baseline.v1', 'goal_changed.v1', 'goal_deleted.v1'
        )),
    CONSTRAINT company_goal_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 200),
    CONSTRAINT company_goal_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_goal_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_goal_events_shape_chk
        CHECK (
            (event_type = 'goal_baseline.v1'
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL)
            OR
            (event_type = 'goal_changed.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot)
            OR
            (event_type = 'goal_deleted.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL)
        ),
    CONSTRAINT company_goal_events_snapshot_shape_chk
        CHECK (
            (from_snapshot IS NULL OR (
                jsonb_typeof(from_snapshot) = 'object'
                AND from_snapshot ?& ARRAY[
                    'title', 'description', 'status', 'parent_goal_id',
                    'sort_order', 'paperclip_goal_id', 'paperclip_snapshot'
                ]
                AND jsonb_typeof(from_snapshot -> 'title') = 'string'
                AND jsonb_typeof(from_snapshot -> 'description') IN ('string', 'null')
                AND jsonb_typeof(from_snapshot -> 'status') = 'string'
                AND jsonb_typeof(from_snapshot -> 'parent_goal_id') IN ('string', 'null')
                AND jsonb_typeof(from_snapshot -> 'sort_order') = 'number'
                AND jsonb_typeof(from_snapshot -> 'paperclip_goal_id') IN ('string', 'null')
                -- Paperclip's historical payload was JSONB without a type
                -- constraint. Preserve a legacy scalar/array exactly rather
                -- than making this migration invent or discard it.
                AND jsonb_typeof(from_snapshot -> 'paperclip_snapshot') IS NOT NULL
            ))
            AND (snapshot IS NULL OR (
                jsonb_typeof(snapshot) = 'object'
                AND snapshot ?& ARRAY[
                    'title', 'description', 'status', 'parent_goal_id',
                    'sort_order', 'paperclip_goal_id', 'paperclip_snapshot'
                ]
                AND jsonb_typeof(snapshot -> 'title') = 'string'
                AND jsonb_typeof(snapshot -> 'description') IN ('string', 'null')
                AND jsonb_typeof(snapshot -> 'status') = 'string'
                AND jsonb_typeof(snapshot -> 'parent_goal_id') IN ('string', 'null')
                AND jsonb_typeof(snapshot -> 'sort_order') = 'number'
                AND jsonb_typeof(snapshot -> 'paperclip_goal_id') IN ('string', 'null')
                AND jsonb_typeof(snapshot -> 'paperclip_snapshot') IS NOT NULL
            ))
        ),
    CONSTRAINT company_goal_events_version_uq
        UNIQUE (company_id, goal_id, aggregate_version)
);

CREATE INDEX company_goal_events_replay_idx
    ON public.company_goal_events(company_id, goal_id, aggregate_version);

COMMENT ON TABLE public.company_goal_events IS
    'Canonical immutable goal snapshots. Version one is the explicit migration/create baseline; later versions are changes or a deletion tombstone.';

INSERT INTO public.company_goal_events(
    company_id, goal_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor
)
SELECT goal.company_id,
       goal.id,
       1,
       'goal_baseline.v1',
       1,
       NULL,
       public.company_goal_snapshot_from_values(
           goal.title,
           goal.description,
           goal.status,
           goal.parent_goal_id,
           goal.sort_order,
           goal.paperclip_goal_id,
           goal.paperclip_snapshot
       ),
       'migration:20260809120000'
  FROM public.goals AS goal
 ORDER BY goal.company_id, goal.id;

CREATE OR REPLACE FUNCTION public.company_goal_current_snapshot(
    p_company_id UUID,
    p_goal_id UUID
) RETURNS JSONB
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_goal_snapshot_from_values(
        goal.title,
        goal.description,
        goal.status,
        goal.parent_goal_id,
        goal.sort_order,
        goal.paperclip_goal_id,
        goal.paperclip_snapshot
    )
      FROM public.goals AS goal
     WHERE goal.company_id = p_company_id
       AND goal.id = p_goal_id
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

CREATE OR REPLACE FUNCTION public.company_goal_baseline_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    INSERT INTO public.company_goal_events(
        company_id, goal_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor
    ) VALUES (
        NEW.company_id,
        NEW.id,
        1,
        'goal_baseline.v1',
        1,
        NULL,
        public.company_goal_snapshot_from_values(
            NEW.title, NEW.description, NEW.status, NEW.parent_goal_id,
            NEW.sort_order, NEW.paperclip_goal_id, NEW.paperclip_snapshot
        ),
        COALESCE(NULLIF(current_setting('hsm.goal_event_actor', true), ''), session_user)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_goal_event_before_update()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    from_snapshot JSONB;
    to_snapshot JSONB;
BEGIN
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id THEN
        RAISE EXCEPTION 'goal identity and tenant are immutable; append a new aggregate instead'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.title IS NOT DISTINCT FROM OLD.title
       AND NEW.description IS NOT DISTINCT FROM OLD.description
       AND NEW.status IS NOT DISTINCT FROM OLD.status
       AND NEW.parent_goal_id IS NOT DISTINCT FROM OLD.parent_goal_id
       AND NEW.sort_order IS NOT DISTINCT FROM OLD.sort_order
       AND NEW.paperclip_goal_id IS NOT DISTINCT FROM OLD.paperclip_goal_id
       AND NEW.paperclip_snapshot IS NOT DISTINCT FROM OLD.paperclip_snapshot THEN
        RETURN NEW;
    END IF;

    from_snapshot := public.company_goal_snapshot_from_values(
        OLD.title, OLD.description, OLD.status, OLD.parent_goal_id,
        OLD.sort_order, OLD.paperclip_goal_id, OLD.paperclip_snapshot
    );
    to_snapshot := public.company_goal_snapshot_from_values(
        NEW.title, NEW.description, NEW.status, NEW.parent_goal_id,
        NEW.sort_order, NEW.paperclip_goal_id, NEW.paperclip_snapshot
    );
    PERFORM public.company_goal_append_transition(
        OLD.company_id, OLD.id, from_snapshot, to_snapshot
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_goal_tombstone_before_delete()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    -- Company deletion is the physical-retention boundary.  The company row
    -- is already invisible when its FK cascade reaches goals, so a tombstone
    -- would immediately be cascaded away as well.
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_goal_append_transition(
        OLD.company_id,
        OLD.id,
        public.company_goal_snapshot_from_values(
            OLD.title, OLD.description, OLD.status, OLD.parent_goal_id,
            OLD.sort_order, OLD.paperclip_goal_id, OLD.paperclip_snapshot
        ),
        NULL
    );
    RETURN OLD;
END
$$;

REVOKE ALL ON FUNCTION public.company_goal_baseline_before_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_goal_event_before_update() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_goal_tombstone_before_delete() FROM PUBLIC;

CREATE TRIGGER company_goals_event_baseline_before_insert
    BEFORE INSERT ON public.goals
    FOR EACH ROW EXECUTE FUNCTION public.company_goal_baseline_before_insert();
CREATE TRIGGER company_goals_event_before_update
    BEFORE UPDATE OF id, company_id, title, description, status, parent_goal_id,
        sort_order, paperclip_goal_id, paperclip_snapshot ON public.goals
    FOR EACH ROW EXECUTE FUNCTION public.company_goal_event_before_update();
CREATE TRIGGER company_goals_event_tombstone_before_delete
    BEFORE DELETE ON public.goals
    FOR EACH ROW EXECUTE FUNCTION public.company_goal_tombstone_before_delete();

CREATE OR REPLACE FUNCTION public.company_goal_events_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_goal_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

REVOKE ALL ON FUNCTION public.company_goal_events_forbid_mutation() FROM PUBLIC;
CREATE TRIGGER company_goal_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_goal_events
    FOR EACH ROW EXECUTE FUNCTION public.company_goal_events_forbid_mutation();

-- ── Project history ─────────────────────────────────────────────────────────

CREATE TABLE public.company_project_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    project_id        UUID NOT NULL,
    aggregate_version BIGINT NOT NULL,
    event_type        TEXT NOT NULL,
    schema_version    SMALLINT NOT NULL DEFAULT 1,
    from_snapshot     JSONB,
    snapshot          JSONB,
    actor             TEXT NOT NULL,
    reason            TEXT,
    source_revision   TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_project_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_project_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_project_events_kind_chk
        CHECK (event_type IN (
            'project_baseline.v1', 'project_changed.v1', 'project_deleted.v1'
        )),
    CONSTRAINT company_project_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 200),
    CONSTRAINT company_project_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_project_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_project_events_shape_chk
        CHECK (
            (event_type = 'project_baseline.v1'
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL)
            OR
            (event_type = 'project_changed.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot)
            OR
            (event_type = 'project_deleted.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL)
        ),
    CONSTRAINT company_project_events_snapshot_shape_chk
        CHECK (
            (from_snapshot IS NULL OR (
                jsonb_typeof(from_snapshot) = 'object'
                AND from_snapshot ?& ARRAY[
                    'title', 'description', 'status', 'sort_order',
                    'parent_project_id', 'kind'
                ]
                AND jsonb_typeof(from_snapshot -> 'title') = 'string'
                AND jsonb_typeof(from_snapshot -> 'description') IN ('string', 'null')
                AND jsonb_typeof(from_snapshot -> 'status') = 'string'
                AND jsonb_typeof(from_snapshot -> 'sort_order') = 'number'
                AND jsonb_typeof(from_snapshot -> 'parent_project_id') IN ('string', 'null')
                AND jsonb_typeof(from_snapshot -> 'kind') = 'string'
            ))
            AND (snapshot IS NULL OR (
                jsonb_typeof(snapshot) = 'object'
                AND snapshot ?& ARRAY[
                    'title', 'description', 'status', 'sort_order',
                    'parent_project_id', 'kind'
                ]
                AND jsonb_typeof(snapshot -> 'title') = 'string'
                AND jsonb_typeof(snapshot -> 'description') IN ('string', 'null')
                AND jsonb_typeof(snapshot -> 'status') = 'string'
                AND jsonb_typeof(snapshot -> 'sort_order') = 'number'
                AND jsonb_typeof(snapshot -> 'parent_project_id') IN ('string', 'null')
                AND jsonb_typeof(snapshot -> 'kind') = 'string'
            ))
        ),
    CONSTRAINT company_project_events_version_uq
        UNIQUE (company_id, project_id, aggregate_version)
);

CREATE INDEX company_project_events_replay_idx
    ON public.company_project_events(company_id, project_id, aggregate_version);

COMMENT ON TABLE public.company_project_events IS
    'Canonical immutable project snapshots. Version one is the explicit migration/create baseline; later versions are changes or a deletion tombstone.';

INSERT INTO public.company_project_events(
    company_id, project_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor
)
SELECT project.company_id,
       project.id,
       1,
       'project_baseline.v1',
       1,
       NULL,
       public.company_project_snapshot_from_values(
           project.title,
           project.description,
           project.status,
           project.sort_order,
           project.parent_project_id,
           project.kind
       ),
       'migration:20260809120000'
  FROM public.projects AS project
 ORDER BY project.company_id, project.id;

CREATE OR REPLACE FUNCTION public.company_project_current_snapshot(
    p_company_id UUID,
    p_project_id UUID
) RETURNS JSONB
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_project_snapshot_from_values(
        project.title,
        project.description,
        project.status,
        project.sort_order,
        project.parent_project_id,
        project.kind
    )
      FROM public.projects AS project
     WHERE project.company_id = p_company_id
       AND project.id = p_project_id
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

CREATE OR REPLACE FUNCTION public.company_project_baseline_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    INSERT INTO public.company_project_events(
        company_id, project_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor
    ) VALUES (
        NEW.company_id,
        NEW.id,
        1,
        'project_baseline.v1',
        1,
        NULL,
        public.company_project_snapshot_from_values(
            NEW.title, NEW.description, NEW.status, NEW.sort_order,
            NEW.parent_project_id, NEW.kind
        ),
        COALESCE(NULLIF(current_setting('hsm.project_event_actor', true), ''), session_user)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_project_event_before_update()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    from_snapshot JSONB;
    to_snapshot JSONB;
BEGIN
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id THEN
        RAISE EXCEPTION 'project identity and tenant are immutable; append a new aggregate instead'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NEW.title IS NOT DISTINCT FROM OLD.title
       AND NEW.description IS NOT DISTINCT FROM OLD.description
       AND NEW.status IS NOT DISTINCT FROM OLD.status
       AND NEW.sort_order IS NOT DISTINCT FROM OLD.sort_order
       AND NEW.parent_project_id IS NOT DISTINCT FROM OLD.parent_project_id
       AND NEW.kind IS NOT DISTINCT FROM OLD.kind THEN
        RETURN NEW;
    END IF;

    from_snapshot := public.company_project_snapshot_from_values(
        OLD.title, OLD.description, OLD.status, OLD.sort_order,
        OLD.parent_project_id, OLD.kind
    );
    to_snapshot := public.company_project_snapshot_from_values(
        NEW.title, NEW.description, NEW.status, NEW.sort_order,
        NEW.parent_project_id, NEW.kind
    );
    PERFORM public.company_project_append_transition(
        OLD.company_id, OLD.id, from_snapshot, to_snapshot
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_project_tombstone_before_delete()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_project_append_transition(
        OLD.company_id,
        OLD.id,
        public.company_project_snapshot_from_values(
            OLD.title, OLD.description, OLD.status, OLD.sort_order,
            OLD.parent_project_id, OLD.kind
        ),
        NULL
    );
    RETURN OLD;
END
$$;

REVOKE ALL ON FUNCTION public.company_project_baseline_before_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_project_event_before_update() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_project_tombstone_before_delete() FROM PUBLIC;

CREATE TRIGGER company_projects_event_baseline_before_insert
    BEFORE INSERT ON public.projects
    FOR EACH ROW EXECUTE FUNCTION public.company_project_baseline_before_insert();
CREATE TRIGGER company_projects_event_before_update
    BEFORE UPDATE OF id, company_id, title, description, status, sort_order,
        parent_project_id, kind ON public.projects
    FOR EACH ROW EXECUTE FUNCTION public.company_project_event_before_update();
CREATE TRIGGER company_projects_event_tombstone_before_delete
    BEFORE DELETE ON public.projects
    FOR EACH ROW EXECUTE FUNCTION public.company_project_tombstone_before_delete();

CREATE OR REPLACE FUNCTION public.company_project_events_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_project_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

REVOKE ALL ON FUNCTION public.company_project_events_forbid_mutation() FROM PUBLIC;
CREATE TRIGGER company_project_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_project_events
    FOR EACH ROW EXECUTE FUNCTION public.company_project_events_forbid_mutation();

-- ── Replay and drift reports ────────────────────────────────────────────────

CREATE OR REPLACE FUNCTION public.company_replay_goal(
    p_company_id UUID,
    p_goal_id UUID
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
          FROM public.company_goal_events AS event
         WHERE event.company_id = p_company_id
           AND event.goal_id = p_goal_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'goal event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'goal_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'goal version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'goal history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'goal event predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'goal_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'goal_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported goal event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'goal history not found' USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_replay_project(
    p_company_id UUID,
    p_project_id UUID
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
          FROM public.company_project_events AS event
         WHERE event.company_id = p_company_id
           AND event.project_id = p_project_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'project event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'project_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'project version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'project history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'project event predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'project_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'project_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported project event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'project history not found' USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_goal_projection_drift(
    p_company_id UUID
) RETURNS TABLE(
    goal_id UUID,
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
    WITH aggregate_ids AS (
        SELECT goal.id AS goal_id FROM public.goals AS goal WHERE goal.company_id = p_company_id
        UNION
        SELECT event.goal_id FROM public.company_goal_events AS event WHERE event.company_id = p_company_id
    ), replayed AS (
        SELECT ids.goal_id, replay.snapshot AS replayed_snapshot,
               replay.aggregate_version, replay.deleted
          FROM aggregate_ids AS ids
          CROSS JOIN LATERAL public.company_replay_goal(p_company_id, ids.goal_id) AS replay
    )
    SELECT replayed.goal_id,
           public.company_goal_current_snapshot(p_company_id, replayed.goal_id),
           replayed.replayed_snapshot,
           replayed.aggregate_version,
           CASE
               WHEN replayed.deleted AND goal.id IS NULL THEN FALSE
               WHEN NOT replayed.deleted AND goal.id IS NOT NULL
                    AND public.company_goal_current_snapshot(p_company_id, replayed.goal_id)
                        IS NOT DISTINCT FROM replayed.replayed_snapshot THEN FALSE
               ELSE TRUE
           END,
           CASE
               WHEN replayed.deleted AND goal.id IS NULL THEN 'deleted_in_sync'
               WHEN replayed.deleted AND goal.id IS NOT NULL THEN 'deleted_projection_present'
               WHEN goal.id IS NULL THEN 'projection_missing'
               WHEN public.company_goal_current_snapshot(p_company_id, replayed.goal_id)
                    IS DISTINCT FROM replayed.replayed_snapshot THEN 'snapshot_mismatch'
               ELSE 'in_sync'
           END
      FROM replayed
      LEFT JOIN public.goals AS goal
        ON goal.company_id = p_company_id AND goal.id = replayed.goal_id
     ORDER BY replayed.goal_id
$$;

CREATE OR REPLACE FUNCTION public.company_project_projection_drift(
    p_company_id UUID
) RETURNS TABLE(
    project_id UUID,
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
    WITH aggregate_ids AS (
        SELECT project.id AS project_id FROM public.projects AS project WHERE project.company_id = p_company_id
        UNION
        SELECT event.project_id FROM public.company_project_events AS event WHERE event.company_id = p_company_id
    ), replayed AS (
        SELECT ids.project_id, replay.snapshot AS replayed_snapshot,
               replay.aggregate_version, replay.deleted
          FROM aggregate_ids AS ids
          CROSS JOIN LATERAL public.company_replay_project(p_company_id, ids.project_id) AS replay
    )
    SELECT replayed.project_id,
           public.company_project_current_snapshot(p_company_id, replayed.project_id),
           replayed.replayed_snapshot,
           replayed.aggregate_version,
           CASE
               WHEN replayed.deleted AND project.id IS NULL THEN FALSE
               WHEN NOT replayed.deleted AND project.id IS NOT NULL
                    AND public.company_project_current_snapshot(p_company_id, replayed.project_id)
                        IS NOT DISTINCT FROM replayed.replayed_snapshot THEN FALSE
               ELSE TRUE
           END,
           CASE
               WHEN replayed.deleted AND project.id IS NULL THEN 'deleted_in_sync'
               WHEN replayed.deleted AND project.id IS NOT NULL THEN 'deleted_projection_present'
               WHEN project.id IS NULL THEN 'projection_missing'
               WHEN public.company_project_current_snapshot(p_company_id, replayed.project_id)
                    IS DISTINCT FROM replayed.replayed_snapshot THEN 'snapshot_mismatch'
               ELSE 'in_sync'
           END
      FROM replayed
      LEFT JOIN public.projects AS project
        ON project.company_id = p_company_id AND project.id = replayed.project_id
     ORDER BY replayed.project_id
$$;

REVOKE ALL ON FUNCTION public.company_goal_snapshot_from_values(TEXT, TEXT, TEXT, UUID, INTEGER, TEXT, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_goal_current_snapshot(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_goal_append_transition(UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_project_snapshot_from_values(TEXT, TEXT, TEXT, INTEGER, UUID, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_project_current_snapshot(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_project_append_transition(UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_goal(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_project(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_goal_projection_drift(UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_project_projection_drift(UUID) FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_goal_events FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_project_events FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_goal_events, public.company_project_events TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_goal_current_snapshot(UUID, UUID),
            public.company_replay_goal(UUID, UUID),
            public.company_goal_projection_drift(UUID),
            public.company_project_current_snapshot(UUID, UUID),
            public.company_replay_project(UUID, UUID),
            public.company_project_projection_drift(UUID)
            TO hsm_company_runtime;
        REVOKE INSERT, UPDATE, DELETE ON public.company_goal_events, public.company_project_events
            FROM hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_goal_events, public.company_project_events TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION
            public.company_goal_current_snapshot(UUID, UUID),
            public.company_replay_goal(UUID, UUID),
            public.company_goal_projection_drift(UUID),
            public.company_project_current_snapshot(UUID, UUID),
            public.company_replay_project(UUID, UUID),
            public.company_project_projection_drift(UUID)
            TO hsm_company_readonly;
    END IF;
END
$$;
