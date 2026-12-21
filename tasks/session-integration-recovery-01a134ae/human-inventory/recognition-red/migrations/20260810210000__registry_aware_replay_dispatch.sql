-- Make registry validation a mandatory precondition of every replay lane.
--
-- Event-table CHECK constraints and insert triggers protect the normal write
-- path, but replay must also defend itself against old rows restored from a
-- damaged backup or rows written while constraints/triggers were bypassed.
-- This migration validates only event identity metadata (never payloads) and
-- dispatches through a closed decoder allowlist.  Payload normalization stays
-- in the existing task-state, authority, and HITL upcasters.

CREATE OR REPLACE FUNCTION public.company_replay_registry_assert_event(
    p_aggregate_kind TEXT,
    p_event_type TEXT,
    p_schema_version INTEGER
) RETURNS VOID
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    schema_contract RECORD;
    event_family TEXT;
    event_version TEXT;
BEGIN
    IF btrim(COALESCE(p_aggregate_kind, '')) = ''
       OR btrim(COALESCE(p_event_type, '')) = ''
       OR p_schema_version IS NULL
       OR p_schema_version <= 0 THEN
        RAISE EXCEPTION 'replay schema identity is incomplete'
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT schema.decoder_ref,
           schema.compatibility_mode,
           schema.predecessor_schema_version,
           schema.upcaster_ref
      INTO schema_contract
      FROM public.company_event_schema_registry AS schema
     WHERE schema.aggregate_kind = p_aggregate_kind
       AND schema.event_type = p_event_type
       AND schema.schema_version = p_schema_version::SMALLINT;
    IF NOT FOUND THEN
        RAISE EXCEPTION
            'immutable event schema is not registered: %/% v%',
            p_aggregate_kind, p_event_type, p_schema_version
            USING ERRCODE = 'check_violation';
    END IF;

    event_version := substring(p_event_type FROM E'\\.v([0-9]+)$');
    IF event_version IS NULL
       OR event_version IS DISTINCT FROM p_schema_version::TEXT THEN
        RAISE EXCEPTION
            'event type/version identity is inconsistent: % v%',
            p_event_type, p_schema_version
            USING ERRCODE = 'check_violation';
    END IF;
    event_family := regexp_replace(p_event_type, E'\\.v[0-9]+$', '');

    -- Event families are closed at the table boundary.  In particular,
    -- task_deleted is shared by the task-state and task-metadata streams.
    IF p_aggregate_kind IN ('task_state', 'task_metadata') THEN
        IF event_family NOT IN (
            CASE WHEN p_aggregate_kind = 'task_state'
                 THEN 'task_state_baseline'
                 ELSE 'task_metadata_baseline' END,
            CASE WHEN p_aggregate_kind = 'task_state'
                 THEN 'task_state_changed'
                 ELSE 'task_metadata_changed' END,
            'task_deleted'
        ) THEN
            RAISE EXCEPTION 'event family does not belong to task aggregate %: %',
                p_aggregate_kind, p_event_type USING ERRCODE = 'check_violation';
        END IF;
    ELSIF event_family NOT IN (
        p_aggregate_kind || '_baseline',
        p_aggregate_kind || '_changed',
        p_aggregate_kind || '_deleted'
    ) THEN
        RAISE EXCEPTION 'event family does not belong to aggregate kind %: %',
            p_aggregate_kind, p_event_type USING ERRCODE = 'check_violation';
    END IF;

    -- Registry metadata is data, not executable code.  Only decoder refs
    -- paired with a reviewed aggregate are executable here.
    IF NOT EXISTS (
        SELECT 1
          FROM (VALUES
              ('task_state', 'company_replay_task_state'),
              ('task_state', 'company_replay_task_state_v2'),
              ('task_metadata', 'company_replay_task_metadata'),
              ('goal', 'company_replay_goal'),
              ('project', 'company_replay_project'),
              ('agent', 'company_replay_agent'),
              ('memory_entry', 'company_replay_memory_entry'),
              ('memory_edge', 'company_replay_memory_edge'),
              ('company', 'company_replay_company'),
              ('run', 'company_replay_run'),
              ('task_run_snapshot', 'company_replay_task_run_snapshot'),
              ('run_wait_condition', 'company_replay_wait_condition'),
              ('workflow_frame', 'company_replay_workflow_frame'),
              ('run_fork', 'company_replay_run_fork'),
              ('run_fork_branch', 'company_replay_run_fork_branch'),
              ('run_fork_branch_execution_intent', 'company_replay_run_fork_branch_execution_intent'),
              ('active_model', 'company_replay_active_model'),
              ('tool_execution', 'company_replay_tool_execution'),
              ('automation_job', 'company_replay_automation_job'),
              ('runtime_daemon', 'company_replay_runtime_daemon'),
              ('trigger_subscription', 'company_replay_trigger_subscription'),
              ('review_annotation', 'company_replay_review_annotation'),
              ('dri_assignment', 'company_replay_dri_assignment'),
              ('agent_squad', 'company_replay_agent_squad'),
              ('agent_squad_member', 'company_replay_agent_squad_member'),
              ('connector_session', 'company_replay_connector_session'),
              ('routine', 'company_replay_routine'),
              ('routine_run', 'company_replay_routine_run'),
              ('hitl_preference', 'company_replay_hitl_preference'),
              ('hitl_preference', 'company_replay_hitl_preference_v2'),
              ('context_policy', 'company_replay_context_policy'),
              ('shared_thread_session', 'company_replay_shared_thread_session'),
              ('agent_channel_membership', 'company_replay_agent_channel_membership'),
              ('task_operational', 'company_replay_task_operational'),
              ('task_context', 'company_replay_task_context'),
              ('connector_account', 'company_replay_connector_account'),
              ('connector_oauth_state', 'company_replay_connector_oauth_state'),
              ('principal_token', 'company_replay_principal_token'),
              ('principal_token', 'company_replay_authority_v2'),
              ('delegation', 'company_replay_delegation'),
              ('delegation', 'company_replay_authority_v2')
          ) AS allowed(aggregate_kind, decoder_ref)
         WHERE allowed.aggregate_kind = p_aggregate_kind
           AND allowed.decoder_ref = schema_contract.decoder_ref
    ) THEN
        RAISE EXCEPTION
            'immutable event decoder is not in the replay allowlist: %/% v% (decoder %)',
            p_aggregate_kind, p_event_type, p_schema_version,
            schema_contract.decoder_ref
            USING ERRCODE = 'feature_not_supported';
    END IF;

    IF p_schema_version = 1 THEN
        IF schema_contract.compatibility_mode IS DISTINCT FROM 'baseline'
           OR schema_contract.predecessor_schema_version IS NOT NULL
           OR schema_contract.upcaster_ref IS NOT NULL THEN
            RAISE EXCEPTION
                'v1 immutable event schema is not a baseline contract: %/%',
                p_aggregate_kind, p_event_type
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN;
    END IF;

    -- These are the only schema-evolved payloads currently executable.  The
    -- aggregate-specific replay functions perform the actual normalization.
    IF p_aggregate_kind = 'task_state'
       AND schema_contract.decoder_ref = 'company_replay_task_state_v2'
       AND schema_contract.compatibility_mode = 'upcast'
       AND schema_contract.upcaster_ref IN (
           'company_upcast_task_state_v2_to_replay',
           'company_upcast_task_state_v1_to_v2'
       ) THEN
        RETURN;
    END IF;
    IF p_aggregate_kind IN ('principal_token', 'delegation')
       AND schema_contract.decoder_ref = 'company_replay_authority_v2'
       AND schema_contract.compatibility_mode = 'upcast'
       AND schema_contract.upcaster_ref = 'company_upcast_authority_v2_to_replay' THEN
        RETURN;
    END IF;
    IF p_aggregate_kind = 'hitl_preference'
       AND schema_contract.decoder_ref = 'company_replay_hitl_preference_v2'
       AND schema_contract.compatibility_mode = 'upcast'
       AND schema_contract.upcaster_ref = 'company_upcast_hitl_preference_v2_to_replay' THEN
        RETURN;
    END IF;

    RAISE EXCEPTION
        'no executable replay decoder for immutable event schema %/% v% (decoder %, mode %)',
        p_aggregate_kind, p_event_type, p_schema_version,
        schema_contract.decoder_ref, schema_contract.compatibility_mode
        USING ERRCODE = 'feature_not_supported';
