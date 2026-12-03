-- Follow-up for request-shape idempotency on resilience episode transitions.
--
-- 20260823030000 was already applied before this hardening existed. Keep that
-- migration immutable and advance the schema here so every installation can
-- verify the same migration checksums.

ALTER TABLE public.company_resilience_episode_events
    ADD COLUMN request_payload JSONB;

-- Existing events predate exact request-shape capture. Preserve them with an
-- explicit legacy marker; a later retry fails closed instead of pretending a
-- differently shaped request is idempotent.
UPDATE public.company_resilience_episode_events
SET request_payload = jsonb_build_object(
    'schema','company_resilience_episode_request_legacy.v1',
    'episodeId',episode_id,
    'aggregateVersion',aggregate_version,
    'eventType',event_type,
    'idempotencyKey',idempotency_key
);

ALTER TABLE public.company_resilience_episode_events
    ALTER COLUMN request_payload SET NOT NULL,
    DROP CONSTRAINT company_resilience_episode_events_snapshot_chk,
    ADD CONSTRAINT company_resilience_episode_events_snapshot_chk CHECK (
        jsonb_typeof(snapshot)='object' AND jsonb_typeof(request_payload)='object'
    );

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
    request_payload JSONB;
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

    request_payload := jsonb_build_object(
        'episodeId',p_episode_id,'transition',p_transition,
        'expectedVersion',p_expected_version,'kind',p_kind,
        'evidenceAsOf',p_evidence_as_of,'evidenceSnapshot',p_evidence_snapshot,
        'priorRegime',p_prior_regime,'newRegime',p_new_regime,
        'affectedCapabilities',COALESCE(to_jsonb(p_affected_capabilities),'[]'::jsonb),
        'attractorDefinitionId',p_attractor_definition_id,
        'attractorConfigurationVersion',p_attractor_configuration_version,
        'minimumOperatingSetDefinitionId',p_minimum_operating_set_definition_id,
        'minimumOperatingSetConfigurationVersion',p_minimum_operating_set_configuration_version,
        'details',COALESCE(p_details,'{}'::jsonb),
        'actor',p_actor,'reason',p_reason
    );

    SELECT * INTO existing_event
      FROM public.company_resilience_episode_events
     WHERE company_id=p_company_id AND idempotency_key=p_idempotency_key;
    IF FOUND THEN
        IF existing_event.episode_id IS DISTINCT FROM p_episode_id
           OR existing_event.request_payload IS DISTINCT FROM request_payload THEN
            RAISE EXCEPTION 'resilience idempotency key belongs to another request'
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
        snapshot,actor,reason,source_revision,causation_id,correlation_id,idempotency_key,
        request_payload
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
        p_idempotency_key,request_payload
    );
    RETURN to_jsonb(current_episode) || jsonb_build_object('idempotent',FALSE);
END;
$$;
