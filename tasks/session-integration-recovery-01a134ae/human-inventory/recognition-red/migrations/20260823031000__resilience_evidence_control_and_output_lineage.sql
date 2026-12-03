-- Durable organizational-dynamics evidence and a record-only resilience-control lifecycle.
-- Nothing in this migration grants execution authority or mutates admission/runtime policy.

CREATE TABLE public.company_provider_observation_snapshots (
    snapshot_id UUID NOT NULL,
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    evidence_as_of TIMESTAMPTZ NOT NULL,
    expected_provider_count INTEGER NOT NULL,
    source TEXT NOT NULL,
    actor TEXT NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    idempotency_key TEXT NOT NULL,
    request_payload JSONB NOT NULL,
    PRIMARY KEY(company_id,snapshot_id),
    UNIQUE(company_id,snapshot_id,evidence_as_of),
    UNIQUE(company_id,idempotency_key),
    CONSTRAINT company_provider_observation_snapshots_count_chk
        CHECK (expected_provider_count>0 AND expected_provider_count<=100),
    CONSTRAINT company_provider_observation_snapshots_text_chk CHECK (
        source=btrim(source) AND source<>'' AND actor=btrim(actor) AND actor<>''
        AND idempotency_key=btrim(idempotency_key) AND idempotency_key<>''
    ),
    CONSTRAINT company_provider_observation_snapshots_time_chk
        CHECK (evidence_as_of<=recorded_at),
    CONSTRAINT company_provider_observation_snapshots_request_chk
        CHECK (jsonb_typeof(request_payload)='object')
);

CREATE TABLE public.company_provider_observations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    snapshot_id UUID NOT NULL,
    provider_key TEXT NOT NULL,
    health TEXT NOT NULL,
    quota JSONB,
    source TEXT NOT NULL,
    details JSONB NOT NULL DEFAULT '{}'::jsonb,
    evidence_as_of TIMESTAMPTZ NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    actor TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    CONSTRAINT company_provider_observations_snapshot_fk
        FOREIGN KEY(company_id,snapshot_id,evidence_as_of)
        REFERENCES public.company_provider_observation_snapshots(
            company_id,snapshot_id,evidence_as_of
        ) ON DELETE RESTRICT,
    CONSTRAINT company_provider_observations_health_chk
        CHECK (health IN ('healthy','stressed','degraded','unavailable','unknown')),
    CONSTRAINT company_provider_observations_text_chk CHECK (
        provider_key=btrim(provider_key) AND provider_key<>'' AND char_length(provider_key)<=200
        AND source=btrim(source) AND source<>'' AND char_length(source)<=500
        AND actor=btrim(actor) AND actor<>'' AND char_length(actor)<=500
        AND idempotency_key=btrim(idempotency_key) AND idempotency_key<>''
        AND char_length(idempotency_key)<=500
    ),
    CONSTRAINT company_provider_observations_shape_chk CHECK (
        (quota IS NULL OR jsonb_typeof(quota)='object')
        AND jsonb_typeof(details)='object'
    ),
    CONSTRAINT company_provider_observations_time_chk
        CHECK (evidence_as_of<=recorded_at),
    UNIQUE(company_id,snapshot_id,provider_key),
    UNIQUE(company_id,idempotency_key)
);

CREATE INDEX company_provider_observations_snapshot_idx
    ON public.company_provider_observations(company_id,snapshot_id,evidence_as_of DESC);

