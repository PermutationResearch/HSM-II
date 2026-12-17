-- Immutable company configuration/context history.
--
-- `companies` remains the hot projection used by the existing API.  Every
-- complete row image is appended to this ledger so context_markdown,
-- default_workspace_root, webhook_url, metadata, and future company columns
-- can be replayed without a hand-maintained list of fields.

ALTER TABLE public.company_event_schema_registry
    DROP CONSTRAINT company_event_schema_registry_kind_chk;
ALTER TABLE public.company_event_schema_registry
    ADD CONSTRAINT company_event_schema_registry_kind_chk
    CHECK (aggregate_kind IN (
        'task_state', 'task_metadata', 'goal', 'project', 'agent',
        'memory_entry', 'memory_edge', 'company'
    ));

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref
) VALUES
    ('company', 'company_baseline.v1', 1, 'company_replay_company'),
    ('company', 'company_changed.v1', 1, 'company_replay_company'),
    ('company', 'company_deleted.v1', 1, 'company_replay_company')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

CREATE TABLE public.company_configuration_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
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
    CONSTRAINT company_configuration_events_version_chk
        CHECK (aggregate_version > 0),
    CONSTRAINT company_configuration_events_schema_chk
        CHECK (schema_version = 1),
    CONSTRAINT company_configuration_events_kind_chk
        CHECK (event_type IN (
            'company_baseline.v1', 'company_changed.v1',
            'company_deleted.v1'
        )),
    CONSTRAINT company_configuration_events_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 200),
    CONSTRAINT company_configuration_events_reason_chk
        CHECK (reason IS NULL OR char_length(reason) <= 1024),
    CONSTRAINT company_configuration_events_source_revision_chk
        CHECK (source_revision IS NULL OR char_length(source_revision) <= 512),
    CONSTRAINT company_configuration_events_idempotency_key_chk
        CHECK (idempotency_key IS NULL OR (
            btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512
        )),
    CONSTRAINT company_configuration_events_shape_chk
        CHECK (
            (event_type = 'company_baseline.v1'
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL)
            OR
            (event_type = 'company_changed.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot)
            OR
            (event_type = 'company_deleted.v1'
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL)
        ),
    CONSTRAINT company_configuration_events_snapshot_shape_chk
        CHECK (
            (from_snapshot IS NULL OR jsonb_typeof(from_snapshot) = 'object')
            AND (snapshot IS NULL OR jsonb_typeof(snapshot) = 'object')
        ),
    CONSTRAINT company_configuration_events_version_uq
        UNIQUE (company_id, aggregate_version)
);

CREATE INDEX company_configuration_events_replay_idx
    ON public.company_configuration_events(company_id, aggregate_version);
CREATE UNIQUE INDEX company_configuration_events_idempotency_key_uq
    ON public.company_configuration_events(company_id, idempotency_key)
    WHERE idempotency_key IS NOT NULL;

COMMENT ON TABLE public.company_configuration_events IS
    'Canonical immutable complete company-row snapshots. The companies row is a replay cache; context and policy configuration changes append here.';

-- The migration boundary is explicit: existing company rows receive a
-- baseline, but no fictional pre-migration changes are manufactured.
INSERT INTO public.company_configuration_events(
    company_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor
)
SELECT company.id,
       1,
       'company_baseline.v1',
       1,
       NULL,
       to_jsonb(company),
       'migration:20260809163000'
  FROM public.companies AS company
 ORDER BY company.id;

-- Include the company aggregate in the common provenance envelope validator.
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

