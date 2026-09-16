-- Commit-bound wakeups for the disposable live trace projection.
--
-- PostgreSQL remains authoritative: NOTIFY carries only the tenant UUID and
-- is delivered after commit. Subscribers always reread bounded ledger rows,
-- so a notification is never treated as data or authorization.

CREATE OR REPLACE FUNCTION notify_company_trace_stream()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    PERFORM pg_notify('hsm_company_trace_stream', NEW.company_id::text);
    RETURN NEW;
END;
$$;

-- `agent_runs` is the public retention view; PostgreSQL triggers belong on
-- the underlying relation that records run lifecycle changes.
DROP TRIGGER IF EXISTS agent_runs_trace_stream_notify ON agent_runs_stored;
CREATE TRIGGER agent_runs_trace_stream_notify
AFTER INSERT OR UPDATE OF status, finished_at ON agent_runs_stored
FOR EACH ROW EXECUTE FUNCTION notify_company_trace_stream();

DROP TRIGGER IF EXISTS run_execution_events_trace_stream_notify ON run_execution_events;
CREATE TRIGGER run_execution_events_trace_stream_notify
AFTER INSERT ON run_execution_events
FOR EACH ROW EXECUTE FUNCTION notify_company_trace_stream();

DROP TRIGGER IF EXISTS task_events_trace_stream_notify ON task_events;
CREATE TRIGGER task_events_trace_stream_notify
AFTER INSERT ON task_events
FOR EACH ROW
WHEN (NEW.event_type IN ('tool_start', 'tool_start_delta', 'tool_complete', 'tool_error'))
EXECUTE FUNCTION notify_company_trace_stream();

REVOKE ALL ON FUNCTION notify_company_trace_stream() FROM PUBLIC;
