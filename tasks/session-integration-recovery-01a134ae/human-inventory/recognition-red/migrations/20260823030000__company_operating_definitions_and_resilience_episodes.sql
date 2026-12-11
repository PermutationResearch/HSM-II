-- Company-authored operating regimes and durable organizational dynamics episodes.
--
-- The company row remains the canonical configuration projection. Its existing
-- complete-row event ledger versions these definitions automatically. Episodes
-- are a separate observed-state aggregate: recording one never changes policy,
-- admission, tasks, runs, providers, or recovery execution.

ALTER TABLE public.companies
    ADD COLUMN attractor_definition JSONB,
    ADD COLUMN minimum_viable_operating_set JSONB;

ALTER TABLE public.companies
    ADD CONSTRAINT companies_attractor_definition_shape_chk CHECK (
        attractor_definition IS NULL OR (
            jsonb_typeof(attractor_definition) = 'object'
            AND attractor_definition->>'schema' = 'company_attractor_definition.v1'
            AND COALESCE(attractor_definition->>'definitionId','')
                ~* '^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$'
            AND btrim(COALESCE(attractor_definition->>'name','')) <> ''
            AND btrim(COALESCE(attractor_definition->>'regimeId','')) <> ''
            AND jsonb_typeof(attractor_definition->'desiredConditions') = 'array'
            AND jsonb_array_length(attractor_definition->'desiredConditions') BETWEEN 1 AND 100
            AND jsonb_typeof(attractor_definition->'stabilityCriteria') = 'array'
            AND jsonb_array_length(attractor_definition->'stabilityCriteria') BETWEEN 1 AND 100
        )
    ),
    ADD CONSTRAINT companies_minimum_operating_set_shape_chk CHECK (
        minimum_viable_operating_set IS NULL OR (
            jsonb_typeof(minimum_viable_operating_set) = 'object'
            AND minimum_viable_operating_set->>'schema'
                = 'company_minimum_viable_operating_set.v1'
            AND COALESCE(minimum_viable_operating_set->>'definitionId','')
                ~* '^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$'
            AND btrim(COALESCE(minimum_viable_operating_set->>'name','')) <> ''
            AND jsonb_typeof(minimum_viable_operating_set->'capabilities') = 'array'
            AND jsonb_array_length(minimum_viable_operating_set->'capabilities') BETWEEN 1 AND 100
            AND jsonb_typeof(minimum_viable_operating_set->'recoveryObjectives') = 'array'
            AND jsonb_array_length(minimum_viable_operating_set->'recoveryObjectives') BETWEEN 1 AND 100
        )
    );

COMMENT ON COLUMN public.companies.attractor_definition IS
    'Company-authored desired operating regime. Version identity is the enclosing company configuration event version.';
COMMENT ON COLUMN public.companies.minimum_viable_operating_set IS
    'Company-authored capabilities required for governed operation and their recovery objectives.';