END
$$;

CREATE OR REPLACE FUNCTION public.company_replay_registry_assert_history(
    p_aggregate_kind TEXT,
    p_company_id UUID,
    p_aggregate_id UUID
) RETURNS VOID
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    mapping RECORD;
    event_row RECORD;
    event_table TEXT;
    aggregate_column TEXT;
    aggregate_id UUID := COALESCE(p_aggregate_id, p_company_id);
    statement TEXT;
BEGIN
    IF p_company_id IS NULL OR btrim(COALESCE(p_aggregate_kind, '')) = '' THEN
        RAISE EXCEPTION 'replay history validation requires tenant and aggregate kind'
            USING ERRCODE = 'not_null_violation';
    END IF;

    IF p_aggregate_kind IN (
        'automation_job', 'runtime_daemon', 'trigger_subscription',
        'review_annotation', 'dri_assignment', 'agent_squad',
        'agent_squad_member'
    ) THEN
        SELECT * INTO mapping
          FROM public.company_scheduler_event_mapping(p_aggregate_kind);
        event_table := mapping.event_table;
        aggregate_column := mapping.aggregate_column;
    ELSIF p_aggregate_kind IN ('routine', 'routine_run') THEN
        SELECT * INTO mapping
          FROM public.company_routine_event_mapping(p_aggregate_kind);
        event_table := mapping.event_table;
        aggregate_column := mapping.aggregate_column;
    ELSE
        CASE p_aggregate_kind
            WHEN 'task_state' THEN
                event_table := 'company_task_state_events';
                aggregate_column := 'task_id';
            WHEN 'task_metadata' THEN
                event_table := 'company_task_metadata_events';
                aggregate_column := 'task_id';
            WHEN 'task_operational' THEN
                event_table := 'company_task_operational_events';
                aggregate_column := 'task_id';
            WHEN 'task_context' THEN
                event_table := 'company_task_context_events';
                aggregate_column := 'task_id';
            WHEN 'goal' THEN
                event_table := 'company_goal_events';
                aggregate_column := 'goal_id';
            WHEN 'project' THEN
                event_table := 'company_project_events';
                aggregate_column := 'project_id';
            WHEN 'agent' THEN
                event_table := 'company_agent_events';
                aggregate_column := 'agent_id';
            WHEN 'memory_entry' THEN
                event_table := 'company_memory_entry_events';
                aggregate_column := 'memory_id';
            WHEN 'memory_edge' THEN
                event_table := 'company_memory_edge_events';
                aggregate_column := 'edge_id';
            WHEN 'company' THEN
                event_table := 'company_configuration_events';
                aggregate_column := 'company_id';
            WHEN 'run' THEN
                event_table := 'company_run_lifecycle_events';
                aggregate_column := 'run_id';
            WHEN 'task_run_snapshot' THEN
                event_table := 'company_task_run_snapshot_events';
                aggregate_column := 'task_id';
            WHEN 'run_wait_condition' THEN
                event_table := 'company_wait_condition_events';
                aggregate_column := 'run_id';
            WHEN 'workflow_frame' THEN
                event_table := 'company_workflow_frame_events';
                aggregate_column := 'frame_id';
            WHEN 'run_fork' THEN
                event_table := 'company_run_fork_events';
                aggregate_column := 'fork_id';
            WHEN 'run_fork_branch' THEN
                event_table := 'company_run_fork_branch_events';
                aggregate_column := 'branch_id';
            WHEN 'run_fork_branch_execution_intent' THEN
                event_table := 'company_run_fork_branch_execution_intent_events';
                aggregate_column := 'intent_id';
            WHEN 'active_model' THEN
                event_table := 'company_active_model_events';
                aggregate_column := 'aggregate_id';
            WHEN 'tool_execution' THEN
                event_table := 'company_tool_execution_events';
                aggregate_column := 'execution_id';
            WHEN 'connector_session' THEN
                event_table := 'company_connector_session_events';
                aggregate_column := 'session_id';
            WHEN 'connector_account' THEN
                event_table := 'company_connector_account_events';
                aggregate_column := 'account_id';
            WHEN 'connector_oauth_state' THEN
                event_table := 'company_connector_oauth_state_events';
                aggregate_column := 'oauth_state_id';
            WHEN 'principal_token', 'delegation' THEN
                event_table := 'company_authority_events';
                aggregate_column := 'aggregate_id';
            WHEN 'hitl_preference' THEN
                event_table := 'company_hitl_preference_events';
                aggregate_column := 'hitl_preference_id';
            WHEN 'context_policy' THEN
                event_table := 'company_context_policy_events';
                aggregate_column := 'context_policy_id';
            WHEN 'shared_thread_session' THEN
                event_table := 'company_shared_thread_session_events';
                aggregate_column := 'session_id';
            WHEN 'agent_channel_membership' THEN
                event_table := 'company_agent_channel_membership_events';
                aggregate_column := 'channel_id';
            ELSE
                RAISE EXCEPTION 'unsupported replay aggregate kind %', p_aggregate_kind
                    USING ERRCODE = 'check_violation';
        END CASE;
    END IF;

    IF p_aggregate_kind IN ('principal_token', 'delegation') THEN
        statement := format(
            'SELECT event_type, schema_version
               FROM public.company_authority_events
              WHERE company_id = $1
                AND aggregate_kind = $2
                AND aggregate_id = $3
              ORDER BY aggregate_version'
        );
        FOR event_row IN EXECUTE statement
            USING p_company_id, p_aggregate_kind, aggregate_id
        LOOP
            PERFORM public.company_replay_registry_assert_event(
                p_aggregate_kind, event_row.event_type, event_row.schema_version
            );
        END LOOP;
        RETURN;
    END IF;

    statement := format(
        'SELECT event_type, schema_version
           FROM public.%I
          WHERE company_id = $1
            AND %I = $2
          ORDER BY aggregate_version',
        event_table, aggregate_column
    );
    FOR event_row IN EXECUTE statement USING p_company_id, aggregate_id LOOP
        PERFORM public.company_replay_registry_assert_event(
            p_aggregate_kind, event_row.event_type, event_row.schema_version
        );
    END LOOP;
