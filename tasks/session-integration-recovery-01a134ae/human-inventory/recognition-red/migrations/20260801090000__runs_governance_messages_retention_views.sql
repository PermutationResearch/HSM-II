-- Bead hsm-company-retention-policies-unenforced-bil, third slice: the
-- remaining three retention subjects, using the mechanism proved on memory in
-- 20260801070000.
--
--   agent_runs             -> agent_runs_stored              (192 read sites)
--   governance_events      -> governance_events_stored       (145 read sites)
--   agent_channel_messages -> agent_channel_messages_stored   (35 read sites)
--
-- Preconditions re-checked per table rather than assumed from the memory case;
-- all three pass, but they are NOT identical to it:
--
--   table                    ON CONFLICT  triggers  RLS  inbound FKs  dep. views
--   agent_runs                    0          2      off      38           1
--   governance_events             0          1      off      17           0
--   agent_channel_messages        0          1      off       5           0
--
-- The triggers are the new element. All four are BEFORE ROW on the base table,
-- and two of them (governance_events_append_only, agent_channel_messages_append_only)
-- are the append-only guards. Writes through an auto-updatable view are
-- rewritten onto the base relation, so base-table row triggers still fire —
-- verified directly on this server before writing this migration, along with
-- SELECT ... FOR UPDATE propagating through a view, which the lease fencing in
-- execution_log.rs and http_worker.rs depends on.
--
-- agent_runs carries a materially different risk from the other four subjects
-- and is treated differently below. memory, governance events, artifacts and
-- messages are evidence: hiding an aged row costs a reader some history. Runs
-- are LIVE OPERATIONAL STATE. The lease reclaimer, the settlement path and the
-- reconcilers all query agent_runs, and a run that disappeared from those
-- queries because it aged past a retention boundary would be orphaned by its
-- own lifecycle machinery — a lease nobody reclaims, a settlement nobody
-- completes.
--
-- Two consequences:
--
--   1. A live run is NEVER hidden. finished_at IS NULL is the escape, and it is
--      a reliable marker here: every terminal row in the live database has
--      finished_at set and all 43 running rows have it NULL.
--   2. Run retention is measured from finished_at, NOT started_at. This refines
--      the mapping documented in 20260801060000, which named started_at before
--      this hazard was understood. Ageing from started_at would mean a run that
--      stayed live longer than the retention window became invisible at the
--      instant it settled — and this codebase verifies mutations by reading
--      state back, so the readback immediately after settlement would find
--      nothing. Ageing from finished_at means "keep a run for N days after it
--      finishes", which is both safer and what an operator would expect.

-- ---------------------------------------------------------------- agent_runs
ALTER TABLE agent_runs RENAME TO agent_runs_stored;

CREATE VIEW agent_runs AS
    SELECT r.*
      FROM agent_runs_stored r
     WHERE r.finished_at IS NULL
        OR COALESCE(
             r.finished_at > public.company_retention_cutoff(r.company_id, 'runs'),
             TRUE);

GRANT SELECT, INSERT, UPDATE ON agent_runs TO hsm_company_runtime;

-- --------------------------------------------------------- governance_events
ALTER TABLE governance_events RENAME TO governance_events_stored;

CREATE VIEW governance_events AS
    SELECT g.*
      FROM governance_events_stored g
     WHERE COALESCE(
             g.created_at > public.company_retention_cutoff(g.company_id, 'governance_events'),
             TRUE);

GRANT SELECT, INSERT ON governance_events TO hsm_company_runtime;

-- ---------------------------------------------------- agent_channel_messages
ALTER TABLE agent_channel_messages RENAME TO agent_channel_messages_stored;

CREATE VIEW agent_channel_messages AS
    SELECT m.*
      FROM agent_channel_messages_stored m
     WHERE COALESCE(
             m.created_at > public.company_retention_cutoff(m.company_id, 'messages'),
             TRUE);