CREATE TABLE public.company_resilience_episodes (
    id UUID PRIMARY KEY,
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    status TEXT NOT NULL,
    aggregate_version BIGINT NOT NULL,
    evidence_as_of TIMESTAMPTZ NOT NULL,
    evidence_snapshot JSONB NOT NULL,
    prior_regime TEXT,
    new_regime TEXT,
    affected_capabilities TEXT[] NOT NULL DEFAULT ARRAY[]::TEXT[],
    attractor_definition_id UUID,
    attractor_configuration_version BIGINT,
    minimum_operating_set_definition_id UUID,
    minimum_operating_set_configuration_version BIGINT,
    details JSONB NOT NULL DEFAULT '{}'::JSONB,
    opened_at TIMESTAMPTZ NOT NULL,
    confirmed_at TIMESTAMPTZ,
    closed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_resilience_episodes_company_id_id_uq UNIQUE(company_id,id),
    CONSTRAINT company_resilience_episodes_kind_chk CHECK (
        kind IN ('overshoot','phase_transition','collapse','recovery')
    ),
    CONSTRAINT company_resilience_episodes_status_chk CHECK (
        status IN ('observed','confirmed','resolved','invalidated')
    ),
    CONSTRAINT company_resilience_episodes_version_chk CHECK (aggregate_version > 0),
    CONSTRAINT company_resilience_episodes_snapshot_chk CHECK (
        jsonb_typeof(evidence_snapshot) = 'object'
        AND evidence_snapshot->>'schema' = 'company_state_snapshot_envelope.v1'
        AND btrim(COALESCE(evidence_snapshot->>'databaseSnapshot','')) <> ''
        AND jsonb_typeof(evidence_snapshot->'sourceStreamHeads') = 'array'
    ),
    CONSTRAINT company_resilience_episodes_details_chk CHECK (jsonb_typeof(details)='object'),
    CONSTRAINT company_resilience_episodes_definition_pair_chk CHECK (
        (attractor_definition_id IS NULL) = (attractor_configuration_version IS NULL)
        AND (minimum_operating_set_definition_id IS NULL)
            = (minimum_operating_set_configuration_version IS NULL)
        AND COALESCE(attractor_configuration_version,1) > 0
        AND COALESCE(minimum_operating_set_configuration_version,1) > 0
    ),
    CONSTRAINT company_resilience_episodes_kind_shape_chk CHECK (
        (kind <> 'phase_transition' OR btrim(COALESCE(new_regime,'')) <> '')
        AND (kind <> 'overshoot' OR (
            btrim(COALESCE(details->>'capacityDimension','')) <> ''
            AND details ? 'used' AND details ? 'limit'
        ))
        AND (kind NOT IN ('collapse','recovery') OR cardinality(affected_capabilities) > 0)
    ),
    CONSTRAINT company_resilience_episodes_timestamps_chk CHECK (
        evidence_as_of <= updated_at
        AND opened_at <= updated_at
        AND (confirmed_at IS NULL OR confirmed_at >= opened_at)
        AND (closed_at IS NULL OR closed_at >= opened_at)
        AND (status = 'observed' OR confirmed_at IS NOT NULL OR status = 'invalidated')
        AND (status NOT IN ('resolved','invalidated') OR closed_at IS NOT NULL)
    )
);

CREATE INDEX company_resilience_episodes_company_status_idx
    ON public.company_resilience_episodes(company_id,status,kind,updated_at DESC);

CREATE TABLE public.company_resilience_episode_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    episode_id UUID NOT NULL,
    aggregate_version BIGINT NOT NULL,
    event_type TEXT NOT NULL,
    schema_version SMALLINT NOT NULL DEFAULT 1,
    from_status TEXT,
    to_status TEXT NOT NULL,
    snapshot JSONB NOT NULL,
    actor TEXT NOT NULL,
    reason TEXT NOT NULL,
    source_revision TEXT,
    causation_id UUID,
    correlation_id UUID,
    idempotency_key TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_resilience_episode_events_episode_fk
        FOREIGN KEY(company_id,episode_id)
        REFERENCES public.company_resilience_episodes(company_id,id)
        DEFERRABLE INITIALLY DEFERRED,
    CONSTRAINT company_resilience_episode_events_version_chk CHECK (aggregate_version > 0),
    CONSTRAINT company_resilience_episode_events_schema_chk CHECK (schema_version = 1),
    CONSTRAINT company_resilience_episode_events_type_chk CHECK (
        event_type IN (
            'episode_observed.v1','episode_confirmed.v1',
            'episode_resolved.v1','episode_invalidated.v1'
        )
    ),
    CONSTRAINT company_resilience_episode_events_status_chk CHECK (
        (from_status IS NULL OR from_status IN ('observed','confirmed','resolved','invalidated'))
        AND to_status IN ('observed','confirmed','resolved','invalidated')
    ),
    CONSTRAINT company_resilience_episode_events_snapshot_chk CHECK (jsonb_typeof(snapshot)='object'),
    CONSTRAINT company_resilience_episode_events_actor_chk CHECK (
        btrim(actor)<>'' AND char_length(actor)<=200
    ),
    CONSTRAINT company_resilience_episode_events_reason_chk CHECK (
        btrim(reason)<>'' AND char_length(reason)<=1024
    ),
    CONSTRAINT company_resilience_episode_events_source_revision_chk CHECK (
        source_revision IS NULL OR char_length(source_revision)<=512
    ),
    CONSTRAINT company_resilience_episode_events_idempotency_chk CHECK (
        btrim(idempotency_key)<>'' AND char_length(idempotency_key)<=512
    ),
    UNIQUE(company_id,episode_id,aggregate_version),
    UNIQUE(company_id,idempotency_key)
);

