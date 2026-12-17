-- Explicit identity for the next generation of the early aggregate snapshots.
--
-- The original v1 payloads intentionally remain unchanged: their event-row
-- tenant/aggregate keys are the historical identity boundary.  New writes use
-- v2 event identities inside the snapshot itself.  Replay normalizes v2 back
-- to the v1 business snapshot after validating the embedded identity, so
-- projections and old callers do not acquire a second state shape.

CREATE OR REPLACE FUNCTION public.company_snapshot_with_identity(
    p_snapshot JSONB,
    p_company_id UUID,
    p_aggregate_id UUID,
    p_aggregate_key TEXT
) RETURNS JSONB
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT CASE
        WHEN p_snapshot IS NULL THEN NULL
        ELSE jsonb_set(
            jsonb_set(
                p_snapshot,
                '{company_id}',
                to_jsonb(p_company_id::TEXT),
                TRUE
            ),
            ARRAY[p_aggregate_key],
            to_jsonb(p_aggregate_id::TEXT),
            TRUE
        )
    END
$$;

CREATE OR REPLACE FUNCTION public.company_snapshot_without_identity(
    p_snapshot JSONB,
    p_aggregate_key TEXT
) RETURNS JSONB
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT CASE
        WHEN p_snapshot IS NULL THEN NULL
        ELSE p_snapshot - ARRAY['company_id', p_aggregate_key]
    END
$$;

CREATE OR REPLACE FUNCTION public.company_snapshot_identity_matches(
    p_snapshot JSONB,
    p_company_id UUID,
    p_aggregate_id UUID,
    p_aggregate_key TEXT
) RETURNS BOOLEAN
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT p_snapshot IS NULL
        OR (
            jsonb_typeof(p_snapshot) = 'object'
            AND p_snapshot ?& ARRAY['company_id', p_aggregate_key]
            AND jsonb_typeof(p_snapshot -> 'company_id') = 'string'
            AND jsonb_typeof(p_snapshot -> p_aggregate_key) = 'string'
            AND p_snapshot ->> 'company_id' = p_company_id::TEXT
            AND p_snapshot ->> p_aggregate_key = p_aggregate_id::TEXT
        )
$$;

CREATE OR REPLACE FUNCTION public.company_assert_snapshot_identity_text(
    p_snapshot JSONB,
    p_company_id TEXT,
    p_aggregate_id TEXT,
    p_aggregate_key TEXT
) RETURNS VOID
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_snapshot IS NULL THEN
        RETURN;
    END IF;
    IF jsonb_typeof(p_snapshot) IS DISTINCT FROM 'object'
       OR NOT (p_snapshot ?& ARRAY['company_id', p_aggregate_key])
       OR jsonb_typeof(p_snapshot -> 'company_id') IS DISTINCT FROM 'string'
       OR jsonb_typeof(p_snapshot -> p_aggregate_key) IS DISTINCT FROM 'string'
       OR p_snapshot ->> 'company_id' IS DISTINCT FROM p_company_id
       OR p_snapshot ->> p_aggregate_key IS DISTINCT FROM p_aggregate_id THEN
        RAISE EXCEPTION
            'immutable snapshot identity does not match its event aggregate'
            USING ERRCODE = 'check_violation';
    END IF;
END
$$;

