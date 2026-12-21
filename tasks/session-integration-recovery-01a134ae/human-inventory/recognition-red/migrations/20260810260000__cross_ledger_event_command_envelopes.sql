-- Cross-ledger command identity for the immutable event boundary.
--
-- Existing event rows deliberately keep nullable causation/correlation and
-- idempotency fields: the migration cannot invent truthful provenance for
-- history that predates the envelope.  New callers that provide all three
-- values get one tenant-scoped command reservation.  The first event creates
-- the reservation; every later event in the same transaction is bound to it.
-- A retry with the same key therefore fails even when it targets a different
-- event ledger, closing the per-ledger-only idempotency gap without rewriting
-- canonical history or changing legacy writers that only provide a partial
-- envelope.

CREATE TABLE public.company_event_command_envelopes (
    command_id       UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id       UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    command_type     TEXT NOT NULL,
    idempotency_key  TEXT NOT NULL,
    causation_id     UUID NOT NULL,
    correlation_id   UUID NOT NULL,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_event_command_envelopes_type_chk
        CHECK (btrim(command_type) <> '' AND char_length(command_type) <= 256),
    CONSTRAINT company_event_command_envelopes_key_chk
        CHECK (btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512),
    UNIQUE (company_id, idempotency_key)
);

CREATE TABLE public.company_event_command_bindings (
    binding_id       UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    command_id       UUID NOT NULL
        REFERENCES public.company_event_command_envelopes(command_id) ON DELETE CASCADE,
    company_id       UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    event_table      TEXT NOT NULL,
    event_id         UUID NOT NULL,
    aggregate_kind   TEXT NOT NULL,
    event_type       TEXT NOT NULL,
    schema_version   SMALLINT NOT NULL,
    causation_id     UUID NOT NULL,
    correlation_id   UUID NOT NULL,
    idempotency_key  TEXT NOT NULL,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_event_command_bindings_table_chk
        CHECK (event_table ~ '^company_[a-z0-9_]+_events$'),
    CONSTRAINT company_event_command_bindings_kind_chk
        CHECK (btrim(aggregate_kind) <> '' AND char_length(aggregate_kind) <= 128),
    CONSTRAINT company_event_command_bindings_type_chk
        CHECK (btrim(event_type) <> '' AND char_length(event_type) <= 256),
    CONSTRAINT company_event_command_bindings_version_chk
        CHECK (schema_version > 0),
    CONSTRAINT company_event_command_bindings_key_chk
        CHECK (btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 512),
    UNIQUE (command_id, event_table, event_id),
    UNIQUE (company_id, event_table, event_id)
);

CREATE INDEX company_event_command_bindings_command_idx
    ON public.company_event_command_bindings(command_id, created_at, binding_id);
CREATE INDEX company_event_command_bindings_tenant_idx
    ON public.company_event_command_bindings(company_id, created_at, binding_id);

CREATE OR REPLACE FUNCTION public.company_event_command_aggregate_kind(
    p_event_table TEXT
) RETURNS TEXT
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT CASE p_event_table
        WHEN 'company_task_state_events' THEN 'task_state'
        WHEN 'company_task_metadata_events' THEN 'task_metadata'
        WHEN 'company_goal_events' THEN 'goal'
        WHEN 'company_project_events' THEN 'project'
        WHEN 'company_agent_events' THEN 'agent'
        WHEN 'company_memory_entry_events' THEN 'memory_entry'
        WHEN 'company_memory_edge_events' THEN 'memory_edge'
        WHEN 'company_configuration_events' THEN 'company'
        WHEN 'company_run_lifecycle_events' THEN 'run'
        WHEN 'company_task_run_snapshot_events' THEN 'task_run_snapshot'
        WHEN 'company_wait_condition_events' THEN 'run_wait_condition'
        WHEN 'company_workflow_frame_events' THEN 'workflow_frame'
        WHEN 'company_run_fork_events' THEN 'run_fork'
        WHEN 'company_run_fork_branch_events' THEN 'run_fork_branch'
        WHEN 'company_run_fork_branch_execution_intent_events'
            THEN 'run_fork_branch_execution_intent'
        WHEN 'company_active_model_events' THEN 'active_model'
        WHEN 'company_tool_execution_events' THEN 'tool_execution'
        WHEN 'company_automation_job_events' THEN 'automation_job'
        WHEN 'company_runtime_daemon_events' THEN 'runtime_daemon'
        WHEN 'company_trigger_subscription_events' THEN 'trigger_subscription'
        WHEN 'company_review_annotation_events' THEN 'review_annotation'
        WHEN 'company_dri_assignment_events' THEN 'dri_assignment'
        WHEN 'company_agent_squad_events' THEN 'agent_squad'
        WHEN 'company_agent_squad_member_events' THEN 'agent_squad_member'
        WHEN 'company_connector_session_events' THEN 'connector_session'
        WHEN 'company_routine_events' THEN 'routine'
        WHEN 'company_routine_run_events' THEN 'routine_run'
        WHEN 'company_hitl_preference_events' THEN 'hitl_preference'
        WHEN 'company_context_policy_events' THEN 'context_policy'
        WHEN 'company_shared_thread_session_events' THEN 'shared_thread_session'
        WHEN 'company_agent_channel_membership_events' THEN 'agent_channel_membership'
        WHEN 'company_task_operational_events' THEN 'task_operational'
        WHEN 'company_task_context_events' THEN 'task_context'
        WHEN 'company_connector_account_events' THEN 'connector_account'
        WHEN 'company_connector_oauth_state_events' THEN 'connector_oauth_state'
        ELSE NULL
    END
