-- Projects become a real recursive container, and memory can belong to one.
--
-- WHAT WAS MISSING. `projects` (20260405200000) carried only title, description, status
-- and sort_order — so "projects manage other projects" had no column to live in, and the
-- work/research/personal split had nowhere to go. Meanwhile `company_memory_entries.scope`
-- was CHECK-constrained to ('shared','agent'), so a project could not own knowledge: it
-- was either the whole company's or one agent's.
--
-- The recursive-container pattern already exists one table over — `goals.parent_goal_id`
-- with goal_graph.rs and replanner.rs on top of it — so this follows that shape rather
-- than inventing another.
--
-- INHERITANCE IS THE POINT of project memory. A sub-project that cannot read its
-- parent's knowledge is worse than no scoping at all, because the operator has to
-- duplicate context into every child. `company_project_ancestry` returns the chain a
-- retrieval filter should match, self first.
--
-- ── A WARNING THIS MIGRATION HAD TO OBEY ────────────────────────────────────
-- `company_memory_entries` is a VIEW, not a table. 20260801070000 renamed the table to
-- `company_memory_entries_stored` and put a retention-filtering view in its place, and
-- states plainly: DDL must target the base table, and a column added to the base table
-- does NOT appear in the view, because SELECT * froze the column list. So this migration
-- alters the base table, recreates the view, and re-runs that file's parity guard at the
-- bottom. Skipping the recreate would silently drop project_id from all 53 read sites.

-- ── Projects: parent and kind ───────────────────────────────────────────────

ALTER TABLE public.projects
    ADD COLUMN IF NOT EXISTS parent_project_id UUID
        REFERENCES public.projects(id) ON DELETE SET NULL,
    ADD COLUMN IF NOT EXISTS kind TEXT NOT NULL DEFAULT 'work';

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conrelid = 'public.projects'::regclass
           AND conname = 'projects_kind_chk'
    ) THEN
        ALTER TABLE public.projects
            ADD CONSTRAINT projects_kind_chk
            CHECK (kind IN ('work', 'research', 'personal'));
    END IF;
END
$$;

CREATE INDEX IF NOT EXISTS idx_projects_parent
    ON public.projects(parent_project_id)
    WHERE parent_project_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_projects_company_kind
    ON public.projects(company_id, kind);

COMMENT ON COLUMN public.projects.parent_project_id IS
    'Containing project. NULL means a top-level project.';
COMMENT ON COLUMN public.projects.kind IS
    'Top-level division: work, research, or personal.';

-- Same walk, same direction, same reasoning as company_agent_is_descendant: up from the
-- descendant, because each node has exactly one parent.
CREATE OR REPLACE FUNCTION public.company_project_is_descendant(
    p_company_id UUID,
    p_ancestor   UUID,
    p_descendant UUID
)
RETURNS BOOLEAN
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    WITH RECURSIVE up(id, depth) AS (
        SELECT p.parent_project_id, 1
          FROM public.projects p
         WHERE p.company_id = p_company_id
           AND p.id = p_descendant
           AND p.parent_project_id IS NOT NULL
        UNION ALL
        SELECT p.parent_project_id, up.depth + 1
          FROM up
          JOIN public.projects p
            ON p.id = up.id AND p.company_id = p_company_id
         WHERE p.parent_project_id IS NOT NULL
           AND up.depth < 64
    )
    SELECT p_ancestor IS NOT NULL
       AND p_descendant IS NOT NULL
       AND p_ancestor <> p_descendant
       AND EXISTS (SELECT 1 FROM up WHERE up.id = p_ancestor);
$$;

COMMENT ON FUNCTION public.company_project_is_descendant(UUID, UUID, UUID) IS
    'True when p_descendant sits strictly below p_ancestor in the project tree.';

-- Self first, then each ancestor outward. This is the set a project-scoped retrieval
-- filter matches against, so a child sees its parents' knowledge but never a sibling's.
CREATE OR REPLACE FUNCTION public.company_project_ancestry(
    p_company_id UUID,
    p_project_id UUID
)
RETURNS UUID[]
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    WITH RECURSIVE up(id, parent_id, depth) AS (
        SELECT p.id, p.parent_project_id, 0
          FROM public.projects p
         WHERE p.company_id = p_company_id
           AND p.id = p_project_id
        UNION ALL
        SELECT p.id, p.parent_project_id, up.depth + 1
          FROM up
          JOIN public.projects p
            ON p.id = up.parent_id AND p.company_id = p_company_id
         WHERE up.depth < 64
    )
    SELECT array_agg(up.id ORDER BY up.depth) FROM up;
