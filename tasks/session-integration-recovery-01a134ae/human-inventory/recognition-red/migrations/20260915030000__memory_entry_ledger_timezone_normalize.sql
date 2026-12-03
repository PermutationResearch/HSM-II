-- Make the memory-entry ledger's drift check independent of the client
-- session TimeZone.
--
-- company_memory_entry_events snapshots are to_jsonb(row) images, and
-- to_jsonb renders timestamptz in the *session* TimeZone. Every server write
-- runs under sqlx (UTC), so snapshots carry "…T22:09:41.37335". A client whose
-- session is not UTC (psql on a laptop in America/Toronto, any future
-- connector) renders the same instant as "…T18:09:41.37335", and
-- company_memory_entry_append_transition then refuses every update with
-- "memory entry projection drift: event version N does not match the
-- projection". On 2026-09-15 that made all 182,475 memory rows look drifted
-- from a non-UTC psql session while the same UPDATE succeeded from sqlx.
--
-- Fix: compare snapshots after normalizing their timestamp fields to UTC text,
-- the way the run lifecycle ledger already does with
-- company_run_snapshot_normalize (20260905020000). Stored events keep their
-- raw shape; only the comparison changes, and from_snapshot is taken from the
-- ledger's own previous event so replay's byte-exact predecessor rule still
-- holds. company_memory_entry_projection_drift uses the same normalization so
-- operator diagnostics agree with the trigger.
--
-- Verified in a rolled-back transaction on the operating database: the same
-- UPDATE under SET TIME ZONE 'America/Toronto' fails before this function
-- set and succeeds after it (see docs/company-os/OPENSEARCH_AGENT_TRACES.md
-- runbook, "ledger time zone" note, and bead hsm-n5v7).

CREATE OR REPLACE FUNCTION public.company_memory_snapshot_normalize(p_snapshot JSONB)
RETURNS JSONB
LANGUAGE plpgsql
IMMUTABLE PARALLEL SAFE
SET search_path TO 'pg_catalog', 'public'
AS $function$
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
    FOREACH field_name IN ARRAY ARRAY[
        'created_at', 'updated_at', 'document_date', 'event_date',
        'valid_from', 'valid_to'
    ] LOOP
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
$function$;

CREATE OR REPLACE FUNCTION public.company_memory_entry_append_transition(p_company_id uuid, p_memory_id uuid, p_from_snapshot jsonb, p_to_snapshot jsonb)
 RETURNS void
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'public'
AS $function$
DECLARE
    previous_event RECORD;
BEGIN
    IF public.company_projection_rebuild_authorized('memory_entry') THEN
        RETURN;
    END IF;
    IF p_from_snapshot IS NULL THEN
        RAISE EXCEPTION 'memory entry transition is missing its predecessor'
            USING ERRCODE = 'check_violation';
    END IF;
    IF public.company_memory_snapshot_normalize(p_to_snapshot)
       IS NOT DISTINCT FROM public.company_memory_snapshot_normalize(p_from_snapshot) THEN
        RETURN;
    END IF;
    SELECT event.aggregate_version, event.event_type, event.snapshot
      INTO previous_event
      FROM public.company_memory_entry_events AS event
     WHERE event.company_id = p_company_id
       AND event.memory_id = p_memory_id
     ORDER BY event.aggregate_version DESC
     LIMIT 1
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'memory entry history has no baseline'
            USING ERRCODE = 'check_violation';
    END IF;
    IF previous_event.event_type = 'memory_entry_deleted.v1' THEN
        RAISE EXCEPTION 'deleted memory entry history cannot be extended'
            USING ERRCODE = 'check_violation';
    END IF;
    IF public.company_memory_snapshot_normalize(previous_event.snapshot)
       IS DISTINCT FROM public.company_memory_snapshot_normalize(p_from_snapshot) THEN
        RAISE EXCEPTION
            'memory entry projection drift: event version % does not match the projection',
            previous_event.aggregate_version
            USING ERRCODE = 'check_violation';
    END IF;
    INSERT INTO public.company_memory_entry_events(
        company_id, memory_id, aggregate_version, event_type, schema_version,
        from_snapshot, snapshot, actor, reason, source_revision
    ) VALUES (
        p_company_id,
        p_memory_id,
        previous_event.aggregate_version + 1,
        CASE WHEN p_to_snapshot IS NULL
             THEN 'memory_entry_deleted.v1'
             ELSE 'memory_entry_changed.v1'
        END,
        1,
        -- The ledger's own predecessor image, verbatim: company_replay_memory_entry
        -- requires from_snapshot to equal the previous event's snapshot byte for
        -- byte, and the caller's rendering of the same row may differ only by
        -- session TimeZone.
        previous_event.snapshot,
        p_to_snapshot,
        COALESCE(NULLIF(current_setting('hsm.memory_event_actor', true), ''), session_user),
        NULLIF(current_setting('hsm.memory_event_reason', true), ''),
        NULLIF(current_setting('hsm.memory_event_source_revision', true), '')
    );
END
$function$;

CREATE OR REPLACE FUNCTION public.company_memory_entry_projection_drift(p_company_id uuid)
 RETURNS TABLE(memory_id uuid, projected_snapshot jsonb, replayed_snapshot jsonb, aggregate_version bigint, has_drift boolean, drift_kind text)
 LANGUAGE sql
 STABLE
 SET search_path TO 'pg_catalog', 'public'
AS $function$
    WITH aggregate_ids AS (
        SELECT memory.id AS memory_id
          FROM public.company_memory_entries_stored AS memory
         WHERE memory.company_id = p_company_id
        UNION
        SELECT event.memory_id
          FROM public.company_memory_entry_events AS event
         WHERE event.company_id = p_company_id
    ), replayed AS (
        SELECT ids.memory_id,
               replay.snapshot AS replayed_snapshot,
               replay.aggregate_version,
               replay.deleted
          FROM aggregate_ids AS ids
          CROSS JOIN LATERAL public.company_replay_memory_entry(
              p_company_id, ids.memory_id
          ) AS replay
    )
    SELECT replayed.memory_id,
           to_jsonb(memory),
           replayed.replayed_snapshot,
           replayed.aggregate_version,
           CASE
               WHEN replayed.deleted AND memory.id IS NULL THEN FALSE
               WHEN NOT replayed.deleted AND memory.id IS NOT NULL
                    AND public.company_memory_snapshot_normalize(to_jsonb(memory)) IS NOT DISTINCT FROM public.company_memory_snapshot_normalize(replayed.replayed_snapshot) THEN FALSE
               ELSE TRUE
           END,
           CASE
               WHEN replayed.deleted AND memory.id IS NULL THEN 'deleted_in_sync'
               WHEN replayed.deleted AND memory.id IS NOT NULL THEN 'deleted_projection_present'
               WHEN memory.id IS NULL THEN 'projection_missing'
               WHEN public.company_memory_snapshot_normalize(to_jsonb(memory)) IS DISTINCT FROM public.company_memory_snapshot_normalize(replayed.replayed_snapshot) THEN 'snapshot_mismatch'
               ELSE 'in_sync'
           END
      FROM replayed
      LEFT JOIN public.company_memory_entries_stored AS memory
        ON memory.company_id = p_company_id
       AND memory.id = replayed.memory_id
     ORDER BY replayed.memory_id
$function$;
