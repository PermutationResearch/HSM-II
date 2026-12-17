-- Make authority replay schema-aware without rewriting canonical history.
--
-- Existing v1 rows remain the canonical normalized envelope.  v2 rows carry a
-- deliberately different immutable payload and are normalized only while
-- replaying.  The registry names the decoder/upcaster, but dispatch remains a
-- closed SQL allowlist so metadata cannot turn into arbitrary code execution.

ALTER TABLE public.company_authority_events
    ADD COLUMN IF NOT EXISTS event_payload JSONB;

ALTER TABLE public.company_authority_events
    DROP CONSTRAINT company_authority_events_schema_chk,
    DROP CONSTRAINT company_authority_events_type_chk,
    DROP CONSTRAINT company_authority_events_shape_chk;

ALTER TABLE public.company_authority_events
    ADD CONSTRAINT company_authority_events_schema_chk
        CHECK (schema_version IN (1, 2)),
    ADD CONSTRAINT company_authority_events_type_chk
        CHECK (event_type IN (
            'principal_token_baseline.v1',
            'principal_token_changed.v1',
            'principal_token_deleted.v1',
            'principal_token_baseline.v2',
            'principal_token_changed.v2',
            'principal_token_deleted.v2',
            'delegation_baseline.v1',
            'delegation_changed.v1',
            'delegation_deleted.v1',
            'delegation_baseline.v2',
            'delegation_changed.v2',
            'delegation_deleted.v2'
        )),
    ADD CONSTRAINT company_authority_events_payload_chk
        CHECK (event_payload IS NULL OR jsonb_typeof(event_payload) = 'object'),
    ADD CONSTRAINT company_authority_events_shape_chk
        CHECK (
            (event_type IN ('principal_token_baseline.v1', 'delegation_baseline.v1')
                AND schema_version = 1
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL
                AND event_payload IS NULL)
            OR
            (event_type IN ('principal_token_changed.v1', 'delegation_changed.v1')
                AND schema_version = 1
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot
                AND event_payload IS NULL)
            OR
            (event_type IN ('principal_token_deleted.v1', 'delegation_deleted.v1')
                AND schema_version = 1
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL
                AND event_payload IS NULL)
            OR
            (event_type IN ('principal_token_baseline.v2', 'delegation_baseline.v2')
                AND schema_version = 2
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NULL
                AND event_payload IS NOT NULL
                AND event_payload ? 'current'
                AND jsonb_typeof(event_payload -> 'current') = 'object'
                AND public.company_authority_snapshot_is_valid(
                    aggregate_kind, event_payload -> 'current'
                )
                AND public.company_replay_snapshot_identity_matches(
                    event_payload -> 'current', company_id, aggregate_id, 'id'
                )
                AND (event_payload -> 'current') IS NOT DISTINCT FROM
                    public.company_authority_snapshot_normalize(
                        aggregate_kind, event_payload -> 'current'
                    ))
            OR
            (event_type IN ('principal_token_changed.v2', 'delegation_changed.v2')
                AND schema_version = 2
                AND aggregate_version > 1
                AND from_snapshot IS NULL
                AND snapshot IS NULL
                AND event_payload IS NOT NULL
                AND event_payload ?& ARRAY['previous', 'current']
                AND jsonb_typeof(event_payload -> 'previous') = 'object'
                AND jsonb_typeof(event_payload -> 'current') = 'object'
                AND public.company_authority_snapshot_is_valid(
                    aggregate_kind, event_payload -> 'previous'
                )
                AND public.company_authority_snapshot_is_valid(
                    aggregate_kind, event_payload -> 'current'
                )
                AND public.company_replay_snapshot_identity_matches(
                    event_payload -> 'previous', company_id, aggregate_id, 'id'
                )
                AND public.company_replay_snapshot_identity_matches(
                    event_payload -> 'current', company_id, aggregate_id, 'id'
                )
                AND (event_payload -> 'previous') IS DISTINCT FROM
                    (event_payload -> 'current')
                AND (event_payload -> 'previous') IS NOT DISTINCT FROM
                    public.company_authority_snapshot_normalize(
                        aggregate_kind, event_payload -> 'previous'
                    )
                AND (event_payload -> 'current') IS NOT DISTINCT FROM
                    public.company_authority_snapshot_normalize(
                        aggregate_kind, event_payload -> 'current'
                    ))
            OR
            (event_type IN ('principal_token_deleted.v2', 'delegation_deleted.v2')
                AND schema_version = 2
                AND aggregate_version > 1
                AND from_snapshot IS NULL
                AND snapshot IS NULL
                AND event_payload IS NOT NULL
                AND event_payload ? 'previous'
                AND jsonb_typeof(event_payload -> 'previous') = 'object'
                AND public.company_authority_snapshot_is_valid(
                    aggregate_kind, event_payload -> 'previous'
                )
                AND public.company_replay_snapshot_identity_matches(
                    event_payload -> 'previous', company_id, aggregate_id, 'id'
                )
                AND (event_payload -> 'previous') IS NOT DISTINCT FROM
                    public.company_authority_snapshot_normalize(
                        aggregate_kind, event_payload -> 'previous'
                    )
                AND (
                    NOT (event_payload ? 'current')
                    OR event_payload -> 'current' = 'null'::JSONB
                ))
        );

