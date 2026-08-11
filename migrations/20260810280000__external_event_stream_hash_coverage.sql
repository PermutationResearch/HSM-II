-- Extend external event-stream head export to every canonical immutable
-- ledger registered by the replay/command-envelope boundaries.  The original
-- anchoring migration intentionally started with the first twelve streams;
-- newer aggregate lanes must be explicitly mapped before an external anchor
-- can claim their history.

ALTER TABLE public.company_event_stream_anchors
    DROP CONSTRAINT IF EXISTS company_event_stream_anchors_kind_chk;

ALTER TABLE public.company_event_stream_anchors
    ADD CONSTRAINT company_event_stream_anchors_kind_chk
    CHECK (aggregate_kind IN (
        'task_state', 'task_metadata', 'goal', 'project', 'agent',
        'memory_entry', 'memory_edge', 'company', 'run',
        'task_run_snapshot', 'run_wait_condition', 'workflow_frame',
        'run_fork', 'run_fork_branch',
        'run_fork_branch_execution_intent', 'active_model',
        'tool_execution', 'automation_job', 'runtime_daemon',
        'trigger_subscription', 'review_annotation', 'dri_assignment',
        'agent_squad', 'agent_squad_member', 'connector_session',
        'routine', 'routine_run', 'hitl_preference', 'context_policy',
        'shared_thread_session', 'agent_channel_membership',
        'task_operational', 'task_context', 'connector_account',
        'connector_oauth_state', 'principal_token', 'delegation'
    ));

CREATE OR REPLACE FUNCTION public.company_export_event_stream_head(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_table TEXT;
    aggregate_column TEXT;
    event_row RECORD;
    expected_version BIGINT := 1;
    event_count BIGINT := 0;
    aggregate_version BIGINT := 0;
    source_event_id UUID;
    head_hash TEXT := repeat('0', 64);
    frame JSONB;
BEGIN
    IF p_company_id IS NULL OR p_aggregate_id IS NULL THEN
        RAISE EXCEPTION 'event-stream head export requires company_id and aggregate_id'
            USING ERRCODE = 'not_null_violation';
    END IF;
    -- Authority streams retain their dedicated SECURITY DEFINER exporter and
    -- signed-tenant assertion. Never let the generic invoker path read the
    -- shared authority ledger directly.
    IF p_aggregate_kind IN ('principal_token', 'delegation') THEN
        RETURN public.company_export_authority_event_stream_head(
            p_company_id, p_aggregate_kind, p_aggregate_id
        );
    END IF;
    IF p_aggregate_kind = 'company'
       AND p_aggregate_id IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'company event-stream aggregate_id must equal company_id'
            USING ERRCODE = 'check_violation';
    END IF;

    CASE p_aggregate_kind
        WHEN 'task_state' THEN
            event_table := 'company_task_state_events';
            aggregate_column := 'task_id';
        WHEN 'task_metadata' THEN
            event_table := 'company_task_metadata_events';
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
        WHEN 'automation_job' THEN
            event_table := 'company_automation_job_events';
            aggregate_column := 'job_id';
        WHEN 'runtime_daemon' THEN
            event_table := 'company_runtime_daemon_events';
            aggregate_column := 'daemon_id';
        WHEN 'trigger_subscription' THEN
            event_table := 'company_trigger_subscription_events';
            aggregate_column := 'subscription_id';
        WHEN 'review_annotation' THEN
            event_table := 'company_review_annotation_events';
            aggregate_column := 'annotation_id';
        WHEN 'dri_assignment' THEN
            event_table := 'company_dri_assignment_events';
            aggregate_column := 'dri_assignment_id';
        WHEN 'agent_squad' THEN
            event_table := 'company_agent_squad_events';
            aggregate_column := 'squad_id';
        WHEN 'agent_squad_member' THEN
            event_table := 'company_agent_squad_member_events';
            aggregate_column := 'squad_member_id';
        WHEN 'connector_session' THEN
            event_table := 'company_connector_session_events';
            aggregate_column := 'session_id';
        WHEN 'routine' THEN
            event_table := 'company_routine_events';
            aggregate_column := 'routine_id';
        WHEN 'routine_run' THEN
            event_table := 'company_routine_run_events';
            aggregate_column := 'routine_run_id';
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
        WHEN 'task_operational' THEN
            event_table := 'company_task_operational_events';
            aggregate_column := 'task_id';
        WHEN 'task_context' THEN
            event_table := 'company_task_context_events';
            aggregate_column := 'task_id';
        WHEN 'connector_account' THEN
            event_table := 'company_connector_account_events';
            aggregate_column := 'account_id';
        WHEN 'connector_oauth_state' THEN
            event_table := 'company_connector_oauth_state_events';
            aggregate_column := 'oauth_state_id';
        ELSE
            RAISE EXCEPTION 'unsupported event-stream aggregate kind %', p_aggregate_kind
                USING ERRCODE = 'check_violation';
    END CASE;

    FOR event_row IN EXECUTE format(
        'SELECT event.id AS event_id,
                event.aggregate_version AS aggregate_version,
                to_jsonb(event) AS event_json
           FROM public.%I AS event
          WHERE event.company_id = $1
            AND event.%I = $2
          ORDER BY event.aggregate_version',
        event_table, aggregate_column
    ) USING p_company_id, p_aggregate_id LOOP
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION
                'event-stream version gap for %/%: expected %, found %',
                p_aggregate_kind, p_aggregate_id,
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        frame := jsonb_build_array(
            'company_os.event_stream_head.v1',
            p_aggregate_kind,
            p_aggregate_id::TEXT,
            head_hash,
            event_row.event_json
        );
        head_hash := encode(sha256(convert_to(frame::TEXT, 'UTF8')), 'hex');
        source_event_id := event_row.event_id;
        aggregate_version := event_row.aggregate_version;
        event_count := event_count + 1;
        expected_version := expected_version + 1;
    END LOOP;

    IF event_count = 0 THEN
        RAISE EXCEPTION 'event-stream history not found for %/%',
            p_aggregate_kind, p_aggregate_id
            USING ERRCODE = 'no_data_found';
    END IF;

    RETURN jsonb_build_object(
        'schema', 'company_os.event_stream_head.v1',
        'company_id', p_company_id,
        'aggregate_kind', p_aggregate_kind,
        'aggregate_id', p_aggregate_id,
        'aggregate_version', aggregate_version,
        'event_count', event_count,
        'source_event_id', source_event_id,
        'head_hash', head_hash
    );
END
$$;

COMMENT ON FUNCTION public.company_export_event_stream_head(UUID, TEXT, UUID) IS
    'Deterministic domain-separated SHA-256 head over every registered canonical immutable event ledger; authority streams are filtered by aggregate kind before export.';