$$;

COMMENT ON FUNCTION public.company_project_ancestry(UUID, UUID) IS
    'The project itself followed by each ancestor, nearest first. The match set for project-scoped memory retrieval, so a child inherits its parents'' knowledge.';

CREATE OR REPLACE FUNCTION public.projects_guard_parent_cycle()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    chain_depth INT;
    parent_company UUID;
BEGIN
    IF NEW.parent_project_id IS NULL THEN
        RETURN NEW;
    END IF;

    IF NEW.parent_project_id = NEW.id THEN
        RAISE EXCEPTION 'projects.parent_project_id: project % cannot contain itself', NEW.id
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT company_id INTO parent_company
      FROM public.projects WHERE id = NEW.parent_project_id;
    IF parent_company IS NULL THEN
        RAISE EXCEPTION 'projects.parent_project_id: parent % does not exist',
            NEW.parent_project_id USING ERRCODE = 'foreign_key_violation';
    END IF;
    IF parent_company <> NEW.company_id THEN
        RAISE EXCEPTION 'projects.parent_project_id: parent belongs to a different company'
            USING ERRCODE = 'check_violation';
    END IF;

    IF public.company_project_is_descendant(
            NEW.company_id, NEW.id, NEW.parent_project_id) THEN
        RAISE EXCEPTION
            'projects.parent_project_id: % is already inside %, so this would close a cycle',
            NEW.parent_project_id, NEW.id USING ERRCODE = 'check_violation';
    END IF;

    WITH RECURSIVE up(id, depth) AS (
        SELECT NEW.parent_project_id, 1
        UNION ALL
        SELECT p.parent_project_id, up.depth + 1
          FROM up
          JOIN public.projects p ON p.id = up.id AND p.company_id = NEW.company_id
         WHERE p.parent_project_id IS NOT NULL
           AND up.depth < 64
    )
    SELECT max(depth) INTO chain_depth FROM up;

    IF chain_depth >= 16 THEN
        RAISE EXCEPTION
            'projects.parent_project_id: nesting would be % deep, which exceeds the supported 16',
            chain_depth USING ERRCODE = 'check_violation';
    END IF;

    RETURN NEW;
END
$$;

COMMENT ON FUNCTION public.projects_guard_parent_cycle() IS
    'Refuses self-containment, cycles, cross-company parents, and nesting deeper than 16.';

DROP TRIGGER IF EXISTS projects_parent_cycle_guard_trg ON public.projects;
CREATE TRIGGER projects_parent_cycle_guard_trg
    BEFORE INSERT OR UPDATE OF parent_project_id ON public.projects
    FOR EACH ROW EXECUTE FUNCTION public.projects_guard_parent_cycle();

-- ── Memory: a third scope ───────────────────────────────────────────────────
--
-- DDL targets the base table, per the warning in 20260801070000.

ALTER TABLE public.company_memory_entries_stored
    ADD COLUMN IF NOT EXISTS project_id UUID
        REFERENCES public.projects(id) ON DELETE CASCADE;

CREATE INDEX IF NOT EXISTS idx_company_memory_project
    ON public.company_memory_entries_stored(company_id, project_id)
    WHERE project_id IS NOT NULL;

COMMENT ON COLUMN public.company_memory_entries_stored.project_id IS
    'Owning project when scope = ''project''. NULL for shared and agent scopes.';

-- Widen the scope vocabulary. The original constraint is discovered rather than named
-- literally: it was declared inline in 20260406120000 and carries whatever name
-- PostgreSQL generated, which is not something to hard-code from memory.
DO $$
DECLARE
    scope_con NAME;
