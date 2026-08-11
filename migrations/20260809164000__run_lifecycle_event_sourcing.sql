-- Immutable AgentRun lifecycle history.
--
-- `agent_runs` is an auto-updatable retention view over `agent_runs_stored`.
-- The stored row remains the hot operational projection, while this ledger is
-- the complete immutable row history used for replay, drift evidence, and
-- privileged projection repair.  Run execution trace events remain a separate
-- append-only child stream; they are evidence inside a lifecycle run, not a
-- replacement for the lifecycle aggregate itself.

ALTER TABLE public.company_event_schema_registry
    DROP CONSTRAINT company_event_schema_registry_kind_chk;
ALTER TABLE public.company_event_schema_registry
    ADD CONSTRAINT company_event_schema_registry_kind_chk
    CHECK (aggregate_kind IN (
        'task_state', 'task_metadata', 'goal', 'project', 'agent',
        'memory_entry', 'memory_edge', 'company', 'run'
    ));

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref
) VALUES
    ('run', 'run_baseline.v1', 1, 'company_replay_run'),
    ('run', 'run_changed.v1', 1, 'company_replay_run'),
    ('run', 'run_deleted.v1', 1, 'company_replay_run')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

CREATE TABLE public.company_run_lifecycle_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    run_id            UUID NOT NULL,
    aggregate_version BIGINT NOT NULL,
    event_type        TEXT NOT NULL,
    schema_version    SMALLINT NOT NULL DEFAULT 1,
    from_snapshot     JSONB,
    snapshot          JSONB,
    actor             TEXT NOT NULL,
    reason            TEXT,
    source_revision   TEXT,
    causation_id      UUID,
    correlation_id    UUID,
    idempotency_key   TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_run_lifecycle_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_run_lifecycle_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_run_lifecycle_events_kind_chk
        CHECK (event_type IN (
            'run_baseline.v1', 'run_changed.v1', 'run_deleted.v1'
        )),
    CONSTRAINT company_run_lifecycle_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 200),
    CONSTRAINT company_run_lifecycle_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_run_lifecycle_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_run_lifecycle_events_idempotency_key_chk
        CHECK (idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )),
    CONSTRAINT company_run_lifecycle_events_shape_chk
        CHECK (
            (event_type = 'run_baseline.v1'
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL)
            OR
            (event_type = 'run_changed.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot)
            OR
            (event_type = 'run_deleted.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL)
        ),
    CONSTRAINT company_run_lifecycle_events_snapshot_shape_chk
        CHECK (
            (from_snapshot IS NULL OR jsonb_typeof(from_snapshot) = 'object')
            AND (snapshot IS NULL OR jsonb_typeof(snapshot) = 'object')
        ),
    CONSTRAINT company_run_lifecycle_events_version_uq
        UNIQUE (company_id, run_id, aggregate_version)
);

CREATE INDEX company_run_lifecycle_events_replay_idx
    ON public.company_run_lifecycle_events(company_id, run_id, aggregate_version);
CREATE UNIQUE INDEX company_run_lifecycle_events_idempotency_key_uq
    ON public.company_run_lifecycle_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_run_lifecycle_events IS
    'Canonical immutable complete agent_runs_stored row snapshots; the agent_runs projection is replayable operational cache.';

-- Expand the common provenance validator without inventing provenance for the
-- migration baseline.  Existing event kinds remain accepted byte-for-byte.
CREATE OR REPLACE FUNCTION public.company_event_provenance_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    raw_causation TEXT;
    raw_correlation TEXT;
    raw_idempotency TEXT;
    v_aggregate_kind TEXT;
BEGIN
    raw_causation := NULLIF(current_setting('hsm.event_causation_id', true), '');
    raw_correlation := NULLIF(current_setting('hsm.event_correlation_id', true), '');
    raw_idempotency := NULLIF(btrim(current_setting('hsm.event_idempotency_key', true)), '');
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

    v_aggregate_kind := CASE TG_TABLE_NAME
        WHEN 'company_task_state_events' THEN 'task_state'
        WHEN 'company_task_metadata_events' THEN 'task_metadata'
        WHEN 'company_goal_events' THEN 'goal'
        WHEN 'company_project_events' THEN 'project'
        WHEN 'company_agent_events' THEN 'agent'
        WHEN 'company_memory_entry_events' THEN 'memory_entry'
        WHEN 'company_memory_edge_events' THEN 'memory_edge'
        WHEN 'company_configuration_events' THEN 'company'
        WHEN 'company_run_lifecycle_events' THEN 'run'
        ELSE NULL
    END;
    IF v_aggregate_kind IS NULL
       OR NOT EXISTS (
           SELECT 1
             FROM public.company_event_schema_registry AS schema
            WHERE schema.aggregate_kind = v_aggregate_kind
              AND schema.event_type = NEW.event_type
              AND schema.schema_version = NEW.schema_version
       ) THEN
        RAISE EXCEPTION
            'unsupported immutable event schema: table %, type %, version %',
            TG_TABLE_NAME, NEW.event_type, NEW.schema_version
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER company_run_lifecycle_events_provenance_before_insert
    BEFORE INSERT ON public.company_run_lifecycle_events
    FOR EACH ROW EXECUTE FUNCTION public.company_event_provenance_before_insert();

-- Existing runs receive a truthful baseline at the migration boundary.  The
-- trigger is installed after this insert so the baseline is never doubled.
INSERT INTO public.company_run_lifecycle_events(
    company_id, run_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor
)
SELECT run.company_id,
       run.id,
       1,
       'run_baseline.v1',
       1,
       NULL,
       to_jsonb(run),
       'migration:20260809164000'
  FROM public.agent_runs_stored AS run
 ORDER BY run.company_id, run.id;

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
BEGIN
    IF public.company_projection_rebuild_authorized('run') THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION 'run lifecycle transition is missing its predecessor'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_to_snapshot IS NOT DISTINCT FROM p_from_snapshot THEN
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
    IF previous_event.snapshot IS DISTINCT FROM p_from_snapshot THEN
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
        CASE WHEN p_to_snapshot IS NULL
             THEN 'run_deleted.v1'
             ELSE 'run_changed.v1'
        END,
        1,
        p_from_snapshot,
        p_to_snapshot,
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
        NEW.company_id, NEW.id, 1, 'run_baseline.v1', 1, NULL, to_jsonb(NEW),
        COALESCE(NULLIF(current_setting('hsm.run_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.run_event_reason', true), ''),
        NULLIF(current_setting('hsm.run_event_source_revision', true), '')
    );
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_lifecycle_before_update()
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
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id THEN
        RAISE EXCEPTION 'run identity is immutable; append a new run instead'
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_run_lifecycle_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), to_jsonb(NEW)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_lifecycle_before_delete()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('run') THEN
        RETURN OLD;
    END IF;
    -- Company erasure is the physical tenant-retention boundary.  A child
    -- row deleted by that cascade must not manufacture a business tombstone.
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_run_lifecycle_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), NULL
    );
    RETURN OLD;
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_lifecycle_events_forbid_mutation()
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
    RAISE EXCEPTION 'company_run_lifecycle_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