$$;

CREATE OR REPLACE FUNCTION public.company_event_command_envelopes_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'event command envelopes are append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE OR REPLACE FUNCTION public.company_event_command_bindings_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND NOT EXISTS (
        SELECT 1 FROM public.companies WHERE id = OLD.company_id
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'event command bindings are append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_event_command_envelopes_append_only
    BEFORE UPDATE OR DELETE ON public.company_event_command_envelopes
    FOR EACH ROW EXECUTE FUNCTION public.company_event_command_envelopes_forbid_mutation();
CREATE TRIGGER company_event_command_bindings_append_only
    BEFORE UPDATE OR DELETE ON public.company_event_command_bindings
    FOR EACH ROW EXECUTE FUNCTION public.company_event_command_bindings_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_event_command_after_insert()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    raw_command_id TEXT := NULLIF(current_setting('hsm.event_command_id', true), '');
    v_command_id UUID;
    envelope RECORD;
    aggregate_kind TEXT;
    command_type TEXT;
BEGIN
    -- Partial/legacy provenance remains valid.  Cross-ledger identity is
    -- activated only when an event carries all three identities.
    IF NEW.idempotency_key IS NULL
       OR NEW.causation_id IS NULL
       OR NEW.correlation_id IS NULL THEN
        IF raw_command_id IS NOT NULL THEN
            RAISE EXCEPTION
                'event command context requires causation, correlation, and idempotency'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN NEW;
    END IF;

    BEGIN
        v_command_id := CASE WHEN raw_command_id IS NULL THEN NULL ELSE raw_command_id::UUID END;
    EXCEPTION WHEN invalid_text_representation THEN
        RAISE EXCEPTION 'event command context is not a UUID'
            USING ERRCODE = 'check_violation';
    END;

    aggregate_kind := CASE
        WHEN TG_TABLE_NAME = 'company_authority_events'
            THEN to_jsonb(NEW) ->> 'aggregate_kind'
        ELSE public.company_event_command_aggregate_kind(TG_TABLE_NAME)
    END;
    IF aggregate_kind IS NULL OR btrim(aggregate_kind) = '' THEN
        RAISE EXCEPTION 'event command binding does not recognize table %', TG_TABLE_NAME
            USING ERRCODE = 'check_violation';
    END IF;

    IF v_command_id IS NULL THEN
        command_type := COALESCE(
            NULLIF(btrim(current_setting('hsm.event_command_type', true)), ''),
            'event_append:' || aggregate_kind
        );
        INSERT INTO public.company_event_command_envelopes(
            company_id, command_type, idempotency_key, causation_id, correlation_id
        ) VALUES (
            NEW.company_id, command_type, btrim(NEW.idempotency_key),
            NEW.causation_id, NEW.correlation_id
        ) RETURNING company_event_command_envelopes.command_id INTO v_command_id;
        PERFORM set_config('hsm.event_command_id', v_command_id::TEXT, true);
    ELSE
        SELECT command_envelope.*
          INTO envelope
          FROM public.company_event_command_envelopes AS command_envelope
         WHERE command_envelope.command_id = v_command_id;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'event command envelope % does not exist', v_command_id
                USING ERRCODE = 'check_violation';
        END IF;
        IF envelope.company_id IS DISTINCT FROM NEW.company_id
           OR envelope.idempotency_key IS DISTINCT FROM btrim(NEW.idempotency_key)
           OR envelope.causation_id IS DISTINCT FROM NEW.causation_id
           OR envelope.correlation_id IS DISTINCT FROM NEW.correlation_id THEN
            RAISE EXCEPTION
                'event provenance does not match command envelope %', v_command_id
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;

    INSERT INTO public.company_event_command_bindings(
        command_id, company_id, event_table, event_id, aggregate_kind,
        event_type, schema_version, causation_id, correlation_id, idempotency_key
    ) VALUES (
        v_command_id, NEW.company_id, TG_TABLE_NAME, NEW.id, aggregate_kind,
        NEW.event_type, NEW.schema_version, NEW.causation_id,
        NEW.correlation_id, btrim(NEW.idempotency_key)
    );
    RETURN NEW;
