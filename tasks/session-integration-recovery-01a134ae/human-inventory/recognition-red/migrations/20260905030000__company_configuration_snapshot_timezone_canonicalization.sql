-- Canonicalize company configuration snapshots to UTC before comparing them.
--
-- `companies` is the projection of company_configuration_events, whose
-- snapshots are complete `to_jsonb(row)` images. JSON conversion of a
-- timestamptz uses the SESSION timezone, so one instant renders as
-- "...T17:04:03.359807Z" from a UTC session and "...T13:04:03.359807-04:00"
-- from an America/Toronto session. The append helper already normalizes the
-- aggregate IDENTITY of both sides (company_snapshot_with_identity, v2), but
-- it compares the timestamps as raw text, so a snapshot written by a session
-- in one timezone makes every later update from a session in another fail with
-- "company projection drift".
--
-- That happened on 2026-09-05: the lifecycle rebase in 20260904080000 wrote
-- its snapshots from the migration session, and the runtime pool (which uses
-- the America/Toronto server default) then could not update any company row.
-- The run lifecycle ledger hit this same class of bug and already solved it in
-- 20260810450000 with company_run_snapshot_normalize; the company aggregate
-- never received the same treatment.
--
-- Fix it at the same seam and the same way: normalize on COMPARISON, so every
-- historical row stays immutable and byte-identical while still comparing
-- equal to the row it describes, whatever timezone either was rendered in. New
-- events are stored already normalized so the ledger converges on one shape.
-- No rebase is performed and no historical row is rewritten.
--
-- Both replaced functions below are the CURRENT (v2, identity-normalizing)
-- definitions read back from the database, with timestamp normalization
-- composed around the existing identity normalization. Nothing else changes:
-- the v2 event types, schema_version 2, the rebuild-authorization bypass, the
-- missing-predecessor and no-op-transition guards, the deleted-history refusal
-- and the actor/reason/source provenance are all preserved exactly.

CREATE OR REPLACE FUNCTION public.company_configuration_snapshot_normalize(
    p_snapshot JSONB
) RETURNS JSONB
LANGUAGE plpgsql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
DECLARE
    normalized JSONB;
    field_name TEXT;
BEGIN
    IF p_snapshot IS NULL OR p_snapshot = 'null'::JSONB THEN
        RETURN p_snapshot;
    END IF;
    IF jsonb_typeof(p_snapshot) IS DISTINCT FROM 'object' THEN
        RETURN p_snapshot;
    END IF;

    normalized := p_snapshot;
    -- The complete timestamptz column set of `companies`. A migration that
    -- adds another timestamptz column must extend this list in the same
    -- migration, or that column silently reintroduces the drift removed here.
    FOREACH field_name IN ARRAY ARRAY['created_at', 'updated_at'] LOOP
        IF p_snapshot ? field_name THEN
            normalized := jsonb_set(
                normalized,
                ARRAY[field_name],
                public.company_authority_snapshot_timestamp_normalize(
                    p_snapshot -> field_name
                ),
                TRUE
            );
        END IF;
    END LOOP;
    RETURN normalized;
END
$$;

REVOKE ALL ON FUNCTION public.company_configuration_snapshot_normalize(JSONB) FROM PUBLIC;
DO $grant_normalize$
DECLARE role_name TEXT;
BEGIN
    FOREACH role_name IN ARRAY ARRAY[
        'hsm_admin', 'hsm_company_migration_owner', 'hsm_company_runtime',
        'hsm_company_readonly', 'hsm_company_executor', 'hsm_company_reconciler'
    ] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = role_name) THEN
            EXECUTE format(
                'GRANT EXECUTE ON FUNCTION public.company_configuration_snapshot_normalize(JSONB) TO %I',
                role_name
            );
        END IF;
    END LOOP;
END
$grant_normalize$;

COMMENT ON FUNCTION public.company_configuration_snapshot_normalize(JSONB) IS
    'Canonicalizes company configuration timestamptz fields to UTC Z while preserving immutable historical payloads.';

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
    normalized_from := public.company_configuration_snapshot_normalize(
        public.company_snapshot_with_identity(
            p_from_snapshot, p_company_id, p_company_id, 'id'
        )
    );
    normalized_to := public.company_configuration_snapshot_normalize(
        public.company_snapshot_with_identity(
            p_to_snapshot, p_company_id, p_company_id, 'id'
        )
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
    previous_snapshot := public.company_configuration_snapshot_normalize(
        public.company_snapshot_with_identity(
            previous_event.snapshot, p_company_id, p_company_id, 'id'
        )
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

-- A baseline must be written in the same canonical shape, or the first update
-- of a newly created company reintroduces the mismatch immediately whenever
-- the creating session and the updating session differ in timezone.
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
        public.company_configuration_snapshot_normalize(
            public.company_snapshot_with_identity(
                to_jsonb(NEW), NEW.id, NEW.id, 'id'
            )
        ),
        COALESCE(NULLIF(current_setting('hsm.company_event_actor', true), ''), session_user)
    );
    RETURN NEW;
END
$$;

-- Fail closed, using the exact comparison the append helper now performs, and
-- from two different session timezones. A migration whose whole purpose is to
-- remove a timezone-dependent comparison must not pass only in the timezone it
-- happened to run in.
DO $company_snapshot_canonicalization_guard$
DECLARE
    drifted_local BIGINT;
    drifted_utc BIGINT;
    original_timezone TEXT := current_setting('TimeZone');
BEGIN
    SELECT count(*) INTO drifted_local
      FROM public.companies AS company
      JOIN LATERAL (
            SELECT event.event_type, event.snapshot
              FROM public.company_configuration_events AS event
             WHERE event.company_id = company.id
             ORDER BY event.aggregate_version DESC
             LIMIT 1
           ) AS last_event ON TRUE
     WHERE last_event.event_type NOT IN ('company_deleted.v1', 'company_deleted.v2')
       AND public.company_configuration_snapshot_normalize(
               public.company_snapshot_with_identity(
                   last_event.snapshot, company.id, company.id, 'id'))
           IS DISTINCT FROM
           public.company_configuration_snapshot_normalize(
               public.company_snapshot_with_identity(
                   to_jsonb(company), company.id, company.id, 'id'));

    PERFORM set_config('TimeZone', 'UTC', TRUE);
    SELECT count(*) INTO drifted_utc
      FROM public.companies AS company
      JOIN LATERAL (
            SELECT event.event_type, event.snapshot
              FROM public.company_configuration_events AS event
             WHERE event.company_id = company.id
             ORDER BY event.aggregate_version DESC
             LIMIT 1
           ) AS last_event ON TRUE
     WHERE last_event.event_type NOT IN ('company_deleted.v1', 'company_deleted.v2')
       AND public.company_configuration_snapshot_normalize(
               public.company_snapshot_with_identity(
                   last_event.snapshot, company.id, company.id, 'id'))
           IS DISTINCT FROM
           public.company_configuration_snapshot_normalize(
               public.company_snapshot_with_identity(
                   to_jsonb(company), company.id, company.id, 'id'));
    PERFORM set_config('TimeZone', original_timezone, TRUE);

    IF drifted_local > 0 OR drifted_utc > 0 THEN
        RAISE EXCEPTION
            'company configuration canonicalization left % company/companies drifted in the session timezone and % in UTC',
            drifted_local, drifted_utc;
    END IF;
END
$company_snapshot_canonicalization_guard$;
