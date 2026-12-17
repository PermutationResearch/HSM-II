-- Bead hsm-agent-runs-lease-hot-eligibility-56o: lease heartbeats can never be
-- HOT updates, because the column they write is indexed.
--
-- 20260717130000 created idx_agent_runs_native_worker_reclaim on
-- (company_id, task_id, worker_lease_expires_at). That makes
-- worker_lease_expires_at an indexed column, and NATIVE_WORKER_LEASE_HEARTBEAT_SQL
-- (src/company_os/http_worker.rs:88) writes exactly that column on every renewal.
-- PostgreSQL disqualifies an UPDATE from the heap-only-tuple path whenever it
-- changes any indexed column, so each heartbeat writes a new heap tuple AND a
-- new entry in all ten indexes on agent_runs, plus WAL for every one of them.
-- The harness lease is 30s (src/company_os/execution_controller.rs:39) and the
-- native worker lease is 5 minutes, so a long-lived run spends hundreds of dead
-- heap tuples and thousands of dead index tuples purely on liveness tracking.
-- VACUUM reclaims the heap pages; it does not shrink the indexes.
--
-- The trailing column buys no selectivity. Every consumer that can use this
-- index constrains (company_id, task_id) by equality and then applies
-- worker_lease_expires_at as a boolean recheck against NOW():
--   src/company_os/http_worker.rs:56, :64, :97   src/company_os/execution_log.rs:73
--   src/company_os/rlm_repl.rs:35, :46           src/company_os/tool_cycle_journal.rs:254
-- and uq_agent_runs_one_canonical_running_per_task is UNIQUE on
-- (company_id, task_id) for running rows, so at most one canonical running run
-- exists per equality probe. The recheck discards nothing the equality prefix
-- had not already narrowed to a single row.
--
-- The one query that would want an ordered range scan on expiry
-- (src/company_os/http_api.rs:1995, ORDER BY ar.worker_lease_expires_at ASC)
-- constrains neither company_id nor task_id, so it cannot use this index for
-- ordering today and loses nothing here. Do NOT "fix" that by adding a separate
-- index on worker_lease_expires_at: that reinstates exactly the problem this
-- migration removes. If that scanner ever needs index support, move the lease
-- columns to a narrow side table so the churn lands on two indexes, not ten.
--
-- The partial predicate is unchanged, and status / worker_lease_generation stay
-- HOT-blocking through it — correctly so, since a status transition or a lease
-- takeover changes index membership. Only the steady-state heartbeat becomes
-- HOT-eligible.
--
-- Measured on this PostgreSQL 16 instance before shipping: 200 rows, 4000
-- heartbeat updates each committed in its own transaction (the production
-- pattern — opportunistic page pruning can then recycle dead versions between
-- renewals), varying only whether the updated column is indexed and the table
-- fillfactor. The probe table carries two indexes, not the ten on agent_runs,
-- so the HOT percentages transfer but the absolute byte figures understate what
-- agent_runs pays:
--
--   updated column indexed   fillfactor   HOT%     heap     indexes
--   yes                      100          0.0%     184 kB   240 kB   <- today
--   yes                       85          0.0%     184 kB   240 kB
--   no                       100         73.5%      80 kB    32 kB   <- this migration
--   no                        85         90.5%      48 kB    32 kB
--
-- Two things that matter for sequencing. Fillfactor does nothing at all while
-- the column stays indexed, so this migration is the prerequisite and not an
-- optimisation on top of one. And the index change alone already carries most
-- of the benefit (0% -> 73.5% HOT, 7.5x less index churn); fillfactor is a
-- multiplier on top, tracked separately as hsm-company-os-hot-churn-fillfactor-9p1.
--
-- A partial predicate does not exempt an indexed column from blocking HOT: the
-- same probe measured 0% HOT for an index with a predicate matching every row,
-- an index with a predicate matching none, and an index with no predicate.

DROP INDEX IF EXISTS idx_agent_runs_native_worker_reclaim;

CREATE INDEX idx_agent_runs_native_worker_reclaim
    ON agent_runs (company_id, task_id)
    WHERE status = 'running' AND worker_lease_generation IS NOT NULL;

-- Fail closed if the lease columns are indexed anywhere on agent_runs. This is
-- the invariant the migration exists to establish, so a future index that
-- silently reintroduces the write amplification breaks the migration rather
-- than shipping.
DO $$
DECLARE
    offending TEXT;
BEGIN
    SELECT string_agg(index_name, ', ' ORDER BY index_name)
      INTO offending
      FROM (
        SELECT DISTINCT index_class.relname AS index_name
          FROM pg_index idx
          JOIN pg_class index_class ON index_class.oid = idx.indexrelid
          JOIN pg_attribute att
            ON att.attrelid = idx.indrelid
           AND att.attnum = ANY (idx.indkey)
         WHERE idx.indrelid = 'public.agent_runs'::regclass
           AND att.attname IN ('worker_lease_expires_at', 'worker_lease_heartbeat_at')
      ) AS offenders;

    IF offending IS NOT NULL THEN
        RAISE EXCEPTION
            'agent_runs lease heartbeat columns must not be indexed (found in: %)',
            offending;
    END IF;

    IF NOT EXISTS (
        SELECT 1
          FROM pg_index idx
          JOIN pg_class index_class ON index_class.oid = idx.indexrelid
         WHERE idx.indrelid = 'public.agent_runs'::regclass
           AND index_class.relname = 'idx_agent_runs_native_worker_reclaim'
           AND idx.indpred IS NOT NULL
    ) THEN
        RAISE EXCEPTION
            'idx_agent_runs_native_worker_reclaim is missing or lost its partial predicate';
    END IF;
END
$$;
