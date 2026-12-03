-- Bead hsm-company-os-hot-churn-fillfactor-9p1: give the two highest-churn
-- tables page headroom so their hot-path updates can stay heap-only.
--
-- A HOT update needs two things at once: no indexed column may change, AND the
-- new tuple version must fit on the same page. At the default fillfactor of 100
-- the second condition is met only by whatever space opportunistic pruning
-- happens to free, so HOT is incidental rather than designed. No fillfactor
-- setting existed anywhere in this migration tree before this file.
--
-- Measured on this PostgreSQL 16 instance (200 rows, 4000 updates, each
-- committed in its own transaction so pruning behaves as it does in production;
-- see 20260801040000 for the full matrix):
--
--   updated column indexed   fillfactor   HOT%     heap
--   yes                      100          0.0%     184 kB
--   yes                       85          0.0%     184 kB
--   no                       100         73.5%      80 kB
--   no                        85         90.5%      48 kB
--
-- Fillfactor is a multiplier, not the primary lever: it measured 0% HOT at both
-- 100 and 85 while the updated column stayed indexed. That is why
-- 20260801040000 (which removes worker_lease_expires_at from the agent_runs
-- reclaim index) is ordered before this file and is a hard prerequisite for the
-- agent_runs half. The tasks half has no such prerequisite — next_event_seq was
-- never indexed — so tasks benefits the moment this lands.
--
-- Why these two tables:
--
--   tasks       — every appended execution event does
--                 UPDATE tasks SET next_event_seq = next_event_seq + 1 RETURNING
--                 (src/company_os/execution_log.rs:82, :94, :110). tasks carries
--                 14 indexes, so a non-HOT counter bump writes 14 index entries.
--   agent_runs  — lease heartbeats (src/company_os/http_worker.rs:88) at a 30s
--                 harness lease and a 5 minute worker lease. 10 indexes.
--
-- 85 rather than the 70 the literature usually reaches for: 90.5% HOT at 85 is
-- already close to the ceiling in the measurement above, and 15% is a cheaper
-- standing cost in heap pages. Revisit with n_tup_hot_upd/n_tup_upd if the
-- measured ratio on real traffic comes in materially below that.
--
-- This sets the storage parameter only. It deliberately does NOT rewrite the
-- tables: VACUUM FULL / REPACK would take ACCESS EXCLUSIVE on two hot tables
-- inside a migration. Existing pages therefore keep their current packing until
-- they are next written, so the HOT ratio improves as pages turn over rather
-- than immediately. Measure on freshly written pages.

ALTER TABLE tasks      SET (fillfactor = 85);
ALTER TABLE agent_runs SET (fillfactor = 85);

-- Fail closed if either table lost the setting, and re-assert the invariant the
-- agent_runs half depends on: the lease columns must still be unindexed, or the
-- fillfactor buys nothing there and this migration is silently inert.
DO $$
DECLARE
    missing TEXT;
    offending TEXT;
BEGIN
    SELECT string_agg(relname, ', ' ORDER BY relname)
      INTO missing
      FROM pg_class
     WHERE oid IN ('public.tasks'::regclass, 'public.agent_runs'::regclass)
       AND COALESCE(
             (SELECT option_value
                FROM pg_options_to_table(reloptions)
               WHERE option_name = 'fillfactor'),
             '100') <> '85';

    IF missing IS NOT NULL THEN
        RAISE EXCEPTION 'fillfactor was not applied to: %', missing;
    END IF;

    SELECT string_agg(DISTINCT index_class.relname, ', ')
      INTO offending
      FROM pg_index idx
      JOIN pg_class index_class ON index_class.oid = idx.indexrelid
      JOIN pg_attribute att
        ON att.attrelid = idx.indrelid
       AND att.attnum = ANY (idx.indkey)
     WHERE idx.indrelid = 'public.agent_runs'::regclass
       AND att.attname IN ('worker_lease_expires_at', 'worker_lease_heartbeat_at');

    IF offending IS NOT NULL THEN
        RAISE EXCEPTION
            'agent_runs fillfactor is inert while the lease columns are indexed (found in: %)',
            offending;
    END IF;
END
$$;
