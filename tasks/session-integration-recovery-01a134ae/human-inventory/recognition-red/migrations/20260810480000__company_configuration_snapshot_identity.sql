-- Explicit tenant/aggregate identity for the next generation of company
-- configuration snapshots.  The companies projection has `id` but no separate
-- tenant column; v2 embeds both `id` and the event tenant as `company_id`, then
-- validates and retains those fields at replay.
-- Historical company.*.v1 rows remain immutable and valid.

ALTER TABLE public.company_configuration_events
    DROP CONSTRAINT company_configuration_events_schema_chk,
    DROP CONSTRAINT company_configuration_events_kind_chk,
    DROP CONSTRAINT company_configuration_events_shape_chk;

ALTER TABLE public.company_configuration_events
    ADD CONSTRAINT company_configuration_events_schema_chk
        CHECK (schema_version IN (1, 2)),
    ADD CONSTRAINT company_configuration_events_kind_chk
        CHECK (event_type IN (
            'company_baseline.v1', 'company_changed.v1',
            'company_deleted.v1', 'company_baseline.v2',
            'company_changed.v2', 'company_deleted.v2'
        )),
    ADD CONSTRAINT company_configuration_events_shape_chk
        CHECK (
            (
                event_type IN ('company_baseline.v1', 'company_baseline.v2')
                AND schema_version = CASE
                    WHEN event_type LIKE '%.v1' THEN 1 ELSE 2 END
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL
            )
            OR (
                event_type IN ('company_changed.v1', 'company_changed.v2')
                AND schema_version = CASE
                    WHEN event_type LIKE '%.v1' THEN 1 ELSE 2 END
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot
            )
            OR (
                event_type IN ('company_deleted.v1', 'company_deleted.v2')
                AND schema_version = CASE
                    WHEN event_type LIKE '%.v1' THEN 1 ELSE 2 END
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL
            )
        ),
    ADD CONSTRAINT company_configuration_events_snapshot_identity_chk
        CHECK (
            schema_version = 1
            OR (
                public.company_snapshot_identity_matches(
                    from_snapshot, company_id, company_id, 'id'
                )
                AND public.company_snapshot_identity_matches(
                    snapshot, company_id, company_id, 'id'
                )
            )
        );

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
)
VALUES
    ('company', 'company_baseline.v2', 2, 'company_replay_company', 'upcast', 1,
        'company_upcast_company_v2_to_replay', 'migration:20260810480000'),
    ('company', 'company_changed.v2', 2, 'company_replay_company', 'upcast', 1,
        'company_upcast_company_v2_to_replay', 'migration:20260810480000'),
    ('company', 'company_deleted.v2', 2, 'company_replay_company', 'upcast', 1,
        'company_upcast_company_v2_to_replay', 'migration:20260810480000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

CREATE OR REPLACE FUNCTION public.company_upcast_company_v2_to_replay(
    p_event JSONB
) RETURNS JSONB
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_type TEXT := p_event ->> 'event_type';
    company_id TEXT := p_event ->> 'company_id';
    from_snapshot JSONB;
    snapshot JSONB;
BEGIN
    IF event_type NOT IN (
        'company_baseline.v2', 'company_changed.v2', 'company_deleted.v2'
    ) OR p_event ->> 'schema_version' IS DISTINCT FROM '2' THEN
        RAISE EXCEPTION 'company v2 upcaster received an unsupported event identity'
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

    -- Company snapshots are canonical full-row images.  Unlike aggregate
    -- payloads whose identity is transport-only, retain id/company_id in the
    -- normalized replay shape after validating both against the event tenant.
    PERFORM public.company_assert_snapshot_identity_text(
        from_snapshot, company_id, company_id, 'id'
    );
    PERFORM public.company_assert_snapshot_identity_text(
        snapshot, company_id, company_id, 'id'
    );

    RETURN jsonb_build_object(
        'event_type', regexp_replace(event_type, E'\\.v2$', '.v1'),
        'schema_version', 1,
        'from_snapshot', from_snapshot,
        'snapshot', snapshot,
        'upcasted_from_event_type', event_type,
        'upcasted_from_schema_version', 2,
        'upcaster_ref', 'company_upcast_company_v2_to_replay'
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_upcast_company_v2_to_replay(JSONB) FROM PUBLIC;

DO $$
DECLARE
    role_name TEXT;
BEGIN
    FOREACH role_name IN ARRAY ARRAY[
        'hsm_admin', 'hsm_company_runtime', 'hsm_company_readonly',
        'hsm_company_executor', 'hsm_company_reconciler'
    ] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = role_name) THEN
            EXECUTE format(
                'GRANT EXECUTE ON FUNCTION public.company_upcast_company_v2_to_replay(JSONB), public.company_event_replay_payload(TEXT, TEXT, INTEGER, JSONB) TO %I',
                role_name
            );
        END IF;
    END LOOP;
END
$$;

-- Extend the closed replay decoder allowlist without replacing later decoder
-- branches installed by the shared registry migrations.
DO $do$
DECLARE
    definition TEXT;
    marker TEXT := $marker$
    RAISE EXCEPTION
        'no executable replay decoder for immutable event schema %/% v% (decoder %, mode %)',
$marker$;
    insertion TEXT := $insertion$
    IF p_aggregate_kind = 'company'
       AND schema_contract.decoder_ref = 'company_replay_company'
       AND schema_contract.compatibility_mode = 'upcast'
       AND schema_contract.upcaster_ref = 'company_upcast_company_v2_to_replay' THEN
        RETURN;
    END IF;

$insertion$;
BEGIN
    SELECT pg_get_functiondef(
        'public.company_replay_registry_assert_event(text,text,integer)'::regprocedure
    ) INTO definition;
    IF definition NOT LIKE '%company_upcast_company_v2_to_replay%' THEN
        IF strpos(definition, marker) = 0 THEN
            RAISE EXCEPTION 'cannot locate replay registry decoder fallback';
        END IF;
        EXECUTE replace(definition, marker, insertion || marker);
    END IF;
END
$do$;

-- Add the company branches to the generic normalization dispatcher.  v1 is a
-- no-op full-row normalization; v2 validates and retains embedded identity.
DO $do$
DECLARE
    definition TEXT;
    marker TEXT := $marker$
    RAISE EXCEPTION
        'no executable replay decoder for immutable event schema %/% v% (decoder %, mode %)',
$marker$;
    insertion TEXT := $insertion$
    IF p_aggregate_kind = 'company'
       AND p_schema_version = 1
       AND schema_contract.compatibility_mode IN ('baseline', 'compatible')
       AND schema_contract.decoder_ref = 'company_replay_company' THEN
        RETURN jsonb_build_object(
            'event_type', p_event_type,
            'schema_version', 1,
            'from_snapshot', public.company_snapshot_with_identity(
                CASE WHEN p_event -> 'from_snapshot' = 'null'::JSONB
                     THEN NULL ELSE p_event -> 'from_snapshot' END,
                (p_event ->> 'company_id')::UUID,
                (p_event ->> 'company_id')::UUID,
                'id'
            ),
            'snapshot', public.company_snapshot_with_identity(
                CASE WHEN p_event -> 'snapshot' = 'null'::JSONB
                     THEN NULL ELSE p_event -> 'snapshot' END,
                (p_event ->> 'company_id')::UUID,
                (p_event ->> 'company_id')::UUID,
                'id'
            )
        );
    END IF;
    IF p_aggregate_kind = 'company'
       AND p_schema_version = 2
       AND schema_contract.compatibility_mode = 'upcast'
       AND schema_contract.decoder_ref = 'company_replay_company'
       AND schema_contract.upcaster_ref = 'company_upcast_company_v2_to_replay' THEN
        RETURN public.company_upcast_company_v2_to_replay(p_event);
    END IF;

$insertion$;
BEGIN
    SELECT pg_get_functiondef(
        'public.company_event_replay_payload(text,text,integer,jsonb)'::regprocedure
    ) INTO definition;
    IF definition NOT LIKE '%company_upcast_company_v2_to_replay%' THEN
        IF strpos(definition, marker) = 0 THEN
            RAISE EXCEPTION 'cannot locate replay payload decoder fallback';
        END IF;
        EXECUTE replace(definition, marker, insertion || marker);
    END IF;
END
$do$;

-- New company transitions append identity-bearing v2 rows.  Existing v1
-- predecessors are canonicalized with the same embedded `id`/`company_id`
-- shape before comparison, so a restored v1 baseline can be followed by v2.
CREATE OR REPLACE FUNCTION public.company_configuration_append_transition(
    p_company_id UUID,
    p_from_snapshot JSONB,
    p_to_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    previous_event RECORD;
    normalized_from JSONB;
    normalized_to JSONB;
    previous_snapshot JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('company') THEN
        RETURN;
    END IF;
    normalized_from := public.company_snapshot_with_identity(
        p_from_snapshot, p_company_id, p_company_id, 'id'
    );
    normalized_to := public.company_snapshot_with_identity(
        p_to_snapshot, p_company_id, p_company_id, 'id'
    );
    IF normalized_from IS NULL THEN
        RAISE EXCEPTION 'company transition is missing its predecessor'
            USING ERRCODE = 'check_violation';
    END IF;
    IF normalized_to IS NOT DISTINCT FROM normalized_from THEN
        RETURN;
    END IF;

    SELECT event.aggregate_version, event.event_type, event.schema_version,
           event.snapshot
      INTO previous_event
      FROM public.company_configuration_events AS event
     WHERE event.company_id = p_company_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'company configuration history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type IN ('company_deleted.v1', 'company_deleted.v2') THEN
        RAISE EXCEPTION 'deleted company history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    previous_snapshot := public.company_snapshot_with_identity(
        previous_event.snapshot, p_company_id, p_company_id, 'id'
    );
    IF previous_snapshot IS DISTINCT FROM normalized_from THEN
        RAISE EXCEPTION
            'company projection drift: event version % does not match the projection',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;

    INSERT INTO public.company_configuration_events(
        company_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id,
        previous_event.aggregate_version + 1,
        CASE WHEN normalized_to IS NULL
             THEN 'company_deleted.v2'
             ELSE 'company_changed.v2'
        END,
        2,
        normalized_from,
        normalized_to,
        COALESCE(NULLIF(current_setting('hsm.company_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.company_event_reason', true), ''),
        NULLIF(current_setting('hsm.company_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_configuration_baseline_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('company') THEN
        RETURN NEW;
    END IF;
    INSERT INTO public.company_configuration_events(
        company_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor
    ) VALUES (
        NEW.id, 1, 'company_baseline.v2', 2, NULL,
        public.company_snapshot_with_identity(
            to_jsonb(NEW), NEW.id, NEW.id, 'id'
        ),
        COALESCE(NULLIF(current_setting('hsm.company_event_actor', true), ''), session_user)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_replay_company(
    p_company_id UUID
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
    PERFORM public.company_replay_registry_assert_history('company', p_company_id, p_company_id);

    FOR event_row IN
        SELECT event.aggregate_version,
               event.event_type,
               event.schema_version,
               to_jsonb(event) AS event_json
          FROM public.company_configuration_events AS event
         WHERE event.company_id = p_company_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'company event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;

        normalized_event := public.company_event_replay_payload(
            'company', event_row.event_type, event_row.schema_version, event_row.event_json
        );
        normalized_from_snapshot := CASE
            WHEN normalized_event -> 'from_snapshot' = 'null'::JSONB THEN NULL
            ELSE normalized_event -> 'from_snapshot'
        END;
        normalized_snapshot := CASE
            WHEN normalized_event -> 'snapshot' = 'null'::JSONB THEN NULL
            ELSE normalized_event -> 'snapshot'
        END;

        IF expected_version = 1 THEN
            IF normalized_event ->> 'event_type' IS DISTINCT FROM 'company_baseline.v1'
               OR normalized_from_snapshot IS NOT NULL
               OR normalized_snapshot IS NULL THEN
                RAISE EXCEPTION 'company version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := normalized_snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'company history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF normalized_from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'company predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF normalized_event ->> 'event_type' = 'company_changed.v1'
               AND normalized_snapshot IS NOT NULL THEN
                accumulated_snapshot := normalized_snapshot;
            ELSIF normalized_event ->> 'event_type' = 'company_deleted.v1'
                  AND normalized_snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported company event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'company history not found' USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_configuration_projection_drift(
    p_company_id UUID
) RETURNS TABLE(
    company_id UUID,
    projected_snapshot JSONB,
    replayed_snapshot JSONB,
    aggregate_version BIGINT,
    has_drift BOOLEAN,
    drift_kind TEXT
)
LANGUAGE sql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
    SELECT replayed.company_id,
           CASE WHEN company.id IS NULL THEN NULL
                ELSE public.company_snapshot_with_identity(
                    to_jsonb(company), replayed.company_id,
                    replayed.company_id, 'id'
                )
           END,
           replayed.replayed_snapshot,
           replayed.aggregate_version,
           CASE
               WHEN replayed.deleted AND company.id IS NULL THEN FALSE
               WHEN NOT replayed.deleted AND company.id IS NOT NULL
                    AND public.company_snapshot_with_identity(
                        to_jsonb(company), replayed.company_id,
                        replayed.company_id, 'id'
                    ) IS NOT DISTINCT FROM replayed.replayed_snapshot THEN FALSE
               ELSE TRUE
           END,
           CASE
               WHEN replayed.deleted AND company.id IS NULL THEN 'deleted_in_sync'
               WHEN replayed.deleted AND company.id IS NOT NULL THEN 'deleted_projection_present'
               WHEN company.id IS NULL THEN 'projection_missing'
               WHEN public.company_snapshot_with_identity(
                        to_jsonb(company), replayed.company_id,
                        replayed.company_id, 'id'
                    ) IS DISTINCT FROM replayed.replayed_snapshot THEN 'snapshot_mismatch'
               ELSE 'in_sync'
           END
      FROM (
          SELECT $1::UUID AS company_id,
                 replay.snapshot AS replayed_snapshot,
                 replay.aggregate_version,
                 replay.deleted
            FROM public.company_replay_company($1) AS replay
      ) AS replayed
      LEFT JOIN public.companies AS company
        ON company.id = replayed.company_id
$$;

-- The company checkpoint/repair wrappers already call company_replay_company;
-- preserve their privileges while exposing the new upcaster to runtime roles.
REVOKE ALL ON FUNCTION public.company_upcast_company_v2_to_replay(JSONB) FROM PUBLIC;

COMMENT ON FUNCTION public.company_replay_company(UUID) IS
    'Deterministically replays the complete companies row, including policy/context configuration; v2 snapshots validate and retain id/company_id.';
