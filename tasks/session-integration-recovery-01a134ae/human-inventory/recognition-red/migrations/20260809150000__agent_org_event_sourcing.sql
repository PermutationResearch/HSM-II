-- Immutable company-agent/org aggregate history.
--
-- `company_agents` remains the hot read projection used by the runtime.  Its
-- complete mutable product/authority state is appended to
-- `company_agent_events`; replay is the authority and the row is a cache.
-- Existing agents receive an explicit migration baseline, not fabricated
-- pre-history.

-- The shared schema registry now also describes agent/org events.  Keep the
-- registry append-only: widening the accepted aggregate vocabulary is itself
-- a forward schema migration.
ALTER TABLE public.company_event_schema_registry
    DROP CONSTRAINT company_event_schema_registry_kind_chk;
ALTER TABLE public.company_event_schema_registry
    ADD CONSTRAINT company_event_schema_registry_kind_chk
    CHECK (aggregate_kind IN (
        'task_state', 'task_metadata', 'goal', 'project', 'agent'
    ));

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref
) VALUES
    ('agent', 'agent_baseline.v1', 1, 'company_replay_agent'),
    ('agent', 'agent_changed.v1', 1, 'company_replay_agent'),
    ('agent', 'agent_deleted.v1', 1, 'company_replay_agent')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

CREATE OR REPLACE FUNCTION public.company_agent_snapshot_from_values(
    p_name                  TEXT,
    p_role                  TEXT,
    p_title                 TEXT,
    p_capabilities          TEXT,
    p_reports_to            UUID,
    p_adapter_type          TEXT,
    p_adapter_config        JSONB,
    p_budget_monthly_cents  INTEGER,
    p_briefing              TEXT,
    p_status                TEXT,
    p_sort_order            INTEGER
) RETURNS JSONB
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT jsonb_build_object(
        'name', p_name,
        'role', p_role,
        'title', p_title,
        'capabilities', p_capabilities,
        'reports_to', p_reports_to,
        'adapter_type', p_adapter_type,
        'adapter_config', COALESCE(p_adapter_config, '{}'::jsonb),
        'budget_monthly_cents', p_budget_monthly_cents,
        'briefing', p_briefing,
        'status', p_status,
        'sort_order', p_sort_order
    )
$$;

CREATE OR REPLACE FUNCTION public.company_agent_snapshot_is_valid(
    p_snapshot JSONB
) RETURNS BOOLEAN
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT CASE
        WHEN p_snapshot IS NULL OR jsonb_typeof(p_snapshot) <> 'object' THEN FALSE
        ELSE COALESCE(
            p_snapshot ?& ARRAY[
                'name', 'role', 'title', 'capabilities', 'reports_to',
                'adapter_type', 'adapter_config', 'budget_monthly_cents',
                'briefing', 'status', 'sort_order'
            ]
            AND jsonb_typeof(p_snapshot -> 'name') = 'string'
            AND jsonb_typeof(p_snapshot -> 'role') = 'string'
            AND jsonb_typeof(p_snapshot -> 'title') IN ('string', 'null')
            AND jsonb_typeof(p_snapshot -> 'capabilities') IN ('string', 'null')
            AND jsonb_typeof(p_snapshot -> 'reports_to') IN ('string', 'null')
            AND jsonb_typeof(p_snapshot -> 'adapter_type') IN ('string', 'null')
            AND jsonb_typeof(p_snapshot -> 'adapter_config') IS NOT NULL
            AND jsonb_typeof(p_snapshot -> 'budget_monthly_cents') IN ('number', 'null')
            AND jsonb_typeof(p_snapshot -> 'briefing') IN ('string', 'null')
            AND jsonb_typeof(p_snapshot -> 'status') = 'string'
            AND jsonb_typeof(p_snapshot -> 'sort_order') = 'number',
            FALSE
        )
    END
$$;