END
$$;

REVOKE ALL ON FUNCTION public.company_event_command_aggregate_kind(TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_event_command_envelopes_forbid_mutation() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_event_command_bindings_forbid_mutation() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_event_command_after_insert() FROM PUBLIC;

-- Install the same post-provenance boundary on every canonical immutable
-- event ledger.  AFTER INSERT is intentional: all legacy per-table triggers
-- have already normalized the common envelope fields before this function
-- validates/binds them.
DO $$
DECLARE
    table_name TEXT;
    event_tables TEXT[] := ARRAY[
        'company_task_state_events', 'company_task_metadata_events',
        'company_goal_events', 'company_project_events', 'company_agent_events',
        'company_memory_entry_events', 'company_memory_edge_events',
        'company_configuration_events', 'company_run_lifecycle_events',
        'company_task_run_snapshot_events', 'company_wait_condition_events',
        'company_workflow_frame_events', 'company_run_fork_events',
        'company_run_fork_branch_events',
        'company_run_fork_branch_execution_intent_events',
        'company_active_model_events', 'company_tool_execution_events',
        'company_automation_job_events', 'company_runtime_daemon_events',
        'company_trigger_subscription_events', 'company_review_annotation_events',
        'company_dri_assignment_events', 'company_agent_squad_events',
        'company_agent_squad_member_events', 'company_connector_session_events',
        'company_routine_events', 'company_routine_run_events',
        'company_hitl_preference_events', 'company_context_policy_events',
        'company_shared_thread_session_events',
        'company_agent_channel_membership_events',
        'company_task_operational_events', 'company_task_context_events',
        'company_connector_account_events', 'company_connector_oauth_state_events',
        'company_authority_events'
    ];
BEGIN
    FOREACH table_name IN ARRAY event_tables LOOP
        IF to_regclass(format('public.%I', table_name)) IS NULL THEN
            RAISE EXCEPTION 'canonical event table is missing: %', table_name;
        END IF;
        EXECUTE format(
            'DROP TRIGGER IF EXISTS company_event_command_after_insert ON public.%I',
            table_name
        );
        EXECUTE format(
            'CREATE TRIGGER company_event_command_after_insert '
            'AFTER INSERT ON public.%I '
            'FOR EACH ROW EXECUTE FUNCTION public.company_event_command_after_insert()',
            table_name
        );
    END LOOP;
END
$$;

ALTER TABLE public.company_event_command_envelopes ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_event_command_bindings ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation ON public.company_event_command_envelopes;
DROP POLICY IF EXISTS company_isolation ON public.company_event_command_bindings;
CREATE POLICY company_isolation ON public.company_event_command_envelopes
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());
CREATE POLICY company_isolation ON public.company_event_command_bindings
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

REVOKE ALL ON TABLE public.company_event_command_envelopes FROM PUBLIC;
REVOKE ALL ON TABLE public.company_event_command_bindings FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT SELECT ON public.company_event_command_envelopes,
            public.company_event_command_bindings TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_event_command_envelopes,
            public.company_event_command_bindings TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_event_command_envelopes,
            public.company_event_command_bindings TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON TABLE public.company_event_command_envelopes IS
    'Append-only tenant-scoped command reservations. A complete causation/correlation/idempotency envelope is unique across every event ledger.';
COMMENT ON TABLE public.company_event_command_bindings IS
    'Append-only links from one command envelope to every canonical event it produced; projections remain disposable caches.';
COMMENT ON FUNCTION public.company_event_command_after_insert() IS
    'Binds complete event provenance to one cross-ledger command envelope; partial legacy provenance remains migration-boundary compatible.';
