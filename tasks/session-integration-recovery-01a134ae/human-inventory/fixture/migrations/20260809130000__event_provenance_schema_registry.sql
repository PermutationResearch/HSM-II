-- Event provenance and schema evolution boundary.
--
-- The immutable ledgers intentionally have different aggregate payloads, but
-- retries and causal tracing need one common envelope.  Historical rows keep
-- NULL provenance because the migration cannot honestly invent a caller or
-- request identity.  New event inserts may provide the envelope explicitly or
-- through transaction-local `hsm.event_*` settings.

CREATE TABLE public.company_event_schema_registry (
    aggregate_kind TEXT NOT NULL,
    event_type     TEXT NOT NULL,
    schema_version SMALLINT NOT NULL,
    decoder_ref    TEXT NOT NULL,
    introduced_at  TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (aggregate_kind, event_type, schema_version),
    CONSTRAINT company_event_schema_registry_kind_chk
        CHECK (aggregate_kind IN (
            'task_state', 'task_metadata', 'goal', 'project'
        )),
    CONSTRAINT company_event_schema_registry_version_chk
        CHECK (schema_version > 0),
    CONSTRAINT company_event_schema_registry_decoder_chk
        CHECK (btrim(decoder_ref) <> '' AND char_length(decoder_ref) <= 512)
);

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref
) VALUES
    ('task_state', 'task_state_baseline.v1', 1, 'company_replay_task_state'),
    ('task_state', 'task_state_changed.v1', 1, 'company_replay_task_state'),
    ('task_state', 'task_deleted.v1', 1, 'company_replay_task_state'),
    ('task_metadata', 'task_metadata_baseline.v1', 1, 'company_replay_task_metadata'),
    ('task_metadata', 'task_metadata_changed.v1', 1, 'company_replay_task_metadata'),
    ('task_metadata', 'task_deleted.v1', 1, 'company_replay_task_metadata'),
    ('goal', 'goal_baseline.v1', 1, 'company_replay_goal'),
    ('goal', 'goal_changed.v1', 1, 'company_replay_goal'),
    ('goal', 'goal_deleted.v1', 1, 'company_replay_goal'),
    ('project', 'project_baseline.v1', 1, 'company_replay_project'),
    ('project', 'project_changed.v1', 1, 'company_replay_project'),
    ('project', 'project_deleted.v1', 1, 'company_replay_project')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

CREATE OR REPLACE FUNCTION public.company_event_schema_registry_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    RAISE EXCEPTION 'company_event_schema_registry is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

REVOKE ALL ON FUNCTION public.company_event_schema_registry_forbid_mutation() FROM PUBLIC;
CREATE TRIGGER company_event_schema_registry_append_only
    BEFORE UPDATE OR DELETE ON public.company_event_schema_registry
    FOR EACH ROW EXECUTE FUNCTION public.company_event_schema_registry_forbid_mutation();

ALTER TABLE public.company_task_state_events
    ADD COLUMN IF NOT EXISTS causation_id UUID,
    ADD COLUMN IF NOT EXISTS correlation_id UUID,
    ADD COLUMN IF NOT EXISTS idempotency_key TEXT;
ALTER TABLE public.company_task_metadata_events
    ADD COLUMN IF NOT EXISTS causation_id UUID,
    ADD COLUMN IF NOT EXISTS correlation_id UUID,
    ADD COLUMN IF NOT EXISTS idempotency_key TEXT;
ALTER TABLE public.company_goal_events
    ADD COLUMN IF NOT EXISTS causation_id UUID,
    ADD COLUMN IF NOT EXISTS correlation_id UUID,
    ADD COLUMN IF NOT EXISTS idempotency_key TEXT;
ALTER TABLE public.company_project_events
    ADD COLUMN IF NOT EXISTS causation_id UUID,
    ADD COLUMN IF NOT EXISTS correlation_id UUID,
    ADD COLUMN IF NOT EXISTS idempotency_key TEXT;

DO $$
DECLARE
    table_name TEXT;