CREATE TABLE public.company_threshold_crossing_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    snapshot_id UUID NOT NULL,
    threshold_owner TEXT NOT NULL,
    threshold_key TEXT NOT NULL,
    threshold_version TEXT NOT NULL,
    metric TEXT NOT NULL,
    boundary_semantics JSONB NOT NULL,
    observed_value DOUBLE PRECISION NOT NULL,
    boundary_value DOUBLE PRECISION NOT NULL,
    crossing TEXT NOT NULL,
    affected_transition TEXT NOT NULL,
    failure_behavior TEXT NOT NULL,
    source TEXT NOT NULL,
    evidence_as_of TIMESTAMPTZ NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    actor TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    request_payload JSONB NOT NULL,
    CONSTRAINT company_threshold_crossings_crossing_chk
        CHECK (crossing IN ('crossed_up','crossed_down','entered','exited')),
    CONSTRAINT company_threshold_crossings_failure_chk
        CHECK (failure_behavior IN ('fail_open','fail_closed','advisory')),
    CONSTRAINT company_threshold_crossings_shape_chk
        CHECK (jsonb_typeof(boundary_semantics)='object'),
    CONSTRAINT company_threshold_crossings_finite_chk CHECK (
        observed_value NOT IN ('Infinity'::float8,'-Infinity'::float8,'NaN'::float8)
        AND boundary_value NOT IN ('Infinity'::float8,'-Infinity'::float8,'NaN'::float8)
    ),
    CONSTRAINT company_threshold_crossings_text_chk CHECK (
        threshold_owner=btrim(threshold_owner) AND threshold_owner<>''
        AND threshold_key=btrim(threshold_key) AND threshold_key<>''
        AND threshold_version=btrim(threshold_version) AND threshold_version<>''
        AND metric=btrim(metric) AND metric<>''
        AND affected_transition=btrim(affected_transition) AND affected_transition<>''
        AND source=btrim(source) AND source<>''
        AND actor=btrim(actor) AND actor<>''
        AND idempotency_key=btrim(idempotency_key) AND idempotency_key<>''
    ),
    CONSTRAINT company_threshold_crossings_time_chk CHECK (evidence_as_of<=recorded_at),
    CONSTRAINT company_threshold_crossings_request_chk CHECK (jsonb_typeof(request_payload)='object'),
    UNIQUE(company_id,idempotency_key)
);

CREATE INDEX company_threshold_crossings_history_idx
    ON public.company_threshold_crossing_events(
        company_id,threshold_owner,threshold_key,evidence_as_of DESC,recorded_at DESC
    );

CREATE TABLE public.company_resilience_response_proposals (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    status TEXT NOT NULL DEFAULT 'proposed',
    aggregate_version BIGINT NOT NULL DEFAULT 1,
    source_snapshot_id UUID NOT NULL,
    source_evidence_as_of TIMESTAMPTZ NOT NULL,
    title TEXT NOT NULL,
    rationale TEXT NOT NULL,
    expected_effect JSONB NOT NULL,
    rollback_criterion JSONB NOT NULL,
    observation_window JSONB NOT NULL,
    bounded_actions JSONB NOT NULL,
    execution_mode TEXT NOT NULL DEFAULT 'record_only',
    proposed_by TEXT NOT NULL,
    verified_by TEXT,
    decided_by TEXT,
    activated_by TEXT,
    proposed_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    verified_at TIMESTAMPTZ,
    decided_at TIMESTAMPTZ,
    activated_at TIMESTAMPTZ,
    measured_at TIMESTAMPTZ,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    idempotency_key TEXT NOT NULL,
    request_payload JSONB NOT NULL,
    CONSTRAINT company_resilience_response_status_chk CHECK (
        status IN ('proposed','verified','approved','rejected','active','measured','closed')
    ),
    CONSTRAINT company_resilience_response_version_chk CHECK (aggregate_version>0),
    CONSTRAINT company_resilience_response_record_only_chk CHECK (execution_mode='record_only'),
    CONSTRAINT company_resilience_response_shape_chk CHECK (
        jsonb_typeof(expected_effect)='object'
        AND jsonb_typeof(rollback_criterion)='object'
        AND jsonb_typeof(observation_window)='object'
        AND jsonb_typeof(bounded_actions)='array'
        AND jsonb_array_length(bounded_actions)>0
        AND bounded_actions <@ '["notify_operator","request_human_review","recommend_admission_pause","recommend_budget_hold","recommend_provider_failover"]'::jsonb
    ),
    CONSTRAINT company_resilience_response_text_chk CHECK (
        title=btrim(title) AND title<>'' AND char_length(title)<=500
        AND rationale=btrim(rationale) AND rationale<>''
        AND proposed_by=btrim(proposed_by) AND proposed_by<>''
        AND idempotency_key=btrim(idempotency_key) AND idempotency_key<>''
    ),
    CONSTRAINT company_resilience_response_evidence_time_chk
        CHECK (source_evidence_as_of<=proposed_at),
    CONSTRAINT company_resilience_response_request_chk
        CHECK (jsonb_typeof(request_payload)='object'),
    CONSTRAINT company_resilience_response_independence_chk CHECK (
        (verified_by IS NULL OR verified_by<>proposed_by)
        AND (decided_by IS NULL OR decided_by<>proposed_by)
    ),
    CONSTRAINT company_resilience_response_state_shape_chk CHECK (
        (status='proposed' AND verified_by IS NULL AND decided_by IS NULL AND activated_by IS NULL)
        OR (status='verified' AND verified_by IS NOT NULL AND decided_by IS NULL AND activated_by IS NULL)
        OR (status IN ('approved','rejected') AND verified_by IS NOT NULL AND decided_by IS NOT NULL AND activated_by IS NULL)
        OR (status IN ('active','measured','closed') AND verified_by IS NOT NULL AND decided_by IS NOT NULL AND activated_by IS NOT NULL)
    ),
    UNIQUE(company_id,idempotency_key),
    UNIQUE(company_id,id)
);

