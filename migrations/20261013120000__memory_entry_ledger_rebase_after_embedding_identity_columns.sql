-- Rebase the memory-entry ledger after 20260927010000 added columns.
--
-- company_memory_entries_stored is the projection of
-- company_memory_entry_events, whose snapshots are whole-row to_jsonb images
-- (20260809160000). Every UPDATE and DELETE goes through
-- company_memory_entry_append_transition (latest body 20260915030000), which
-- refuses a row whose normalized OLD image differs from the normalized
-- snapshot of its last event: "memory entry projection drift: event version N
-- does not match the projection". The normalizer only rewrites timestamps.
--
-- 20260927010000 added embedding_space, embedding_surface and
-- embedding_source_digest to company_memory_entries_stored without appending
-- an event, so every row that existed then carries three NULL keys its last
-- event does not. On the operating database on 2026-10-13 that was all 707
-- live rows across 30 companies (last events 2026-08-14 .. 2026-09-22), and in
-- a rolled-back transaction both an UPDATE and a DELETE of such a row failed
-- with the drift error. That blocks embedding backfill, supersession,
-- capture removal and erasure for every pre-09-27 memory. Rows inserted after
-- 20260927010000 are unaffected because their baseline carries the columns.
--
-- The fix is the one 20260904080000 (companies) and 20260905020000 (runs)
-- used: write the events. Historical events stay immutable. Each affected row
-- gets one memory_entry_changed.v1 event whose from_snapshot is the last
-- event's snapshot verbatim (replay's byte-exact predecessor rule) and whose
-- snapshot is to_jsonb(row) as the row-level triggers would write it,
-- attributed to this migration.
--
-- Only drift that is exactly the three new keys is rebased. Any other
-- difference between a row and its ledger is not this migration's to bless,
-- so the guard at the end fails closed on it instead of laundering it into
-- history.

-- Snapshots render timestamptz in the session zone; runtime writers are UTC.
SELECT set_config('TimeZone', 'UTC', TRUE);

INSERT INTO public.company_memory_entry_events(
    company_id, memory_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason
)
SELECT memory.company_id, memory.id, 1, 'memory_entry_baseline.v1', 1,
       NULL, to_jsonb(memory),
       'migration:20261013120000',
       'baseline for a memory entry row that had no ledger history'
  FROM public.company_memory_entries_stored AS memory
 WHERE EXISTS (SELECT 1 FROM public.companies WHERE id = memory.company_id)
   AND NOT EXISTS (
        SELECT 1 FROM public.company_memory_entry_events AS event
         WHERE event.company_id = memory.company_id
           AND event.memory_id = memory.id
       )
 ORDER BY memory.company_id, memory.id;

INSERT INTO public.company_memory_entry_events(
    company_id, memory_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason
)
SELECT memory.company_id, memory.id, last_event.aggregate_version + 1,
       'memory_entry_changed.v1', 1,
       last_event.snapshot, to_jsonb(memory),
       'migration:20261013120000',
       'schema rebase: the row image gained embedding_space, embedding_surface and embedding_source_digest (20260927010000) that no event carried'
  FROM public.company_memory_entries_stored AS memory
  JOIN LATERAL (
        SELECT event.aggregate_version, event.event_type, event.snapshot
          FROM public.company_memory_entry_events AS event
         WHERE event.company_id = memory.company_id
           AND event.memory_id = memory.id
         ORDER BY event.aggregate_version DESC
         LIMIT 1
       ) AS last_event ON TRUE
 WHERE last_event.event_type <> 'memory_entry_deleted.v1'
   AND NOT (last_event.snapshot ?| ARRAY[
        'embedding_space', 'embedding_surface', 'embedding_source_digest'
       ])
   AND public.company_memory_snapshot_normalize(
           last_event.snapshot || jsonb_build_object(
               'embedding_space', memory.embedding_space,
               'embedding_surface', memory.embedding_surface,
               'embedding_source_digest', memory.embedding_source_digest
           )
       ) IS NOT DISTINCT FROM public.company_memory_snapshot_normalize(to_jsonb(memory))
 ORDER BY memory.company_id, memory.id;

-- Fail closed: after the rebase no live row may still disagree with its
-- ledger, otherwise its next UPDATE or DELETE fails exactly as before.
DO $memory_entry_ledger_rebase_guard$
DECLARE
    remaining BIGINT;
    sample TEXT;
BEGIN
    SELECT count(*), string_agg(memory.id::TEXT, ', ' ORDER BY memory.id)
      INTO remaining, sample
      FROM public.company_memory_entries_stored AS memory
      JOIN LATERAL (
            SELECT event.event_type, event.snapshot
              FROM public.company_memory_entry_events AS event
             WHERE event.company_id = memory.company_id
               AND event.memory_id = memory.id
             ORDER BY event.aggregate_version DESC
             LIMIT 1
           ) AS last_event ON TRUE
     WHERE last_event.event_type <> 'memory_entry_deleted.v1'
       AND public.company_memory_snapshot_normalize(last_event.snapshot)
           IS DISTINCT FROM public.company_memory_snapshot_normalize(to_jsonb(memory));
    IF remaining > 0 THEN
        RAISE EXCEPTION
            'memory entry ledger rebase left % row(s) drifted beyond the 20260927010000 columns: %',
            remaining, left(sample, 400);
    END IF;
END
$memory_entry_ledger_rebase_guard$;