END
$$;

REVOKE ALL ON FUNCTION public.company_replay_registry_assert_event(TEXT, TEXT, INTEGER) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_replay_registry_assert_history(TEXT, UUID, UUID) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_replay_registry_assert_event(TEXT, TEXT, INTEGER),
            public.company_replay_registry_assert_history(TEXT, UUID, UUID)
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_replay_registry_assert_event(TEXT, TEXT, INTEGER),
            public.company_replay_registry_assert_history(TEXT, UUID, UUID)
            TO hsm_company_readonly;
    END IF;
END
$$;

-- Direct replay functions have one stable decoder ref in the registry.  Add a
-- guard immediately after BEGIN while preserving their existing body,
-- volatility, security mode, owner, and grants.  SQL wrappers are covered by
-- their PL/pgSQL replay engine (scheduler/routine/authority) below.
DO $$
DECLARE
    target RECORD;
    aggregate_kind TEXT;
    aggregate_kind_count BIGINT;
    aggregate_id_name TEXT;
    definition TEXT;
    replacement TEXT;
    marker TEXT := E'\nBEGIN';
    marker_position INTEGER;
BEGIN
    FOR target IN
        SELECT proc.oid,
               proc.proname,
               proc.proargnames,
               language.lanname
          FROM pg_catalog.pg_proc AS proc
          JOIN pg_catalog.pg_namespace AS namespace
            ON namespace.oid = proc.pronamespace
          JOIN pg_catalog.pg_language AS language
            ON language.oid = proc.prolang
         WHERE namespace.nspname = 'public'
           AND proc.proname LIKE 'company_replay_%'
           AND proc.prokind = 'f'
           AND language.lanname = 'plpgsql'
           AND proc.proname NOT IN (
               'company_replay_authority',
               'company_replay_scheduler',
               'company_replay_routine_aggregate'
           )
    LOOP
        SELECT min(schema.aggregate_kind), count(DISTINCT schema.aggregate_kind)
          INTO aggregate_kind, aggregate_kind_count
          FROM public.company_event_schema_registry AS schema
         WHERE schema.decoder_ref = target.proname;
        IF aggregate_kind_count IS DISTINCT FROM 1 THEN
            CONTINUE;
        END IF;

        SELECT argument_name
          INTO aggregate_id_name
         FROM unnest(target.proargnames) WITH ORDINALITY AS argument(argument_name, position)
         WHERE argument.argument_name IS NOT NULL
           AND argument.argument_name LIKE 'p\_%' ESCAPE '\'
           AND argument.argument_name <> 'p_company_id'
           AND argument.argument_name <> 'p_aggregate_kind'
         ORDER BY argument.position
         LIMIT 1;
        IF aggregate_id_name IS NULL THEN
            aggregate_id_name := 'p_company_id';
        END IF;

        definition := pg_get_functiondef(target.oid);
        IF definition LIKE '%company_replay_registry_assert_history(%' THEN
            CONTINUE;
        END IF;
        marker_position := strpos(definition, marker);
        IF marker_position = 0 THEN
            RAISE EXCEPTION 'cannot locate replay BEGIN for %', target.proname;
        END IF;
        replacement := format(
            E'\nBEGIN\n    PERFORM public.company_replay_registry_assert_history(%L, p_company_id, %I);',
            aggregate_kind, aggregate_id_name
        );
        definition := substr(definition, 1, marker_position - 1)
            || replacement
            || substr(definition, marker_position + length(marker));
        EXECUTE definition;
    END LOOP;
