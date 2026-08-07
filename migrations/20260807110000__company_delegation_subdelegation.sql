-- Sub-delegation along the org chart: let a manager grant a slice of what it holds.
--
-- WHAT WAS WRONG. Every validity check for a delegation required the grantor to be an
-- active owner/admin — in `company_active_delegation_lock` (20260806190000), in the
-- non-locking branch in work_package_governance.rs, and in the create_delegation
-- handler. The authority graph was therefore exactly one hop deep: owner/admin to
-- grantee, and nothing else. A company that models Chief of Staff -> manager -> builder
-- could store that chart in `reports_to` but could not express its authority, because
-- the manager in the middle had no way to grant anything to anyone.
--
-- THE SHAPE. A delegation may now be carved from another delegation. The child names
-- its `parent_delegation_id`, carries `depth = parent.depth + 1`, and is valid only
-- while every link above it is still valid. Root grants (depth 0) keep exactly today's
-- rule, so existing rows and existing callers are unaffected.
--
-- REVOCATION IS A READ-TIME PROPERTY, not a cascading write. A delegation is valid only
-- if every ancestor is active and unexpired, so revoking the CoS's grant instantly kills
-- everything beneath it without touching a single child row. The alternative — cascading
-- `status='revoked'` down the subtree — would mean a revoke fans out an unbounded write
-- under the authority lock, and would leave the ledger asserting a child was
-- independently revoked when it was only orphaned.
--
-- WHY A TRIGGER AND NOT CHECK CONSTRAINTS. Every invariant here is relational: it
-- compares the new row against its parent row. A CHECK constraint cannot read another
-- row. This is the same reason 20260806180000 guards privileged roles with a trigger.

ALTER TABLE public.company_delegations
    ADD COLUMN IF NOT EXISTS parent_delegation_id UUID
        REFERENCES public.company_delegations(id) ON DELETE CASCADE,
    ADD COLUMN IF NOT EXISTS depth SMALLINT NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS redelegable BOOLEAN NOT NULL DEFAULT false;

-- The chain walk hits this on every governed mutation that resolves a delegation.
CREATE INDEX IF NOT EXISTS idx_company_delegations_parent
    ON public.company_delegations(parent_delegation_id)
    WHERE parent_delegation_id IS NOT NULL;

COMMENT ON COLUMN public.company_delegations.parent_delegation_id IS
    'The grant this one is carved from. NULL means a root grant issued by an owner/admin.';
COMMENT ON COLUMN public.company_delegations.depth IS
    'Distance from the root grant. 0 = issued by an owner/admin. Capped at 4.';
COMMENT ON COLUMN public.company_delegations.redelegable IS
    'Whether the grantee may carve further grants out of this one for its own reports.';

-- ── Invariants ──────────────────────────────────────────────────────────────

