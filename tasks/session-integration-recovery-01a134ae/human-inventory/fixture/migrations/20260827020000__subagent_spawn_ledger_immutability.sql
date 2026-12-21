-- Subagent spawn-ledger immutability (hsm-5p8o attribution decision).
--
-- The tree-spend ceiling and spend attribution resolve membership by joining
-- spend_events.task_id through company_os_subagent_spawns (child_task_id is
-- UNIQUE per company, so the join is deterministic). A spend_events identity
-- column (the run_fork_branch_id analog) is therefore not needed — but the
-- join BASE was unguarded: an UPDATE moving a spawn between trees, or a
-- DELETE, would silently move that child's spend out of the ceiling and out
-- of the audit trail.
--
-- Freeze the identity of every spawn row and forbid DELETE, while leaving
-- the lifecycle columns (state, dispatch_generation, dispatch_started_at,
-- bound_at, failure_code, failed_at, settled_at) free to transition.
-- child_run_id binds once (NULL -> run) and may never rebind.

CREATE OR REPLACE FUNCTION public.company_os_subagent_spawn_identity_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'subagent spawn ledger rows are append-only'
            USING ERRCODE = '42501';
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.parent_run_id IS DISTINCT FROM OLD.parent_run_id
       OR NEW.parent_task_id IS DISTINCT FROM OLD.parent_task_id
       OR NEW.root_run_id IS DISTINCT FROM OLD.root_run_id
       OR NEW.spawn_depth IS DISTINCT FROM OLD.spawn_depth
       OR NEW.role IS DISTINCT FROM OLD.role
       OR NEW.directive IS DISTINCT FROM OLD.directive
       OR NEW.spawn_key IS DISTINCT FROM OLD.spawn_key
       OR NEW.actor IS DISTINCT FROM OLD.actor
       OR NEW.child_task_id IS DISTINCT FROM OLD.child_task_id
       OR NEW.created_at IS DISTINCT FROM OLD.created_at
       OR NEW.approval_event_id IS DISTINCT FROM OLD.approval_event_id THEN
        RAISE EXCEPTION 'subagent spawn identity is immutable'
            USING ERRCODE = '42501';
    END IF;
    IF OLD.child_run_id IS NOT NULL
       AND NEW.child_run_id IS DISTINCT FROM OLD.child_run_id THEN
        RAISE EXCEPTION 'subagent spawn child run binding may not be rewritten'
            USING ERRCODE = '42501';
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS company_os_subagent_spawns_identity_immutable
    ON public.company_os_subagent_spawns;
CREATE TRIGGER company_os_subagent_spawns_identity_immutable
BEFORE UPDATE OR DELETE ON public.company_os_subagent_spawns
FOR EACH ROW EXECUTE FUNCTION public.company_os_subagent_spawn_identity_guard();
