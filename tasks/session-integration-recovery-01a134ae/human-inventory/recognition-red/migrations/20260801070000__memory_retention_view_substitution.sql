-- Bead hsm-company-retention-policies-unenforced-bil, second slice: enforce the
-- memory retention boundary by construction rather than by call-site discipline.
--
-- 20260801060000 shipped company_retention_cutoff() and wired the one subject
-- ('artifacts') whose read surface is a single query. memory cannot be wired
-- that way: company_memory_entries has 53 read sites. A guarantee that depends
-- on 53 call sites each remembering a filter is not a guarantee, and the first
-- one anyone forgets is a silent retention breach.
--
-- So the table is renamed and a filtering view takes its name. Every existing
-- read reaches the view without being edited, and any read added later is
-- filtered by default. Enforcement stops being a thing anyone can forget.
--
--   company_memory_entries         -> the VIEW. Retention-filtered. What all
--                                     ordinary reads and writes should use.
--   company_memory_entries_stored  -> the BASE TABLE. Unfiltered. For DDL, for
--                                     foreign keys, and for the rare internal
--                                     path that must see expired history.
--
-- IMPORTANT for future migrations: DDL must target company_memory_entries_stored.
-- ALTER TABLE against the view name will fail, and a column added to the base
-- table does NOT appear in the view — SELECT * froze the column list when the
-- view was created. The parity guard at the bottom of this file exists to make
-- that failure loud; a migration that adds a column to the base table must also
-- recreate the view.
--
-- Why this is safe to do to this table specifically, all verified before writing:
--   * zero INSERT ... ON CONFLICT statements target it. ON CONFLICT cannot be
--     used against a view, and would have been a hard blocker.
--   * zero non-internal triggers, so there is nothing to move to the view.
--   * RLS is not enabled (relrowsecurity = false), so there is no interaction.
--   * zero pre-existing views depend on it, so the rename breaks no rewrite rule.
--   * the 10 inbound foreign keys follow the table through the rename and keep
--     pointing at the base table, which is what referential integrity needs —
--     a view cannot be an FK target.
--
-- The view is deliberately simple (one FROM entry, no DISTINCT/GROUP BY/join,
-- plain column references) so PostgreSQL treats it as auto-updatable and the
-- 13 INSERT and 13 UPDATE sites keep working untouched. WITH CHECK OPTION is
-- deliberately NOT set: an INSERT need not satisfy the retention predicate, and
-- adding it would reject every insert whose company has a retention policy.
--
-- Behaviour change to be aware of: an UPDATE or DELETE through the view cannot
-- reach a row that is already past the boundary. That is consistent with the
-- boundary's meaning (expired rows are not eligible for active work) and is
-- harmless for the supersede path, whose only write to an old row sets
-- is_latest = false on a row the view already hides. A path that genuinely must
-- mutate expired history should name company_memory_entries_stored explicitly.

ALTER TABLE company_memory_entries RENAME TO company_memory_entries_stored;

-- company_retention_cutoff returns NULL to mean "retain everything" — both when
-- no enabled policy exists and when a legal hold is in force. created_at > NULL
-- is NULL, so the COALESCE is what turns "no boundary" into "keep the row", and
-- the filter therefore fails toward exposing data rather than hiding it.
CREATE VIEW company_memory_entries AS
    SELECT m.*
      FROM company_memory_entries_stored m
     WHERE COALESCE(
             m.created_at > public.company_retention_cutoff(m.company_id, 'memory'),
             TRUE);

-- Replicate the grants the table carried, so the runtime keeps reaching memory
-- under its own role. The base table keeps its own grants for the privileged
-- full-history paths.
GRANT SELECT, INSERT, UPDATE, DELETE ON company_memory_entries TO hsm_company_runtime;

DO $$
DECLARE
    view_cols TEXT;
    base_cols TEXT;
    updatable TEXT;
BEGIN
    IF to_regclass('public.company_memory_entries_stored') IS NULL THEN
        RAISE EXCEPTION 'company_memory_entries_stored base table is missing';
    END IF;

    IF NOT EXISTS (
        SELECT 1 FROM pg_class
         WHERE oid = 'public.company_memory_entries'::regclass AND relkind = 'v'
    ) THEN
        RAISE EXCEPTION 'company_memory_entries must be a view after substitution';
    END IF;

    -- Auto-updatability is what keeps the 26 existing write sites working. If a
    -- future edit makes the view non-updatable, every write breaks at runtime;
    -- fail here instead.
    SELECT is_updatable INTO updatable
      FROM information_schema.views
     WHERE table_schema = 'public' AND table_name = 'company_memory_entries';
    IF updatable IS DISTINCT FROM 'YES' THEN
        RAISE EXCEPTION 'company_memory_entries view is not auto-updatable (is_updatable=%)',
            COALESCE(updatable, 'unknown');
    END IF;

    -- SELECT * froze the column list. If the base table ever gains a column
    -- without the view being recreated, reads silently lose it.
    SELECT string_agg(column_name, ',' ORDER BY column_name) INTO view_cols
      FROM information_schema.columns
     WHERE table_schema = 'public' AND table_name = 'company_memory_entries';
    SELECT string_agg(column_name, ',' ORDER BY column_name) INTO base_cols
      FROM information_schema.columns
     WHERE table_schema = 'public' AND table_name = 'company_memory_entries_stored';
    IF view_cols IS DISTINCT FROM base_cols THEN
        RAISE EXCEPTION
            'company_memory_entries view has drifted from its base table columns';
    END IF;

    -- The inbound foreign keys must still resolve to the base table. A view
    -- cannot be an FK target, so anything still pointing at the view name would
    -- mean the rename did not carry them.
    IF EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE confrelid = 'public.company_memory_entries'::regclass
    ) THEN
        RAISE EXCEPTION 'foreign keys must reference the base table, not the view';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE confrelid = 'public.company_memory_entries_stored'::regclass
    ) THEN
        RAISE EXCEPTION 'inbound foreign keys did not follow the renamed base table';
    END IF;
END
$$;