-- SECURITY DEFINER for the same reason as the reports_to cycle guard: it calls
-- `company_agent_is_descendant`, and an INVOKER trigger would push that EXECUTE
-- requirement onto every role that writes a delegation row. Reads and raises only.
CREATE OR REPLACE FUNCTION public.company_delegations_guard_subdelegation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    parent public.company_delegations%ROWTYPE;
BEGIN
    -- Only active rows assert authority. Revoking or expiring must stay possible even
    -- after the parent is gone, which is precisely when it matters most.
    IF NEW.status <> 'active' THEN
        RETURN NEW;
    END IF;

    -- An UPDATE that leaves every authority-defining column alone is not a re-grant.
    IF TG_OP = 'UPDATE'
       AND NEW.parent_delegation_id IS NOT DISTINCT FROM OLD.parent_delegation_id
       AND NEW.depth               IS NOT DISTINCT FROM OLD.depth
       AND NEW.redelegable         IS NOT DISTINCT FROM OLD.redelegable
       AND NEW.action_scope        IS NOT DISTINCT FROM OLD.action_scope
       AND NEW.expires_at          IS NOT DISTINCT FROM OLD.expires_at
       AND NEW.grantor_id          IS NOT DISTINCT FROM OLD.grantor_id
       AND NEW.grantee_id          IS NOT DISTINCT FROM OLD.grantee_id
       AND NEW.grantor_kind        IS NOT DISTINCT FROM OLD.grantor_kind
       AND NEW.grantee_kind        IS NOT DISTINCT FROM OLD.grantee_kind
    THEN
        RETURN NEW;
    END IF;

    -- ── Root grant: today's rule, unchanged ─────────────────────────────────
    IF NEW.parent_delegation_id IS NULL THEN
        IF NEW.depth <> 0 THEN
            RAISE EXCEPTION 'company_delegations: a grant with no parent must have depth 0, got %',
                NEW.depth USING ERRCODE = 'check_violation';
        END IF;
        RETURN NEW;
    END IF;

    -- ── Sub-delegation ──────────────────────────────────────────────────────
    SELECT * INTO parent
      FROM public.company_delegations d
     WHERE d.id = NEW.parent_delegation_id;

    IF NOT FOUND THEN
        RAISE EXCEPTION 'company_delegations: parent delegation % does not exist',
            NEW.parent_delegation_id USING ERRCODE = 'foreign_key_violation';
    END IF;

    IF parent.company_id <> NEW.company_id THEN
        RAISE EXCEPTION 'company_delegations: parent delegation belongs to a different company'
            USING ERRCODE = 'check_violation';
    END IF;

    IF parent.status <> 'active' OR parent.expires_at IS NULL
       OR parent.expires_at <= clock_timestamp() THEN
        RAISE EXCEPTION 'company_delegations: parent delegation % is not active and unexpired',
            NEW.parent_delegation_id USING ERRCODE = 'insufficient_privilege';
    END IF;

    IF NOT parent.redelegable THEN
        RAISE EXCEPTION 'company_delegations: parent delegation % is not redelegable',
            NEW.parent_delegation_id USING ERRCODE = 'insufficient_privilege';
    END IF;

    -- Platform authority is never re-grantable through the tenant path. The
    -- create_delegation handler already refuses to issue '*'; this closes the
    -- same door on the carve-out side.
    IF parent.action_scope = '*' OR NEW.action_scope = '*' THEN
        RAISE EXCEPTION 'company_delegations: global authority cannot be sub-delegated'
            USING ERRCODE = 'insufficient_privilege';
    END IF;

    -- No scope widening. Scopes are flat strings with no containment relation, so
    -- the only sound rule is exact equality.
    IF NEW.action_scope <> parent.action_scope THEN
        RAISE EXCEPTION
            'company_delegations: sub-delegation scope `%` must match the parent scope `%`',
            NEW.action_scope, parent.action_scope USING ERRCODE = 'insufficient_privilege';
    END IF;

    -- No lifetime escalation.
    IF NEW.expires_at IS NULL OR NEW.expires_at > parent.expires_at THEN
        RAISE EXCEPTION
            'company_delegations: sub-delegation cannot outlive its parent (% > %)',
            NEW.expires_at, parent.expires_at USING ERRCODE = 'insufficient_privilege';
    END IF;

    IF NEW.depth <> parent.depth + 1 THEN
        RAISE EXCEPTION 'company_delegations: depth must be parent depth + 1 (expected %, got %)',
            parent.depth + 1, NEW.depth USING ERRCODE = 'check_violation';
    END IF;

    IF NEW.depth > 4 THEN
        RAISE EXCEPTION 'company_delegations: sub-delegation chain deeper than 4 is refused'
            USING ERRCODE = 'insufficient_privilege';
    END IF;

    -- The carve-out must be issued by whoever actually holds the parent grant.
    IF NEW.grantor_kind IS DISTINCT FROM parent.grantee_kind
       OR NEW.grantor_id IS DISTINCT FROM parent.grantee_id THEN
        RAISE EXCEPTION
            'company_delegations: only the holder of delegation % may carve a grant out of it',
            NEW.parent_delegation_id USING ERRCODE = 'insufficient_privilege';
    END IF;

    -- The org chart is the boundary. Both ends must be company agents, because a
    -- runtime binding has no position in the chart to be bounded by.
    IF NEW.grantor_kind <> 'company_agent' OR NEW.grantee_kind <> 'company_agent' THEN
        RAISE EXCEPTION
            'company_delegations: sub-delegation requires company_agent principals on both ends'
            USING ERRCODE = 'insufficient_privilege';
    END IF;

    IF NOT public.company_agent_is_descendant(
            NEW.company_id, NEW.grantor_id, NEW.grantee_id) THEN
        RAISE EXCEPTION
            'company_delegations: grantee % is not inside grantor %''s reports_to subtree',
            NEW.grantee_id, NEW.grantor_id USING ERRCODE = 'insufficient_privilege';
    END IF;

    RETURN NEW;