COMMENT ON COLUMN public.company_authority_events.event_payload IS
    'Schema-specific immutable authority event body. v2 uses current/previous safe snapshots and is normalized by the registered replay upcaster.';

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
)
VALUES
    ('principal_token', 'principal_token_baseline.v2', 2,
        'company_replay_authority_v2', 'upcast', 1,
        'company_upcast_authority_v2_to_replay', 'migration:20260810181000'),
    ('principal_token', 'principal_token_changed.v2', 2,
        'company_replay_authority_v2', 'upcast', 1,
        'company_upcast_authority_v2_to_replay', 'migration:20260810181000'),
    ('principal_token', 'principal_token_deleted.v2', 2,
        'company_replay_authority_v2', 'upcast', 1,
        'company_upcast_authority_v2_to_replay', 'migration:20260810181000'),
    ('delegation', 'delegation_baseline.v2', 2,
        'company_replay_authority_v2', 'upcast', 1,
        'company_upcast_authority_v2_to_replay', 'migration:20260810181000'),
    ('delegation', 'delegation_changed.v2', 2,
        'company_replay_authority_v2', 'upcast', 1,
        'company_upcast_authority_v2_to_replay', 'migration:20260810181000'),
    ('delegation', 'delegation_deleted.v2', 2,
        'company_replay_authority_v2', 'upcast', 1,
        'company_upcast_authority_v2_to_replay', 'migration:20260810181000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

CREATE OR REPLACE FUNCTION public.company_upcast_authority_v2_to_replay(
    p_event JSONB
) RETURNS JSONB
LANGUAGE plpgsql
IMMUTABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    aggregate_kind TEXT := p_event ->> 'aggregate_kind';
    event_type TEXT := p_event ->> 'event_type';
    payload JSONB := p_event -> 'event_payload';
    previous_snapshot JSONB := NULL;
    current_snapshot JSONB := NULL;
    normalized_event_type TEXT;
BEGIN
    IF p_event IS NULL OR jsonb_typeof(p_event) IS DISTINCT FROM 'object'
       OR aggregate_kind NOT IN ('principal_token', 'delegation')
       OR p_event ->> 'schema_version' IS DISTINCT FROM '2'
       OR event_type NOT IN (
           'principal_token_baseline.v2',
           'principal_token_changed.v2',
           'principal_token_deleted.v2',
           'delegation_baseline.v2',
           'delegation_changed.v2',
           'delegation_deleted.v2'
       ) THEN
        RAISE EXCEPTION 'authority v2 upcaster received an unsupported event identity'
            USING ERRCODE = 'check_violation';
    END IF;
    IF (aggregate_kind = 'principal_token' AND event_type NOT LIKE 'principal_token_%')
       OR (aggregate_kind = 'delegation' AND event_type NOT LIKE 'delegation_%') THEN
        RAISE EXCEPTION 'authority v2 event kind/type mismatch'
            USING ERRCODE = 'check_violation';
    END IF;
    IF payload IS NULL OR jsonb_typeof(payload) IS DISTINCT FROM 'object' THEN
        RAISE EXCEPTION 'authority v2 event payload must be an object'
            USING ERRCODE = 'check_violation';
    END IF;

    IF event_type LIKE '%_baseline.v2' THEN
        IF jsonb_typeof(payload -> 'current') IS DISTINCT FROM 'object' THEN
            RAISE EXCEPTION 'authority v2 baseline payload is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        current_snapshot := public.company_authority_snapshot_normalize(
            aggregate_kind, payload -> 'current'
        );
    ELSE
        IF jsonb_typeof(payload -> 'previous') IS DISTINCT FROM 'object'
           OR (event_type LIKE '%_changed.v2'
               AND jsonb_typeof(payload -> 'current') IS DISTINCT FROM 'object')
           OR (event_type LIKE '%_changed.v2'
               AND (payload -> 'previous') IS NOT DISTINCT FROM (payload -> 'current')) THEN
            RAISE EXCEPTION 'authority v2 transition payload is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        previous_snapshot := public.company_authority_snapshot_normalize(
            aggregate_kind, payload -> 'previous'
        );
        IF event_type LIKE '%_changed.v2' THEN
            current_snapshot := public.company_authority_snapshot_normalize(
                aggregate_kind, payload -> 'current'
            );
        ELSIF payload ? 'current' AND payload -> 'current' <> 'null'::JSONB THEN
            RAISE EXCEPTION 'authority v2 deletion payload must end in null'
                USING ERRCODE = 'check_violation';
        END IF;
    END IF;

    IF NOT public.company_authority_snapshot_is_valid(aggregate_kind, current_snapshot)
       AND current_snapshot IS NOT NULL THEN
        RAISE EXCEPTION 'authority v2 current snapshot is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    IF NOT public.company_authority_snapshot_is_valid(aggregate_kind, previous_snapshot)
       AND previous_snapshot IS NOT NULL THEN
        RAISE EXCEPTION 'authority v2 predecessor snapshot is invalid'
            USING ERRCODE = 'check_violation';
    END IF;

    normalized_event_type := regexp_replace(event_type, E'\.v2$', '.v1');
    RETURN jsonb_build_object(
        'aggregate_kind', aggregate_kind,
        'event_type', normalized_event_type,
        'schema_version', 1,
        'from_snapshot', previous_snapshot,
        'snapshot', current_snapshot,
        'upcasted_from_event_type', event_type,
        'upcasted_from_schema_version', 2,
        'upcaster_ref', 'company_upcast_authority_v2_to_replay'
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_authority_event_replay_payload(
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
    normalized_from JSONB;
    normalized_snapshot JSONB;
BEGIN
    IF p_aggregate_kind NOT IN ('principal_token', 'delegation')
       OR p_event_type IS NULL
       OR p_schema_version IS NULL
       OR p_event IS NULL
       OR jsonb_typeof(p_event) IS DISTINCT FROM 'object' THEN
        RAISE EXCEPTION 'authority replay requires an aggregate, schema identity, and object payload'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_event ->> 'aggregate_kind' IS DISTINCT FROM p_aggregate_kind
       OR p_event ->> 'event_type' IS DISTINCT FROM p_event_type
       OR p_event ->> 'schema_version' IS DISTINCT FROM p_schema_version::TEXT THEN
        RAISE EXCEPTION 'authority replay payload identity does not match its registry key'
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT schema.*
      INTO schema_contract
      FROM public.company_event_schema_registry AS schema
     WHERE schema.aggregate_kind = p_aggregate_kind
       AND schema.event_type = p_event_type
       AND schema.schema_version = p_schema_version;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'authority event schema is not registered: %/% v%',
            p_aggregate_kind, p_event_type, p_schema_version
            USING ERRCODE = 'check_violation';
    END IF;
    IF schema_contract.compatibility_mode = 'breaking' THEN
        RAISE EXCEPTION 'breaking authority event schema requires an explicit decoder: %/% v%',
            p_aggregate_kind, p_event_type, p_schema_version
            USING ERRCODE = 'feature_not_supported';
    END IF;

    IF p_schema_version = 1
       AND schema_contract.compatibility_mode IN ('baseline', 'compatible')
       AND (
           (p_aggregate_kind = 'principal_token'
               AND schema_contract.decoder_ref = 'company_replay_principal_token')
           OR (p_aggregate_kind = 'delegation'
               AND schema_contract.decoder_ref = 'company_replay_delegation')
       ) THEN
        normalized_from := public.company_authority_snapshot_normalize(
            p_aggregate_kind, NULLIF(p_event -> 'from_snapshot', 'null'::JSONB)
        );
        normalized_snapshot := public.company_authority_snapshot_normalize(
            p_aggregate_kind, NULLIF(p_event -> 'snapshot', 'null'::JSONB)
        );
        IF normalized_from IS NOT DISTINCT FROM NULLIF(p_event -> 'from_snapshot', 'null'::JSONB)
           AND normalized_snapshot IS NOT DISTINCT FROM NULLIF(p_event -> 'snapshot', 'null'::JSONB) THEN
            RETURN jsonb_build_object(
                'aggregate_kind', p_aggregate_kind,
                'event_type', p_event_type,
                'schema_version', 1,
                'from_snapshot', normalized_from,
                'snapshot', normalized_snapshot
            );
        END IF;
        RAISE EXCEPTION 'authority v1 event snapshots are not normalized'
            USING ERRCODE = 'check_violation';
    END IF;

    IF p_schema_version = 2
       AND schema_contract.compatibility_mode = 'upcast'
       AND schema_contract.decoder_ref = 'company_replay_authority_v2' THEN
        CASE schema_contract.upcaster_ref
            WHEN 'company_upcast_authority_v2_to_replay' THEN
                RETURN public.company_upcast_authority_v2_to_replay(p_event);
            ELSE
                RAISE EXCEPTION
                    'authority event upcaster is not in the replay allowlist: %',
                    schema_contract.upcaster_ref
                    USING ERRCODE = 'feature_not_supported';
        END CASE;
    END IF;

    RAISE EXCEPTION
        'no executable authority replay decoder for immutable event schema %/% v% (decoder %, mode %)',
        p_aggregate_kind,
        p_event_type,
        p_schema_version,
        schema_contract.decoder_ref,
        schema_contract.compatibility_mode
        USING ERRCODE = 'feature_not_supported';
END
$$;

CREATE OR REPLACE FUNCTION public.company_replay_authority(
    p_company_id UUID,
    p_aggregate_kind TEXT,
    p_aggregate_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_row RECORD;
    normalized_event JSONB;
    normalized_event_type TEXT;
    normalized_from JSONB;
    normalized_snapshot JSONB;
    expected_version BIGINT := 1;
    accumulated_snapshot JSONB := NULL;
    saw_event BOOLEAN := FALSE;
    saw_tombstone BOOLEAN := FALSE;
BEGIN
    PERFORM public.company_authority_assert_tenant(p_company_id);
    IF p_aggregate_kind NOT IN ('principal_token', 'delegation') THEN
        RAISE EXCEPTION 'unsupported authority replay aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
    FOR event_row IN
        SELECT event.aggregate_version,
               event.event_type,
               event.schema_version,
               to_jsonb(event) AS event_json
          FROM public.company_authority_events AS event
         WHERE event.company_id = p_company_id
           AND event.aggregate_kind = p_aggregate_kind
           AND event.aggregate_id = p_aggregate_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'authority event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        normalized_event := public.company_authority_event_replay_payload(
            p_aggregate_kind,
            event_row.event_type,
            event_row.schema_version,
            event_row.event_json
        );
        normalized_event_type := normalized_event ->> 'event_type';
        normalized_from := NULLIF(normalized_event -> 'from_snapshot', 'null'::JSONB);
        normalized_snapshot := NULLIF(normalized_event -> 'snapshot', 'null'::JSONB);

        IF normalized_from IS NOT NULL
           AND NOT public.company_authority_snapshot_is_valid(
               p_aggregate_kind, normalized_from
           ) THEN
            RAISE EXCEPTION 'authority predecessor shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        IF normalized_snapshot IS NOT NULL
           AND NOT public.company_authority_snapshot_is_valid(
               p_aggregate_kind, normalized_snapshot
           ) THEN
            RAISE EXCEPTION 'authority snapshot shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        PERFORM public.company_assert_replay_snapshot_identity(
            normalized_from, p_company_id, p_aggregate_id, 'id',
            'authority predecessor'
        );
        PERFORM public.company_assert_replay_snapshot_identity(
            normalized_snapshot, p_company_id, p_aggregate_id, 'id',
            'authority snapshot'
        );

        IF p_aggregate_kind = 'principal_token' THEN
            IF expected_version = 1 THEN
                IF normalized_event_type IS DISTINCT FROM 'principal_token_baseline.v1'
                   OR normalized_from IS NOT NULL OR normalized_snapshot IS NULL THEN
                    RAISE EXCEPTION 'principal-token version 1 must be a complete baseline'
                        USING ERRCODE = 'check_violation';
                END IF;
            ELSIF normalized_event_type NOT IN (
                'principal_token_changed.v1', 'principal_token_deleted.v1'
            ) THEN
                RAISE EXCEPTION 'unsupported principal-token event shape at version %',
                    event_row.aggregate_version USING ERRCODE = 'check_violation';
            END IF;
        ELSE
            IF expected_version = 1 THEN
                IF normalized_event_type IS DISTINCT FROM 'delegation_baseline.v1'
                   OR normalized_from IS NOT NULL OR normalized_snapshot IS NULL THEN
                    RAISE EXCEPTION 'delegation version 1 must be a complete baseline'
                        USING ERRCODE = 'check_violation';
                END IF;
            ELSIF normalized_event_type NOT IN ('delegation_changed.v1', 'delegation_deleted.v1') THEN
                RAISE EXCEPTION 'unsupported delegation event shape at version %',
                    event_row.aggregate_version USING ERRCODE = 'check_violation';
            END IF;
        END IF;

        IF expected_version = 1 THEN
            accumulated_snapshot := normalized_snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'deleted authority history continues after tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF normalized_from IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'authority predecessor mismatch at version %',
                    event_row.aggregate_version USING ERRCODE = 'check_violation';
            END IF;
            IF normalized_event_type LIKE '%_deleted.v1' THEN
                IF normalized_snapshot IS NOT NULL THEN
                    RAISE EXCEPTION 'authority deletion event must have a null snapshot'
                        USING ERRCODE = 'check_violation';
                END IF;
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                IF normalized_snapshot IS NULL THEN
                    RAISE EXCEPTION 'authority transition event must have a snapshot'
                        USING ERRCODE = 'check_violation';
                END IF;
                accumulated_snapshot := normalized_snapshot;
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'authority history not found for %/%',
            p_aggregate_kind, p_aggregate_id USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

-- Keep the shared registry-aware helper compatible with task-state callers,
-- while routing authority aggregates through their reviewed decoder.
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
        RAISE EXCEPTION 'immutable event schema is not registered: %/% v%',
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

REVOKE ALL ON FUNCTION public.company_upcast_authority_v2_to_replay(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_authority_event_replay_payload(TEXT, TEXT, INTEGER, JSONB) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_upcast_authority_v2_to_replay(JSONB),
            public.company_authority_event_replay_payload(TEXT, TEXT, INTEGER, JSONB)
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_upcast_authority_v2_to_replay(JSONB),
            public.company_authority_event_replay_payload(TEXT, TEXT, INTEGER, JSONB)
            TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_authority_event_replay_payload(TEXT, TEXT, INTEGER, JSONB) IS
    'Registry-aware immutable authority normalization. v2 dispatch is a closed upcaster allowlist and rejects unknown references.';
COMMENT ON FUNCTION public.company_replay_authority(UUID, TEXT, UUID) IS
    'Deterministic authority replay through the append-only schema registry; v2 safe snapshots are normalized before state transitions.';
