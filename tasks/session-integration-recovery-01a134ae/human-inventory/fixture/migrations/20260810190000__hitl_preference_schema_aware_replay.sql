-- Make HITL-preference schema evolution executable during replay.
--
-- v1 rows keep their typed snapshot columns.  v2 rows deliberately carry a
-- different event body (`current`, `before`, and `after`) in an immutable JSON
-- payload; replay normalizes that body through the append-only schema registry
-- and a closed upcaster allowlist.  The mutable hitl_preferences row remains a
-- disposable projection and no historical row is updated in this migration.

ALTER TABLE public.company_hitl_preference_events
    ADD COLUMN event_payload JSONB;

ALTER TABLE public.company_hitl_preference_events
    DROP CONSTRAINT company_hitl_preference_events_schema_chk,
    DROP CONSTRAINT company_hitl_preference_events_kind_chk,
    DROP CONSTRAINT company_hitl_preference_events_shape_chk;

ALTER TABLE public.company_hitl_preference_events
    ADD CONSTRAINT company_hitl_preference_events_schema_chk
        CHECK (schema_version IN (1, 2)),
    ADD CONSTRAINT company_hitl_preference_events_kind_chk
        CHECK (event_type IN (
            'hitl_preference_baseline.v1',
            'hitl_preference_changed.v1',
            'hitl_preference_deleted.v1',
            'hitl_preference_baseline.v2',
            'hitl_preference_changed.v2',
            'hitl_preference_deleted.v2'
        )),
    ADD CONSTRAINT company_hitl_preference_events_payload_chk
        CHECK (event_payload IS NULL OR jsonb_typeof(event_payload) = 'object'),
    ADD CONSTRAINT company_hitl_preference_events_shape_chk
        CHECK (
            (event_type = 'hitl_preference_baseline.v1'
                AND schema_version = 1
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL
                AND event_payload IS NULL)
            OR
            (event_type = 'hitl_preference_changed.v1'
                AND schema_version = 1
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot
                AND event_payload IS NULL)
            OR
            (event_type = 'hitl_preference_deleted.v1'
                AND schema_version = 1
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL
                AND event_payload IS NULL)
            OR
            (event_type = 'hitl_preference_baseline.v2'
                AND schema_version = 2
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NULL
                AND event_payload IS NOT NULL
                AND event_payload ? 'current'
                AND NOT (event_payload ? 'before')
                AND NOT (event_payload ? 'after')
                AND public.company_hitl_preference_snapshot_is_valid(
                    event_payload -> 'current'
                ))
            OR
            (event_type = 'hitl_preference_changed.v2'
                AND schema_version = 2
                AND aggregate_version > 1
                AND from_snapshot IS NULL
                AND snapshot IS NULL
                AND event_payload IS NOT NULL
                AND event_payload ?& ARRAY['before', 'after']
                AND public.company_hitl_preference_snapshot_is_valid(
                    event_payload -> 'before'
                )
                AND public.company_hitl_preference_snapshot_is_valid(
                    event_payload -> 'after'
                )
                AND event_payload -> 'before' IS DISTINCT FROM event_payload -> 'after')
            OR
            (event_type = 'hitl_preference_deleted.v2'
                AND schema_version = 2
                AND aggregate_version > 1
                AND from_snapshot IS NULL
                AND snapshot IS NULL
                AND event_payload IS NOT NULL
                AND event_payload ? 'before'
                AND (NOT (event_payload ? 'after')
                     OR event_payload -> 'after' = 'null'::JSONB)
                AND public.company_hitl_preference_snapshot_is_valid(
                    event_payload -> 'before'
                ))
        );