CREATE INDEX company_resilience_response_status_idx
    ON public.company_resilience_response_proposals(company_id,status,updated_at DESC);

CREATE TABLE public.company_resilience_response_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    proposal_id UUID NOT NULL,
    aggregate_version BIGINT NOT NULL,
    event_type TEXT NOT NULL,
    from_status TEXT,
    to_status TEXT NOT NULL,
    actor TEXT NOT NULL,
    reason TEXT NOT NULL,
    payload JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    idempotency_key TEXT NOT NULL,
    request_payload JSONB NOT NULL,
    CONSTRAINT company_resilience_response_event_fk
        FOREIGN KEY(company_id,proposal_id)
        REFERENCES public.company_resilience_response_proposals(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_resilience_response_event_version_chk CHECK (aggregate_version>0),
    CONSTRAINT company_resilience_response_event_type_chk CHECK (
        event_type IN ('proposed','verified','approved','rejected','activated','measured','closed')
    ),
    CONSTRAINT company_resilience_response_event_shape_chk CHECK (
        jsonb_typeof(payload)='object' AND jsonb_typeof(request_payload)='object'
    ),
    CONSTRAINT company_resilience_response_event_text_chk CHECK (
        actor=btrim(actor) AND actor<>'' AND reason=btrim(reason) AND reason<>''
        AND idempotency_key=btrim(idempotency_key) AND idempotency_key<>''
    ),
    UNIQUE(company_id,proposal_id,aggregate_version),
    UNIQUE(company_id,idempotency_key)
);

CREATE INDEX company_resilience_response_events_replay_idx
    ON public.company_resilience_response_events(company_id,proposal_id,aggregate_version);

