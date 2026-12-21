-- Explicit tenant/aggregate identity for the next generation of agent
-- snapshots.  Historical agent.*.v1 payloads remain byte-for-byte valid;
-- v2 rows carry their identity in the snapshot and are normalized back to the
-- v1 business shape only at the replay boundary.

ALTER TABLE public.company_agent_events
    DROP CONSTRAINT company_agent_events_schema_chk,
    DROP CONSTRAINT company_agent_events_kind_chk,
    DROP CONSTRAINT company_agent_events_shape_chk;

ALTER TABLE public.company_agent_events
    ADD CONSTRAINT company_agent_events_schema_chk
        CHECK (schema_version IN (1, 2)),
    ADD CONSTRAINT company_agent_events_kind_chk
        CHECK (event_type IN (
            'agent_baseline.v1', 'agent_changed.v1', 'agent_deleted.v1',
            'agent_baseline.v2', 'agent_changed.v2', 'agent_deleted.v2'
        )),
    ADD CONSTRAINT company_agent_events_shape_chk
        CHECK (
            (
                event_type IN ('agent_baseline.v1', 'agent_baseline.v2')
                AND schema_version = CASE
                    WHEN event_type LIKE '%.v1' THEN 1 ELSE 2 END
                AND aggregate_version = 1
                AND from_snapshot IS NULL
                AND snapshot IS NOT NULL
            )
            OR (
                event_type IN ('agent_changed.v1', 'agent_changed.v2')
                AND schema_version = CASE
                    WHEN event_type LIKE '%.v1' THEN 1 ELSE 2 END
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NOT NULL
                AND from_snapshot IS DISTINCT FROM snapshot
            )
            OR (
                event_type IN ('agent_deleted.v1', 'agent_deleted.v2')
                AND schema_version = CASE
                    WHEN event_type LIKE '%.v1' THEN 1 ELSE 2 END
                AND aggregate_version > 1
                AND from_snapshot IS NOT NULL
                AND snapshot IS NULL
            )
        ),
    ADD CONSTRAINT company_agent_events_snapshot_identity_chk
        CHECK (
            schema_version = 1
            OR (
                public.company_snapshot_identity_matches(
                    from_snapshot, company_id, agent_id, 'agent_id'
                )
                AND public.company_snapshot_identity_matches(
                    snapshot, company_id, agent_id, 'agent_id'
                )
            )
        );

INSERT INTO public.company_event_schema_registry(
    aggregate_kind, event_type, schema_version, decoder_ref,
    compatibility_mode, predecessor_schema_version, upcaster_ref, migration_ref
)
VALUES
    ('agent', 'agent_baseline.v2', 2, 'company_replay_agent', 'upcast', 1,
        'company_upcast_agent_v2_to_replay', 'migration:20260810470000'),
    ('agent', 'agent_changed.v2', 2, 'company_replay_agent', 'upcast', 1,
        'company_upcast_agent_v2_to_replay', 'migration:20260810470000'),
    ('agent', 'agent_deleted.v2', 2, 'company_replay_agent', 'upcast', 1,
        'company_upcast_agent_v2_to_replay', 'migration:20260810470000')
ON CONFLICT (aggregate_kind, event_type, schema_version) DO NOTHING;

CREATE OR REPLACE FUNCTION public.company_upcast_agent_v2_to_replay(
    p_event JSONB
) RETURNS JSONB
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_type TEXT := p_event ->> 'event_type';
    from_snapshot JSONB;
    snapshot JSONB;