BEGIN
    SELECT conname INTO scope_con
      FROM pg_constraint
     WHERE conrelid = 'public.company_memory_entries_stored'::regclass
       AND contype = 'c'
       AND pg_get_constraintdef(oid) ILIKE '%scope%'
       AND pg_get_constraintdef(oid) ILIKE '%shared%'
       AND pg_get_constraintdef(oid) ILIKE '%agent%'
     LIMIT 1;

    IF scope_con IS NOT NULL THEN
        EXECUTE format(
            'ALTER TABLE public.company_memory_entries_stored DROP CONSTRAINT %I',
            scope_con);
    END IF;

    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conrelid = 'public.company_memory_entries_stored'::regclass
           AND conname = 'company_memory_entries_scope_chk'
    ) THEN
        ALTER TABLE public.company_memory_entries_stored
            ADD CONSTRAINT company_memory_entries_scope_chk
            CHECK (scope IN ('shared', 'agent', 'project'));
    END IF;
END
$$;

-- A project-scoped row must name its project, and no other scope may name one. Without
-- this a row could claim scope='project' with no project and retrieval would have to guess.
--
-- Deliberately silent about `company_agent_id`. The obvious companion rule —
-- scope='agent' implies company_agent_id IS NOT NULL — would be wrong here: that FK is
-- ON DELETE SET NULL, so deleting an agent nulls the column on its memory rows while the
-- scope stays 'agent'. Adding that rule would turn every agent deletion into a constraint
-- violation. The agent and shared scopes keep exactly the semantics they had.
--
-- project_id is ON DELETE CASCADE rather than SET NULL for the same reason, read the
-- other way: SET NULL would strand a scope='project' row with no project and make
-- deleting a project fail. Knowledge owned by a project goes when the project goes.
DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
         WHERE conrelid = 'public.company_memory_entries_stored'::regclass
           AND conname = 'company_memory_entries_project_scope_chk'
    ) THEN
        ALTER TABLE public.company_memory_entries_stored
            ADD CONSTRAINT company_memory_entries_project_scope_chk
            CHECK (
                (scope = 'project' AND project_id IS NOT NULL)
             OR (scope <> 'project' AND project_id IS NULL)
            )
            NOT VALID;
    END IF;
END
$$;

-- NOT VALID above, then validated separately: the 182k existing rows are scanned without
-- holding ACCESS EXCLUSIVE for the duration. If any row violates it, this fails loudly
-- here rather than leaving a constraint that quietly does not hold.
ALTER TABLE public.company_memory_entries_stored
    VALIDATE CONSTRAINT company_memory_entries_project_scope_chk;

-- ── Recreate the view so the new column is actually readable ────────────────
--
-- SELECT * is deliberate and matches how 20260801070000 built it: the star is expanded
-- at creation time, so recreating here captures project_id. The predicate is copied from
-- the live definition unchanged. Kept trivially simple (one FROM, no join, no DISTINCT)
-- because auto-updatability is what keeps the 26 existing write sites working.
CREATE OR REPLACE VIEW public.company_memory_entries AS
    SELECT *
      FROM public.company_memory_entries_stored m
     WHERE COALESCE(created_at > public.company_retention_cutoff(company_id, 'memory'), true);

-- ── Re-run the parity guard from 20260801070000 ─────────────────────────────

DO $$
DECLARE
    updatable TEXT;
    view_cols TEXT;
    base_cols TEXT;
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_class
         WHERE oid = 'public.company_memory_entries'::regclass AND relkind = 'v'
    ) THEN
        RAISE EXCEPTION 'company_memory_entries must still be a view';
    END IF;

    SELECT is_updatable INTO updatable
      FROM information_schema.views
     WHERE table_schema = 'public' AND table_name = 'company_memory_entries';
    IF updatable IS DISTINCT FROM 'YES' THEN
        RAISE EXCEPTION 'company_memory_entries view is not auto-updatable (is_updatable=%)',
            COALESCE(updatable, 'unknown');
    END IF;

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
END
$$;

REVOKE ALL ON FUNCTION public.company_project_is_descendant(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_project_ancestry(UUID, UUID) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_project_is_descendant(UUID, UUID, UUID) TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_project_ancestry(UUID, UUID) TO hsm_company_runtime;
        GRANT SELECT, INSERT, UPDATE, DELETE ON public.company_memory_entries TO hsm_company_runtime;
    END IF;
END
$$;
