-- Rebase the memory-entry ledger after 20260927010000 added columns.
--
-- company_memory_entries_stored is the projection of
-- company_memory_entry_events, whose snapshots are complete row images
-- (20260809160000). Every UPDATE or DELETE goes through
-- company_memory_entry_append_transition, which refuses a row whose normalized
-- OLD image differs from the normalized snapshot of the last event: "memory
-- entry projection drift: event version N does not match the projection".
-- company_memory_snapshot_normalize (20260915030000) only canonicalizes
-- timestamps, so a key present on the row and absent from the snapshot is
-- drift.
--
-- 20260927010000 added embedding_space, embedding_surface and
-- embedding_source_digest to company_memory_entries_stored without appending
-- an event, so every memory row that existed then carries three keys its last
-- event does not. On the operating database on 2026-10-13 that was 707 of 707
-- rows: no memory row could be superseded, edited, re-embedded or deleted, and
-- memory_arbitrator's supersession (which clears the predecessor's is_latest)
-- failed for every pre-existing fact. Rows created after 20260927010000 are
-- unaffected because their baseline already carries the columns.
--
-- The fix is the one 20260905020000 used for runs: write the events. Historical
-- events stay immutable. Each drifted row gets one memory_entry_changed.v1
-- event whose from_snapshot is the last event's snapshot, verbatim (replay
-- requires it byte for byte), and whose snapshot is the normalized row image
-- the row has today, attributed to this migration. The comparison is over the
-- whole normalized image, so drift from any earlier unrebased column change is
-- repaired too. The append helper's own comparison then holds again for the
-- next real transition.

INSERT INTO public.company_memory_entry_events(
    company_id, memory_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason
)
SELECT memory.company_id, memory.id, 1, 'memory_entry_baseline.v1', 1,
       NULL, public.company_memory_snapshot_normalize(to_jsonb(memory)),
       'migration:20261013200000',
       'baseline for a memory row that had no ledger history'
  FROM public.company_memory_entries_stored AS memory
 WHERE NOT EXISTS (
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
       last_event.snapshot,
       public.company_memory_snapshot_normalize(to_jsonb(memory)),
       'migration:20261013200000',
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
   AND public.company_memory_snapshot_normalize(last_event.snapshot)
       IS DISTINCT FROM public.company_memory_snapshot_normalize(to_jsonb(memory))
 ORDER BY memory.company_id, memory.id;

-- Fail closed: after the rebase every live memory row must have history whose
-- last snapshot matches it, otherwise its next UPDATE fails exactly as before.
DO $memory_ledger_rebase_guard$
DECLARE
    remaining BIGINT;
BEGIN
    SELECT count(*)
      INTO remaining
      FROM public.company_memory_entries_stored AS memory
      LEFT JOIN LATERAL (
            SELECT event.event_type, event.snapshot
              FROM public.company_memory_entry_events AS event
             WHERE event.company_id = memory.company_id
               AND event.memory_id = memory.id
             ORDER BY event.aggregate_version DESC
             LIMIT 1
           ) AS last_event ON TRUE
     WHERE last_event.event_type IS NULL
        OR last_event.event_type = 'memory_entry_deleted.v1'
        OR public.company_memory_snapshot_normalize(last_event.snapshot)
           IS DISTINCT FROM public.company_memory_snapshot_normalize(to_jsonb(memory));
    IF remaining > 0 THEN
        RAISE EXCEPTION
            'memory ledger rebase left % memory row(s) still drifted from their ledger',
            remaining;
    END IF;
END
$memory_ledger_rebase_guard$;