CREATE OR REPLACE FUNCTION public.company_configuration_append_transition(
    p_company_id UUID,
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
    IF public.company_projection_rebuild_authorized('company') THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION 'company transition is missing its predecessor'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_to_snapshot IS NOT DISTINCT FROM p_from_snapshot THEN
        RETURN;
    END IF;

    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_configuration_events AS event
     WHERE event.company_id = p_company_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'company configuration history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'company_deleted.v1' THEN
        RAISE EXCEPTION 'deleted company history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.snapshot IS DISTINCT FROM p_from_snapshot THEN
        RAISE EXCEPTION
            'company projection drift: event version % does not match the projection',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;

    INSERT INTO public.company_configuration_events(
        company_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id,
        previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL
             THEN 'company_deleted.v1'
             ELSE 'company_changed.v1'
        END,
        1,
        p_from_snapshot,
        p_to_snapshot,
        COALESCE(NULLIF(current_setting('hsm.company_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.company_event_reason', true), ''),
        NULLIF(current_setting('hsm.company_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_configuration_baseline_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('company') THEN
        RETURN NEW;
    END IF;
    INSERT INTO public.company_configuration_events(
        company_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor
    ) VALUES (
        NEW.id, 1, 'company_baseline.v1', 1, NULL, to_jsonb(NEW),
        COALESCE(NULLIF(current_setting('hsm.company_event_actor', true), ''), session_user)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_configuration_before_update()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('company') THEN
        RETURN NEW;
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id THEN
        RAISE EXCEPTION 'company identity is immutable; append a new company instead'
            USING ERRCODE = 'check_violation';
    END IF;
    PERFORM public.company_configuration_append_transition(
        OLD.id, to_jsonb(OLD), to_jsonb(NEW)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_configuration_before_delete()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('company') THEN
        RETURN OLD;
    END IF;
    -- During ON DELETE CASCADE the parent is already absent by the time
    -- dependent rows fire; never append a synthetic company tombstone there.
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.id) THEN
        RETURN OLD;
    END IF;
    PERFORM public.company_configuration_append_transition(
        OLD.id, to_jsonb(OLD), NULL
    );
    RETURN OLD;
END
$$;

CREATE OR REPLACE FUNCTION public.company_configuration_events_forbid_mutation()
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
    RAISE EXCEPTION 'company_configuration_events is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

DROP TRIGGER IF EXISTS company_configuration_events_provenance_before_insert
    ON public.company_configuration_events;
CREATE TRIGGER company_configuration_events_provenance_before_insert
    BEFORE INSERT ON public.company_configuration_events
    FOR EACH ROW EXECUTE FUNCTION public.company_event_provenance_before_insert();

DROP TRIGGER IF EXISTS companies_configuration_baseline_after_insert
    ON public.companies;
CREATE TRIGGER companies_configuration_baseline_after_insert
    AFTER INSERT ON public.companies
    FOR EACH ROW EXECUTE FUNCTION public.company_configuration_baseline_before_insert();
DROP TRIGGER IF EXISTS companies_configuration_before_update
    ON public.companies;
CREATE TRIGGER companies_configuration_before_update
    BEFORE UPDATE ON public.companies
    FOR EACH ROW EXECUTE FUNCTION public.company_configuration_before_update();
DROP TRIGGER IF EXISTS companies_configuration_before_delete
    ON public.companies;
CREATE TRIGGER companies_configuration_before_delete
    BEFORE DELETE ON public.companies
    FOR EACH ROW EXECUTE FUNCTION public.company_configuration_before_delete();
DROP TRIGGER IF EXISTS companies_configuration_events_append_only
    ON public.company_configuration_events;
CREATE TRIGGER companies_configuration_events_append_only
    BEFORE UPDATE OR DELETE ON public.company_configuration_events
    FOR EACH ROW EXECUTE FUNCTION public.company_configuration_events_forbid_mutation();

-- Rebuilding a company row should not seed a second quality instrument row.
CREATE OR REPLACE FUNCTION public.company_eval_instrument_seed()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('company') THEN
        RETURN NULL;
    END IF;
    INSERT INTO public.company_eval_instrument_log
        (company_id, dataset_content_hash, previous_hash)
    VALUES (NEW.id, public.company_eval_dataset_content_hash(NEW.id), NULL);
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_replay_company(
    p_company_id UUID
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
          FROM public.company_configuration_events AS event
         WHERE event.company_id = p_company_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'company event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF event_row.event_type IS DISTINCT FROM 'company_baseline.v1'
               OR event_row.from_snapshot IS NOT NULL
               OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'company version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := event_row.snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'company history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'company predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF event_row.event_type = 'company_changed.v1'
               AND event_row.snapshot IS NOT NULL THEN
                accumulated_snapshot := event_row.snapshot;
            ELSIF event_row.event_type = 'company_deleted.v1'
                  AND event_row.snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported company event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'company history not found' USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_configuration_projection_drift(
    p_company_id UUID
) RETURNS TABLE(
    company_id UUID,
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
           to_jsonb(company),
           replayed.replayed_snapshot,
           replayed.aggregate_version,
           CASE
               WHEN replayed.deleted AND company.id IS NULL THEN FALSE
               WHEN NOT replayed.deleted AND company.id IS NOT NULL
                    AND to_jsonb(company) IS NOT DISTINCT FROM replayed.replayed_snapshot THEN FALSE
               ELSE TRUE
           END,
           CASE
               WHEN replayed.deleted AND company.id IS NULL THEN 'deleted_in_sync'
               WHEN replayed.deleted AND company.id IS NOT NULL THEN 'deleted_projection_present'
               WHEN company.id IS NULL THEN 'projection_missing'
               WHEN to_jsonb(company) IS DISTINCT FROM replayed.replayed_snapshot THEN 'snapshot_mismatch'
               ELSE 'in_sync'
           END
      FROM (
          SELECT $1::UUID AS company_id,
                 replay.snapshot AS replayed_snapshot,
                 replay.aggregate_version,
                 replay.deleted
            FROM public.company_replay_company($1) AS replay
      ) AS replayed
      LEFT JOIN public.companies AS company
        ON company.id = replayed.company_id
$$;

-- Add company to the shared replay checkpoint/repair tables.
ALTER TABLE public.company_aggregate_replay_checkpoints
    DROP CONSTRAINT company_aggregate_replay_checkpoints_kind_chk;
ALTER TABLE public.company_aggregate_replay_checkpoints
    ADD CONSTRAINT company_aggregate_replay_checkpoints_kind_chk
    CHECK (aggregate_kind IN (
        'task_state', 'task_metadata', 'goal', 'project', 'agent',
        'memory_entry', 'memory_edge', 'company'
    ));

ALTER TABLE public.company_projection_repair_receipts
    DROP CONSTRAINT company_projection_repair_receipts_kind_chk;
ALTER TABLE public.company_projection_repair_receipts
    ADD CONSTRAINT company_projection_repair_receipts_kind_chk
    CHECK (aggregate_kind IN (
        'task_state', 'task_metadata', 'goal', 'project', 'agent',
        'memory_entry', 'memory_edge', 'company'
    ));

CREATE OR REPLACE FUNCTION public.company_record_company_replay_checkpoint(
    p_company_id UUID,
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
        hashtext(p_company_id::TEXT), hashtext('company:' || p_company_id::TEXT)
    );
    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'company'
       AND checkpoint.aggregate_id = p_company_id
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
      FROM public.company_replay_company(p_company_id) AS replay;
    SELECT event.id INTO source_event_id
      FROM public.company_configuration_events AS event
     WHERE event.company_id = p_company_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot checkpoint company without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;

    INSERT INTO public.company_aggregate_replay_checkpoints(
        company_id, aggregate_kind, aggregate_id, aggregate_version,
        source_event_id, snapshot, deleted, request_id, created_by
    ) VALUES (
        p_company_id, 'company', p_company_id, replay_version,
        source_event_id, replay_snapshot, replay_deleted,
        p_request_id, session_user
    ) ON CONFLICT DO NOTHING;

    SELECT checkpoint.* INTO existing
      FROM public.company_aggregate_replay_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.aggregate_kind = 'company'
       AND checkpoint.aggregate_id = p_company_id
       AND checkpoint.request_id = p_request_id;
    IF NOT FOUND THEN
        SELECT checkpoint.* INTO existing
          FROM public.company_aggregate_replay_checkpoints AS checkpoint
         WHERE checkpoint.company_id = p_company_id
           AND checkpoint.aggregate_kind = 'company'
           AND checkpoint.aggregate_id = p_company_id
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

CREATE OR REPLACE FUNCTION public.company_current_company_replay_checkpoint(
    p_company_id UUID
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
       AND checkpoint.aggregate_kind = 'company'
       AND checkpoint.aggregate_id = p_company_id
     ORDER BY checkpoint.aggregate_version DESC
     LIMIT 1;
    IF NOT FOUND THEN RETURN; END IF;

    SELECT event.aggregate_version, event.id
      INTO head_version, head_event_id
      FROM public.company_configuration_events AS event
     WHERE event.company_id = p_company_id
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

CREATE OR REPLACE FUNCTION public.company_rebuild_company_projection(
    p_company_id UUID,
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
    repaired_company public.companies%ROWTYPE;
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
        hashtext(p_company_id::TEXT), hashtext('company:' || p_company_id::TEXT)
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'company'
       AND receipt.aggregate_id = p_company_id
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
      FROM public.company_replay_company(p_company_id) AS replay;
    SELECT event.id INTO source_event_id
      FROM public.company_configuration_events AS event
     WHERE event.company_id = p_company_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1;
    IF source_event_id IS NULL THEN
        RAISE EXCEPTION 'cannot repair company without canonical history'
            USING ERRCODE = 'no_data_found';
    END IF;

    SELECT EXISTS (SELECT 1 FROM public.companies WHERE id = p_company_id)
      INTO projection_exists;
    PERFORM set_config('hsm.projection_rebuild_kind', 'company', TRUE);
    IF replay_deleted THEN
        -- Deleting a company cascades all tenant state.  A projection repair
        -- refuses to perform that cross-aggregate erase; tenant erasure must
        -- use the existing company deletion workflow instead.
        IF projection_exists THEN
            RAISE EXCEPTION
                'deleted company projection cannot be repaired in place; use tenant erasure workflow'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSE
        SELECT * INTO repaired_company
          FROM jsonb_populate_record(NULL::public.companies, replay_snapshot);
        IF repaired_company.id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'company replay snapshot identity mismatch'
                USING ERRCODE = 'check_violation';
        END IF;
        SELECT string_agg(
                   format('%1$I = repaired.%1$I', attribute.attname),
                   ', ' ORDER BY attribute.attnum
               )
          INTO set_clause
          FROM pg_attribute AS attribute
         WHERE attribute.attrelid = 'public.companies'::regclass
           AND attribute.attnum > 0
           AND NOT attribute.attisdropped
           AND attribute.attgenerated = '';
        IF projection_exists THEN
            EXECUTE format(
                'UPDATE public.companies AS target SET %s '
                'FROM jsonb_populate_record(NULL::public.companies, $1) AS repaired '
                'WHERE target.id = $2',
                set_clause
            ) USING replay_snapshot, p_company_id;
        ELSE
            EXECUTE
                'INSERT INTO public.companies '
                'SELECT repaired.* FROM jsonb_populate_record('
                'NULL::public.companies, $1) AS repaired'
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
        p_company_id, 'company', p_company_id, replay_version,
        source_event_id, p_request_id, replay_deleted, result, session_user
    );
    SELECT receipt.* INTO existing_receipt
      FROM public.company_projection_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.aggregate_kind = 'company'
       AND receipt.aggregate_id = p_company_id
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

-- Preserve the memory-aware public wrappers while adding the company branch.
ALTER FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID)
    RENAME TO company_current_replay_checkpoint_memory_legacy;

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
    IF p_aggregate_kind = 'company' THEN
        RETURN QUERY
        SELECT company.checkpoint_id, company.snapshot,
               company.aggregate_version, company.deleted,
               company.source_event_id
          FROM public.company_current_company_replay_checkpoint(p_company_id) AS company;
        RETURN;
    END IF;
    RETURN QUERY
    SELECT legacy.checkpoint_id, legacy.snapshot,
           legacy.aggregate_version, legacy.deleted,
           legacy.source_event_id
      FROM public.company_current_replay_checkpoint_memory_legacy(
          p_company_id, p_aggregate_kind, p_aggregate_id
      ) AS legacy;
END
$$;

ALTER FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID)
    RENAME TO company_record_replay_checkpoint_memory_legacy;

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
    IF p_aggregate_kind = 'company' THEN
        IF p_aggregate_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'company checkpoint aggregate_id must equal company_id'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN public.company_record_company_replay_checkpoint(
            p_company_id, p_request_id
        );
    END IF;
    RETURN public.company_record_replay_checkpoint_memory_legacy(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

ALTER FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
    RENAME TO company_rebuild_projection_memory_legacy;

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
    IF p_aggregate_kind = 'company' THEN
        IF p_aggregate_id IS DISTINCT FROM p_company_id THEN
            RAISE EXCEPTION 'company repair aggregate_id must equal company_id'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN public.company_rebuild_company_projection(
            p_company_id, p_request_id
        );
    END IF;
    RETURN public.company_rebuild_projection_memory_legacy(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_record_company_replay_checkpoint(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_company_replay_checkpoint(UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_company_projection(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_configuration_append_transition(UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_company(UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_configuration_projection_drift(UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_current_replay_checkpoint(UUID, TEXT, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_projection(UUID, TEXT, UUID, UUID) FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_configuration_events FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_record_company_replay_checkpoint(UUID, UUID),
            public.company_record_replay_checkpoint(UUID, TEXT, UUID, UUID),
            public.company_rebuild_company_projection(UUID, UUID),
            public.company_rebuild_projection(UUID, TEXT, UUID, UUID)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_configuration_events TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_company(UUID),
            public.company_configuration_projection_drift(UUID),
            public.company_current_company_replay_checkpoint(UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_current_replay_checkpoint_memory_legacy(UUID, TEXT, UUID)
            TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_configuration_events TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_replay_company(UUID),
            public.company_configuration_projection_drift(UUID),
            public.company_current_company_replay_checkpoint(UUID),
            public.company_current_replay_checkpoint(UUID, TEXT, UUID),
            public.company_current_replay_checkpoint_memory_legacy(UUID, TEXT, UUID)
            TO hsm_company_runtime;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_replay_company(UUID) IS
    'Deterministically replays the complete companies row, including policy/context configuration.';
COMMENT ON FUNCTION public.company_rebuild_company_projection(UUID, UUID) IS
    'Admin-only, idempotent company configuration projection rebuild from canonical full-row replay. Tenant deletion cascades are deliberately refused.';
