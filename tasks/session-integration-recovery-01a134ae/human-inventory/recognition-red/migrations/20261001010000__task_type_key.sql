-- Task-type key: the stable label that groups recurring work so later runs of
-- the same kind of task can be compared (cost, human steps, success).
--
-- Convention: when a task comes from the task-template library
-- (config/company-os-task-templates.v1.json), the key is the template `id`,
-- e.g. `pm.resident-inbox-triage-daily`. Otherwise the creator names a stable
-- slug. NULL means the type is unknown; nothing is inferred.
--
-- The key is write-once: it may be set at insert, or once later on a task that
-- has none, and never changed afterwards. It therefore needs no change history,
-- and it deliberately does NOT join a task event stream. Adding it to the
-- context snapshot would change every task's normalized snapshot and require a
-- rebase event per task (the failure mode 20260905020000 repaired for runs).
-- The creating request records the key in its `task_created` receipt. Limit:
-- a task restored from its event ledgers after deletion comes back without the
-- key.
--
-- Runs carry no copy: a run's type is its task's type, which keeps the
-- whole-row run lifecycle snapshots over agent_runs_stored unchanged.

ALTER TABLE public.tasks ADD COLUMN task_type_key TEXT;

ALTER TABLE public.tasks
    ADD CONSTRAINT tasks_task_type_key_shape
    CHECK (task_type_key IS NULL OR task_type_key ~ '^[a-z0-9][a-z0-9._-]{0,127}$');

CREATE INDEX tasks_company_task_type_key_idx
    ON public.tasks (company_id, task_type_key, created_at)
    WHERE task_type_key IS NOT NULL;

CREATE OR REPLACE FUNCTION public.company_tasks_task_type_key_write_once()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF OLD.task_type_key IS NOT NULL
       AND NEW.task_type_key IS DISTINCT FROM OLD.task_type_key THEN
        RAISE EXCEPTION 'tasks.task_type_key is write-once (task %)', OLD.id
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER tasks_task_type_key_write_once
    BEFORE UPDATE OF task_type_key ON public.tasks
    FOR EACH ROW EXECUTE FUNCTION public.company_tasks_task_type_key_write_once();

COMMENT ON COLUMN public.tasks.task_type_key IS
    'Write-once recurring task type (template id or stable slug); NULL = unknown. See migration 20261001010000.';
