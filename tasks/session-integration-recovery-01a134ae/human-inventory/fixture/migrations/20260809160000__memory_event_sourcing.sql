-- Immutable memory-entry and memory-edge aggregate histories.
--
-- Memory writes currently target an auto-updatable retention view named
-- company_memory_entries.  The stored base table is the canonical projection
-- boundary; triggers live there so existing API writes continue to work while
-- every complete row (including embeddings and future derived columns) is
-- captured as JSONB.

ALTER TABLE public.company_event_schema_registry
    DROP CONSTRAINT company_event_schema_registry_kind_chk;
ALTER TABLE public.company_event_schema_registry
    ADD CONSTRAINT company_event_schema_registry_kind_chk
    CHECK (aggregate_kind IN (
        'task_state', 'task_metadata', 'goal', 'project', 'agent',
        'memory_entry', 'memory_edge'
    ));

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref
) VALUES
    ('memory_entry', 'memory_entry_baseline.v1', 1, 'company_replay_memory_entry'),
    ('memory_entry', 'memory_entry_changed.v1', 1, 'company_replay_memory_entry'),
    ('memory_entry', 'memory_entry_deleted.v1', 1, 'company_replay_memory_entry'),
    ('memory_edge', 'memory_edge_baseline.v1', 1, 'company_replay_memory_edge'),
    ('memory_edge', 'memory_edge_changed.v1', 1, 'company_replay_memory_edge'),
    ('memory_edge', 'memory_edge_deleted.v1', 1, 'company_replay_memory_edge')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