BEGIN
    IF event_type NOT IN (
        'agent_baseline.v2', 'agent_changed.v2', 'agent_deleted.v2'
    ) OR p_event ->> 'schema_version' IS DISTINCT FROM '2' THEN
        RAISE EXCEPTION 'agent v2 upcaster received an unsupported event identity'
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
        from_snapshot, p_event ->> 'company_id', p_event ->> 'agent_id', 'agent_id'
    );
    PERFORM public.company_assert_snapshot_identity_text(
        snapshot, p_event ->> 'company_id', p_event ->> 'agent_id', 'agent_id'
    );

    RETURN jsonb_build_object(
        'event_type', regexp_replace(event_type, E'\\.v2$', '.v1'),
        'schema_version', 1,
        'from_snapshot', public.company_snapshot_without_identity(from_snapshot, 'agent_id'),
        'snapshot', public.company_snapshot_without_identity(snapshot, 'agent_id'),
        'upcasted_from_event_type', event_type,
        'upcasted_from_schema_version', 2,
        'upcaster_ref', 'company_upcast_agent_v2_to_replay'
    );
END
$$;
REVOKE ALL ON FUNCTION public.company_upcast_agent_v2_to_replay(JSONB) FROM PUBLIC;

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
                'GRANT EXECUTE ON FUNCTION public.company_upcast_agent_v2_to_replay(JSONB), public.company_event_replay_payload(TEXT, TEXT, INTEGER, JSONB) TO %I',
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
    IF p_aggregate_kind = 'agent'
       AND schema_contract.decoder_ref = 'company_replay_agent'
       AND schema_contract.compatibility_mode = 'upcast'
       AND schema_contract.upcaster_ref = 'company_upcast_agent_v2_to_replay' THEN
        RETURN;
    END IF;

$insertion$;
BEGIN
    SELECT pg_get_functiondef(
        'public.company_replay_registry_assert_event(text,text,integer)'::regprocedure
    ) INTO definition;
    IF definition NOT LIKE '%company_upcast_agent_v2_to_replay%' THEN
        IF strpos(definition, marker) = 0 THEN
            RAISE EXCEPTION 'cannot locate replay registry decoder fallback';
        END IF;
        EXECUTE replace(definition, marker, insertion || marker);
    END IF;
END
$do$;

-- Add the agent branches to the generic normalization dispatcher.  v1 is a
-- no-op business-shape normalization; v2 validates identity and strips only
-- the two transport identity fields.
DO $do$
DECLARE
    definition TEXT;
    marker TEXT := $marker$
    RAISE EXCEPTION
        'no executable replay decoder for immutable event schema %/% v% (decoder %, mode %)',
$marker$;
    insertion TEXT := $insertion$
    IF p_aggregate_kind = 'agent'
       AND p_schema_version = 1
       AND schema_contract.compatibility_mode IN ('baseline', 'compatible')
       AND schema_contract.decoder_ref = 'company_replay_agent' THEN
        RETURN jsonb_build_object(
            'event_type', p_event_type,
            'schema_version', 1,
            'from_snapshot', p_event -> 'from_snapshot',
            'snapshot', p_event -> 'snapshot'
        );
    END IF;
    IF p_aggregate_kind = 'agent'
       AND p_schema_version = 2
       AND schema_contract.compatibility_mode = 'upcast'
       AND schema_contract.decoder_ref = 'company_replay_agent'
       AND schema_contract.upcaster_ref = 'company_upcast_agent_v2_to_replay' THEN
        RETURN public.company_upcast_agent_v2_to_replay(p_event);
    END IF;

$insertion$;
BEGIN
    SELECT pg_get_functiondef(
        'public.company_event_replay_payload(text,text,integer,jsonb)'::regprocedure
    ) INTO definition;
    IF definition NOT LIKE '%company_upcast_agent_v2_to_replay%' THEN
        IF strpos(definition, marker) = 0 THEN
            RAISE EXCEPTION 'cannot locate replay payload decoder fallback';
        END IF;
        EXECUTE replace(definition, marker, insertion || marker);
    END IF;
END
$do$;

