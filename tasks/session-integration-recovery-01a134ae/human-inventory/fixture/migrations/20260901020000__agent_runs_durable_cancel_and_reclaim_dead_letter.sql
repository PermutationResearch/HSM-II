-- Durable cancellation and bounded reclaim for native-worker runs.
--
-- Cancellation used to live only in a process-local registry
-- (src/company_os/run_steer.rs): an Interrupt that reached a host other than
-- the one executing the run was refused as "no live session", and a run whose
-- worker had died could not be cancelled at all until its lease expired and
-- was reclaimed into fresh execution. The lease machinery already carries a
-- generation-fenced heartbeat every 60s; a durable cancel request lets that
-- heartbeat observe the intent on whichever host holds the lease.
--
-- Reclaim had no bound: a run whose re-entry was refused on every 15s tick was
-- retried forever with no record. `reclaim_refusals` counts consecutive
-- refusals so the reclaimer can dead-letter the run (automation_dead_letters,
-- kind 'native_worker_reclaim') and hand the task to a human instead.
--
-- `agent_runs` is a retention view over `agent_runs_stored` (migration
-- 20260801090000) with an explicit column list, so the base table takes the
-- columns and the view is re-created to expose them. CREATE OR REPLACE may
-- only append columns, which is exactly what happens here; grants and
-- dependents on the view are preserved.
--
-- None of these columns is indexed. The lease heartbeat UPDATE must stay
-- heap-only-tuple eligible (migration 20260801040000,
-- scripts/check-lease-hot-eligibility.sh).

ALTER TABLE agent_runs_stored
    ADD COLUMN IF NOT EXISTS cancel_requested_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS cancel_requested_by TEXT,
    ADD COLUMN IF NOT EXISTS reclaim_refusals INTEGER NOT NULL DEFAULT 0;

ALTER TABLE agent_runs_stored
    ADD CONSTRAINT agent_runs_reclaim_refusals_chk CHECK (reclaim_refusals >= 0);

ALTER TABLE agent_runs_stored
    ADD CONSTRAINT agent_runs_cancel_requested_by_chk CHECK (
        cancel_requested_by IS NULL
        OR (btrim(cancel_requested_by) <> '' AND char_length(cancel_requested_by) <= 200)
    );

-- A cancel request names who asked, or nobody asked.
ALTER TABLE agent_runs_stored
    ADD CONSTRAINT agent_runs_cancel_request_shape_chk CHECK (
        (cancel_requested_at IS NULL) = (cancel_requested_by IS NULL)
    );

COMMENT ON COLUMN agent_runs_stored.cancel_requested_at IS
    'Durable operator cancel intent. Observed by the lease heartbeat on the executing host; the worker still owns the terminal transition.';
COMMENT ON COLUMN agent_runs_stored.reclaim_refusals IS
    'Consecutive refused reclaim attempts for an expired-lease running run. Reset to 0 when a reclaim succeeds; dead-lettered at the configured bound.';

-- Same predicate as 20260801090000; only the column list grows.
CREATE OR REPLACE VIEW agent_runs AS
    SELECT r.*
      FROM agent_runs_stored r
     WHERE r.finished_at IS NULL
        OR COALESCE(
             r.finished_at > public.company_retention_cutoff(r.company_id, 'runs'),
             TRUE);

DO $agent_runs_view_exposes_cancel_columns$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'agent_runs'
          AND column_name = 'cancel_requested_at'
    ) OR NOT EXISTS (
        SELECT 1 FROM information_schema.columns
        WHERE table_schema = 'public' AND table_name = 'agent_runs'
          AND column_name = 'reclaim_refusals'
    ) THEN
        RAISE EXCEPTION 'agent_runs view does not expose the new cancel/reclaim columns';
    END IF;
END
$agent_runs_view_exposes_cancel_columns$;