CREATE TABLE public.company_memory_entry_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    memory_id         UUID NOT NULL,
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
    CONSTRAINT company_memory_entry_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_memory_entry_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_memory_entry_events_kind_chk
        CHECK (event_type IN (
            'memory_entry_baseline.v1', 'memory_entry_changed.v1',
            'memory_entry_deleted.v1'
        )),
    CONSTRAINT company_memory_entry_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 200),
    CONSTRAINT company_memory_entry_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_memory_entry_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_memory_entry_events_idempotency_key_chk
        CHECK (idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )),
    CONSTRAINT company_memory_entry_events_shape_chk
        CHECK (
            (event_type = 'memory_entry_baseline.v1'
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL)
            OR
            (event_type = 'memory_entry_changed.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot)
            OR
            (event_type = 'memory_entry_deleted.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL)
        ),
    CONSTRAINT company_memory_entry_events_snapshot_shape_chk
        CHECK (
            (from_snapshot IS NULL OR jsonb_typeof(from_snapshot) = 'object')
            AND (snapshot IS NULL OR jsonb_typeof(snapshot) = 'object')
        ),
    CONSTRAINT company_memory_entry_events_version_uq
        UNIQUE (company_id, memory_id, aggregate_version)
);

CREATE INDEX company_memory_entry_events_replay_idx
    ON public.company_memory_entry_events(company_id, memory_id, aggregate_version);
CREATE UNIQUE INDEX company_memory_entry_events_idempotency_key_uq
    ON public.company_memory_entry_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

CREATE TABLE public.company_memory_edge_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    edge_id           UUID NOT NULL,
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
    CONSTRAINT company_memory_edge_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_memory_edge_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_memory_edge_events_kind_chk
        CHECK (event_type IN (
            'memory_edge_baseline.v1', 'memory_edge_changed.v1',
            'memory_edge_deleted.v1'
        )),
    CONSTRAINT company_memory_edge_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 200),
    CONSTRAINT company_memory_edge_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_memory_edge_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_memory_edge_events_idempotency_key_chk
        CHECK (idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )),
    CONSTRAINT company_memory_edge_events_shape_chk
        CHECK (
            (event_type = 'memory_edge_baseline.v1'
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL)
            OR
            (event_type = 'memory_edge_changed.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot)
            OR
            (event_type = 'memory_edge_deleted.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL)
        ),
    CONSTRAINT company_memory_edge_events_snapshot_shape_chk
        CHECK (
            (from_snapshot IS NULL OR jsonb_typeof(from_snapshot) = 'object')
            AND (snapshot IS NULL OR jsonb_typeof(snapshot) = 'object')
        ),
    CONSTRAINT company_memory_edge_events_version_uq
        UNIQUE (company_id, edge_id, aggregate_version)
);

CREATE INDEX company_memory_edge_events_replay_idx
    ON public.company_memory_edge_events(company_id, edge_id, aggregate_version);
CREATE UNIQUE INDEX company_memory_edge_events_idempotency_key_uq
    ON public.company_memory_edge_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_memory_entry_events IS
    'Canonical immutable full-row memory-entry snapshots. The JSON object is generated from the stored composite row so embedding, provenance, retention, and future columns are not silently omitted.';
COMMENT ON TABLE public.company_memory_edge_events IS
    'Canonical immutable full-row memory-edge snapshots. Edge upserts and deletes are replayable independently of the memory-entry projection.';

-- Existing rows become the explicit migration boundary. No pre-migration
-- memory history is invented.
INSERT INTO public.company_memory_entry_events(
    company_id, memory_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor
)
SELECT memory.company_id,
       memory.id,
       1,
       'memory_entry_baseline.v1',
       1,
       NULL,
       to_jsonb(memory),
       'migration:20260809160000'
  FROM public.company_memory_entries_stored AS memory
 ORDER BY memory.company_id, memory.id;

INSERT INTO public.company_memory_edge_events(
    company_id, edge_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor
)
SELECT edge.company_id,
       edge.id,
       1,
       'memory_edge_baseline.v1',
       1,
       NULL,
       to_jsonb(edge),
       'migration:20260809160000'
  FROM public.memory_edges AS edge
 ORDER BY edge.company_id, edge.id;

-- Extend the shared provenance/schema validator for the two memory ledgers.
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

CREATE OR REPLACE FUNCTION public.company_memory_entry_append_transition(
    p_company_id UUID,
    p_memory_id UUID,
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
    IF public.company_projection_rebuild_authorized('memory_entry') THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION 'memory entry transition is missing its predecessor'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_to_snapshot IS NOT DISTINCT FROM p_from_snapshot THEN
        RETURN;
    END IF;
    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_memory_entry_events AS event
     WHERE event.company_id = p_company_id
       AND event.memory_id = p_memory_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'memory entry history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'memory_entry_deleted.v1' THEN
        RAISE EXCEPTION 'deleted memory entry history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM p_from_snapshot THEN
        RAISE EXCEPTION
            'memory entry projection drift: event version % does not match the projection',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_memory_entry_events(
        company_id, memory_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id,
        p_memory_id,
        previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL
             THEN 'memory_entry_deleted.v1'
             ELSE 'memory_entry_changed.v1'
        END,
        1,
        p_from_snapshot,
        p_to_snapshot,
        COALESCE(NULLIF(current_setting('hsm.memory_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.memory_event_reason', true), ''),
        NULLIF(current_setting('hsm.memory_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_memory_edge_append_transition(
    p_company_id UUID,
    p_edge_id UUID,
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
    IF public.company_projection_rebuild_authorized('memory_edge') THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION 'memory edge transition is missing its predecessor'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_to_snapshot IS NOT DISTINCT FROM p_from_snapshot THEN
        RETURN;
    END IF;
    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_memory_edge_events AS event
     WHERE event.company_id = p_company_id
       AND event.edge_id = p_edge_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'memory edge history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'memory_edge_deleted.v1' THEN
        RAISE EXCEPTION 'deleted memory edge history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM p_from_snapshot THEN
        RAISE EXCEPTION
            'memory edge projection drift: event version % does not match the projection',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_memory_edge_events(
        company_id, edge_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id,
        p_edge_id,
        previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL
             THEN 'memory_edge_deleted.v1'
             ELSE 'memory_edge_changed.v1'
        END,
        1,
        p_from_snapshot,
        p_to_snapshot,
        COALESCE(NULLIF(current_setting('hsm.memory_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.memory_event_reason', true), ''),
        NULLIF(current_setting('hsm.memory_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_memory_entry_baseline_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('memory_entry') THEN
        RETURN NEW;
    END IF;
    INSERT INTO public.company_memory_entry_events(
        company_id, memory_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor
    ) VALUES (
        NEW.company_id, NEW.id, 1, 'memory_entry_baseline.v1', 1, NULL,
        to_jsonb(NEW),
        COALESCE(NULLIF(current_setting('hsm.memory_event_actor', true), ''), session_user)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_memory_entry_before_update()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('memory_entry') THEN
        RETURN NEW;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN NEW;
    END IF;
    PERFORM public.company_memory_entry_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), to_jsonb(NEW)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_memory_entry_before_delete()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('memory_entry') THEN
        RETURN OLD;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_memory_entry_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), NULL
    );
    RETURN OLD;
END
$$;

CREATE OR REPLACE FUNCTION public.company_memory_edge_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('memory_edge') THEN
        RETURN NEW;
    END IF;
    INSERT INTO public.company_memory_edge_events(
        company_id, edge_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor
    ) VALUES (
        NEW.company_id, NEW.id, 1, 'memory_edge_baseline.v1', 1, NULL,
        to_jsonb(NEW),
        COALESCE(NULLIF(current_setting('hsm.memory_event_actor', true), ''), session_user)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_memory_edge_before_update()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('memory_edge') THEN
        RETURN NEW;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN NEW;
    END IF;
    PERFORM public.company_memory_edge_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), to_jsonb(NEW)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_memory_edge_before_delete()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('memory_edge') THEN
        RETURN OLD;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_memory_edge_append_transition(
        OLD.company_id, OLD.id, to_jsonb(OLD), NULL
    );
    RETURN OLD;
END
$$;

CREATE OR REPLACE FUNCTION public.company_memory_entry_identity_guard()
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
            'memory entry identity is immutable; append a new entry instead'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_memory_edge_identity_guard()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.from_memory_id IS DISTINCT FROM OLD.from_memory_id
       OR NEW.to_memory_id IS DISTINCT FROM OLD.to_memory_id THEN
        RAISE EXCEPTION
            'memory edge identity is immutable; delete and append a new edge instead'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_memory_entry_events_forbid_mutation()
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
    RAISE EXCEPTION 'company_memory_entry_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE OR REPLACE FUNCTION public.company_memory_edge_events_forbid_mutation()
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
    RAISE EXCEPTION 'company_memory_edge_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

DROP TRIGGER IF EXISTS company_memory_entry_events_provenance_before_insert
    ON public.company_memory_entry_events;
CREATE TRIGGER company_memory_entry_events_provenance_before_insert
    BEFORE INSERT ON public.company_memory_entry_events
    FOR EACH ROW EXECUTE FUNCTION public.company_event_provenance_before_insert();
DROP TRIGGER IF EXISTS company_memory_edge_events_provenance_before_insert
    ON public.company_memory_edge_events;
CREATE TRIGGER company_memory_edge_events_provenance_before_insert
    BEFORE INSERT ON public.company_memory_edge_events
    FOR EACH ROW EXECUTE FUNCTION public.company_event_provenance_before_insert();

DROP TRIGGER IF EXISTS company_memory_entries_event_baseline_before_insert
    ON public.company_memory_entries_stored;
CREATE TRIGGER company_memory_entries_event_baseline_before_insert
    BEFORE INSERT ON public.company_memory_entries_stored
    FOR EACH ROW EXECUTE FUNCTION public.company_memory_entry_baseline_before_insert();
DROP TRIGGER IF EXISTS company_memory_entries_event_before_update
    ON public.company_memory_entries_stored;
CREATE TRIGGER company_memory_entries_event_before_update
    BEFORE UPDATE ON public.company_memory_entries_stored
    FOR EACH ROW EXECUTE FUNCTION public.company_memory_entry_before_update();
DROP TRIGGER IF EXISTS company_memory_entries_event_before_delete
    ON public.company_memory_entries_stored;
CREATE TRIGGER company_memory_entries_event_before_delete
    BEFORE DELETE ON public.company_memory_entries_stored
    FOR EACH ROW EXECUTE FUNCTION public.company_memory_entry_before_delete();
DROP TRIGGER IF EXISTS company_memory_entries_identity_immutable_trg
    ON public.company_memory_entries_stored;
CREATE TRIGGER company_memory_entries_identity_immutable_trg
    BEFORE UPDATE OF id, company_id ON public.company_memory_entries_stored
    FOR EACH ROW EXECUTE FUNCTION public.company_memory_entry_identity_guard();

DROP TRIGGER IF EXISTS memory_edges_event_before_insert ON public.memory_edges;
CREATE TRIGGER memory_edges_event_before_insert
    BEFORE INSERT ON public.memory_edges
    FOR EACH ROW EXECUTE FUNCTION public.company_memory_edge_before_insert();
DROP TRIGGER IF EXISTS memory_edges_event_before_update ON public.memory_edges;
CREATE TRIGGER memory_edges_event_before_update
    BEFORE UPDATE ON public.memory_edges
    FOR EACH ROW EXECUTE FUNCTION public.company_memory_edge_before_update();
DROP TRIGGER IF EXISTS memory_edges_event_before_delete ON public.memory_edges;
CREATE TRIGGER memory_edges_event_before_delete
    BEFORE DELETE ON public.memory_edges
    FOR EACH ROW EXECUTE FUNCTION public.company_memory_edge_before_delete();
DROP TRIGGER IF EXISTS memory_edges_identity_immutable_trg ON public.memory_edges;
CREATE TRIGGER memory_edges_identity_immutable_trg
    BEFORE UPDATE OF id, company_id, from_memory_id, to_memory_id ON public.memory_edges
    FOR EACH ROW EXECUTE FUNCTION public.company_memory_edge_identity_guard();

CREATE TRIGGER company_memory_entry_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_memory_entry_events
    FOR EACH ROW EXECUTE FUNCTION public.company_memory_entry_events_forbid_mutation();
CREATE TRIGGER company_memory_edge_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_memory_edge_events
    FOR EACH ROW EXECUTE FUNCTION public.company_memory_edge_events_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_replay_memory_entry(
    p_company_id UUID,
    p_memory_id UUID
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
          FROM public.company_memory_entry_events AS event
         WHERE event.company_id = p_company_id
           AND event.memory_id = p_memory_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'memory entry event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'memory_entry_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'memory entry version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'memory entry history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'memory entry predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'memory_entry_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'memory_entry_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported memory entry event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'memory entry history not found' USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_replay_memory_edge(
    p_company_id UUID,
    p_edge_id UUID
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
          FROM public.company_memory_edge_events AS event
         WHERE event.company_id = p_company_id
           AND event.edge_id = p_edge_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'memory edge event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'memory_edge_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'memory edge version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'memory edge history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'memory edge predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'memory_edge_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'memory_edge_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported memory edge event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'memory edge history not found' USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_memory_entry_projection_drift(
    p_company_id UUID
) RETURNS TABLE(
    memory_id UUID,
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
        SELECT memory.id AS memory_id
          FROM public.company_memory_entries_stored AS memory
         WHERE memory.company_id = p_company_id
        UNION
        SELECT event.memory_id
          FROM public.company_memory_entry_events AS event
         WHERE event.company_id = p_company_id
    ), replayed AS (
        SELECT ids.memory_id,
               replay.snapshot AS replayed_snapshot,
               replay.aggregate_version,
               replay.deleted
          FROM aggregate_ids AS ids
          CROSS JOIN LATERAL public.company_replay_memory_entry(
              p_company_id, ids.memory_id
          ) AS replay
    )
    SELECT replayed.memory_id,
           to_jsonb(memory),
           replayed.replayed_snapshot,
           replayed.aggregate_version,
           CASE
               WHEN replayed.deleted AND memory.id IS NULL THEN FALSE
               WHEN NOT replayed.deleted AND memory.id IS NOT NULL
                    AND to_jsonb(memory) IS NOT DISTINCT FROM replayed.replayed_snapshot THEN FALSE
               ELSE TRUE
           END,
           CASE
               WHEN replayed.deleted AND memory.id IS NULL THEN 'deleted_in_sync'
               WHEN replayed.deleted AND memory.id IS NOT NULL THEN 'deleted_projection_present'
               WHEN memory.id IS NULL THEN 'projection_missing'
               WHEN to_jsonb(memory) IS DISTINCT FROM replayed.replayed_snapshot THEN 'snapshot_mismatch'
               ELSE 'in_sync'
           END
      FROM replayed
      LEFT JOIN public.company_memory_entries_stored AS memory
        ON memory.company_id = p_company_id
       AND memory.id = replayed.memory_id
     ORDER BY replayed.memory_id
$$;

CREATE OR REPLACE FUNCTION public.company_memory_edge_projection_drift(
    p_company_id UUID
) RETURNS TABLE(
    edge_id UUID,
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
        SELECT edge.id AS edge_id
          FROM public.memory_edges AS edge
         WHERE edge.company_id = p_company_id
        UNION
        SELECT event.edge_id
          FROM public.company_memory_edge_events AS event
         WHERE event.company_id = p_company_id
    ), replayed AS (
        SELECT ids.edge_id,
               replay.snapshot AS replayed_snapshot,
               replay.aggregate_version,
               replay.deleted
          FROM aggregate_ids AS ids
          CROSS JOIN LATERAL public.company_replay_memory_edge(
              p_company_id, ids.edge_id
          ) AS replay
    )
    SELECT replayed.edge_id,
           to_jsonb(edge),
           replayed.replayed_snapshot,
           replayed.aggregate_version,
           CASE
               WHEN replayed.deleted AND edge.id IS NULL THEN FALSE
               WHEN NOT replayed.deleted AND edge.id IS NOT NULL
                    AND to_jsonb(edge) IS NOT DISTINCT FROM replayed.replayed_snapshot THEN FALSE
               ELSE TRUE
           END,
           CASE
               WHEN replayed.deleted AND edge.id IS NULL THEN 'deleted_in_sync'
               WHEN replayed.deleted AND edge.id IS NOT NULL THEN 'deleted_projection_present'
               WHEN edge.id IS NULL THEN 'projection_missing'
               WHEN to_jsonb(edge) IS DISTINCT FROM replayed.replayed_snapshot THEN 'snapshot_mismatch'
               ELSE 'in_sync'
           END
      FROM replayed
      LEFT JOIN public.memory_edges AS edge
        ON edge.company_id = p_company_id
       AND edge.id = replayed.edge_id
     ORDER BY replayed.edge_id
$$;

REVOKE ALL ON FUNCTION public.company_memory_entry_append_transition(UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_memory_edge_append_transition(UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_memory_entry(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_memory_edge(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_memory_entry_projection_drift(UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_memory_edge_projection_drift(UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_memory_entry_identity_guard() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_memory_edge_identity_guard() FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_memory_entry_events FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_memory_edge_events FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_memory_entry_events,
            public.company_memory_edge_events TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_memory_entry(UUID, UUID),
            public.company_replay_memory_edge(UUID, UUID),
            public.company_memory_entry_projection_drift(UUID),
            public.company_memory_edge_projection_drift(UUID)
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_memory_entry_events,
            public.company_memory_edge_events TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_memory_entry(UUID, UUID),
            public.company_replay_memory_edge(UUID, UUID),
            public.company_memory_entry_projection_drift(UUID),
            public.company_memory_edge_projection_drift(UUID)
            TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_replay_memory_entry(UUID, UUID) IS
    'Deterministically replays a complete memory-entry row snapshot, including retention/provenance/embedding fields.';
COMMENT ON FUNCTION public.company_replay_memory_edge(UUID, UUID) IS
    'Deterministically replays a complete memory-edge row snapshot.';
