-- Independently approved, evidence-only overshoot detectors.
--
-- A detector may evaluate named resilience metrics and append an `observed`
-- overshoot episode after a persistence window. It cannot confirm an episode
-- or mutate admission, budgets, routing, tasks, runs, grants, RuntimePolicy,
-- connectors, or recovery execution.

CREATE TABLE public.company_overshoot_detector_policies (
    id UUID PRIMARY KEY,
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    detector_key TEXT NOT NULL,
    version BIGINT NOT NULL,
    name TEXT NOT NULL,
    approval_request_id UUID NOT NULL,
    affected_capacity_dimensions TEXT[] NOT NULL,
    conditions JSONB NOT NULL,
    persistence_seconds BIGINT NOT NULL,
    sample_interval_seconds BIGINT NOT NULL,
    freshness_seconds BIGINT NOT NULL,
    cooldown_seconds BIGINT NOT NULL,
    max_open_episodes INTEGER NOT NULL,
    missing_evidence_behavior TEXT NOT NULL,
    resolution_conditions JSONB NOT NULL,
    effective_at TIMESTAMPTZ NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    registered_by TEXT NOT NULL,
    registered_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    idempotency_key TEXT NOT NULL,
    request_payload JSONB NOT NULL,
    CONSTRAINT company_overshoot_detector_policy_approval_fk
        FOREIGN KEY(company_id,approval_request_id)
        REFERENCES public.company_approval_requests(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_overshoot_detector_policy_version_chk CHECK (version>0),
    CONSTRAINT company_overshoot_detector_policy_dimensions_chk CHECK (
        cardinality(affected_capacity_dimensions) BETWEEN 1 AND 8
        AND array_position(affected_capacity_dimensions,'') IS NULL
    ),
    CONSTRAINT company_overshoot_detector_policy_conditions_chk CHECK (
        jsonb_typeof(conditions)='array'
        AND jsonb_array_length(conditions) BETWEEN 1 AND 10
        AND jsonb_typeof(resolution_conditions)='array'
        AND jsonb_array_length(resolution_conditions) BETWEEN 1 AND 10
    ),
    CONSTRAINT company_overshoot_detector_policy_timing_chk CHECK (
        sample_interval_seconds BETWEEN 15 AND 86400
        AND persistence_seconds BETWEEN sample_interval_seconds AND 2592000
        AND freshness_seconds BETWEEN sample_interval_seconds AND 604800
        AND cooldown_seconds BETWEEN sample_interval_seconds AND 7776000
        AND expires_at>effective_at
        AND expires_at<=GREATEST(effective_at,registered_at)+interval '1 year'
    ),
    CONSTRAINT company_overshoot_detector_policy_open_limit_chk
        CHECK (max_open_episodes BETWEEN 1 AND 10),
    CONSTRAINT company_overshoot_detector_policy_missing_chk
        CHECK (missing_evidence_behavior='do_not_open'),
    CONSTRAINT company_overshoot_detector_policy_text_chk CHECK (
        detector_key=btrim(detector_key) AND detector_key<>'' AND char_length(detector_key)<=200
        AND name=btrim(name) AND name<>'' AND char_length(name)<=500
        AND registered_by=btrim(registered_by) AND registered_by<>''
        AND idempotency_key=btrim(idempotency_key) AND idempotency_key<>''
        AND jsonb_typeof(request_payload)='object'
    ),
    UNIQUE(company_id,detector_key,version),
    UNIQUE(company_id,approval_request_id),
    UNIQUE(company_id,idempotency_key),
    UNIQUE(company_id,id),
    UNIQUE(company_id,id,version)
);

CREATE INDEX company_overshoot_detector_policy_effective_idx
    ON public.company_overshoot_detector_policies(
        company_id,effective_at DESC,detector_key,version DESC
    );

CREATE OR REPLACE FUNCTION public.company_overshoot_detector_policy_guard()
RETURNS trigger
LANGUAGE plpgsql
AS $$
DECLARE
    approval public.company_approval_requests%ROWTYPE;
    prior_version BIGINT;
    condition JSONB;
    expected_source TEXT;
BEGIN
    IF TG_OP<>'INSERT' THEN
        RAISE EXCEPTION 'company overshoot detector policies are append-only'
            USING ERRCODE='55000';
    END IF;
    IF cardinality(NEW.affected_capacity_dimensions)<>(
        SELECT count(DISTINCT dimension)
          FROM unnest(NEW.affected_capacity_dimensions) dimension
    ) THEN
        RAISE EXCEPTION 'overshoot detector capacity dimensions must be unique'
            USING ERRCODE='23514';
    END IF;
    IF jsonb_array_length(NEW.conditions)<>(
        SELECT count(DISTINCT item->>'id') FROM jsonb_array_elements(NEW.conditions) item
    ) OR jsonb_array_length(NEW.resolution_conditions)<>(
        SELECT count(DISTINCT item->>'id') FROM jsonb_array_elements(NEW.resolution_conditions) item
    ) THEN
        RAISE EXCEPTION 'overshoot detector condition ids must be unique within each condition set'
            USING ERRCODE='23514';
    END IF;
    FOR condition IN
        SELECT item FROM jsonb_array_elements(NEW.conditions || NEW.resolution_conditions) item
    LOOP
        expected_source := CASE condition->>'metric'
            WHEN 'capacity.budget_utilization' THEN 'company_capacity_vector'
            WHEN 'capacity.execution_utilization' THEN 'company_capacity_vector'
            WHEN 'feedback.blocking_7d_count' THEN 'company_feedback_evidence'
            WHEN 'feedback.pending_policy_proposals' THEN 'company_feedback_evidence'
            WHEN 'memory.bytes' THEN 'company_memory_entries'
            WHEN 'memory.bytes_added_7d' THEN 'company_memory_entries'
            WHEN 'memory.entries' THEN 'company_memory_entries'
            WHEN 'memory.entries_added_7d' THEN 'company_memory_entries'
            WHEN 'projection.drifted_aggregate_count' THEN 'company_projection_drift'
            WHEN 'provider.health_score' THEN 'company_provider_observation_snapshots'
            WHEN 'quality.minimum_threshold_distance' THEN 'company_threshold_registry'
            WHEN 'review.backlog_count' THEN 'company_tasks'
            WHEN 'review.oldest_age_hours' THEN 'company_tasks'
            WHEN 'run.failed_24h_count' THEN 'company_run_lifecycle_events'
            WHEN 'run.terminal_7d_count' THEN 'company_run_lifecycle_events'
            WHEN 'skill.active_agent_count' THEN 'company_agents'
            WHEN 'skill.declared_agent_count' THEN 'company_agents'
            WHEN 'task.blocked_count' THEN 'company_tasks'
            WHEN 'task.dependency_blocked_count' THEN 'company_tasks'
            WHEN 'task.oldest_open_age_hours' THEN 'company_tasks'
            WHEN 'task.open_count' THEN 'company_tasks'
            ELSE NULL
        END;
        IF jsonb_typeof(condition) IS DISTINCT FROM 'object'
           OR btrim(COALESCE(condition->>'id',''))=''
           OR COALESCE(condition->>'operator','') NOT IN ('gte','lte')
           OR jsonb_typeof(condition->'boundary') IS DISTINCT FROM 'number'
           OR expected_source IS NULL
           OR condition->>'evidenceSource' IS DISTINCT FROM expected_source THEN
            RAISE EXCEPTION 'overshoot detector conditions require unique ids, catalog metrics, canonical sources, gte/lte operators, and numeric boundaries'
                USING ERRCODE='23514';
        END IF;
    END LOOP;
    SELECT * INTO approval
      FROM public.company_approval_requests request
     WHERE request.company_id=NEW.company_id
       AND request.id=NEW.approval_request_id
     FOR SHARE;
    IF NOT FOUND OR approval.status<>'approved'
       OR approval.risk_domain<>'resilience'
       OR approval.action_type<>'activate_overshoot_detector_policy'
       OR approval.subject_type<>'company'
       OR approval.subject_id<>NEW.company_id::text
       OR approval.decided_by IS NULL
       OR approval.requested_by IS NULL
       OR approval.decided_by=approval.requested_by
       OR approval.decided_at IS NULL
       OR (approval.expires_at IS NOT NULL AND approval.expires_at<=transaction_timestamp()) THEN
        RAISE EXCEPTION 'overshoot detector policy requires an active independent approval'
            USING ERRCODE='42501';
    END IF;
    IF approval.request_payload->>'schema'
            IS DISTINCT FROM 'company_overshoot_detector_policy_approval.v1'
       OR approval.request_payload->>'policyId' IS DISTINCT FROM NEW.id::text
       OR approval.request_payload->>'detectorKey' IS DISTINCT FROM NEW.detector_key
       OR (approval.request_payload->>'version')::bigint IS DISTINCT FROM NEW.version
       OR approval.request_payload->>'name' IS DISTINCT FROM NEW.name
       OR approval.request_payload->'affectedCapacityDimensions'
            IS DISTINCT FROM to_jsonb(NEW.affected_capacity_dimensions)
       OR approval.request_payload->'conditions' IS DISTINCT FROM NEW.conditions
       OR (approval.request_payload->>'persistenceSeconds')::bigint
            IS DISTINCT FROM NEW.persistence_seconds
       OR (approval.request_payload->>'sampleIntervalSeconds')::bigint
            IS DISTINCT FROM NEW.sample_interval_seconds
       OR (approval.request_payload->>'freshnessSeconds')::bigint
            IS DISTINCT FROM NEW.freshness_seconds
       OR (approval.request_payload->>'cooldownSeconds')::bigint
            IS DISTINCT FROM NEW.cooldown_seconds
       OR (approval.request_payload->>'maxOpenEpisodes')::integer
            IS DISTINCT FROM NEW.max_open_episodes
       OR approval.request_payload->>'missingEvidenceBehavior'
            IS DISTINCT FROM NEW.missing_evidence_behavior
       OR approval.request_payload->'resolutionConditions'
            IS DISTINCT FROM NEW.resolution_conditions
       OR (approval.request_payload->>'effectiveAt')::timestamptz
            IS DISTINCT FROM NEW.effective_at
       OR (approval.request_payload->>'expiresAt')::timestamptz
            IS DISTINCT FROM NEW.expires_at THEN
        RAISE EXCEPTION 'approval payload does not bind the exact overshoot detector policy'
            USING ERRCODE='23514';
    END IF;
    SELECT max(policy.version) INTO prior_version
      FROM public.company_overshoot_detector_policies policy
     WHERE policy.company_id=NEW.company_id
       AND policy.detector_key=NEW.detector_key;
    IF NEW.version<>COALESCE(prior_version,0)+1 THEN
        RAISE EXCEPTION 'overshoot detector policy version must advance exactly once'
            USING ERRCODE='40001';
    END IF;
    IF NEW.effective_at<approval.decided_at THEN
        RAISE EXCEPTION 'overshoot detector policy cannot predate its approval'
            USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER company_overshoot_detector_policy_append_only
BEFORE INSERT OR UPDATE OR DELETE ON public.company_overshoot_detector_policies
FOR EACH ROW EXECUTE FUNCTION public.company_overshoot_detector_policy_guard();

-- Mutable supervised projection used only to remember sampled persistence and
-- cooldown. The immutable policy and episode ledgers remain authoritative.
CREATE TABLE public.company_overshoot_detector_state (
    company_id UUID NOT NULL,
    policy_id UUID NOT NULL,
    policy_version BIGINT NOT NULL,
    last_evaluated_at TIMESTAMPTZ NOT NULL,
    last_status TEXT NOT NULL,
    condition_met_since TIMESTAMPTZ,
    last_evidence_snapshot JSONB NOT NULL,
    last_episode_id UUID,
    last_episode_opened_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    PRIMARY KEY(company_id,policy_id,policy_version),
    CONSTRAINT company_overshoot_detector_state_policy_fk
        FOREIGN KEY(company_id,policy_id,policy_version)
        REFERENCES public.company_overshoot_detector_policies(company_id,id,version)
        ON DELETE CASCADE,
    CONSTRAINT company_overshoot_detector_state_episode_fk
        FOREIGN KEY(company_id,last_episode_id)
        REFERENCES public.company_resilience_episodes(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_overshoot_detector_state_status_chk
        CHECK (last_status IN ('condition_met','clear','incomplete')),
    CONSTRAINT company_overshoot_detector_state_shape_chk CHECK (
        jsonb_typeof(last_evidence_snapshot)='object'
        AND last_evidence_snapshot->>'schema'='company_overshoot_detector_evaluation.v1'
        AND COALESCE((last_evidence_snapshot->>'advisoryOnly')::boolean,false)
        AND NOT COALESCE((last_evidence_snapshot->>'changesExecution')::boolean,true)
        AND NOT COALESCE((last_evidence_snapshot->>'confirmsEpisode')::boolean,true)
    ),
    CONSTRAINT company_overshoot_detector_state_time_chk CHECK (
        condition_met_since IS NULL OR condition_met_since<=last_evaluated_at
    ),
    CONSTRAINT company_overshoot_detector_state_episode_pair_chk CHECK (
        (last_episode_id IS NULL)=(last_episode_opened_at IS NULL)
    )
);

DO $$
DECLARE table_name TEXT;
BEGIN
    FOREACH table_name IN ARRAY ARRAY[
        'company_overshoot_detector_policies',
        'company_overshoot_detector_state'
    ] LOOP
        EXECUTE format('ALTER TABLE public.%I ENABLE ROW LEVEL SECURITY',table_name);
        EXECUTE format('ALTER TABLE public.%I FORCE ROW LEVEL SECURITY',table_name);
        EXECUTE format(
            'CREATE POLICY company_isolation ON public.%I USING '
            '(company_id=public.app_current_company_id()) WITH CHECK '
            '(company_id=public.app_current_company_id())',table_name
        );
        EXECUTE format('REVOKE ALL ON public.%I FROM PUBLIC',table_name);
        IF to_regrole('hsm_company_readonly') IS NOT NULL THEN
            EXECUTE format('GRANT SELECT ON public.%I TO hsm_company_readonly',table_name);
        END IF;
    END LOOP;
    IF to_regrole('hsm_company_runtime') IS NOT NULL THEN
        GRANT SELECT,INSERT ON public.company_overshoot_detector_policies
            TO hsm_company_runtime;
        GRANT SELECT,INSERT,UPDATE ON public.company_overshoot_detector_state
            TO hsm_company_runtime;
    END IF;
END;
$$;

COMMENT ON TABLE public.company_overshoot_detector_policies IS
    'Append-only, independently approved evidence-only overshoot detector definitions. They authorize observation, never intervention or confirmation.';
COMMENT ON TABLE public.company_overshoot_detector_state IS
    'Supervised sampled persistence/cooldown projection for overshoot detection. Immutable policy and episode ledgers remain authoritative.';
