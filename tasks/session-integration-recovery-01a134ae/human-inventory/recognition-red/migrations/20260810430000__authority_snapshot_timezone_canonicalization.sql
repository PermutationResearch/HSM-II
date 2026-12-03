-- Authority snapshots contain timestamptz values.  JSON conversion uses the
-- session timezone, so the same instant was serialized as `-04:00` by the
-- fixture connection and `+00` by a runtime pool connection.  Treat the
-- instant as canonical evidence, not the session's display offset.

CREATE OR REPLACE FUNCTION public.company_authority_snapshot_timestamp_normalize(
    p_value JSONB
) RETURNS JSONB
LANGUAGE plpgsql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
DECLARE parsed TIMESTAMPTZ;
BEGIN
    IF p_value IS NULL OR p_value = 'null'::JSONB THEN
        RETURN 'null'::JSONB;
    END IF;
    IF jsonb_typeof(p_value) <> 'string' THEN
        RETURN p_value;
    END IF;
    BEGIN
        parsed := (p_value #>> '{}')::TIMESTAMPTZ;
        RETURN to_jsonb(to_char(
            parsed AT TIME ZONE 'UTC',
            'YYYY-MM-DD"T"HH24:MI:SS.US"Z"'
        ));
    EXCEPTION WHEN OTHERS THEN
        -- Shape validation remains the authority boundary.  Preserve an
        -- invalid legacy value here so the existing validator can reject it
        -- with its normal, explicit error.
        RETURN p_value;
    END;
END
$$;

CREATE OR REPLACE FUNCTION public.company_authority_snapshot_normalize(
    p_aggregate_kind TEXT,
    p_snapshot JSONB
) RETURNS JSONB
LANGUAGE plpgsql IMMUTABLE PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_snapshot IS NULL OR p_snapshot = 'null'::JSONB THEN
        RETURN NULL;
    ELSIF p_aggregate_kind = 'principal_token' THEN
        RETURN jsonb_build_object(
            'id', p_snapshot -> 'id',
            'company_id', p_snapshot -> 'company_id',
            'principal', p_snapshot -> 'principal',
            'principal_kind', p_snapshot -> 'principal_kind',
            'principal_id', p_snapshot -> 'principal_id',
            'token_hash_fingerprint', p_snapshot -> 'token_hash_fingerprint',
            'token_hash_present', p_snapshot -> 'token_hash_present',
            'status', p_snapshot -> 'status',
            'expires_at', public.company_authority_snapshot_timestamp_normalize(
                p_snapshot -> 'expires_at'),
            'created_by', p_snapshot -> 'created_by',
            'last_used_at', public.company_authority_snapshot_timestamp_normalize(
                p_snapshot -> 'last_used_at'),
            'revoked_at', public.company_authority_snapshot_timestamp_normalize(
                p_snapshot -> 'revoked_at'),
            'revoked_by', p_snapshot -> 'revoked_by',
            'revocation_reason', p_snapshot -> 'revocation_reason',
            'rotated_from', p_snapshot -> 'rotated_from',
            'created_at', public.company_authority_snapshot_timestamp_normalize(
                p_snapshot -> 'created_at')
        );
    ELSIF p_aggregate_kind = 'delegation' THEN
        RETURN jsonb_build_object(
            'id', p_snapshot -> 'id',
            'company_id', p_snapshot -> 'company_id',
            'grantor', p_snapshot -> 'grantor',
            'grantee', p_snapshot -> 'grantee',
            'grantor_kind', p_snapshot -> 'grantor_kind',
            'grantor_id', p_snapshot -> 'grantor_id',
            'grantee_kind', p_snapshot -> 'grantee_kind',
            'grantee_id', p_snapshot -> 'grantee_id',
            'action_scope', p_snapshot -> 'action_scope',
            'status', p_snapshot -> 'status',
            'expires_at', public.company_authority_snapshot_timestamp_normalize(
                p_snapshot -> 'expires_at'),
            'metadata', public.company_authority_safe_json(p_snapshot -> 'metadata'),
            'revoked_at', public.company_authority_snapshot_timestamp_normalize(
                p_snapshot -> 'revoked_at'),
            'revoked_by', p_snapshot -> 'revoked_by',
            'revocation_reason', p_snapshot -> 'revocation_reason',
            'parent_delegation_id', p_snapshot -> 'parent_delegation_id',
            'depth', p_snapshot -> 'depth',
            'redelegable', p_snapshot -> 'redelegable',
            'created_at', public.company_authority_snapshot_timestamp_normalize(
                p_snapshot -> 'created_at')
        );
    ELSE
        RAISE EXCEPTION 'unsupported authority aggregate kind %', p_aggregate_kind
            USING ERRCODE = 'check_violation';
    END IF;
END
$$;

-- Existing v1 history is immutable.  Compare the predecessor after the same
-- normalization used for the live projection, so a legacy offset cannot block
-- a valid transition made by a pool in another timezone.
CREATE OR REPLACE FUNCTION public.company_authority_append_transition(
    p_aggregate_kind TEXT,
    p_company_id UUID,
    p_aggregate_id UUID,
    p_from_snapshot JSONB,
    p_to_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    previous_event RECORD;
    normalized_from JSONB;
    normalized_to JSONB;
    previous_snapshot JSONB;
    changed_type TEXT;
    deleted_type TEXT;
BEGIN
    IF public.company_projection_rebuild_authorized(p_aggregate_kind) THEN
        RETURN;
    END IF;
    PERFORM public.company_authority_assert_tenant(p_company_id);
    PERFORM pg_advisory_xact_lock(
        hashtext(p_company_id::TEXT),
        hashtext(p_aggregate_kind || ':' || p_aggregate_id::TEXT)
    );
    normalized_from := public.company_authority_snapshot_normalize(
        p_aggregate_kind, p_from_snapshot);
    normalized_to := public.company_authority_snapshot_normalize(
        p_aggregate_kind, p_to_snapshot);
    IF normalized_to IS NOT DISTINCT FROM normalized_from THEN
        RETURN;
    END IF;
    IF NOT public.company_authority_snapshot_is_valid(p_aggregate_kind, normalized_from)
       OR NOT public.company_replay_snapshot_identity_matches(
           normalized_from, p_company_id, p_aggregate_id, 'id'
       )
       OR (
           p_to_snapshot IS NOT NULL
           AND (
               NOT public.company_authority_snapshot_is_valid(p_aggregate_kind, normalized_to)
               OR NOT public.company_replay_snapshot_identity_matches(
                   normalized_to, p_company_id, p_aggregate_id, 'id'
               )
           )
       ) THEN
        RAISE EXCEPTION 'authority transition identity or shape is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT event.aggregate_version, event.event_type, event.schema_version,
           event.snapshot, to_jsonb(event) AS event_json
      INTO previous_event
      FROM public.company_authority_events AS event
     WHERE event.company_id = p_company_id
       AND event.aggregate_kind = p_aggregate_kind
       AND event.aggregate_id = p_aggregate_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'authority history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type IN ('principal_token_deleted.v1', 'delegation_deleted.v1') THEN
        RAISE EXCEPTION 'deleted authority history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    previous_snapshot := public.company_authority_snapshot_normalize(
        p_aggregate_kind, previous_event.snapshot);
    IF previous_snapshot IS DISTINCT FROM normalized_from THEN
        RAISE EXCEPTION 'authority projection drift at event version %',
            previous_event.aggregate_version USING ERRCODE = 'check_violation';
    END IF;
    changed_type := CASE p_aggregate_kind
        WHEN 'principal_token' THEN 'principal_token_changed.v1'
        WHEN 'delegation' THEN 'delegation_changed.v1'
    END;
    deleted_type := CASE p_aggregate_kind
        WHEN 'principal_token' THEN 'principal_token_deleted.v1'
        WHEN 'delegation' THEN 'delegation_deleted.v1'
    END;
    INSERT INTO public.company_authority_events(
        company_id, aggregate_kind, aggregate_id, aggregate_version, event_type,
        schema_version, from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id, p_aggregate_kind, p_aggregate_id,
        previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL THEN deleted_type ELSE changed_type END,
        1, normalized_from, CASE WHEN p_to_snapshot IS NULL THEN NULL ELSE normalized_to END,
        COALESCE(
            public.company_authority_trusted_setting('hsm.authority_event_actor'),
            public.company_authority_trusted_setting('hsm.event_actor'),
            session_user
        ),
        COALESCE(
            public.company_authority_trusted_setting('hsm.authority_event_reason'),
            CASE
                WHEN COALESCE(normalized_to ->> 'revocation_reason',
                              normalized_from ->> 'revocation_reason') IS NULL THEN NULL
                ELSE 'sha256:' || public.company_authority_text_digest(
                    COALESCE(normalized_to ->> 'revocation_reason',
                             normalized_from ->> 'revocation_reason')
                )
            END
        ),
        public.company_authority_trusted_setting('hsm.authority_event_source_revision')
    );
END
$$;

-- Replay v1 history through the new normalizer before the registry decoder.
-- This preserves immutable legacy payloads while allowing mixed session
-- offsets across historical and newly appended events.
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
    event_json JSONB;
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
        SELECT event.aggregate_version, event.event_type, event.schema_version,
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
        event_json := event_row.event_json;
        IF event_row.schema_version = 1 THEN
            event_json := jsonb_set(
                event_json, '{from_snapshot}',
                COALESCE(public.company_authority_snapshot_normalize(
                    p_aggregate_kind, NULLIF(event_json -> 'from_snapshot', 'null'::JSONB)),
                    'null'::JSONB), TRUE);
            event_json := jsonb_set(
                event_json, '{snapshot}',
                COALESCE(public.company_authority_snapshot_normalize(
                    p_aggregate_kind, NULLIF(event_json -> 'snapshot', 'null'::JSONB)),
                    'null'::JSONB), TRUE);
        END IF;
        normalized_event := public.company_authority_event_replay_payload(
            p_aggregate_kind, event_row.event_type, event_row.schema_version, event_json);
        normalized_event_type := normalized_event ->> 'event_type';
        normalized_from := NULLIF(normalized_event -> 'from_snapshot', 'null'::JSONB);
        normalized_snapshot := NULLIF(normalized_event -> 'snapshot', 'null'::JSONB);

        IF normalized_from IS NOT NULL
           AND NOT public.company_authority_snapshot_is_valid(p_aggregate_kind, normalized_from) THEN
            RAISE EXCEPTION 'authority predecessor shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        IF normalized_snapshot IS NOT NULL
           AND NOT public.company_authority_snapshot_is_valid(p_aggregate_kind, normalized_snapshot) THEN
            RAISE EXCEPTION 'authority snapshot shape is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        PERFORM public.company_assert_replay_snapshot_identity(
            normalized_from, p_company_id, p_aggregate_id, 'id', 'authority predecessor');
        PERFORM public.company_assert_replay_snapshot_identity(
            normalized_snapshot, p_company_id, p_aggregate_id, 'id', 'authority snapshot');

        IF p_aggregate_kind = 'principal_token' THEN
            IF expected_version = 1 THEN
                IF normalized_event_type IS DISTINCT FROM 'principal_token_baseline.v1'
                   OR normalized_from IS NOT NULL OR normalized_snapshot IS NULL THEN
                    RAISE EXCEPTION 'principal-token version 1 must be a complete baseline'
                        USING ERRCODE = 'check_violation';
                END IF;
            ELSIF normalized_event_type NOT IN (
                'principal_token_changed.v1', 'principal_token_deleted.v1') THEN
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

REVOKE ALL ON FUNCTION public.company_authority_snapshot_timestamp_normalize(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_authority_snapshot_normalize(TEXT, JSONB) FROM PUBLIC;

-- The helper is deliberately non-definer and contains no credential material;
-- grant it only to the capability roles that already execute replay/normalize
-- routines.  This also keeps disposable sqlx fixtures (whose migration owner
-- is the test superuser) equivalent to operator-owned clusters.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_migration_owner') THEN
        GRANT EXECUTE ON FUNCTION public.company_authority_snapshot_timestamp_normalize(JSONB)
            TO hsm_company_migration_owner;
        GRANT EXECUTE ON FUNCTION public.company_authority_snapshot_normalize(TEXT, JSONB)
            TO hsm_company_migration_owner;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_authority_snapshot_timestamp_normalize(JSONB)
            TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_authority_snapshot_normalize(TEXT, JSONB)
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION public.company_authority_snapshot_timestamp_normalize(JSONB)
            TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION public.company_authority_snapshot_normalize(TEXT, JSONB)
            TO hsm_company_readonly;
    END IF;
END
$$;