CREATE TABLE public.company_agent_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    agent_id          UUID NOT NULL,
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
    CONSTRAINT company_agent_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_agent_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_agent_events_kind_chk
        CHECK (event_type IN (
            'agent_baseline.v1', 'agent_changed.v1', 'agent_deleted.v1'
        )),
    CONSTRAINT company_agent_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 200),
    CONSTRAINT company_agent_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_agent_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_agent_events_idempotency_key_chk
        CHECK (idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )),
    CONSTRAINT company_agent_events_shape_chk
        CHECK (
            (event_type = 'agent_baseline.v1'
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL)
            OR
            (event_type = 'agent_changed.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot)
            OR
            (event_type = 'agent_deleted.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL)
        ),
    CONSTRAINT company_agent_events_snapshot_shape_chk
        CHECK (
            (from_snapshot IS NULL OR public.company_agent_snapshot_is_valid(from_snapshot))
            AND (snapshot IS NULL OR public.company_agent_snapshot_is_valid(snapshot))
        ),
    CONSTRAINT company_agent_events_version_uq
        UNIQUE (company_id, agent_id, aggregate_version)
);

CREATE INDEX company_agent_events_replay_idx
    ON public.company_agent_events(company_id, agent_id, aggregate_version);
CREATE UNIQUE INDEX company_agent_events_idempotency_key_uq
    ON public.company_agent_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_agent_events IS
    'Canonical immutable company-agent snapshots, including role and reports_to authority structure. Version one is the migration/create baseline; later versions are changes or a deletion tombstone.';

INSERT INTO public.company_agent_events(
    company_id, agent_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor
)
SELECT agent.company_id,
       agent.id,
       1,
       'agent_baseline.v1',
       1,
       NULL,
       public.company_agent_snapshot_from_values(
           agent.name,
           agent.role,
           agent.title,
           agent.capabilities,
           agent.reports_to,
           agent.adapter_type,
           agent.adapter_config,
           agent.budget_monthly_cents,
           agent.briefing,
           agent.status,
           agent.sort_order
       ),
       'migration:20260809150000'
  FROM public.company_agents AS agent
 ORDER BY agent.company_id, agent.id;

-- Add the agent table to the common provenance validator installed by the
-- previous migration.  Historical rows remain NULL; new rows can use the
-- explicit columns or transaction-local hsm.event_* settings.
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

CREATE TRIGGER company_agent_events_provenance_before_insert
    BEFORE INSERT ON public.company_agent_events
    FOR EACH ROW EXECUTE FUNCTION public.company_event_provenance_before_insert();

COMMENT ON COLUMN public.company_agent_events.causation_id IS
    'Identifier of the command/event that directly caused this append; NULL is retained for migration history.';
COMMENT ON COLUMN public.company_agent_events.correlation_id IS
    'Identifier shared by all appends in one request/workflow.';
COMMENT ON COLUMN public.company_agent_events.idempotency_key IS
    'Tenant-scoped retry identity. At most one agent event may claim a key.';

CREATE OR REPLACE FUNCTION public.company_agent_current_snapshot(
    p_company_id UUID,
    p_agent_id UUID
) RETURNS JSONB
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_agent_snapshot_from_values(
        agent.name,
        agent.role,
        agent.title,
        agent.capabilities,
        agent.reports_to,
        agent.adapter_type,
        agent.adapter_config,
        agent.budget_monthly_cents,
        agent.briefing,
        agent.status,
        agent.sort_order
    )
      FROM public.company_agents AS agent
     WHERE agent.company_id = p_company_id
       AND agent.id = p_agent_id
$$;

CREATE OR REPLACE FUNCTION public.company_agent_append_transition(
    p_company_id UUID,
    p_agent_id UUID,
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
    IF public.company_projection_rebuild_authorized('agent') THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION 'agent transition is missing its predecessor'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_to_snapshot IS NOT DISTINCT FROM p_from_snapshot THEN
        RETURN;
    END IF;

    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_agent_events AS event
     WHERE event.company_id = p_company_id
       AND event.agent_id = p_agent_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'agent history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'agent_deleted.v1' THEN
        RAISE EXCEPTION 'deleted agent history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM p_from_snapshot THEN
        RAISE EXCEPTION
            'agent projection drift: event version % does not match the projection',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;

    INSERT INTO public.company_agent_events(
        company_id, agent_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id,
        p_agent_id,
        previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL
             THEN 'agent_deleted.v1'
             ELSE 'agent_changed.v1'
        END,
        1,
        p_from_snapshot,
        p_to_snapshot,
        COALESCE(NULLIF(current_setting('hsm.agent_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.agent_event_reason', true), ''),
        NULLIF(current_setting('hsm.agent_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_baseline_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('agent') THEN
        RETURN NEW;
    END IF;
    INSERT INTO public.company_agent_events(
        company_id, agent_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor
    ) VALUES (
        NEW.company_id,
        NEW.id,
        1,
        'agent_baseline.v1',
        1,
        NULL,
        public.company_agent_snapshot_from_values(
            NEW.name,
            NEW.role,
            NEW.title,
            NEW.capabilities,
            NEW.reports_to,
            NEW.adapter_type,
            NEW.adapter_config,
            NEW.budget_monthly_cents,
            NEW.briefing,
            NEW.status,
            NEW.sort_order
        ),
        COALESCE(NULLIF(current_setting('hsm.agent_event_actor', true), ''), session_user)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_event_before_update()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('agent') THEN
        RETURN NEW;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN NEW;
    END IF;
    PERFORM public.company_agent_append_transition(
        OLD.company_id,
        OLD.id,
        public.company_agent_snapshot_from_values(
            OLD.name,
            OLD.role,
            OLD.title,
            OLD.capabilities,
            OLD.reports_to,
            OLD.adapter_type,
            OLD.adapter_config,
            OLD.budget_monthly_cents,
            OLD.briefing,
            OLD.status,
            OLD.sort_order
        ),
        public.company_agent_snapshot_from_values(
            NEW.name,
            NEW.role,
            NEW.title,
            NEW.capabilities,
            NEW.reports_to,
            NEW.adapter_type,
            NEW.adapter_config,
            NEW.budget_monthly_cents,
            NEW.briefing,
            NEW.status,
            NEW.sort_order
        )
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_event_before_delete()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('agent') THEN
        RETURN OLD;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_agent_append_transition(
        OLD.company_id,
        OLD.id,
        public.company_agent_snapshot_from_values(
            OLD.name,
            OLD.role,
            OLD.title,
            OLD.capabilities,
            OLD.reports_to,
            OLD.adapter_type,
            OLD.adapter_config,
            OLD.budget_monthly_cents,
            OLD.briefing,
            OLD.status,
            OLD.sort_order
        ),
        NULL
    );
    RETURN OLD;
END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_events_forbid_mutation()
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
    RAISE EXCEPTION 'company_agent_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE OR REPLACE FUNCTION public.company_agents_identity_guard()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id THEN
        RAISE EXCEPTION
            'company_agents identity is immutable; create a new aggregate instead'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_agents_reports_to_tenant_guard()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NEW.reports_to IS NULL THEN
        RETURN NEW;
    END IF;
    IF NOT EXISTS (
        SELECT 1
          FROM public.company_agents AS manager
         WHERE manager.company_id = NEW.company_id
           AND manager.id = NEW.reports_to
    ) THEN
        RAISE EXCEPTION
            'company_agents.reports_to must reference an agent in the same company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS company_agents_event_baseline_before_insert ON public.company_agents;
CREATE TRIGGER company_agents_event_baseline_before_insert
    BEFORE INSERT ON public.company_agents
    FOR EACH ROW EXECUTE FUNCTION public.company_agent_baseline_before_insert();

DROP TRIGGER IF EXISTS company_agents_event_before_update ON public.company_agents;
CREATE TRIGGER company_agents_event_before_update
    BEFORE UPDATE OF name, role, title, capabilities, reports_to, adapter_type,
        adapter_config, budget_monthly_cents, briefing, status, sort_order
    ON public.company_agents
    FOR EACH ROW EXECUTE FUNCTION public.company_agent_event_before_update();

DROP TRIGGER IF EXISTS company_agents_event_before_delete ON public.company_agents;
CREATE TRIGGER company_agents_event_before_delete
    BEFORE DELETE ON public.company_agents
    FOR EACH ROW EXECUTE FUNCTION public.company_agent_event_before_delete();

DROP TRIGGER IF EXISTS company_agent_events_append_only ON public.company_agent_events;
CREATE TRIGGER company_agent_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_agent_events
    FOR EACH ROW EXECUTE FUNCTION public.company_agent_events_forbid_mutation();

DROP TRIGGER IF EXISTS company_agents_identity_immutable_trg ON public.company_agents;
CREATE TRIGGER company_agents_identity_immutable_trg
    BEFORE UPDATE OF id, company_id ON public.company_agents
    FOR EACH ROW EXECUTE FUNCTION public.company_agents_identity_guard();

DROP TRIGGER IF EXISTS company_agents_reports_to_tenant_guard_trg ON public.company_agents;
CREATE TRIGGER company_agents_reports_to_tenant_guard_trg
    BEFORE INSERT OR UPDATE OF company_id, reports_to ON public.company_agents
    FOR EACH ROW EXECUTE FUNCTION public.company_agents_reports_to_tenant_guard();

CREATE OR REPLACE FUNCTION public.company_replay_agent(
    p_company_id UUID,
    p_agent_id UUID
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
          FROM public.company_agent_events AS event
         WHERE event.company_id = p_company_id
           AND event.agent_id = p_agent_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'agent event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'agent_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'agent version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'agent history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'agent event predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'agent_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'agent_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported agent event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'agent history not found' USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_projection_drift(
    p_company_id UUID
) RETURNS TABLE(
    agent_id UUID,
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
        SELECT agent.id AS agent_id
          FROM public.company_agents AS agent
         WHERE agent.company_id = p_company_id
        UNION
        SELECT event.agent_id
          FROM public.company_agent_events AS event
         WHERE event.company_id = p_company_id
    ), replayed AS (
        SELECT ids.agent_id,
               replay.snapshot AS replayed_snapshot,
               replay.aggregate_version,
               replay.deleted
          FROM aggregate_ids AS ids
          CROSS JOIN LATERAL public.company_replay_agent(
              p_company_id, ids.agent_id
          ) AS replay
    )
    SELECT replayed.agent_id,
           public.company_agent_current_snapshot(p_company_id, replayed.agent_id),
           replayed.replayed_snapshot,
           replayed.aggregate_version,
           CASE
               WHEN replayed.deleted AND agent.id IS NULL THEN FALSE
               WHEN NOT replayed.deleted AND agent.id IS NOT NULL
                    AND public.company_agent_current_snapshot(
                        p_company_id, replayed.agent_id
                    ) IS NOT DISTINCT FROM replayed.replayed_snapshot THEN FALSE
               ELSE TRUE
           END,
           CASE
               WHEN replayed.deleted AND agent.id IS NULL THEN 'deleted_in_sync'
               WHEN replayed.deleted AND agent.id IS NOT NULL THEN 'deleted_projection_present'
               WHEN agent.id IS NULL THEN 'projection_missing'
               WHEN public.company_agent_current_snapshot(
                   p_company_id, replayed.agent_id
               ) IS DISTINCT FROM replayed.replayed_snapshot THEN 'snapshot_mismatch'
               ELSE 'in_sync'
           END
      FROM replayed
      LEFT JOIN public.company_agents AS agent
        ON agent.company_id = p_company_id
       AND agent.id = replayed.agent_id
     ORDER BY replayed.agent_id
$$;

REVOKE ALL ON FUNCTION public.company_agent_snapshot_from_values(
    TEXT, TEXT, TEXT, TEXT, UUID, TEXT, JSONB, INTEGER, TEXT, TEXT, INTEGER
) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_snapshot_is_valid(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_current_snapshot(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_append_transition(UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_agent(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_projection_drift(UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agents_identity_guard() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agents_reports_to_tenant_guard() FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_agent_events FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_agent_events TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_agent_current_snapshot(UUID, UUID),
            public.company_replay_agent(UUID, UUID),
            public.company_agent_projection_drift(UUID)
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_agent_events TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION
            public.company_agent_current_snapshot(UUID, UUID),
            public.company_replay_agent(UUID, UUID),
            public.company_agent_projection_drift(UUID)
            TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_replay_agent(UUID, UUID) IS
    'Deterministically replays the complete immutable agent/org snapshot history, including role and reports_to authority structure.';
COMMENT ON FUNCTION public.company_agent_projection_drift(UUID) IS
    'Compares every company-agent projection row to canonical replay and reports missing, extra, or mismatched caches.';