END
$$;

-- These two engines dispatch several registry kinds from a dynamic table
-- mapping, so they receive the aggregate kind supplied by the caller.
DO $$
DECLARE
    target RECORD;
    definition TEXT;
    marker TEXT := E'\nBEGIN';
    marker_position INTEGER;
    replacement TEXT;
BEGIN
    FOR target IN
        SELECT proc.oid, proc.proname
          FROM pg_catalog.pg_proc AS proc
          JOIN pg_catalog.pg_namespace AS namespace
            ON namespace.oid = proc.pronamespace
          JOIN pg_catalog.pg_language AS language
            ON language.oid = proc.prolang
         WHERE namespace.nspname = 'public'
           AND proc.proname IN ('company_replay_scheduler', 'company_replay_routine_aggregate')
           AND language.lanname = 'plpgsql'
    LOOP
        definition := pg_get_functiondef(target.oid);
        IF definition LIKE '%company_replay_registry_assert_history(%' THEN
            CONTINUE;
        END IF;
        marker_position := strpos(definition, marker);
        IF marker_position = 0 THEN
            RAISE EXCEPTION 'cannot locate replay BEGIN for %', target.proname;
        END IF;
        replacement := E'\nBEGIN\n    PERFORM public.company_replay_registry_assert_history(p_aggregate_kind, p_company_id, p_aggregate_id);';
        definition := substr(definition, 1, marker_position - 1)
            || replacement
            || substr(definition, marker_position + length(marker));
        EXECUTE definition;
    END LOOP;
END
$$;

COMMENT ON FUNCTION public.company_replay_registry_assert_event(TEXT, TEXT, INTEGER) IS
    'Closed registry/decoder validation for immutable event identity. It never interprets payloads or executes registry text.';
COMMENT ON FUNCTION public.company_replay_registry_assert_history(TEXT, UUID, UUID) IS
    'Validates every event identity in one tenant aggregate before a replay reducer runs.';
