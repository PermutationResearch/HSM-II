-- Rebase the run lifecycle ledger after 20260901020000 added columns.
--
-- agent_runs_stored is the projection of company_run_lifecycle_events, whose
-- snapshots are complete row images (20260809164000). Every lifecycle write
-- goes through company_run_lifecycle_append_transition, which refuses a row
-- whose normalized OLD image differs from the normalized snapshot of the last
-- event: "run projection drift: event version N does not match the projection".
--
-- 20260901020000 added cancel_requested_at, cancel_requested_by and
-- reclaim_refusals to agent_runs_stored without appending an event, so every
-- run that existed then now carries three keys its last event does not. On
-- the operating database on 2026-09-05 that was 3000 of 3002 runs, and the
-- effect was live: hsm_company_automation could not record a native-worker
-- reclaim refusal ("failed to record native-worker reclaim refusal ... run
-- projection drift: event version 3"), so refusals were happening without
-- receipts. Runs created after 20260901020000 are unaffected because their
-- baseline already carries the columns.
--
-- The fix is the one 20260809164000 used for the baseline: write the events.
-- Historical rows stay immutable. Each affected run gets one run_changed.v1
-- event whose from_snapshot is the last event's snapshot and whose snapshot is
-- the normalized row image the run has today, attributed to this migration.
-- The append helper's own comparison then holds again for the next real
-- transition. The same repair was applied to companies in 20260904080000.

INSERT INTO company_run_lifecycle_events(
    company_id, run_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason
)
SELECT run.company_id, run.id, 1, 'run_baseline.v1', 1,
       NULL, public.company_run_snapshot_normalize(to_jsonb(run)),
       'migration:20260905020000',
       'baseline for a run row that had no lifecycle history'
  FROM agent_runs_stored AS run
 WHERE NOT EXISTS (
        SELECT 1 FROM company_run_lifecycle_events AS event
         WHERE event.company_id = run.company_id
           AND event.run_id = run.id
       )
 ORDER BY run.company_id, run.id;

INSERT INTO company_run_lifecycle_events(
    company_id, run_id, aggregate_version, event_type, schema_version,
    from_snapshot, snapshot, actor, reason
)
SELECT run.company_id, run.id, last_event.aggregate_version + 1, 'run_changed.v1', 1,
       last_event.snapshot, public.company_run_snapshot_normalize(to_jsonb(run)),
       'migration:20260905020000',
       'schema rebase: the row image gained cancel_requested_at, cancel_requested_by and reclaim_refusals (20260901020000) that no event carried'
  FROM agent_runs_stored AS run
  JOIN LATERAL (
        SELECT event.aggregate_version, event.event_type, event.snapshot
          FROM company_run_lifecycle_events AS event
         WHERE event.company_id = run.company_id
           AND event.run_id = run.id
         ORDER BY event.aggregate_version DESC
         LIMIT 1
       ) AS last_event ON TRUE
 WHERE last_event.event_type <> 'run_deleted.v1'
   AND public.company_run_snapshot_normalize(last_event.snapshot)
       IS DISTINCT FROM public.company_run_snapshot_normalize(to_jsonb(run))
 ORDER BY run.company_id, run.id;

-- Fail closed: after the rebase no live run may still disagree with its
-- ledger, otherwise the next lifecycle write on it fails exactly as before.
DO $run_ledger_rebase_guard$
DECLARE
    remaining BIGINT;
BEGIN
    SELECT count(*)
      INTO remaining
      FROM agent_runs_stored AS run
      JOIN LATERAL (
            SELECT event.event_type, event.snapshot
              FROM company_run_lifecycle_events AS event
             WHERE event.company_id = run.company_id
               AND event.run_id = run.id
             ORDER BY event.aggregate_version DESC
             LIMIT 1
           ) AS last_event ON TRUE
     WHERE last_event.event_type <> 'run_deleted.v1'
       AND public.company_run_snapshot_normalize(last_event.snapshot)
           IS DISTINCT FROM public.company_run_snapshot_normalize(to_jsonb(run));
    IF remaining > 0 THEN
        RAISE EXCEPTION
            'run ledger rebase left % run(s) still drifted from their lifecycle ledger',
            remaining;
    END IF;
END
$run_ledger_rebase_guard$;
