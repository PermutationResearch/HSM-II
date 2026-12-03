-- Keep rolling-deployment task/run writers on one parent-before-child lock order.
--
-- Legacy writers insert child events directly and rely on the
-- compatibility trigger to advance agent_runs.next_event_seq.  Running that
-- trigger AFTER INSERT takes child then parent locks, the inverse of current
-- writers.  A BEFORE trigger advances the same counter before the child tuple
-- is inserted, so both generations take parent then child locks.

DROP TRIGGER IF EXISTS run_execution_events_sync_parent_sequence_trg
    ON public.run_execution_events;
DROP TRIGGER IF EXISTS task_events_sync_parent_sequence_trg
    ON public.task_events;

CREATE TRIGGER task_events_sync_parent_sequence_trg
    BEFORE INSERT ON public.task_events
    FOR EACH ROW
    EXECUTE FUNCTION public.sync_task_event_parent_sequence();

CREATE TRIGGER run_execution_events_sync_parent_sequence_trg
    BEFORE INSERT ON public.run_execution_events
    FOR EACH ROW
    EXECUTE FUNCTION public.sync_run_event_parent_sequence();

DO $verify_parent_first_run_event_trigger$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM pg_trigger
        WHERE tgrelid = 'public.task_events'::regclass
          AND tgname = 'task_events_sync_parent_sequence_trg'
          AND NOT tgisinternal
          AND tgenabled = 'O'
          AND tgtype = 7
          AND tgnargs = 0
          AND tgqual IS NULL
          AND tgfoid = 'public.sync_task_event_parent_sequence()'::regprocedure
    ) THEN
        RAISE EXCEPTION 'task_events_sync_parent_sequence_trg is not a compatible BEFORE INSERT trigger';
    END IF;

    IF NOT EXISTS (
        SELECT 1
        FROM pg_trigger
        WHERE tgrelid = 'public.run_execution_events'::regclass
          AND tgname = 'run_execution_events_sync_parent_sequence_trg'
          AND NOT tgisinternal
          AND tgenabled = 'O'
          AND tgtype = 7
          AND tgnargs = 0
          AND tgqual IS NULL
          AND tgfoid = 'public.sync_run_event_parent_sequence()'::regprocedure
    ) THEN
        RAISE EXCEPTION 'run_execution_events_sync_parent_sequence_trg is not a compatible BEFORE INSERT trigger';
    END IF;
END
$verify_parent_first_run_event_trigger$;
