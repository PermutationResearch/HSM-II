-- Make immutable event-schema evolution executable for task-state history.
--
-- v2 deliberately uses a different payload shape for transitions.  The
-- typed v1 columns remain intact for old history; replay resolves the
-- registry row and invokes a closed, reviewed upcaster to normalize v2 into
-- the existing state-machine envelope.  Unknown decoder/upcaster references
-- fail closed instead of becoming arbitrary SQL calls.

ALTER TABLE public.company_task_state_events
    ADD COLUMN event_payload JSONB;

ALTER TABLE public.company_task_state_events
    DROP CONSTRAINT company_task_state_events_schema_chk,
    DROP CONSTRAINT company_task_state_events_kind_chk,
    DROP CONSTRAINT company_task_state_events_shape_chk;

ALTER TABLE public.company_task_state_events
    ADD CONSTRAINT company_task_state_events_schema_chk
        CHECK (schema_version IN (1, 2)),
    ADD CONSTRAINT company_task_state_events_kind_chk
        CHECK (event_type IN (
            'task_state_baseline.v1',
            'task_state_changed.v1',
            'task_deleted.v1',
            'task_state_baseline.v2',
            'task_state_changed.v2',
            'task_deleted.v2'
        )),
    ADD CONSTRAINT company_task_state_events_payload_chk
        CHECK (event_payload IS NULL OR jsonb_typeof(event_payload) = 'object'),
    ADD CONSTRAINT company_task_state_events_shape_chk
        CHECK (
            (event_type = 'task_state_baseline.v1'
                AND schema_version = 1
                AND aggregate_version = 1
                AND from_state IS NULL
                AND to_state IS NOT NULL
                AND event_payload IS NULL)
            OR
            (event_type = 'task_state_changed.v1'
                AND schema_version = 1
                AND aggregate_version > 1
                AND from_state IS NOT NULL
                AND to_state IS NOT NULL
                AND from_state IS DISTINCT FROM to_state
                AND event_payload IS NULL)
            OR
            (event_type = 'task_deleted.v1'
                AND schema_version = 1
                AND aggregate_version > 1
                AND from_state IS NOT NULL
                AND to_state IS NULL
                AND event_payload IS NULL)
            OR
            (event_type = 'task_state_baseline.v2'
                AND schema_version = 2
                AND aggregate_version = 1
                AND from_state IS NULL
                AND to_state IS NULL
                AND event_payload IS NOT NULL
                AND event_payload ? 'state'
                AND jsonb_typeof(event_payload->'state') = 'string'
                AND btrim(event_payload->>'state') <> '')
            OR
            (event_type = 'task_state_changed.v2'
                AND schema_version = 2
                AND aggregate_version > 1
                AND from_state IS NULL
                AND to_state IS NULL
                AND event_payload IS NOT NULL
                AND event_payload ?& ARRAY['previous', 'next']
                AND jsonb_typeof(event_payload->'previous') = 'string'
                AND jsonb_typeof(event_payload->'next') = 'string'
                AND btrim(event_payload->>'previous') <> ''
                AND btrim(event_payload->>'next') <> ''
                AND event_payload->>'previous' IS DISTINCT FROM event_payload->>'next')
            OR
            (event_type = 'task_deleted.v2'
                AND schema_version = 2
                AND aggregate_version > 1
                AND from_state IS NULL
                AND to_state IS NULL
                AND event_payload IS NOT NULL
                AND event_payload ? 'previous'
                AND jsonb_typeof(event_payload->'previous') = 'string'
                AND btrim(event_payload->>'previous') <> ''
                AND (
                    NOT (event_payload ? 'next')
                    OR event_payload->'next' = 'null'::JSONB
                ))
        );

COMMENT ON COLUMN public.company_task_state_events.event_payload IS
    'Schema-specific immutable event body. v2 task-state events use previous/next (or state) and are normalized by the registered replay upcaster.';

CREATE OR REPLACE FUNCTION public.company_upcast_task_state_v2_to_replay(
    p_event JSONB
) RETURNS JSONB
LANGUAGE plpgsql
IMMUTABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_type TEXT := p_event->>'event_type';
    payload JSONB := p_event->'event_payload';
    from_state TEXT;
    to_state TEXT;
    normalized_event_type TEXT;
