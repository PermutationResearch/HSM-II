-- Bead hsm-company-os-hot-churn-fillfactor-9p1: retune tasks from fillfactor 85
-- to 70, on a measurement taken against the real table shape.
--
-- 20260801050000 set both tasks and agent_runs to 85, justifying it as
-- "90.5% HOT at 85 is already close to the ceiling". That figure came from the
-- synthetic probe table built for 20260801040000, not from tasks. Re-measured
-- here against a faithful copy — CREATE TABLE (LIKE public.tasks INCLUDING ALL),
-- which reproduces all 15 indexes and confirms next_event_seq is unindexed —
-- the number does not transfer.
--
-- METHOD: 200 rows per table, 20 update rounds each
-- (UPDATE ... SET next_event_seq = next_event_seq + 1, the exact hot-path
-- statement from src/company_os/execution_log.rs), every statement in its own
-- transaction so pruning behaves as it does in production. 4000 updates per
-- table. Read from pg_stat_user_tables after pg_stat_force_next_flush().
--
--   fillfactor   n_tup_upd   n_tup_hot_upd   HOT%     heap     indexes
--   100               4000               0    0.0%   648 kB     584 kB
--    85               4000             624   15.6%   656 kB     584 kB
--    70               4000            1248   31.2%   656 kB     568 kB
--    50               4000            2078   52.0%   672 kB     552 kB
--
-- Two things follow. First, 85 buys 15.6% on this table, not 90.5%, so roughly
-- 84% of counter bumps still write all 15 index entries. Second, the heap cost
-- the bead anticipated ("roughly 15 percent more heap pages") does not appear:
-- 85 and 70 are the same 656 kB, and even 50 costs 24 kB (3.7%) over fillfactor
-- 100 while carrying SMALLER indexes. In a churn workload dead tuple versions
-- dominate heap size, so reserving page headroom largely pays for itself.
--
-- 70 rather than 50: 50 is better on every number here, but this probe seeds
-- only the three NOT NULL columns without defaults, so its rows are narrower
-- than production tasks rows. Narrower rows pack more densely, which flatters
-- the low-fillfactor end. The monotonic direction is robust; the exact
-- percentages are not. 70 doubles measured HOT at no measured heap cost and
-- stays inside the range the literature supports, so it is the change this
-- evidence justifies. Revisit toward 50 with n_tup_hot_upd/n_tup_upd on real
-- production traffic.
--
-- agent_runs is deliberately NOT retuned here. It was measured only through the
-- tasks-shaped probe, and it has 10 indexes and a different row width, so it
-- needs its own measurement before its value moves.
--
-- As in 20260801050000, this sets the storage parameter only and does not
-- rewrite the table; existing pages keep their packing until next written.
--
-- Note on naming: 20260801090000 later renames agent_runs to agent_runs_stored
-- behind a view, so the fillfactor set on agent_runs by 20260801050000 follows
-- the relation and lands on agent_runs_stored. Verified present after applying.

ALTER TABLE tasks SET (fillfactor = 70);

DO $$
DECLARE
    actual TEXT;
BEGIN
    SELECT COALESCE(
             (SELECT option_value
                FROM pg_options_to_table(reloptions)
               WHERE option_name = 'fillfactor'),
             '100')
      INTO actual
      FROM pg_class
     WHERE oid = 'public.tasks'::regclass;

    IF actual <> '70' THEN
        RAISE EXCEPTION 'tasks fillfactor is %, expected 70', actual;
    END IF;

    -- The retune is only meaningful while the hot-path column stays unindexed.
    IF EXISTS (
        SELECT 1
          FROM pg_index idx
          JOIN pg_attribute att
            ON att.attrelid = idx.indrelid
           AND att.attnum = ANY (idx.indkey)
         WHERE idx.indrelid = 'public.tasks'::regclass
           AND att.attname = 'next_event_seq'
    ) THEN
        RAISE EXCEPTION
            'tasks.next_event_seq is indexed; fillfactor cannot make its updates HOT';
    END IF;
END
$$;