COMMENT ON COLUMN public.company_hitl_preference_events.event_payload IS
    'Schema-specific immutable HITL preference body. v2 events use current/before/after and are normalized by the registered replay upcaster.';

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref,
    migration_ref
)
VALUES
    ('hitl_preference', 'hitl_preference_baseline.v2', 2,
        'company_replay_hitl_preference_v2', 'upcast', 1,
        'company_upcast_hitl_preference_v2_to_replay',
        'migration:20260810190000'),
    ('hitl_preference', 'hitl_preference_changed.v2', 2,
        'company_replay_hitl_preference_v2', 'upcast', 1,
        'company_upcast_hitl_preference_v2_to_replay',
        'migration:20260810190000'),
    ('hitl_preference', 'hitl_preference_deleted.v2', 2,
        'company_replay_hitl_preference_v2', 'upcast', 1,
        'company_upcast_hitl_preference_v2_to_replay',
        'migration:20260810190000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

CREATE OR REPLACE FUNCTION public.company_upcast_hitl_preference_v2_to_replay(
    p_event JSONB
) RETURNS JSONB
LANGUAGE plpgsql
IMMUTABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_type TEXT := p_event ->> 'event_type';
    payload JSONB := p_event -> 'event_payload';
    from_snapshot JSONB;
    snapshot JSONB;
    normalized_event_type TEXT;
BEGIN
    IF p_event IS NULL OR jsonb_typeof(p_event) IS DISTINCT FROM 'object'
       OR p_event ->> 'schema_version' IS DISTINCT FROM '2'
       OR event_type NOT IN (
           'hitl_preference_baseline.v2',
           'hitl_preference_changed.v2',
           'hitl_preference_deleted.v2'
       ) THEN
        RAISE EXCEPTION 'HITL preference v2 upcaster received an unsupported event identity'
            USING ERRCODE = 'check_violation';
    END IF;
    IF payload IS NULL OR jsonb_typeof(payload) IS DISTINCT FROM 'object' THEN
        RAISE EXCEPTION 'HITL preference v2 event payload must be an object'
            USING ERRCODE = 'check_violation';
    END IF;

    IF event_type = 'hitl_preference_baseline.v2' THEN
        IF NOT (payload ? 'current')
           OR payload ? 'before'
           OR payload ? 'after'
           OR NOT public.company_hitl_preference_snapshot_is_valid(
               payload -> 'current'
           ) THEN
            RAISE EXCEPTION 'HITL preference v2 baseline payload is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        from_snapshot := NULL;
        snapshot := payload -> 'current';
    ELSIF event_type = 'hitl_preference_changed.v2' THEN
        IF NOT (payload ?& ARRAY['before', 'after'])
           OR NOT public.company_hitl_preference_snapshot_is_valid(
               payload -> 'before'
           )
           OR NOT public.company_hitl_preference_snapshot_is_valid(
               payload -> 'after'
           )
           OR payload -> 'before' IS NOT DISTINCT FROM payload -> 'after' THEN
            RAISE EXCEPTION 'HITL preference v2 transition payload is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        from_snapshot := payload -> 'before';
        snapshot := payload -> 'after';
    ELSE
        IF NOT (payload ? 'before')
           OR (payload ? 'after' AND payload -> 'after' <> 'null'::JSONB)
           OR NOT public.company_hitl_preference_snapshot_is_valid(
               payload -> 'before'
           ) THEN
            RAISE EXCEPTION 'HITL preference v2 deletion payload is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        from_snapshot := payload -> 'before';
        snapshot := NULL;
    END IF;

    normalized_event_type := regexp_replace(event_type, E'\.v2$', '.v1');
    RETURN jsonb_build_object(
        'event_type', normalized_event_type,
        'schema_version', 1,
        'from_snapshot', from_snapshot,
        'snapshot', snapshot,
        'upcasted_from_event_type', event_type,
        'upcasted_from_schema_version', 2,
        'upcaster_ref', 'company_upcast_hitl_preference_v2_to_replay'
    );
END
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
    IF p_aggregate_kind IN ('principal_token', 'delegation') THEN
        RETURN public.company_authority_event_replay_payload(
            p_aggregate_kind, p_event_type, p_schema_version, p_event
        );
    END IF;
    IF p_aggregate_kind IS NULL
       OR p_event_type IS NULL
       OR p_schema_version IS NULL
       OR p_event IS NULL
       OR jsonb_typeof(p_event) IS DISTINCT FROM 'object' THEN
        RAISE EXCEPTION 'event replay requires an aggregate, schema identity, and object payload'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_event ->> 'event_type' IS DISTINCT FROM p_event_type
       OR p_event ->> 'schema_version' IS DISTINCT FROM p_schema_version::TEXT THEN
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
            'from_state', p_event -> 'from_state',
            'to_state', p_event -> 'to_state'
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

    IF p_aggregate_kind = 'hitl_preference'
       AND p_schema_version = 1
       AND schema_contract.compatibility_mode IN ('baseline', 'compatible')
       AND schema_contract.decoder_ref = 'company_replay_hitl_preference' THEN
        RETURN jsonb_build_object(
            'event_type', p_event_type,
            'schema_version', 1,
            'from_snapshot', p_event -> 'from_snapshot',
            'snapshot', p_event -> 'snapshot'
        );
    END IF;

    IF p_aggregate_kind = 'hitl_preference'
       AND p_schema_version = 2
       AND schema_contract.compatibility_mode = 'upcast'
       AND schema_contract.decoder_ref = 'company_replay_hitl_preference_v2' THEN
        CASE schema_contract.upcaster_ref
            WHEN 'company_upcast_hitl_preference_v2_to_replay' THEN
                RETURN public.company_upcast_hitl_preference_v2_to_replay(p_event);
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

CREATE OR REPLACE FUNCTION public.company_replay_hitl_preference(
    p_company_id UUID,
    p_hitl_preference_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_row RECORD;
    normalized_event JSONB;
    normalized_event_type TEXT;
    normalized_from_snapshot JSONB;
    normalized_snapshot JSONB;
    expected_version BIGINT := 1;
    accumulated_snapshot JSONB := NULL;
    saw_event BOOLEAN := FALSE;
    saw_tombstone BOOLEAN := FALSE;
BEGIN
    FOR event_row IN
        SELECT event.*
          FROM public.company_hitl_preference_events AS event
         WHERE event.company_id = p_company_id
           AND event.hitl_preference_id = p_hitl_preference_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        normalized_event := public.company_event_replay_payload(
            'hitl_preference',
            event_row.event_type,
            event_row.schema_version,
            to_jsonb(event_row)
        );
        normalized_event_type := normalized_event ->> 'event_type';
        normalized_from_snapshot := CASE
            WHEN normalized_event -> 'from_snapshot' = 'null'::JSONB THEN NULL
            ELSE normalized_event -> 'from_snapshot'
        END;
        normalized_snapshot := CASE
            WHEN normalized_event -> 'snapshot' = 'null'::JSONB THEN NULL
            ELSE normalized_event -> 'snapshot'
        END;

        IF normalized_from_snapshot IS NOT NULL
           AND NOT public.company_hitl_preference_snapshot_is_valid(
               normalized_from_snapshot
           ) THEN
            RAISE EXCEPTION 'HITL preference predecessor shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        IF normalized_snapshot IS NOT NULL
           AND NOT public.company_hitl_preference_snapshot_is_valid(
               normalized_snapshot
           ) THEN
            RAISE EXCEPTION 'HITL preference snapshot shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        PERFORM public.company_assert_replay_snapshot_identity(
            normalized_from_snapshot, p_company_id, p_hitl_preference_id, 'id',
            'HITL preference predecessor'
        );
        PERFORM public.company_assert_replay_snapshot_identity(
            normalized_snapshot, p_company_id, p_hitl_preference_id, 'id',
            'HITL preference'
        );
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION
                'HITL preference event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF normalized_event_type IS DISTINCT FROM 'hitl_preference_baseline.v1'
               OR normalized_from_snapshot IS NOT NULL
               OR normalized_snapshot IS NULL THEN
                RAISE EXCEPTION 'HITL preference version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := normalized_snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION
                    'HITL preference history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF normalized_from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'HITL preference predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF normalized_event_type = 'hitl_preference_changed.v1'
               AND normalized_snapshot IS NOT NULL THEN
                accumulated_snapshot := normalized_snapshot;
            ELSIF normalized_event_type = 'hitl_preference_deleted.v1'
                  AND normalized_snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION
                    'unsupported HITL preference event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'HITL preference history not found'
            USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

REVOKE ALL ON FUNCTION public.company_upcast_hitl_preference_v2_to_replay(JSONB)
    FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_upcast_hitl_preference_v2_to_replay(JSONB),
            public.company_event_replay_payload(TEXT, TEXT, INTEGER, JSONB),
            public.company_replay_hitl_preference(UUID, UUID)
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_upcast_hitl_preference_v2_to_replay(JSONB),
            public.company_event_replay_payload(TEXT, TEXT, INTEGER, JSONB),
            public.company_replay_hitl_preference(UUID, UUID)
            TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_upcast_hitl_preference_v2_to_replay(JSONB) IS
    'Closed deterministic upcaster from HITL preference v2 payloads to the v1 replay envelope.';
COMMENT ON FUNCTION public.company_replay_hitl_preference(UUID, UUID) IS
    'Registry-aware deterministic replay of the immutable HITL preference event stream; v2 payloads are normalized by their registered upcaster.';