CREATE TABLE public.company_resilience_control_measurements (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    proposal_id UUID NOT NULL,
    snapshot_id UUID NOT NULL,
    evidence_as_of TIMESTAMPTZ NOT NULL,
    measures JSONB NOT NULL,
    rollback_criterion_met BOOLEAN NOT NULL,
    conclusion TEXT NOT NULL,
    actor TEXT NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    idempotency_key TEXT NOT NULL,
    CONSTRAINT company_resilience_control_measurement_fk
        FOREIGN KEY(company_id,proposal_id)
        REFERENCES public.company_resilience_response_proposals(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_resilience_control_measurement_shape_chk
        CHECK (jsonb_typeof(measures)='object'),
    CONSTRAINT company_resilience_control_measurement_text_chk CHECK (
        conclusion=btrim(conclusion) AND conclusion<>''
        AND actor=btrim(actor) AND actor<>''
        AND idempotency_key=btrim(idempotency_key) AND idempotency_key<>''
    ),
    CONSTRAINT company_resilience_control_measurement_time_chk CHECK (evidence_as_of<=recorded_at),
    UNIQUE(company_id,idempotency_key)
);

CREATE TABLE public.company_output_attributions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    output_kind TEXT NOT NULL,
    output_ref TEXT NOT NULL,
    task_id UUID,
    run_id UUID,
    evidence_as_of TIMESTAMPTZ NOT NULL,
    evidence JSONB NOT NULL,
    actor TEXT NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT transaction_timestamp(),
    idempotency_key TEXT NOT NULL,
    request_payload JSONB NOT NULL,
    CONSTRAINT company_output_attributions_task_fk
        FOREIGN KEY(company_id,task_id) REFERENCES public.tasks(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_output_attributions_run_fk
        FOREIGN KEY(company_id,run_id) REFERENCES public.agent_runs_stored(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_output_attributions_shape_chk CHECK (
        jsonb_typeof(evidence)='object' AND jsonb_typeof(request_payload)='object'
        AND (task_id IS NOT NULL OR run_id IS NOT NULL)
    ),
    CONSTRAINT company_output_attributions_text_chk CHECK (
        output_kind=btrim(output_kind) AND output_kind<>''
        AND output_ref=btrim(output_ref) AND output_ref<>''
        AND actor=btrim(actor) AND actor<>''
        AND idempotency_key=btrim(idempotency_key) AND idempotency_key<>''
    ),
    CONSTRAINT company_output_attributions_time_chk CHECK (evidence_as_of<=recorded_at),
    UNIQUE(company_id,output_kind,output_ref),
    UNIQUE(company_id,idempotency_key),
    UNIQUE(company_id,id)
);

CREATE TABLE public.company_output_resource_attributions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    output_attribution_id UUID NOT NULL,
    resource_kind TEXT NOT NULL,
    resource_ref TEXT NOT NULL,
    quantity DOUBLE PRECISION,
    unit TEXT,
    evidence_ref TEXT NOT NULL,
    details JSONB NOT NULL DEFAULT '{}'::jsonb,
    CONSTRAINT company_output_resource_attribution_fk
        FOREIGN KEY(company_id,output_attribution_id)
        REFERENCES public.company_output_attributions(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_output_resource_attribution_kind_chk CHECK (
        resource_kind IN ('agent','tool','provider','model','skill','human','memory','money','time','quota')
    ),
    CONSTRAINT company_output_resource_attribution_quantity_chk CHECK (
        quantity IS NULL OR (
            quantity>=0 AND quantity NOT IN ('Infinity'::float8,'-Infinity'::float8,'NaN'::float8)
        )
    ),
    CONSTRAINT company_output_resource_attribution_shape_chk CHECK (
        jsonb_typeof(details)='object' AND (quantity IS NULL)=(unit IS NULL)
    ),
    CONSTRAINT company_output_resource_attribution_text_chk CHECK (
        resource_ref=btrim(resource_ref) AND resource_ref<>''
        AND evidence_ref=btrim(evidence_ref) AND evidence_ref<>''
        AND (unit IS NULL OR (unit=btrim(unit) AND unit<>''))
    ),
    UNIQUE(company_id,output_attribution_id,resource_kind,resource_ref,evidence_ref)
);

CREATE TABLE public.company_output_value_attributions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    output_attribution_id UUID NOT NULL,
    value_event_id UUID NOT NULL,
    attribution_note TEXT NOT NULL,
    CONSTRAINT company_output_value_attribution_output_fk
        FOREIGN KEY(company_id,output_attribution_id)
        REFERENCES public.company_output_attributions(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_output_value_attribution_value_fk
        FOREIGN KEY(company_id,value_event_id)
        REFERENCES public.company_workflow_value_events(company_id,id) ON DELETE RESTRICT,
    CONSTRAINT company_output_value_attribution_note_chk
        CHECK (attribution_note=btrim(attribution_note) AND attribution_note<>''),
    UNIQUE(company_id,output_attribution_id,value_event_id)
);

CREATE OR REPLACE FUNCTION public.company_resilience_append_only_guard()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION '% is append-only',TG_TABLE_NAME USING ERRCODE='55000';
END;
$$;

DO $$
DECLARE table_name TEXT;
BEGIN
    FOREACH table_name IN ARRAY ARRAY[
        'company_provider_observation_snapshots',
        'company_provider_observations',
        'company_threshold_crossing_events',
        'company_resilience_response_events',
        'company_resilience_control_measurements',
        'company_output_attributions',
        'company_output_resource_attributions',
        'company_output_value_attributions'
    ] LOOP
        EXECUTE format(
            'CREATE TRIGGER %I_append_only BEFORE UPDATE OR DELETE ON public.%I '
            'FOR EACH ROW EXECUTE FUNCTION public.company_resilience_append_only_guard()',
            table_name,table_name
        );
    END LOOP;
END;
$$;

CREATE OR REPLACE FUNCTION public.company_resilience_response_transition_guard()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF TG_OP='INSERT' THEN
        IF NEW.status<>'proposed' OR NEW.aggregate_version<>1 THEN
            RAISE EXCEPTION 'new resilience response must begin proposed at version 1'
                USING ERRCODE='23514';
        END IF;
        RETURN NEW;
    END IF;
    IF NEW.company_id<>OLD.company_id OR NEW.id<>OLD.id
       OR NEW.proposed_by<>OLD.proposed_by OR NEW.source_snapshot_id<>OLD.source_snapshot_id
       OR NEW.source_evidence_as_of<>OLD.source_evidence_as_of OR NEW.title<>OLD.title
       OR NEW.rationale<>OLD.rationale OR NEW.expected_effect<>OLD.expected_effect
       OR NEW.rollback_criterion<>OLD.rollback_criterion
       OR NEW.observation_window<>OLD.observation_window
       OR NEW.execution_mode<>OLD.execution_mode OR NEW.bounded_actions<>OLD.bounded_actions
       OR NEW.idempotency_key<>OLD.idempotency_key
       OR NEW.request_payload<>OLD.request_payload THEN
        RAISE EXCEPTION 'immutable resilience response identity changed' USING ERRCODE='23514';
    END IF;
    IF NEW.aggregate_version<>OLD.aggregate_version+1 THEN
        RAISE EXCEPTION 'resilience response version must advance exactly once' USING ERRCODE='40001';
    END IF;
    IF NOT (
        (OLD.status='proposed' AND NEW.status IN ('verified','rejected'))
        OR (OLD.status='verified' AND NEW.status IN ('approved','rejected'))
        OR (OLD.status='approved' AND NEW.status='active')
        OR (OLD.status='active' AND NEW.status IN ('measured','closed'))
        OR (OLD.status='measured' AND NEW.status='closed')
    ) THEN
        RAISE EXCEPTION 'invalid resilience response transition % from %',NEW.status,OLD.status
            USING ERRCODE='23514';
    END IF;
    IF NEW.verified_by IS NOT NULL AND NEW.verified_by=NEW.proposed_by THEN
        RAISE EXCEPTION 'resilience response verification must be independent'
            USING ERRCODE='42501';
    END IF;
    IF NEW.status='measured' AND NOT EXISTS(
        SELECT 1 FROM public.company_resilience_control_measurements measurement
        WHERE measurement.company_id=NEW.company_id AND measurement.proposal_id=NEW.id
    ) THEN
        RAISE EXCEPTION 'measured resilience response requires a durable control measurement'
            USING ERRCODE='23514';
    END IF;
    NEW.updated_at:=transaction_timestamp();
    RETURN NEW;
END;
$$;

CREATE TRIGGER company_resilience_response_transition
BEFORE INSERT OR UPDATE ON public.company_resilience_response_proposals
FOR EACH ROW EXECUTE FUNCTION public.company_resilience_response_transition_guard();

DO $$
DECLARE table_name TEXT;
BEGIN
    FOREACH table_name IN ARRAY ARRAY[
        'company_provider_observation_snapshots','company_provider_observations',
        'company_threshold_crossing_events',
        'company_resilience_response_proposals','company_resilience_response_events',
        'company_resilience_control_measurements','company_output_attributions',
        'company_output_resource_attributions','company_output_value_attributions'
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
        IF to_regrole('hsm_company_runtime') IS NOT NULL THEN
            EXECUTE format('GRANT SELECT,INSERT ON public.%I TO hsm_company_runtime',table_name);
        END IF;
    END LOOP;
END;
$$;

DO $$
BEGIN
    IF to_regrole('hsm_company_runtime') IS NOT NULL THEN
        GRANT UPDATE ON public.company_resilience_response_proposals TO hsm_company_runtime;
    END IF;
END;
$$;

COMMENT ON TABLE public.company_provider_observations IS
    'Append-only provider health/quota evidence. snapshot_id plus evidence_as_of makes a provider set time-coherent.';
COMMENT ON TABLE public.company_threshold_crossing_events IS
    'Complete append-only crossing history projected from thresholds whose authority remains with threshold_owner.';
COMMENT ON TABLE public.company_resilience_response_proposals IS
    'Independently reviewed resilience-response lifecycle. execution_mode is permanently record_only.';
COMMENT ON TABLE public.company_output_attributions IS
    'Per-output lineage header; normalized resource/value links attribute conversion without copying source ledgers.';
