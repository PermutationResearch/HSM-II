-- Close the server-owned parent task a governed subagent-capable run creates
-- for itself, once that run reaches a terminal status. Without this those
-- auto-created anchors ("Governed agent session · <model>") accumulate as
-- unworkable open/in_progress tasks long after their run has ended.
--
-- Placed at the database so it covers every run-terminal writer: the generic
-- PATCH endpoint, the external adapter completion, the native worker terminal
-- UPDATE, and terminal reconciliation — none of which share one Rust choke
-- point.
--
-- The close is event-sourced: updating `tasks.state` fires the
-- `company_task_state_event_before_update` trigger, which records
-- `task_state_changed.v1` with the actor/reason set below. `cancelled` is the
-- only terminal state reachable from every live state (`open`, `in_progress`,
-- `blocked`, `waiting_admin`, `close_pending`), matching TaskState's
-- `can_transition_to(_, Cancelled)` table; already-terminal parents are left
-- untouched so replay and double-finalization stay idempotent.

CREATE OR REPLACE FUNCTION public.company_auto_close_parent_task_on_run_terminal()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    -- Fired only when status changed; skip no-op writes and non-terminal
    -- transitions, and runs that were not auto-parented.
    IF NEW.status IS NOT DISTINCT FROM OLD.status THEN
        RETURN NEW;
    END IF;
    IF NEW.status NOT IN ('success', 'error', 'cancelled') THEN
        RETURN NEW;
    END IF;
    IF NULLIF(NEW.meta->>'auto_parent_task_id', '') IS NULL THEN
        RETURN NEW;
    END IF;

    PERFORM set_config('hsm.task_event_actor', 'system', true);
    PERFORM set_config('hsm.task_event_reason', 'auto-created parent task closed on run terminal', true);

    UPDATE public.tasks
       SET state = 'cancelled',
           updated_at = now()
     WHERE company_id = NEW.company_id
       AND id = (NEW.meta->>'auto_parent_task_id')::uuid
       AND state IN ('open', 'in_progress', 'blocked', 'waiting_admin', 'close_pending');

    RETURN NEW;
END
$$;

REVOKE ALL ON FUNCTION public.company_auto_close_parent_task_on_run_terminal() FROM PUBLIC;

CREATE TRIGGER company_auto_close_parent_task_on_run_terminal
    AFTER UPDATE OF status ON public.agent_runs_stored
    FOR EACH ROW
    EXECUTE FUNCTION public.company_auto_close_parent_task_on_run_terminal();
