-- Make `company_agents.reports_to` walkable, and therefore usable as authority.
--
-- WHY THIS COMES FIRST. `reports_to` has been a self-FK with no cycle guard since
-- 20260401140000. Nothing walked it, so nothing ever looped. The next two migrations
-- make the delegation predicate and the task layer walk it on every governed mutation,
-- and a recursive walk over a cyclic graph does not return. The graph has to be proven
-- acyclic before anything depends on it.
--
-- Measured on the live company database before writing this: 455 of 495 agents carry a
-- `reports_to`, the deepest chain is 4 hops, and there are no cycles. So the guard is
-- additive for existing data — it constrains new writes only, and no backfill is needed.
--
-- STRUCTURAL, NOT LIFECYCLE. The walk deliberately ignores `status`. A deactivated
-- middle manager does not sever the chart: the CoS above it can still direct the
-- builder below it. Authority checks the *principals* for `status='active'` separately
-- (the delegation predicate already does, on both grantor and grantee), so folding
-- status into the walk would double-enforce it in one place and surprise in another.
--
-- WALK DIRECTION. Up, from the descendant toward the root. Each node has exactly one
-- parent, so walking up is a chain of single-row index lookups on the primary key;
-- walking down would fan out across every report at every level.

-- The walk cap (64) sits deliberately far above the depth the trigger enforces (16).
-- If they were equal, a chain at the limit would make the cycle check silently return
-- "no cycle" because it ran out of budget rather than because it reached the root —
-- the cap has to be unreachable for the answer to mean what it says.

CREATE OR REPLACE FUNCTION public.company_agent_is_descendant(
    p_company_id  UUID,
    p_ancestor    UUID,
    p_descendant  UUID
)
RETURNS BOOLEAN
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    WITH RECURSIVE up(id, depth) AS (
        SELECT a.reports_to, 1
          FROM public.company_agents a
         WHERE a.company_id = p_company_id
           AND a.id = p_descendant
           AND a.reports_to IS NOT NULL
        UNION ALL
        SELECT a.reports_to, up.depth + 1
          FROM up
          JOIN public.company_agents a
            ON a.id = up.id AND a.company_id = p_company_id
         WHERE a.reports_to IS NOT NULL
           AND up.depth < 64
    )
    SELECT p_ancestor IS NOT NULL
       AND p_descendant IS NOT NULL
       AND p_ancestor <> p_descendant
       AND EXISTS (SELECT 1 FROM up WHERE up.id = p_ancestor);
$$;

COMMENT ON FUNCTION public.company_agent_is_descendant(UUID, UUID, UUID) IS
    'True when p_descendant sits strictly below p_ancestor in the reports_to chart. Strict: an agent is never its own descendant. Structural — ignores status, which authority checks separately.';

-- The task-layer predicate: may this actor direct work at this target? An agent may
-- always direct itself, which is why this is a separate entry point rather than a
-- caller-side `OR actor = target` repeated at six call sites.
CREATE OR REPLACE FUNCTION public.company_agent_can_direct(
    p_company_id UUID,
    p_actor      UUID,
    p_target     UUID
)
RETURNS BOOLEAN
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT p_actor IS NOT NULL
       AND p_target IS NOT NULL
       AND (
            p_actor = p_target
         OR public.company_agent_is_descendant(p_company_id, p_actor, p_target)
       );
$$;

COMMENT ON FUNCTION public.company_agent_can_direct(UUID, UUID, UUID) IS
    'True when p_actor may assign work to p_target: itself, or anyone in its reports_to subtree. Refuses upward and sideways assignment.';

-- ── Cycle guard ─────────────────────────────────────────────────────────────

-- SECURITY DEFINER, unlike the privileged-role guard next door. That one is INVOKER on
-- purpose, because it reads `current_user` to detect arrival through a definer routine.
-- This one calls `company_agent_is_descendant`, so an INVOKER trigger would require
-- every role that ever writes `reports_to` to hold EXECUTE on the helper — the runtime
-- role, the migration owner, the paperclip importer, and anything added later. Rather
-- than enumerate that set and get it wrong, the guard carries its own authority. It
-- only reads and raises, so there is nothing here to escalate with.
CREATE OR REPLACE FUNCTION public.company_agents_guard_reports_to_cycle()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    chain_depth INT;
BEGIN
    -- Detaching is always safe, and this is the path the `ON DELETE SET NULL`
    -- cascade takes when a manager row is removed. Leaving it unguarded keeps
    -- company deletion from tripping over its own cleanup.
    IF NEW.reports_to IS NULL THEN
        RETURN NEW;
    END IF;

    IF NEW.reports_to = NEW.id THEN
        RAISE EXCEPTION 'company_agents.reports_to: agent % cannot report to itself', NEW.id
            USING ERRCODE = 'check_violation';
    END IF;

    -- Would the proposed parent already be somewhere below this agent? Asked against
    -- current committed state, which is correct for both INSERT (this row is not yet
    -- visible) and UPDATE (this row still carries its previous parent).
    IF public.company_agent_is_descendant(NEW.company_id, NEW.id, NEW.reports_to) THEN
        RAISE EXCEPTION
            'company_agents.reports_to: % already reports (transitively) to %, so this would close a cycle',
            NEW.reports_to, NEW.id
            USING ERRCODE = 'check_violation';
    END IF;

    WITH RECURSIVE up(id, depth) AS (
        SELECT NEW.reports_to, 1
        UNION ALL
        SELECT a.reports_to, up.depth + 1
          FROM up
          JOIN public.company_agents a
            ON a.id = up.id AND a.company_id = NEW.company_id
         WHERE a.reports_to IS NOT NULL
           AND up.depth < 64
    )
    SELECT max(depth) INTO chain_depth FROM up;

    IF chain_depth >= 16 THEN
        RAISE EXCEPTION
            'company_agents.reports_to: chain would be % deep, which exceeds the supported 16',
            chain_depth
            USING ERRCODE = 'check_violation';
    END IF;

    RETURN NEW;
END
$$;

COMMENT ON FUNCTION public.company_agents_guard_reports_to_cycle() IS
    'Refuses self-reference, cycles, and chains deeper than 16 on company_agents.reports_to. A recursive authority walk over a cyclic chart would not terminate.';

DROP TRIGGER IF EXISTS company_agents_reports_to_cycle_guard_trg ON public.company_agents;
CREATE TRIGGER company_agents_reports_to_cycle_guard_trg
    BEFORE INSERT OR UPDATE OF reports_to ON public.company_agents
    FOR EACH ROW EXECUTE FUNCTION public.company_agents_guard_reports_to_cycle();

REVOKE ALL ON FUNCTION public.company_agent_is_descendant(UUID, UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_agent_can_direct(UUID, UUID, UUID) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_agent_is_descendant(UUID, UUID, UUID) TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_agent_can_direct(UUID, UUID, UUID) TO hsm_company_runtime;
    END IF;
END
$$;