END
$$;

COMMENT ON FUNCTION public.company_delegations_guard_subdelegation() IS
    'Enforces the sub-delegation invariants: parent active/unexpired/redelegable, no scope widening, no lifetime escalation, depth <= 4, grantor holds the parent, grantee inside the grantor''s reports_to subtree.';

DROP TRIGGER IF EXISTS company_delegations_subdelegation_guard_trg ON public.company_delegations;
CREATE TRIGGER company_delegations_subdelegation_guard_trg
    BEFORE INSERT OR UPDATE ON public.company_delegations
    FOR EACH ROW EXECUTE FUNCTION public.company_delegations_guard_subdelegation();

-- ── Chain-aware locked lookup ───────────────────────────────────────────────
--
-- Replaces the single-row version from 20260806190000. Same contract, same return
-- shape, same reason for SECURITY DEFINER (`FOR SHARE` needs UPDATE privilege, which
-- hsm-7pr8 slice 1 revoked from the runtime role).
--
-- THE LOCK IS THE POINT. A recursive CTE cannot carry `FOR SHARE`, so the chain is
-- collected first, locked as a set, and only then re-asserted. Checking before locking
-- would reopen the revoke-between-decision-and-mutation race the original exists to
-- close; the re-read after the lock is what makes the answer durable for the life of
-- the transaction.

CREATE OR REPLACE FUNCTION public.company_active_delegation_lock(
    p_company_id UUID,
    p_actor      TEXT,
    p_scope      TEXT
)
RETURNS TABLE (
    id           UUID,
    grantor      TEXT,
    action_scope TEXT,
    expires_at   TEXT
)
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    leaf  public.company_delegations%ROWTYPE;
    chain UUID[];
BEGIN
    -- Candidate: the newest active grant naming this actor as grantee for this scope.
    SELECT d.* INTO leaf
      FROM public.company_delegations d
     WHERE d.company_id = p_company_id
       AND d.action_scope IN (p_scope, '*')
       AND d.status = 'active'
       AND d.expires_at > clock_timestamp()
       AND (
         (d.grantee_kind = 'company_agent' AND EXISTS (
            SELECT 1 FROM public.company_agents a
             WHERE a.company_id = p_company_id AND a.id = d.grantee_id
               AND a.name = p_actor AND a.status = 'active'))
         OR (d.grantee_kind = 'agent_binding' AND EXISTS (
            SELECT 1 FROM public.agent_bindings b
             WHERE b.company_id = p_company_id AND b.id = d.grantee_id
               AND b.label = p_actor AND b.status = 'active'))
       )
     ORDER BY d.created_at DESC
     LIMIT 1;

    IF NOT FOUND THEN
        RETURN;
    END IF;

    WITH RECURSIVE up(id, parent_id, hops) AS (
        SELECT d.id, d.parent_delegation_id, 0
          FROM public.company_delegations d
         WHERE d.id = leaf.id
        UNION ALL
        SELECT d.id, d.parent_delegation_id, up.hops + 1
          FROM up
          JOIN public.company_delegations d ON d.id = up.parent_id
         WHERE up.hops < 8
    )
    SELECT array_agg(up.id) INTO chain FROM up;

    -- Pin every link before judging any of it.
    PERFORM 1 FROM public.company_delegations d
      WHERE d.id = ANY(chain)
      FOR SHARE;

    -- Re-read under the lock: any link revoked or expired collapses the whole chain.
    IF EXISTS (
        SELECT 1 FROM public.company_delegations d
         WHERE d.id = ANY(chain)
           AND (d.status <> 'active'
                OR d.expires_at IS NULL
                OR d.expires_at <= clock_timestamp())
    ) THEN
        RETURN;
    END IF;

    -- The root of the chain still has to trace back to an owner/admin. Without this
    -- a sub-delegation would outlive the demotion of the executive who authorised it.
    IF NOT EXISTS (
        SELECT 1
          FROM public.company_delegations d
          JOIN public.company_agents a
            ON a.company_id = p_company_id AND a.id = d.grantor_id
         WHERE d.id = ANY(chain)
           AND d.parent_delegation_id IS NULL
           AND d.grantor_kind = 'company_agent'
           AND a.status = 'active'
           AND lower(a.role) IN ('owner', 'admin')
    ) THEN
        RETURN;
    END IF;

    RETURN QUERY SELECT leaf.id, leaf.grantor, leaf.action_scope, leaf.expires_at::text;