BEGIN
    IF p_event IS NULL OR jsonb_typeof(p_event) IS DISTINCT FROM 'object' THEN
        RAISE EXCEPTION 'task-state upcaster requires an event object'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_event->>'schema_version' IS DISTINCT FROM '2'
       OR event_type NOT IN (
           'task_state_baseline.v2',
           'task_state_changed.v2',
           'task_deleted.v2'
       ) THEN
        RAISE EXCEPTION 'task-state v2 upcaster received an unsupported event identity'
            USING ERRCODE = 'check_violation';
    END IF;
    IF payload IS NULL OR jsonb_typeof(payload) IS DISTINCT FROM 'object' THEN
        RAISE EXCEPTION 'task-state v2 event payload must be an object'
            USING ERRCODE = 'check_violation';
    END IF;

    IF event_type = 'task_state_baseline.v2' THEN
        IF jsonb_typeof(payload->'state') IS DISTINCT FROM 'string'
           OR btrim(payload->>'state') = '' THEN
            RAISE EXCEPTION 'task-state v2 baseline payload is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        from_state := NULL;
        to_state := payload->>'state';
    ELSIF event_type = 'task_state_changed.v2' THEN
        IF jsonb_typeof(payload->'previous') IS DISTINCT FROM 'string'
           OR jsonb_typeof(payload->'next') IS DISTINCT FROM 'string'
           OR btrim(payload->>'previous') = ''
           OR btrim(payload->>'next') = ''
           OR payload->>'previous' IS NOT DISTINCT FROM payload->>'next' THEN
            RAISE EXCEPTION 'task-state v2 transition payload is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        from_state := payload->>'previous';
        to_state := payload->>'next';
    ELSE
        IF jsonb_typeof(payload->'previous') IS DISTINCT FROM 'string'
           OR btrim(payload->>'previous') = ''
           OR (payload ? 'next' AND payload->'next' <> 'null'::JSONB) THEN
            RAISE EXCEPTION 'task-state v2 deletion payload is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        from_state := payload->>'previous';
        to_state := NULL;
    END IF;

    normalized_event_type := regexp_replace(event_type, E'\.v2$', '.v1');
    RETURN jsonb_build_object(
        'event_type', normalized_event_type,
        'schema_version', 1,
        'from_state', from_state,
        'to_state', to_state,
        'upcasted_from_event_type', event_type,
        'upcasted_from_schema_version', 2,
        'upcaster_ref', 'company_upcast_task_state_v2_to_replay'
    );
END
$$;

-- Compatibility alias for the ref used by the original schema-contract
-- example.  Both names remain closed allowlist entries; neither is dynamic.
CREATE OR REPLACE FUNCTION public.company_upcast_task_state_v1_to_v2(
    p_event JSONB
) RETURNS JSONB
LANGUAGE sql
IMMUTABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
    SELECT public.company_upcast_task_state_v2_to_replay($1)
$$;

CREATE OR REPLACE FUNCTION public.company_event_replay_payload(
    p_aggregate_kind TEXT,
    p_event_type TEXT,
    p_schema_version INTEGER,
    p_event JSONB
) RETURNS JSONB
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    schema_contract RECORD;
BEGIN
    IF p_aggregate_kind IS NULL
       OR p_event_type IS NULL
       OR p_schema_version IS NULL
       OR p_event IS NULL
       OR jsonb_typeof(p_event) IS DISTINCT FROM 'object' THEN
        RAISE EXCEPTION 'event replay requires an aggregate, schema identity, and object payload'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_event->>'event_type' IS DISTINCT FROM p_event_type
       OR p_event->>'schema_version' IS DISTINCT FROM p_schema_version::TEXT THEN
        RAISE EXCEPTION 'event replay payload identity does not match its registry key'
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT schema.*
      INTO schema_contract
      FROM public.company_event_schema_registry AS schema
     WHERE schema.aggregate_kind = p_aggregate_kind
       AND schema.event_type = p_event_type
       AND schema.schema_version = p_schema_version;
    IF NOT FOUND THEN
        RAISE EXCEPTION
            'immutable event schema is not registered: %/% v%',
            p_aggregate_kind, p_event_type, p_schema_version
            USING ERRCODE = 'check_violation';
    END IF;
    IF schema_contract.compatibility_mode = 'breaking' THEN
        RAISE EXCEPTION
            'breaking immutable event schema requires an explicit replay decoder: %/% v%',
            p_aggregate_kind, p_event_type, p_schema_version
            USING ERRCODE = 'feature_not_supported';
    END IF;

    IF p_aggregate_kind = 'task_state'
       AND p_schema_version = 1
       AND schema_contract.compatibility_mode IN ('baseline', 'compatible')
       AND schema_contract.decoder_ref = 'company_replay_task_state' THEN
        RETURN jsonb_build_object(
            'event_type', p_event_type,
            'schema_version', 1,
            'from_state', p_event->'from_state',
            'to_state', p_event->'to_state'
        );
    END IF;

    IF p_aggregate_kind = 'task_state'
       AND p_schema_version = 2
       AND schema_contract.compatibility_mode = 'upcast'
       AND schema_contract.decoder_ref = 'company_replay_task_state_v2' THEN
        CASE schema_contract.upcaster_ref
            WHEN 'company_upcast_task_state_v2_to_replay' THEN
                RETURN public.company_upcast_task_state_v2_to_replay(p_event);
            WHEN 'company_upcast_task_state_v1_to_v2' THEN
                RETURN public.company_upcast_task_state_v1_to_v2(p_event);
            ELSE
                RAISE EXCEPTION
                    'immutable event upcaster is not in the replay allowlist: %',
                    schema_contract.upcaster_ref
                    USING ERRCODE = 'feature_not_supported';
        END CASE;
    END IF;

    RAISE EXCEPTION
        'no executable replay decoder for immutable event schema %/% v% (decoder %, mode %)',
        p_aggregate_kind,
        p_event_type,
        p_schema_version,
        schema_contract.decoder_ref,
        schema_contract.compatibility_mode
        USING ERRCODE = 'feature_not_supported';
