-- A waiting RLM dispatch has no live owner continuation. Record that terminal
-- handoff explicitly instead of leaving the run indistinguishable from active work.
DO $agent_runs_waiting_status$
DECLARE
    current_definition TEXT;
BEGIN
    SELECT pg_get_constraintdef(oid, false)
    INTO current_definition
    FROM pg_constraint
    WHERE conrelid = 'public.agent_runs'::regclass
      AND conname = 'agent_runs_status_chk'
      AND contype = 'c';

    IF current_definition IS NULL THEN
        RAISE EXCEPTION 'agent_runs_status_chk is missing';
    END IF;

    IF current_definition =
       'CHECK ((status = ANY (ARRAY[''running''::text, ''waiting''::text, ''success''::text, ''error''::text, ''cancelled''::text])))' THEN
        RETURN;
    END IF;

    IF current_definition <>
       'CHECK ((status = ANY (ARRAY[''running''::text, ''success''::text, ''error''::text, ''cancelled''::text])))' THEN
        RAISE EXCEPTION 'agent_runs_status_chk exists with an incompatible definition: %',
            current_definition;
    END IF;

    ALTER TABLE agent_runs DROP CONSTRAINT agent_runs_status_chk;
    ALTER TABLE agent_runs
        ADD CONSTRAINT agent_runs_status_chk CHECK (
            status IN ('running', 'waiting', 'success', 'error', 'cancelled')
        );

    SELECT pg_get_constraintdef(oid, false)
    INTO current_definition
    FROM pg_constraint
    WHERE conrelid = 'public.agent_runs'::regclass
      AND conname = 'agent_runs_status_chk'
      AND contype = 'c';

    IF current_definition <>
       'CHECK ((status = ANY (ARRAY[''running''::text, ''waiting''::text, ''success''::text, ''error''::text, ''cancelled''::text])))' THEN
        RAISE EXCEPTION 'agent_runs_status_chk waiting definition is incompatible: %',
            current_definition;
    END IF;
END
$agent_runs_waiting_status$;

DO $task_run_snapshots_waiting_status$
DECLARE
    current_definition TEXT;
BEGIN
    SELECT pg_get_constraintdef(oid, false)
    INTO current_definition
    FROM pg_constraint
    WHERE conrelid = 'public.task_run_snapshots'::regclass
      AND conname = 'task_run_snapshots_status_chk'
      AND contype = 'c';

    IF current_definition IS NULL THEN
        RAISE EXCEPTION 'task_run_snapshots_status_chk is missing';
    END IF;

    IF current_definition =
       'CHECK ((run_status = ANY (ARRAY[''idle''::text, ''running''::text, ''waiting''::text, ''success''::text, ''error''::text])))' THEN
        RETURN;
    END IF;

    IF current_definition <>
       'CHECK ((run_status = ANY (ARRAY[''idle''::text, ''running''::text, ''success''::text, ''error''::text])))' THEN
        RAISE EXCEPTION 'task_run_snapshots_status_chk exists with an incompatible definition: %',
            current_definition;
    END IF;

    ALTER TABLE task_run_snapshots DROP CONSTRAINT task_run_snapshots_status_chk;
    ALTER TABLE task_run_snapshots
        ADD CONSTRAINT task_run_snapshots_status_chk CHECK (
            run_status IN ('idle', 'running', 'waiting', 'success', 'error')
        );

    SELECT pg_get_constraintdef(oid, false)
    INTO current_definition
    FROM pg_constraint
    WHERE conrelid = 'public.task_run_snapshots'::regclass
      AND conname = 'task_run_snapshots_status_chk'
      AND contype = 'c';

    IF current_definition <>
       'CHECK ((run_status = ANY (ARRAY[''idle''::text, ''running''::text, ''waiting''::text, ''success''::text, ''error''::text])))' THEN
        RAISE EXCEPTION 'task_run_snapshots_status_chk waiting definition is incompatible: %',
            current_definition;
    END IF;
END
$task_run_snapshots_waiting_status$;