CREATE INDEX company_resilience_episode_events_replay_idx
    ON public.company_resilience_episode_events(company_id,episode_id,aggregate_version);

CREATE OR REPLACE FUNCTION public.company_resilience_episode_events_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
BEGIN
    IF TG_OP='DELETE'
       AND NOT EXISTS(SELECT 1 FROM public.companies WHERE id=OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_resilience_episode_events is append-only'
        USING ERRCODE='55000';
END;
$$;

CREATE TRIGGER company_resilience_episode_events_append_only
BEFORE UPDATE OR DELETE ON public.company_resilience_episode_events
FOR EACH ROW EXECUTE FUNCTION public.company_resilience_episode_events_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_record_resilience_episode_transition(
    p_company_id UUID,
    p_episode_id UUID,
    p_transition TEXT,
    p_expected_version BIGINT,
    p_kind TEXT,
    p_evidence_as_of TIMESTAMPTZ,
    p_evidence_snapshot JSONB,
    p_prior_regime TEXT,
    p_new_regime TEXT,
    p_affected_capabilities TEXT[],
    p_attractor_definition_id UUID,
    p_attractor_configuration_version BIGINT,
    p_minimum_operating_set_definition_id UUID,
    p_minimum_operating_set_configuration_version BIGINT,
    p_details JSONB,
    p_actor TEXT,
    p_reason TEXT,
    p_idempotency_key TEXT
) RETURNS JSONB
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path=pg_catalog,public
AS $$
DECLARE
    current_episode public.company_resilience_episodes%ROWTYPE;
    existing_event public.company_resilience_episode_events%ROWTYPE;
    next_status TEXT;
    next_version BIGINT;
    event_type TEXT;
    definition_snapshot JSONB;
    transaction_time TIMESTAMPTZ := transaction_timestamp();
BEGIN
    IF public.app_current_company_id() IS DISTINCT FROM p_company_id THEN
        RAISE EXCEPTION 'resilience episode tenant context mismatch'
            USING ERRCODE='42501';
    END IF;
    IF NOT EXISTS(SELECT 1 FROM public.companies WHERE id=p_company_id) THEN
        RAISE EXCEPTION 'resilience episode company not found' USING ERRCODE='02000';
    END IF;
    IF p_evidence_as_of > transaction_time THEN
        RAISE EXCEPTION 'resilience episode evidence cannot come from the future'
            USING ERRCODE='23514';
    END IF;
    IF jsonb_typeof(p_evidence_snapshot) IS DISTINCT FROM 'object'
       OR p_evidence_snapshot->>'schema' IS DISTINCT FROM 'company_state_snapshot_envelope.v1'
       OR btrim(COALESCE(p_evidence_snapshot->>'databaseSnapshot',''))=''
       OR jsonb_typeof(p_evidence_snapshot->'sourceStreamHeads') IS DISTINCT FROM 'array' THEN
        RAISE EXCEPTION 'resilience episode requires a complete snapshot envelope'
            USING ERRCODE='23514';
    END IF;
    IF btrim(COALESCE(p_actor,''))='' OR btrim(COALESCE(p_reason,''))=''
       OR btrim(COALESCE(p_idempotency_key,''))='' THEN
        RAISE EXCEPTION 'actor, reason, and idempotency key are required'
            USING ERRCODE='23514';
    END IF;

    SELECT * INTO existing_event
      FROM public.company_resilience_episode_events
     WHERE company_id=p_company_id AND idempotency_key=p_idempotency_key;
    IF FOUND THEN
        IF existing_event.episode_id IS DISTINCT FROM p_episode_id THEN
            RAISE EXCEPTION 'resilience idempotency key belongs to another episode'
                USING ERRCODE='23505';
        END IF;
        SELECT * INTO current_episode
          FROM public.company_resilience_episodes
         WHERE company_id=p_company_id AND id=p_episode_id;
        RETURN to_jsonb(current_episode) || jsonb_build_object('idempotent',TRUE);
    END IF;

    IF p_attractor_definition_id IS NOT NULL THEN
        SELECT event.snapshot INTO definition_snapshot
          FROM public.company_configuration_events event
         WHERE event.company_id=p_company_id
           AND event.aggregate_version=p_attractor_configuration_version
           AND event.snapshot->'attractor_definition'->>'definitionId'
                =p_attractor_definition_id::TEXT;
        IF definition_snapshot IS NULL THEN
            RAISE EXCEPTION 'attractor definition/version does not belong to company history'
                USING ERRCODE='23503';
        END IF;
    END IF;
    IF p_minimum_operating_set_definition_id IS NOT NULL THEN
        SELECT event.snapshot INTO definition_snapshot
          FROM public.company_configuration_events event
         WHERE event.company_id=p_company_id
           AND event.aggregate_version=p_minimum_operating_set_configuration_version
           AND event.snapshot->'minimum_viable_operating_set'->>'definitionId'
                =p_minimum_operating_set_definition_id::TEXT;
        IF definition_snapshot IS NULL THEN
            RAISE EXCEPTION 'minimum operating set definition/version does not belong to company history'
                USING ERRCODE='23503';
        END IF;
    END IF;

    SELECT * INTO current_episode
      FROM public.company_resilience_episodes
     WHERE company_id=p_company_id AND id=p_episode_id
     FOR UPDATE;

    IF NOT FOUND THEN
        IF p_transition IS DISTINCT FROM 'observe' OR p_expected_version IS DISTINCT FROM 0 THEN
            RAISE EXCEPTION 'new resilience episode must begin with observe at expected version 0'
                USING ERRCODE='40001';
        END IF;
        next_status := 'observed';
        next_version := 1;
        event_type := 'episode_observed.v1';
        IF p_kind NOT IN ('overshoot','phase_transition','collapse','recovery') THEN
            RAISE EXCEPTION 'unsupported resilience episode kind %',p_kind
                USING ERRCODE='23514';
        END IF;
        INSERT INTO public.company_resilience_episodes(
            id,company_id,kind,status,aggregate_version,evidence_as_of,evidence_snapshot,
            prior_regime,new_regime,affected_capabilities,
            attractor_definition_id,attractor_configuration_version,
            minimum_operating_set_definition_id,minimum_operating_set_configuration_version,
            details,opened_at,created_at,updated_at
        ) VALUES (
            p_episode_id,p_company_id,p_kind,next_status,next_version,
            p_evidence_as_of,p_evidence_snapshot,NULLIF(btrim(p_prior_regime),''),
            NULLIF(btrim(p_new_regime),''),COALESCE(p_affected_capabilities,ARRAY[]::TEXT[]),
            p_attractor_definition_id,p_attractor_configuration_version,
            p_minimum_operating_set_definition_id,p_minimum_operating_set_configuration_version,
            COALESCE(p_details,'{}'::JSONB),transaction_time,transaction_time,transaction_time
        ) RETURNING * INTO current_episode;
    ELSE
        IF current_episode.aggregate_version IS DISTINCT FROM p_expected_version THEN
            RAISE EXCEPTION 'resilience episode version conflict: expected %, current %',
                p_expected_version,current_episode.aggregate_version
                USING ERRCODE='40001';
        END IF;
        IF current_episode.kind IS DISTINCT FROM p_kind THEN
            RAISE EXCEPTION 'resilience episode kind is immutable' USING ERRCODE='23514';
        END IF;
        next_status := CASE
            WHEN current_episode.status='observed' AND p_transition='confirm' THEN 'confirmed'
            WHEN current_episode.status='observed' AND p_transition='invalidate' THEN 'invalidated'
            WHEN current_episode.status='confirmed' AND p_transition='resolve' THEN 'resolved'
            WHEN current_episode.status='confirmed' AND p_transition='invalidate' THEN 'invalidated'
            ELSE NULL
        END;
        IF next_status IS NULL THEN
            RAISE EXCEPTION 'invalid resilience transition % from %',
                p_transition,current_episode.status USING ERRCODE='23514';
        END IF;
        IF current_episode.kind='recovery' AND next_status='confirmed' THEN
            IF btrim(COALESCE(p_details->>'collapseEpisodeId',''))=''
               OR NOT EXISTS(
                   SELECT 1 FROM public.company_resilience_episodes collapse_episode
                    WHERE collapse_episode.company_id=p_company_id
                      AND collapse_episode.id=(p_details->>'collapseEpisodeId')::UUID
                      AND collapse_episode.kind='collapse'
                      AND collapse_episode.status='resolved'
               ) THEN
                RAISE EXCEPTION 'confirmed recovery must link a resolved collapse episode'
                    USING ERRCODE='23514';
            END IF;
        END IF;
        next_version := current_episode.aggregate_version+1;
        event_type := CASE next_status
            WHEN 'confirmed' THEN 'episode_confirmed.v1'
            WHEN 'resolved' THEN 'episode_resolved.v1'
            ELSE 'episode_invalidated.v1'
        END;
        UPDATE public.company_resilience_episodes SET
            status=next_status,
            aggregate_version=next_version,
            evidence_as_of=p_evidence_as_of,
            evidence_snapshot=p_evidence_snapshot,
            details=COALESCE(p_details,details),
            confirmed_at=CASE WHEN next_status='confirmed' THEN transaction_time ELSE confirmed_at END,
            closed_at=CASE WHEN next_status IN ('resolved','invalidated') THEN transaction_time ELSE closed_at END,
            updated_at=transaction_time
        WHERE company_id=p_company_id AND id=p_episode_id
        RETURNING * INTO current_episode;
    END IF;

    INSERT INTO public.company_resilience_episode_events(
        company_id,episode_id,aggregate_version,event_type,from_status,to_status,
        snapshot,actor,reason,source_revision,causation_id,correlation_id,idempotency_key
    ) VALUES (
        p_company_id,p_episode_id,next_version,event_type,
        CASE WHEN next_version=1 THEN NULL ELSE
            CASE p_transition WHEN 'confirm' THEN 'observed'
                WHEN 'resolve' THEN 'confirmed'
                WHEN 'invalidate' THEN CASE WHEN next_version=2 THEN 'observed' ELSE 'confirmed' END
                ELSE NULL END
        END,
        next_status,to_jsonb(current_episode),p_actor,p_reason,
        NULLIF(current_setting('hsm.event_source_revision',true),''),
        NULLIF(current_setting('hsm.event_causation_id',true),'')::UUID,
        NULLIF(current_setting('hsm.event_correlation_id',true),'')::UUID,
        p_idempotency_key
    );
    RETURN to_jsonb(current_episode) || jsonb_build_object('idempotent',FALSE);
END;
$$;

ALTER TABLE public.company_resilience_episodes ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_resilience_episodes FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_resilience_episodes
    USING(company_id=public.app_current_company_id())
    WITH CHECK(company_id=public.app_current_company_id());

ALTER TABLE public.company_resilience_episode_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_resilience_episode_events FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_resilience_episode_events
    USING(company_id=public.app_current_company_id())
    WITH CHECK(company_id=public.app_current_company_id());

REVOKE ALL ON public.company_resilience_episodes FROM PUBLIC;
REVOKE ALL ON public.company_resilience_episode_events FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_record_resilience_episode_transition(
    UUID,UUID,TEXT,BIGINT,TEXT,TIMESTAMPTZ,JSONB,TEXT,TEXT,TEXT[],
    UUID,BIGINT,UUID,BIGINT,JSONB,TEXT,TEXT,TEXT
) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON public.company_resilience_episodes,
            public.company_resilience_episode_events TO hsm_company_readonly;
    END IF;
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT ON public.company_resilience_episodes,
            public.company_resilience_episode_events TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_record_resilience_episode_transition(
            UUID,UUID,TEXT,BIGINT,TEXT,TIMESTAMPTZ,JSONB,TEXT,TEXT,TEXT[],
            UUID,BIGINT,UUID,BIGINT,JSONB,TEXT,TEXT,TEXT
        ) TO hsm_company_runtime;
    END IF;
END;
$$;

COMMENT ON TABLE public.company_resilience_episodes IS
    'Current projection of durable organizational overshoot, phase transition, collapse, and recovery episodes. It is evidence, not response authority.';
COMMENT ON TABLE public.company_resilience_episode_events IS
    'Append-only resilience episode transition ledger. Confirmed states require explicit transitions and never arise from missing metrics.';