GRANT SELECT, INSERT, UPDATE, DELETE ON agent_channel_messages TO hsm_company_runtime;

DO $$
DECLARE
    pair RECORD;
    updatable TEXT;
    view_cols TEXT;
    base_cols TEXT;
    probe_company UUID;
    live_visible INTEGER;
BEGIN
    FOR pair IN
        SELECT * FROM (VALUES
            ('agent_runs', 'agent_runs_stored'),
            ('governance_events', 'governance_events_stored'),
            ('agent_channel_messages', 'agent_channel_messages_stored')
        ) AS t(view_name, base_name)
    LOOP
        IF to_regclass('public.' || pair.base_name) IS NULL THEN
            RAISE EXCEPTION 'base table % is missing', pair.base_name;
        END IF;

        IF NOT EXISTS (
            SELECT 1 FROM pg_class
             WHERE oid = ('public.' || pair.view_name)::regclass AND relkind = 'v'
        ) THEN
            RAISE EXCEPTION '% must be a view after substitution', pair.view_name;
        END IF;

        -- Auto-updatability keeps the existing write sites working untouched.
        SELECT is_updatable INTO updatable
          FROM information_schema.views
         WHERE table_schema = 'public' AND table_name = pair.view_name;
        IF updatable IS DISTINCT FROM 'YES' THEN
            RAISE EXCEPTION '% view is not auto-updatable (is_updatable=%)',
                pair.view_name, COALESCE(updatable, 'unknown');
        END IF;

        -- SELECT * froze the column list; a later migration that adds a column
        -- to the base table must recreate the view.
        SELECT string_agg(column_name, ',' ORDER BY column_name) INTO view_cols
          FROM information_schema.columns
         WHERE table_schema = 'public' AND table_name = pair.view_name;
        SELECT string_agg(column_name, ',' ORDER BY column_name) INTO base_cols
          FROM information_schema.columns
         WHERE table_schema = 'public' AND table_name = pair.base_name;
        IF view_cols IS DISTINCT FROM base_cols THEN
            RAISE EXCEPTION '% view has drifted from % columns',
                pair.view_name, pair.base_name;
        END IF;

        -- A view cannot be an FK target, so the inbound keys must have followed
        -- the rename onto the base table.
        IF EXISTS (
            SELECT 1 FROM pg_constraint
             WHERE confrelid = ('public.' || pair.view_name)::regclass
        ) THEN
            RAISE EXCEPTION 'foreign keys still reference the view %', pair.view_name;
        END IF;
        IF NOT EXISTS (
            SELECT 1 FROM pg_constraint
             WHERE confrelid = ('public.' || pair.base_name)::regclass
        ) THEN
            RAISE EXCEPTION 'inbound foreign keys did not follow % through the rename',
                pair.base_name;
        END IF;
    END LOOP;

    -- The safety property agent_runs exists for: an aggressively short policy
    -- must not hide a run that has not finished.
    probe_company := gen_random_uuid();
    INSERT INTO companies (id, slug, display_name)
        VALUES (probe_company, 'retention-live-run-guard-' || probe_company::text,
                'retention live run guard');
    INSERT INTO company_retention_policies
        (company_id, policy_key, subject_type, retention_days)
        VALUES (probe_company, 'runs-guard', 'runs', 1);
    INSERT INTO agent_runs_stored (company_id, external_system, status, started_at, finished_at)
        VALUES (probe_company, 'hsm', 'running', now() - interval '400 days', NULL);

    SELECT count(*) INTO live_visible FROM agent_runs WHERE company_id = probe_company;
    IF live_visible <> 1 THEN
        RAISE EXCEPTION
            'a live run older than the retention boundary must stay visible (saw % rows)',
            live_visible;
    END IF;

    DELETE FROM agent_runs_stored WHERE company_id = probe_company;
    DELETE FROM company_retention_policies WHERE company_id = probe_company;
    DELETE FROM companies WHERE id = probe_company;
END
$$;