REVOKE ALL ON FUNCTION public.company_snapshot_with_identity(JSONB, UUID, UUID, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_snapshot_without_identity(JSONB, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_snapshot_identity_matches(JSONB, UUID, UUID, TEXT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_assert_snapshot_identity_text(JSONB, TEXT, TEXT, TEXT) FROM PUBLIC;

DO $$
DECLARE role_name TEXT;
BEGIN
    FOREACH role_name IN ARRAY ARRAY[
        'hsm_admin', 'hsm_company_runtime', 'hsm_company_readonly',
        'hsm_company_executor', 'hsm_company_reconciler'
    ] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = role_name) THEN
            EXECUTE format(
                'GRANT EXECUTE ON FUNCTION public.company_snapshot_with_identity(JSONB, UUID, UUID, TEXT), public.company_snapshot_without_identity(JSONB, TEXT), public.company_snapshot_identity_matches(JSONB, UUID, UUID, TEXT), public.company_assert_snapshot_identity_text(JSONB, TEXT, TEXT, TEXT) TO %I',
                role_name
            );
        END IF;
    END LOOP;
END
$$;

-- Historical v1 rows stay valid.  The v2 shape is the same business payload
-- plus two immutable identity fields, and every v2 snapshot must match the
-- event-row keys.
ALTER TABLE public.company_task_metadata_events
    DROP CONSTRAINT company_task_metadata_events_schema_chk,
    DROP CONSTRAINT company_task_metadata_events_kind_chk,
    DROP CONSTRAINT company_task_metadata_events_shape_chk;
ALTER TABLE public.company_task_metadata_events
    ADD CONSTRAINT company_task_metadata_events_schema_chk
        CHECK (schema_version IN (1, 2)),
    ADD CONSTRAINT company_task_metadata_events_kind_chk
        CHECK (event_type IN (
            'task_metadata_baseline.v1', 'task_metadata_changed.v1', 'task_deleted.v1',
            'task_metadata_baseline.v2', 'task_metadata_changed.v2', 'task_deleted.v2'
        )),
    ADD CONSTRAINT company_task_metadata_events_shape_chk
        CHECK (
            (
                event_type IN ('task_metadata_baseline.v1', 'task_metadata_baseline.v2')
                AND schema_version = CASE
                    WHEN event_type LIKE '%.v1' THEN 1 ELSE 2 END
                AND aggregate_version = 1
                AND from_metadata IS NULL
                AND metadata IS NOT NULL
            )
            OR (
                event_type IN ('task_metadata_changed.v1', 'task_metadata_changed.v2')
                AND schema_version = CASE
                    WHEN event_type LIKE '%.v1' THEN 1 ELSE 2 END
                AND aggregate_version > 1
                AND from_metadata IS NOT NULL
                AND metadata IS NOT NULL
                AND from_metadata IS DISTINCT FROM metadata
            )
            OR (
                event_type IN ('task_deleted.v1', 'task_deleted.v2')
                AND schema_version = CASE
                    WHEN event_type LIKE '%.v1' THEN 1 ELSE 2 END
                AND aggregate_version > 1
                AND from_metadata IS NOT NULL
                AND metadata IS NULL
            )
        ),
    ADD CONSTRAINT company_task_metadata_events_snapshot_identity_chk
        CHECK (
            schema_version = 1
            OR (
                public.company_snapshot_identity_matches(
                    from_metadata, company_id, task_id, 'task_id'
                )
                AND public.company_snapshot_identity_matches(
                    metadata, company_id, task_id, 'task_id'
                )
            )
        );

ALTER TABLE public.company_goal_events
    DROP CONSTRAINT company_goal_events_schema_chk,
    DROP CONSTRAINT company_goal_events_kind_chk,
    DROP CONSTRAINT company_goal_events_shape_chk;
ALTER TABLE public.company_goal_events
    ADD CONSTRAINT company_goal_events_schema_chk
        CHECK (schema_version IN (1, 2)),
    ADD CONSTRAINT company_goal_events_kind_chk
        CHECK (event_type IN (
            'goal_baseline.v1', 'goal_changed.v1', 'goal_deleted.v1',
            'goal_baseline.v2', 'goal_changed.v2', 'goal_deleted.v2'
        )),
    ADD CONSTRAINT company_goal_events_shape_chk
        CHECK (
            (
                event_type IN ('goal_baseline.v1', 'goal_baseline.v2')
                AND schema_version = CASE
                    WHEN event_type LIKE '%.v1' THEN 1 ELSE 2 END
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL
            )
            OR (
                event_type IN ('goal_changed.v1', 'goal_changed.v2')
                AND schema_version = CASE
                    WHEN event_type LIKE '%.v1' THEN 1 ELSE 2 END
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot
            )
            OR (
                event_type IN ('goal_deleted.v1', 'goal_deleted.v2')
                AND schema_version = CASE
                    WHEN event_type LIKE '%.v1' THEN 1 ELSE 2 END
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL
            )
        ),
    ADD CONSTRAINT company_goal_events_snapshot_identity_chk
        CHECK (
            schema_version = 1
            OR (
                public.company_snapshot_identity_matches(
                    from_snapshot, company_id, goal_id, 'goal_id'
                )
                AND public.company_snapshot_identity_matches(
                    snapshot, company_id, goal_id, 'goal_id'
                )
            )
        );

ALTER TABLE public.company_project_events
    DROP CONSTRAINT company_project_events_schema_chk,
    DROP CONSTRAINT company_project_events_kind_chk,
    DROP CONSTRAINT company_project_events_shape_chk;
ALTER TABLE public.company_project_events
    ADD CONSTRAINT company_project_events_schema_chk
        CHECK (schema_version IN (1, 2)),
    ADD CONSTRAINT company_project_events_kind_chk
        CHECK (event_type IN (
            'project_baseline.v1', 'project_changed.v1', 'project_deleted.v1',
            'project_baseline.v2', 'project_changed.v2', 'project_deleted.v2'
        )),
    ADD CONSTRAINT company_project_events_shape_chk
        CHECK (
            (
                event_type IN ('project_baseline.v1', 'project_baseline.v2')
                AND schema_version = CASE
                    WHEN event_type LIKE '%.v1' THEN 1 ELSE 2 END
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL
            )
            OR (
                event_type IN ('project_changed.v1', 'project_changed.v2')
                AND schema_version = CASE
                    WHEN event_type LIKE '%.v1' THEN 1 ELSE 2 END
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot
            )
            OR (
                event_type IN ('project_deleted.v1', 'project_deleted.v2')
                AND schema_version = CASE
                    WHEN event_type LIKE '%.v1' THEN 1 ELSE 2 END
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL
            )
        ),
    ADD CONSTRAINT company_project_events_snapshot_identity_chk
        CHECK (
            schema_version = 1
            OR (
                public.company_snapshot_identity_matches(
                    from_snapshot, company_id, project_id, 'project_id'
                )
                AND public.company_snapshot_identity_matches(
                    snapshot, company_id, project_id, 'project_id'
                )
            )
        );

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
)
VALUES
    ('task_metadata', 'task_metadata_baseline.v2', 2,
        'company_replay_task_metadata', 'upcast', 1,
        'company_upcast_task_metadata_v2_to_replay', 'migration:20260810440000'),
    ('task_metadata', 'task_metadata_changed.v2', 2,
        'company_replay_task_metadata', 'upcast', 1,
        'company_upcast_task_metadata_v2_to_replay', 'migration:20260810440000'),
    ('task_metadata', 'task_deleted.v2', 2,
        'company_replay_task_metadata', 'upcast', 1,
        'company_upcast_task_metadata_v2_to_replay', 'migration:20260810440000'),
    ('goal', 'goal_baseline.v2', 2,
        'company_replay_goal', 'upcast', 1,
        'company_upcast_goal_v2_to_replay', 'migration:20260810440000'),
    ('goal', 'goal_changed.v2', 2,
        'company_replay_goal', 'upcast', 1,
        'company_upcast_goal_v2_to_replay', 'migration:20260810440000'),
    ('goal', 'goal_deleted.v2', 2,
        'company_replay_goal', 'upcast', 1,
        'company_upcast_goal_v2_to_replay', 'migration:20260810440000'),
    ('project', 'project_baseline.v2', 2,
        'company_replay_project', 'upcast', 1,
        'company_upcast_project_v2_to_replay', 'migration:20260810440000'),
    ('project', 'project_changed.v2', 2,
        'company_replay_project', 'upcast', 1,
        'company_upcast_project_v2_to_replay', 'migration:20260810440000'),
    ('project', 'project_deleted.v2', 2,
        'company_replay_project', 'upcast', 1,
        'company_upcast_project_v2_to_replay', 'migration:20260810440000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

CREATE OR REPLACE FUNCTION public.company_upcast_task_metadata_v2_to_replay(
    p_event JSONB
) RETURNS JSONB
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE event_type TEXT := p_event ->> 'event_type';
    from_metadata JSONB;
    metadata JSONB;
BEGIN
    IF event_type NOT IN (
        'task_metadata_baseline.v2', 'task_metadata_changed.v2', 'task_deleted.v2'
    ) OR p_event ->> 'schema_version' IS DISTINCT FROM '2' THEN
        RAISE EXCEPTION 'task-metadata v2 upcaster received an unsupported event identity'
            USING ERRCODE = 'check_violation';
    END IF;
    from_metadata := CASE
        WHEN p_event -> 'from_metadata' = 'null'::JSONB THEN NULL
        ELSE p_event -> 'from_metadata'
    END;
    metadata := CASE
        WHEN p_event -> 'metadata' = 'null'::JSONB THEN NULL
        ELSE p_event -> 'metadata'
    END;
    PERFORM public.company_assert_snapshot_identity_text(
        from_metadata, p_event ->> 'company_id', p_event ->> 'task_id', 'task_id'
    );
    PERFORM public.company_assert_snapshot_identity_text(
        metadata, p_event ->> 'company_id', p_event ->> 'task_id', 'task_id'
    );
    RETURN jsonb_build_object(
        'event_type', regexp_replace(event_type, E'\.v2$', '.v1'),
        'schema_version', 1,
        'from_metadata', public.company_snapshot_without_identity(from_metadata, 'task_id'),
        'metadata', public.company_snapshot_without_identity(metadata, 'task_id'),
        'upcasted_from_event_type', event_type,
        'upcasted_from_schema_version', 2,
        'upcaster_ref', 'company_upcast_task_metadata_v2_to_replay'
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_upcast_goal_v2_to_replay(
    p_event JSONB
) RETURNS JSONB
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE event_type TEXT := p_event ->> 'event_type';
    from_snapshot JSONB;
    snapshot JSONB;
BEGIN
    IF event_type NOT IN ('goal_baseline.v2', 'goal_changed.v2', 'goal_deleted.v2')
       OR p_event ->> 'schema_version' IS DISTINCT FROM '2' THEN
        RAISE EXCEPTION 'goal v2 upcaster received an unsupported event identity'
            USING ERRCODE = 'check_violation';
    END IF;
    from_snapshot := CASE
        WHEN p_event -> 'from_snapshot' = 'null'::JSONB THEN NULL
        ELSE p_event -> 'from_snapshot'
    END;
    snapshot := CASE
        WHEN p_event -> 'snapshot' = 'null'::JSONB THEN NULL
        ELSE p_event -> 'snapshot'
    END;
    PERFORM public.company_assert_snapshot_identity_text(
        from_snapshot, p_event ->> 'company_id', p_event ->> 'goal_id', 'goal_id'
    );
    PERFORM public.company_assert_snapshot_identity_text(
        snapshot, p_event ->> 'company_id', p_event ->> 'goal_id', 'goal_id'
    );
    RETURN jsonb_build_object(
        'event_type', regexp_replace(event_type, E'\.v2$', '.v1'),
        'schema_version', 1,
        'from_snapshot', public.company_snapshot_without_identity(from_snapshot, 'goal_id'),
        'snapshot', public.company_snapshot_without_identity(snapshot, 'goal_id'),
        'upcasted_from_event_type', event_type,
        'upcasted_from_schema_version', 2,
        'upcaster_ref', 'company_upcast_goal_v2_to_replay'
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_upcast_project_v2_to_replay(
    p_event JSONB
) RETURNS JSONB
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE event_type TEXT := p_event ->> 'event_type';
    from_snapshot JSONB;
    snapshot JSONB;
BEGIN
    IF event_type NOT IN ('project_baseline.v2', 'project_changed.v2', 'project_deleted.v2')
       OR p_event ->> 'schema_version' IS DISTINCT FROM '2' THEN
        RAISE EXCEPTION 'project v2 upcaster received an unsupported event identity'
            USING ERRCODE = 'check_violation';
    END IF;
    from_snapshot := CASE
        WHEN p_event -> 'from_snapshot' = 'null'::JSONB THEN NULL
        ELSE p_event -> 'from_snapshot'
    END;
    snapshot := CASE
        WHEN p_event -> 'snapshot' = 'null'::JSONB THEN NULL
        ELSE p_event -> 'snapshot'
    END;
    PERFORM public.company_assert_snapshot_identity_text(
        from_snapshot, p_event ->> 'company_id', p_event ->> 'project_id', 'project_id'
    );
    PERFORM public.company_assert_snapshot_identity_text(
        snapshot, p_event ->> 'company_id', p_event ->> 'project_id', 'project_id'
    );
    RETURN jsonb_build_object(
        'event_type', regexp_replace(event_type, E'\.v2$', '.v1'),
        'schema_version', 1,
        'from_snapshot', public.company_snapshot_without_identity(from_snapshot, 'project_id'),
        'snapshot', public.company_snapshot_without_identity(snapshot, 'project_id'),
        'upcasted_from_event_type', event_type,
        'upcasted_from_schema_version', 2,
        'upcaster_ref', 'company_upcast_project_v2_to_replay'
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_upcast_task_metadata_v2_to_replay(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_upcast_goal_v2_to_replay(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_upcast_project_v2_to_replay(JSONB) FROM PUBLIC;

-- Replay is SECURITY INVOKER.  Keep the upcasters and their dispatcher
-- callable by the same governed read/replay roles as the aggregate reducers;
-- revoking PUBLIC above must not turn a valid v2 history into a permission
-- error for runtime or read-only callers.
DO $$
DECLARE role_name TEXT;
BEGIN
    FOREACH role_name IN ARRAY ARRAY[
        'hsm_admin', 'hsm_company_runtime', 'hsm_company_readonly',
        'hsm_company_executor', 'hsm_company_reconciler'
    ] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = role_name) THEN
            EXECUTE format(
                'GRANT EXECUTE ON FUNCTION public.company_upcast_task_metadata_v2_to_replay(JSONB), public.company_upcast_goal_v2_to_replay(JSONB), public.company_upcast_project_v2_to_replay(JSONB), public.company_event_replay_payload(TEXT, TEXT, INTEGER, JSONB) TO %I',
                role_name
            );
        END IF;
    END LOOP;
END
$$;

-- Extend the closed registry decoder allowlist without replacing the later
-- aggregate registrations that may have been added by concurrent migrations.
DO $do$
DECLARE
    definition TEXT;
    marker TEXT := $marker$
    RAISE EXCEPTION
        'no executable replay decoder for immutable event schema %/% v% (decoder %, mode %)',
$marker$;
    insertion TEXT := $insertion$
    IF p_aggregate_kind = 'task_metadata'
       AND schema_contract.decoder_ref = 'company_replay_task_metadata'
       AND schema_contract.compatibility_mode = 'upcast'
       AND schema_contract.upcaster_ref = 'company_upcast_task_metadata_v2_to_replay' THEN
        RETURN;
    END IF;
    IF p_aggregate_kind = 'goal'
       AND schema_contract.decoder_ref = 'company_replay_goal'
       AND schema_contract.compatibility_mode = 'upcast'
       AND schema_contract.upcaster_ref = 'company_upcast_goal_v2_to_replay' THEN
        RETURN;
    END IF;
    IF p_aggregate_kind = 'project'
       AND schema_contract.decoder_ref = 'company_replay_project'
       AND schema_contract.compatibility_mode = 'upcast'
       AND schema_contract.upcaster_ref = 'company_upcast_project_v2_to_replay' THEN
        RETURN;
    END IF;

$insertion$;
BEGIN
    SELECT pg_get_functiondef(
        'public.company_replay_registry_assert_event(text,text,integer)'::regprocedure
    ) INTO definition;
    IF definition NOT LIKE '%company_upcast_task_metadata_v2_to_replay%' THEN
        IF strpos(definition, marker) = 0 THEN
            RAISE EXCEPTION 'cannot locate replay registry decoder fallback';
        END IF;
        EXECUTE replace(definition, marker, insertion || marker);
    END IF;
END
$do$;

-- The generic payload dispatcher is the public normalization boundary for
-- replay/checkpoint callers.  Insert only the three new branches and retain
-- the existing task-state, HITL, and authority branches verbatim.
DO $do$
DECLARE
    definition TEXT;
    marker TEXT := $marker$
    RAISE EXCEPTION
        'no executable replay decoder for immutable event schema %/% v% (decoder %, mode %)',
$marker$;
    insertion TEXT := $insertion$
    IF p_aggregate_kind = 'task_metadata'
       AND p_schema_version = 1
       AND schema_contract.decoder_ref = 'company_replay_task_metadata' THEN
        RETURN jsonb_build_object(
            'event_type', p_event_type,
            'schema_version', 1,
            'from_metadata', public.company_snapshot_without_identity(
                CASE WHEN p_event -> 'from_metadata' = 'null'::JSONB THEN NULL ELSE p_event -> 'from_metadata' END,
                'task_id'
            ),
            'metadata', public.company_snapshot_without_identity(
                CASE WHEN p_event -> 'metadata' = 'null'::JSONB THEN NULL ELSE p_event -> 'metadata' END,
                'task_id'
            )
        );
    END IF;
    IF p_aggregate_kind = 'task_metadata'
       AND p_schema_version = 2
       AND schema_contract.decoder_ref = 'company_replay_task_metadata'
       AND schema_contract.compatibility_mode = 'upcast'
       AND schema_contract.upcaster_ref = 'company_upcast_task_metadata_v2_to_replay' THEN
        RETURN public.company_upcast_task_metadata_v2_to_replay(p_event);
    END IF;
    IF p_aggregate_kind = 'goal'
       AND p_schema_version = 1
       AND schema_contract.decoder_ref = 'company_replay_goal' THEN
        RETURN jsonb_build_object(
            'event_type', p_event_type,
            'schema_version', 1,
            'from_snapshot', public.company_snapshot_without_identity(
                CASE WHEN p_event -> 'from_snapshot' = 'null'::JSONB THEN NULL ELSE p_event -> 'from_snapshot' END,
                'goal_id'
            ),
            'snapshot', public.company_snapshot_without_identity(
                CASE WHEN p_event -> 'snapshot' = 'null'::JSONB THEN NULL ELSE p_event -> 'snapshot' END,
                'goal_id'
            )
        );
    END IF;
    IF p_aggregate_kind = 'goal'
       AND p_schema_version = 2
       AND schema_contract.decoder_ref = 'company_replay_goal'
       AND schema_contract.compatibility_mode = 'upcast'
       AND schema_contract.upcaster_ref = 'company_upcast_goal_v2_to_replay' THEN
        RETURN public.company_upcast_goal_v2_to_replay(p_event);
    END IF;
    IF p_aggregate_kind = 'project'
       AND p_schema_version = 1
       AND schema_contract.decoder_ref = 'company_replay_project' THEN
        RETURN jsonb_build_object(
            'event_type', p_event_type,
            'schema_version', 1,
            'from_snapshot', public.company_snapshot_without_identity(
                CASE WHEN p_event -> 'from_snapshot' = 'null'::JSONB THEN NULL ELSE p_event -> 'from_snapshot' END,
                'project_id'
            ),
            'snapshot', public.company_snapshot_without_identity(
                CASE WHEN p_event -> 'snapshot' = 'null'::JSONB THEN NULL ELSE p_event -> 'snapshot' END,
                'project_id'
            )
        );
    END IF;
    IF p_aggregate_kind = 'project'
       AND p_schema_version = 2
       AND schema_contract.decoder_ref = 'company_replay_project'
       AND schema_contract.compatibility_mode = 'upcast'
       AND schema_contract.upcaster_ref = 'company_upcast_project_v2_to_replay' THEN
        RETURN public.company_upcast_project_v2_to_replay(p_event);
    END IF;

$insertion$;
BEGIN
    SELECT pg_get_functiondef(
        'public.company_event_replay_payload(text,text,integer,jsonb)'::regprocedure
    ) INTO definition;
    IF definition NOT LIKE '%company_upcast_task_metadata_v2_to_replay%' THEN
        IF strpos(definition, marker) = 0 THEN
            RAISE EXCEPTION 'cannot locate replay payload decoder fallback';
        END IF;
        EXECUTE replace(definition, marker, insertion || marker);
    END IF;
END
$do$;

-- Existing replay functions are recreated below so mixed v1/v2 histories are
-- normalized at the event boundary.  The history registry guard remains the
-- first operation in each function.
CREATE OR REPLACE FUNCTION public.company_replay_task_metadata(
    p_company_id UUID,
    p_task_id UUID
) RETURNS TABLE(metadata JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_row RECORD;
    normalized_event JSONB;
    normalized_from_metadata JSONB;
    normalized_metadata JSONB;
    expected_version BIGINT := 1;
    accumulated_metadata JSONB := NULL;
    saw_event BOOLEAN := FALSE;
    saw_tombstone BOOLEAN := FALSE;
BEGIN
    PERFORM public.company_replay_registry_assert_history(
        'task_metadata', p_company_id, p_task_id
    );
    FOR event_row IN
        SELECT event.*
          FROM public.company_task_metadata_events AS event
         WHERE event.company_id = p_company_id
           AND event.task_id = p_task_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        normalized_event := public.company_event_replay_payload(
            'task_metadata', event_row.event_type, event_row.schema_version,
            to_jsonb(event_row)
        );
        normalized_from_metadata := CASE
            WHEN normalized_event -> 'from_metadata' = 'null'::JSONB THEN NULL
            ELSE normalized_event -> 'from_metadata'
        END;
        normalized_metadata := CASE
            WHEN normalized_event -> 'metadata' = 'null'::JSONB THEN NULL
            ELSE normalized_event -> 'metadata'
        END;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'task metadata event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF normalized_event ->> 'event_type' IS DISTINCT FROM 'task_metadata_baseline.v1'
               OR normalized_from_metadata IS NOT NULL
               OR normalized_metadata IS NULL THEN
                RAISE EXCEPTION 'task metadata version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_metadata := normalized_metadata;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'task metadata history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF normalized_from_metadata IS DISTINCT FROM accumulated_metadata THEN
                RAISE EXCEPTION 'task metadata event predecessor mismatch at version %',
                    event_row.aggregate_version USING ERRCODE = 'check_violation';
            END IF;
            IF normalized_event ->> 'event_type' = 'task_metadata_changed.v1'
               AND normalized_metadata IS NOT NULL THEN
                accumulated_metadata := normalized_metadata;
            ELSIF normalized_event ->> 'event_type' = 'task_deleted.v1'
                  AND normalized_metadata IS NULL THEN
                accumulated_metadata := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported task metadata event shape at version %',
                    event_row.aggregate_version USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'task metadata history not found' USING ERRCODE = 'no_data_found';
    END IF;
    metadata := accumulated_metadata;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_replay_goal(
    p_company_id UUID,
    p_goal_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_row RECORD;
    normalized_event JSONB;
    normalized_from_snapshot JSONB;
    normalized_snapshot JSONB;
    expected_version BIGINT := 1;
    accumulated_snapshot JSONB := NULL;
    saw_event BOOLEAN := FALSE;
    saw_tombstone BOOLEAN := FALSE;
BEGIN
    PERFORM public.company_replay_registry_assert_history('goal', p_company_id, p_goal_id);
    FOR event_row IN
        SELECT event.*
          FROM public.company_goal_events AS event
         WHERE event.company_id = p_company_id
           AND event.goal_id = p_goal_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        normalized_event := public.company_event_replay_payload(
            'goal', event_row.event_type, event_row.schema_version, to_jsonb(event_row)
        );
        normalized_from_snapshot := CASE
            WHEN normalized_event -> 'from_snapshot' = 'null'::JSONB THEN NULL
            ELSE normalized_event -> 'from_snapshot'
        END;
        normalized_snapshot := CASE
            WHEN normalized_event -> 'snapshot' = 'null'::JSONB THEN NULL
            ELSE normalized_event -> 'snapshot'
        END;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'goal event version gap: expected %, found %',
                expected_version, event_row.aggregate_version USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF normalized_event ->> 'event_type' IS DISTINCT FROM 'goal_baseline.v1'
               OR normalized_from_snapshot IS NOT NULL
               OR normalized_snapshot IS NULL THEN
                RAISE EXCEPTION 'goal version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := normalized_snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'goal history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF normalized_from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'goal event predecessor mismatch at version %',
                    event_row.aggregate_version USING ERRCODE = 'check_violation';
            END IF;
            IF normalized_event ->> 'event_type' = 'goal_changed.v1'
               AND normalized_snapshot IS NOT NULL THEN
                accumulated_snapshot := normalized_snapshot;
            ELSIF normalized_event ->> 'event_type' = 'goal_deleted.v1'
                  AND normalized_snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported goal event shape at version %',
                    event_row.aggregate_version USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'goal history not found' USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_replay_project(
    p_company_id UUID,
    p_project_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_row RECORD;
    normalized_event JSONB;
    normalized_from_snapshot JSONB;
    normalized_snapshot JSONB;
    expected_version BIGINT := 1;
    accumulated_snapshot JSONB := NULL;
    saw_event BOOLEAN := FALSE;
    saw_tombstone BOOLEAN := FALSE;
BEGIN
    PERFORM public.company_replay_registry_assert_history('project', p_company_id, p_project_id);
    FOR event_row IN
        SELECT event.*
          FROM public.company_project_events AS event
         WHERE event.company_id = p_company_id
           AND event.project_id = p_project_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        normalized_event := public.company_event_replay_payload(
            'project', event_row.event_type, event_row.schema_version, to_jsonb(event_row)
        );
        normalized_from_snapshot := CASE
            WHEN normalized_event -> 'from_snapshot' = 'null'::JSONB THEN NULL
            ELSE normalized_event -> 'from_snapshot'
        END;
        normalized_snapshot := CASE
            WHEN normalized_event -> 'snapshot' = 'null'::JSONB THEN NULL
            ELSE normalized_event -> 'snapshot'
        END;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'project event version gap: expected %, found %',
                expected_version, event_row.aggregate_version USING ERRCODE = 'check_violation';
        END IF;
        IF expected_version = 1 THEN
            IF normalized_event ->> 'event_type' IS DISTINCT FROM 'project_baseline.v1'
               OR normalized_from_snapshot IS NOT NULL
               OR normalized_snapshot IS NULL THEN
                RAISE EXCEPTION 'project version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := normalized_snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'project history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF normalized_from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'project event predecessor mismatch at version %',
                    event_row.aggregate_version USING ERRCODE = 'check_violation';
            END IF;
            IF normalized_event ->> 'event_type' = 'project_changed.v1'
               AND normalized_snapshot IS NOT NULL THEN
                accumulated_snapshot := normalized_snapshot;
            ELSIF normalized_event ->> 'event_type' = 'project_deleted.v1'
                  AND normalized_snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported project event shape at version %',
                    event_row.aggregate_version USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'project history not found' USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

-- New projection writes use v2 identities.  The transition functions compare
-- predecessor snapshots after stripping identity, allowing a v1 baseline to
-- be followed by a v2 event without rewriting the old row.
CREATE OR REPLACE FUNCTION public.company_task_metadata_append_transition(
    p_company_id UUID,
    p_task_id UUID,
    p_from_metadata JSONB,
    p_to_metadata JSONB
) RETURNS VOID
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE previous_event RECORD; from_metadata_v2 JSONB; metadata_v2 JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('task') THEN
        RETURN;
    END IF;
    IF p_from_metadata IS NULL THEN
        RAISE EXCEPTION 'task metadata transition is missing its predecessor' USING ERRCODE = 'check_violation';
    END IF;
    IF p_to_metadata IS NOT DISTINCT FROM p_from_metadata THEN RETURN; END IF;
    SELECT event.aggregate_version, event.event_type, event.metadata
      INTO previous_event
      FROM public.company_task_metadata_events AS event
     WHERE event.company_id = p_company_id AND event.task_id = p_task_id
     ORDER BY event.aggregate_version DESC LIMIT 1 FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'task metadata history has no baseline' USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type IN ('task_deleted.v1', 'task_deleted.v2') THEN
        RAISE EXCEPTION 'deleted task metadata history cannot be extended' USING ERRCODE = 'check_violation';
    END IF;
    IF public.company_snapshot_without_identity(previous_event.metadata, 'task_id')
       IS DISTINCT FROM p_from_metadata THEN
        RAISE EXCEPTION 'task metadata projection drift: event version % does not match the projection',
            previous_event.aggregate_version USING ERRCODE = 'check_violation';
    END IF;
    from_metadata_v2 := public.company_snapshot_with_identity(
        p_from_metadata, p_company_id, p_task_id, 'task_id'
    );
    metadata_v2 := public.company_snapshot_with_identity(
        p_to_metadata, p_company_id, p_task_id, 'task_id'
    );
    INSERT INTO public.company_task_metadata_events(
        company_id, task_id, aggregate_version, event_type, schema_version,
        from_metadata, metadata, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_task_id, previous_event.aggregate_version + 1,
        CASE WHEN p_to_metadata IS NULL THEN 'task_deleted.v2' ELSE 'task_metadata_changed.v2' END,
        2, from_metadata_v2, metadata_v2,
        COALESCE(NULLIF(current_setting('hsm.task_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.task_event_reason', true), ''),
        NULLIF(current_setting('hsm.task_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_task_metadata_baseline_before_insert()
RETURNS trigger LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    INSERT INTO public.company_task_metadata_events(
        company_id, task_id, aggregate_version, event_type, schema_version,
        from_metadata, metadata, actor
    ) VALUES (
        NEW.company_id, NEW.id, 1, 'task_metadata_baseline.v2', 2, NULL,
        public.company_snapshot_with_identity(
            public.company_task_metadata_snapshot_from_values(
                NEW.title, NEW.specification, NEW.owner_persona,
                NEW.assignee_agent_id, NEW.checked_out_by, NEW.checked_out_until,
                NEW.blocked_by_task_id, NEW.workspace_attachment_paths,
                NEW.capability_refs, '[]'::jsonb
            ), NEW.company_id, NEW.id, 'task_id'
        ),
        COALESCE(NULLIF(current_setting('hsm.task_event_actor', true), ''), session_user)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_goal_append_transition(
    p_company_id UUID, p_goal_id UUID, p_from_snapshot JSONB, p_to_snapshot JSONB
) RETURNS VOID LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE previous_event RECORD; from_snapshot_v2 JSONB; snapshot_v2 JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('goal') THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION 'goal transition is missing its predecessor' USING ERRCODE = 'check_violation';
    END IF;
    IF p_to_snapshot IS NOT DISTINCT FROM p_from_snapshot THEN RETURN; END IF;
    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event FROM public.company_goal_events AS event
     WHERE event.company_id = p_company_id AND event.goal_id = p_goal_id
     ORDER BY event.aggregate_version DESC LIMIT 1 FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'goal history has no baseline' USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type IN ('goal_deleted.v1', 'goal_deleted.v2') THEN
        RAISE EXCEPTION 'deleted goal history cannot be extended' USING ERRCODE = 'check_violation';
    END IF;
    IF public.company_snapshot_without_identity(previous_event.snapshot, 'goal_id')
       IS DISTINCT FROM p_from_snapshot THEN
        RAISE EXCEPTION 'goal projection drift: event version % does not match the projection',
            previous_event.aggregate_version USING ERRCODE = 'check_violation';
    END IF;
    from_snapshot_v2 := public.company_snapshot_with_identity(
        p_from_snapshot, p_company_id, p_goal_id, 'goal_id'
    );
    snapshot_v2 := public.company_snapshot_with_identity(
        p_to_snapshot, p_company_id, p_goal_id, 'goal_id'
    );
    INSERT INTO public.company_goal_events(
        company_id, goal_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_goal_id, previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL THEN 'goal_deleted.v2' ELSE 'goal_changed.v2' END,
        2, from_snapshot_v2, snapshot_v2,
        COALESCE(NULLIF(current_setting('hsm.goal_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.goal_event_reason', true), ''),
        NULLIF(current_setting('hsm.goal_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_goal_baseline_before_insert()
RETURNS trigger LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('goal') THEN
        RETURN NEW;
    END IF;
    INSERT INTO public.company_goal_events(
        company_id, goal_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor
    ) VALUES (
        NEW.company_id, NEW.id, 1, 'goal_baseline.v2', 2, NULL,
        public.company_snapshot_with_identity(
            public.company_goal_snapshot_from_values(
                NEW.title, NEW.description, NEW.status, NEW.parent_goal_id,
                NEW.sort_order, NEW.paperclip_goal_id, NEW.paperclip_snapshot
            ), NEW.company_id, NEW.id, 'goal_id'
        ),
        COALESCE(NULLIF(current_setting('hsm.goal_event_actor', true), ''), session_user)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_project_append_transition(
    p_company_id UUID, p_project_id UUID, p_from_snapshot JSONB, p_to_snapshot JSONB
) RETURNS VOID LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
DECLARE previous_event RECORD; from_snapshot_v2 JSONB; snapshot_v2 JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('project') THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION 'project transition is missing its predecessor' USING ERRCODE = 'check_violation';
    END IF;
    IF p_to_snapshot IS NOT DISTINCT FROM p_from_snapshot THEN RETURN; END IF;
    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event FROM public.company_project_events AS event
     WHERE event.company_id = p_company_id AND event.project_id = p_project_id
     ORDER BY event.aggregate_version DESC LIMIT 1 FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'project history has no baseline' USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type IN ('project_deleted.v1', 'project_deleted.v2') THEN
        RAISE EXCEPTION 'deleted project history cannot be extended' USING ERRCODE = 'check_violation';
    END IF;
    IF public.company_snapshot_without_identity(previous_event.snapshot, 'project_id')
       IS DISTINCT FROM p_from_snapshot THEN
        RAISE EXCEPTION 'project projection drift: event version % does not match the projection',
            previous_event.aggregate_version USING ERRCODE = 'check_violation';
    END IF;
    from_snapshot_v2 := public.company_snapshot_with_identity(
        p_from_snapshot, p_company_id, p_project_id, 'project_id'
    );
    snapshot_v2 := public.company_snapshot_with_identity(
        p_to_snapshot, p_company_id, p_project_id, 'project_id'
    );
    INSERT INTO public.company_project_events(
        company_id, project_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_project_id, previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL THEN 'project_deleted.v2' ELSE 'project_changed.v2' END,
        2, from_snapshot_v2, snapshot_v2,
        COALESCE(NULLIF(current_setting('hsm.project_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.project_event_reason', true), ''),
        NULLIF(current_setting('hsm.project_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_project_baseline_before_insert()
RETURNS trigger LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('project') THEN
        RETURN NEW;
    END IF;
    INSERT INTO public.company_project_events(
        company_id, project_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor
    ) VALUES (
        NEW.company_id, NEW.id, 1, 'project_baseline.v2', 2, NULL,
        public.company_snapshot_with_identity(
            public.company_project_snapshot_from_values(
                NEW.title, NEW.description, NEW.status, NEW.sort_order,
                NEW.parent_project_id, NEW.kind
            ), NEW.company_id, NEW.id, 'project_id'
        ),
        COALESCE(NULLIF(current_setting('hsm.project_event_actor', true), ''), session_user)
    );
    RETURN NEW;
END
$$;

REVOKE ALL ON FUNCTION public.company_task_metadata_append_transition(UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_task_metadata_baseline_before_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_goal_append_transition(UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_goal_baseline_before_insert() FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_project_append_transition(UUID, UUID, JSONB, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_project_baseline_before_insert() FROM PUBLIC;

COMMENT ON CONSTRAINT company_task_metadata_events_snapshot_identity_chk
    ON public.company_task_metadata_events IS
    'v2 task metadata snapshots must carry the same company_id/task_id as their immutable event row; legacy v1 rows remain replayable.';
COMMENT ON CONSTRAINT company_goal_events_snapshot_identity_chk
    ON public.company_goal_events IS
    'v2 goal snapshots must carry the same company_id/goal_id as their immutable event row; legacy v1 rows remain replayable.';
COMMENT ON CONSTRAINT company_project_events_snapshot_identity_chk
    ON public.company_project_events IS
    'v2 project snapshots must carry the same company_id/project_id as their immutable event row; legacy v1 rows remain replayable.';