DROP TRIGGER IF EXISTS agent_runs_lifecycle_baseline_after_insert
    ON public.agent_runs_stored;
CREATE TRIGGER agent_runs_lifecycle_baseline_after_insert
    AFTER INSERT ON public.agent_runs_stored
    FOR EACH ROW EXECUTE FUNCTION public.company_run_lifecycle_baseline_after_insert();

DROP TRIGGER IF EXISTS agent_runs_lifecycle_before_update
    ON public.agent_runs_stored;
CREATE TRIGGER agent_runs_lifecycle_before_update
    BEFORE UPDATE ON public.agent_runs_stored
    FOR EACH ROW EXECUTE FUNCTION public.company_run_lifecycle_before_update();

DROP TRIGGER IF EXISTS agent_runs_lifecycle_before_delete
    ON public.agent_runs_stored;
CREATE TRIGGER agent_runs_lifecycle_before_delete
    BEFORE DELETE ON public.agent_runs_stored
    FOR EACH ROW EXECUTE FUNCTION public.company_run_lifecycle_before_delete();

DROP TRIGGER IF EXISTS company_run_lifecycle_events_append_only
    ON public.company_run_lifecycle_events;
CREATE TRIGGER company_run_lifecycle_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_run_lifecycle_events
    FOR EACH ROW EXECUTE FUNCTION public.company_run_lifecycle_events_forbid_mutation();

ALTER TABLE public.company_run_lifecycle_events ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_run_lifecycle_events
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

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
           to_jsonb(run),
           replayed.replayed_snapshot,
           replayed.aggregate_version,
           CASE
               WHEN replayed.deleted AND run.id IS NULL THEN FALSE
               WHEN NOT replayed.deleted AND run.id IS NOT NULL
                    AND to_jsonb(run) IS NOT DISTINCT FROM replayed.replayed_snapshot THEN FALSE
               ELSE TRUE
           END,
           CASE
               WHEN replayed.deleted AND run.id IS NULL THEN 'deleted_in_sync'
               WHEN replayed.deleted AND run.id IS NOT NULL THEN 'deleted_projection_present'
               WHEN run.id IS NULL THEN 'projection_missing'
               WHEN to_jsonb(run) IS DISTINCT FROM replayed.replayed_snapshot THEN 'snapshot_mismatch'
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

REVOKE ALL ON FUNCTION public.company_run_lifecycle_append_transition(UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_run_lifecycle_baseline_after_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_run_lifecycle_before_update() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_run_lifecycle_before_delete() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_run_lifecycle_events_forbid_mutation() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_run(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_run_lifecycle_projection_drift(UUID, UUID) FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_run_lifecycle_events FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_run_lifecycle_events TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_run(UUID, UUID),
            public.company_run_lifecycle_projection_drift(UUID, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_run_lifecycle_events TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_run(UUID, UUID),
            public.company_run_lifecycle_projection_drift(UUID, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_replay_run(UUID, UUID) IS
    'Deterministically replays the complete agent_runs_stored row from immutable lifecycle snapshots.';