END
$$;

COMMENT ON FUNCTION public.company_active_delegation_lock(UUID, TEXT, TEXT) IS
    'Locked active-delegation lookup, chain-aware. A grant is valid only while every ancestor is active and unexpired and the root still traces to an active owner/admin. Collects the chain, locks it as a set, then re-asserts under the lock.';

REVOKE ALL ON FUNCTION public.company_active_delegation_lock(UUID, TEXT, TEXT) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_active_delegation_lock(UUID, TEXT, TEXT) TO hsm_company_runtime;
    END IF;
END
$$;

-- ── Re-parenting revokes the grants it invalidates ──────────────────────────
--
-- The read path deliberately does not re-walk the org chart — that would mean two
-- recursive walks on every governed mutation. Instead, moving an agent in the chart is
-- treated as the rare, explicit event it is: it revokes any sub-delegation the move has
-- made unsound, leaving an auditable `revoked_at`/`revocation_reason` rather than a
-- grant that silently stops meaning what it said.
--
-- Rechecks every active sub-delegation in the company rather than computing the moved
-- subtree. Delegations are few and re-parenting is rare, so this is bounded by
-- delegation count instead of agent count, and it cannot miss a case.

CREATE OR REPLACE FUNCTION public.company_agents_reparent_revoke_subdelegations()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    UPDATE public.company_delegations d
       SET status = 'revoked',
           revoked_at = now(),
           revoked_by = 'system:reports_to_change',
           revocation_reason =
               'grantee left the grantor''s reports_to subtree when agent '
               || NEW.id::text || ' was re-parented'
     WHERE d.company_id = NEW.company_id
       AND d.status = 'active'
       AND d.parent_delegation_id IS NOT NULL
       AND d.grantor_kind = 'company_agent'
       AND d.grantee_kind = 'company_agent'
       AND NOT public.company_agent_is_descendant(
               d.company_id, d.grantor_id, d.grantee_id);
    RETURN NULL;
END
$$;

COMMENT ON FUNCTION public.company_agents_reparent_revoke_subdelegations() IS
    'After a reports_to change, revokes every active sub-delegation whose grantee is no longer inside its grantor''s subtree. Keeps the read path to a single chain walk.';

DROP TRIGGER IF EXISTS company_agents_reparent_revoke_trg ON public.company_agents;
CREATE TRIGGER company_agents_reparent_revoke_trg
    AFTER UPDATE OF reports_to ON public.company_agents
    FOR EACH ROW
    WHEN (NEW.reports_to IS DISTINCT FROM OLD.reports_to)
    EXECUTE FUNCTION public.company_agents_reparent_revoke_subdelegations();