BEGIN
    FOREACH table_name IN ARRAY ARRAY[
        'company_task_state_events',
        'company_task_metadata_events',
        'company_goal_events',
        'company_project_events'
    ] LOOP
        EXECUTE format(
            'ALTER TABLE public.%I ADD CONSTRAINT %I CHECK (idempotency_key IS NULL OR (btrim(idempotency_key) <> '''' AND char_length(idempotency_key) <= 512))',
            table_name,
            table_name || '_idempotency_key_chk'
        );
        EXECUTE format(
            'CREATE UNIQUE INDEX %I ON public.%I(company_id, idempotency_key) WHERE idempotency_key IS NOT NULL',
            table_name || '_idempotency_key_uq',
            table_name
        );
    END LOOP;
END
$$;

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
    -- Explicit envelope values win.  Transaction-local settings are a safe
    -- bridge for existing writers until each route passes a typed envelope.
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

REVOKE ALL ON FUNCTION public.company_event_provenance_before_insert() FROM PUBLIC;
CREATE TRIGGER company_task_state_events_provenance_before_insert
    BEFORE INSERT ON public.company_task_state_events
    FOR EACH ROW EXECUTE FUNCTION public.company_event_provenance_before_insert();
CREATE TRIGGER company_task_metadata_events_provenance_before_insert
    BEFORE INSERT ON public.company_task_metadata_events
    FOR EACH ROW EXECUTE FUNCTION public.company_event_provenance_before_insert();
CREATE TRIGGER company_goal_events_provenance_before_insert
    BEFORE INSERT ON public.company_goal_events
    FOR EACH ROW EXECUTE FUNCTION public.company_event_provenance_before_insert();
CREATE TRIGGER company_project_events_provenance_before_insert
    BEFORE INSERT ON public.company_project_events
    FOR EACH ROW EXECUTE FUNCTION public.company_event_provenance_before_insert();

COMMENT ON COLUMN public.company_task_state_events.causation_id IS
    'Identifier of the command/event that directly caused this append; NULL is retained for pre-envelope history.';
COMMENT ON COLUMN public.company_task_state_events.correlation_id IS
    'Identifier shared by all appends in one request/workflow; NULL is retained for pre-envelope history.';
COMMENT ON COLUMN public.company_task_state_events.idempotency_key IS
    'Tenant-scoped retry identity. At most one event in this ledger may claim a key.';
COMMENT ON TABLE public.company_event_schema_registry IS
    'Append-only decoder registry for immutable event types. Adding a schema version is an explicit migration, not a silent payload reinterpretation.';
COMMENT ON INDEX public.company_task_state_events_idempotency_key_uq IS
    'Retry keys are unique within one tenant and one aggregate ledger; cross-ledger command identity remains a future envelope concern.';
COMMENT ON INDEX public.company_task_metadata_events_idempotency_key_uq IS
    'Retry keys are unique within one tenant and one aggregate ledger; cross-ledger command identity remains a future envelope concern.';
COMMENT ON INDEX public.company_goal_events_idempotency_key_uq IS
    'Retry keys are unique within one tenant and one aggregate ledger; cross-ledger command identity remains a future envelope concern.';
COMMENT ON INDEX public.company_project_events_idempotency_key_uq IS
    'Retry keys are unique within one tenant and one aggregate ledger; cross-ledger command identity remains a future envelope concern.';

REVOKE INSERT, UPDATE, DELETE ON public.company_event_schema_registry FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_task_state_events FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_task_metadata_events FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_goal_events FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_project_events FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_event_schema_registry TO hsm_company_runtime;
        GRANT SELECT ON public.company_task_state_events,
            public.company_task_metadata_events,
            public.company_goal_events,
            public.company_project_events TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_event_schema_registry TO hsm_company_readonly;
        GRANT SELECT ON public.company_task_state_events,
            public.company_task_metadata_events,
            public.company_goal_events,
            public.company_project_events TO hsm_company_readonly;
    END IF;
END
$$;