END
$$;

CREATE OR REPLACE FUNCTION public.company_replay_task_state(
    p_company_id UUID,
    p_task_id UUID
) RETURNS TABLE(state TEXT, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_row RECORD;
    normalized_event JSONB;
    normalized_event_type TEXT;
    normalized_from_state TEXT;
    normalized_to_state TEXT;
    expected_version BIGINT := 1;
    accumulated_state TEXT := NULL;
    saw_event BOOLEAN := FALSE;
    saw_tombstone BOOLEAN := FALSE;
BEGIN
    FOR event_row IN
        SELECT event.aggregate_version,
               event.event_type,
               event.schema_version,
               event.from_state,
               event.to_state,
               to_jsonb(event) AS event_json
          FROM public.company_task_state_events AS event
         WHERE event.company_id = p_company_id
           AND event.task_id = p_task_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION
                'task state event version gap: expected %, found %',
                expected_version,
                event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;

        normalized_event := public.company_event_replay_payload(
            'task_state',
            event_row.event_type,
            event_row.schema_version,
            event_row.event_json
        );
        normalized_event_type := normalized_event->>'event_type';
        normalized_from_state := normalized_event->>'from_state';
        normalized_to_state := normalized_event->>'to_state';

        IF expected_version = 1 THEN
            IF normalized_event_type IS DISTINCT FROM 'task_state_baseline.v1'
               OR normalized_from_state IS NOT NULL
               OR normalized_to_state IS NULL THEN
                RAISE EXCEPTION 'task state version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_state := normalized_to_state;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'task state history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF normalized_from_state IS DISTINCT FROM accumulated_state THEN
                RAISE EXCEPTION
                    'task state event predecessor mismatch at version %: expected %, found %',
                    event_row.aggregate_version,
                    accumulated_state,
                    normalized_from_state
                    USING ERRCODE = 'check_violation';
            END IF;

            IF normalized_event_type = 'task_state_changed.v1'
               AND normalized_to_state IS NOT NULL THEN
                accumulated_state := normalized_to_state;
            ELSIF normalized_event_type = 'task_deleted.v1'
                  AND normalized_to_state IS NULL THEN
                accumulated_state := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported task state event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;

    IF NOT saw_event THEN
        RAISE EXCEPTION 'task state history not found'
            USING ERRCODE = 'no_data_found';
    END IF;

    state := accumulated_state;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

REVOKE ALL ON FUNCTION public.company_upcast_task_state_v2_to_replay(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_upcast_task_state_v1_to_v2(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_event_replay_payload(TEXT, TEXT, INTEGER, JSONB) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_upcast_task_state_v2_to_replay(JSONB),
            public.company_upcast_task_state_v1_to_v2(JSONB),
            public.company_event_replay_payload(TEXT, TEXT, INTEGER, JSONB),
            public.company_replay_task_state(UUID, UUID)
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_upcast_task_state_v2_to_replay(JSONB),
            public.company_upcast_task_state_v1_to_v2(JSONB),
            public.company_event_replay_payload(TEXT, TEXT, INTEGER, JSONB),
            public.company_replay_task_state(UUID, UUID)
            TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_event_replay_payload(TEXT, TEXT, INTEGER, JSONB) IS
    'Registry-aware immutable event normalization. Dispatch is a closed allowlist and rejects unknown decoders/upcasters.';
COMMENT ON FUNCTION public.company_replay_task_state(UUID, UUID) IS
    'Deterministic task-state replay through the append-only schema registry; v2 payloads are normalized by their registered upcaster.';