-- New agent transitions append identity-bearing v2 rows.  The predecessor is
-- normalized before comparison so a migration baseline followed by a v2
-- transition remains a valid mixed history.
CREATE OR REPLACE FUNCTION public.company_agent_append_transition(
    p_company_id UUID,
    p_agent_id UUID,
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
    previous_snapshot JSONB;
BEGIN
    IF public.company_projection_rebuild_authorized('agent') THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION 'agent transition is missing its predecessor'
            USING ERRCODE = 'check_violation';
    END IF;
    IF p_to_snapshot IS NOT DISTINCT FROM p_from_snapshot THEN
        RETURN;
    END IF;

    SELECT event.aggregate_version, event.event_type, event.schema_version,
           event.snapshot
      INTO previous_event
      FROM public.company_agent_events AS event
     WHERE event.company_id = p_company_id
       AND event.agent_id = p_agent_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'agent history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type IN ('agent_deleted.v1', 'agent_deleted.v2') THEN
        RAISE EXCEPTION 'deleted agent history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;

    previous_snapshot := CASE
        WHEN previous_event.schema_version = 2
        THEN public.company_snapshot_without_identity(previous_event.snapshot, 'agent_id')
        ELSE previous_event.snapshot
    END;
    IF previous_snapshot IS DISTINCT FROM p_from_snapshot THEN
        RAISE EXCEPTION
            'agent projection drift: event version % does not match the projection',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;

    INSERT INTO public.company_agent_events(
        company_id, agent_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id,
        p_agent_id,
        previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL
             THEN 'agent_deleted.v2'
             ELSE 'agent_changed.v2'
        END,
        2,
        public.company_snapshot_with_identity(
            p_from_snapshot, p_company_id, p_agent_id, 'agent_id'
        ),
        public.company_snapshot_with_identity(
            p_to_snapshot, p_company_id, p_agent_id, 'agent_id'
        ),
        COALESCE(NULLIF(current_setting('hsm.agent_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.agent_event_reason', true), ''),
        NULLIF(current_setting('hsm.agent_event_source_revision', true), '')
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_agent_baseline_before_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('agent') THEN
        RETURN NEW;
    END IF;
    INSERT INTO public.company_agent_events(
        company_id, agent_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor
    ) VALUES (
        NEW.company_id,
        NEW.id,
        1,
        'agent_baseline.v2',
        2,
        NULL,
        public.company_snapshot_with_identity(
            public.company_agent_snapshot_from_values(
                NEW.name,
                NEW.role,
                NEW.title,
                NEW.capabilities,
                NEW.reports_to,
                NEW.adapter_type,
                NEW.adapter_config,
                NEW.budget_monthly_cents,
                NEW.briefing,
                NEW.status,
                NEW.sort_order
            ),
            NEW.company_id,
            NEW.id,
            'agent_id'
        ),
        COALESCE(NULLIF(current_setting('hsm.agent_event_actor', true), ''), session_user)
    );
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_replay_agent(
    p_company_id UUID,
    p_agent_id UUID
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
    PERFORM public.company_replay_registry_assert_history('agent', p_company_id, p_agent_id);

    FOR event_row IN
        SELECT event.aggregate_version,
               event.event_type,
               event.schema_version,
               to_jsonb(event) AS event_json
          FROM public.company_agent_events AS event
         WHERE event.company_id = p_company_id
           AND event.agent_id = p_agent_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'agent event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;

        normalized_event := public.company_event_replay_payload(
            'agent', event_row.event_type, event_row.schema_version, event_row.event_json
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
            IF normalized_event ->> 'event_type' IS DISTINCT FROM 'agent_baseline.v1'
               OR normalized_from_snapshot IS NOT NULL
               OR normalized_snapshot IS NULL THEN
                RAISE EXCEPTION 'agent version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := normalized_snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'agent history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF normalized_from_snapshot IS DISTINCT FROM accumulated_snapshot THEN
                RAISE EXCEPTION 'agent event predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF normalized_event ->> 'event_type' = 'agent_changed.v1'
               AND normalized_snapshot IS NOT NULL THEN
                accumulated_snapshot := normalized_snapshot;
            ELSIF normalized_event ->> 'event_type' = 'agent_deleted.v1'
                  AND normalized_snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported agent event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;

    IF NOT saw_event THEN
        RAISE EXCEPTION 'agent history not found' USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;
