-- A trace header is created while a worker is still running.  Keep that
-- durable evidence pending until TraceWriter has successfully persisted the
-- terminal suffix; task settlement must not publish an incomplete trace.

ALTER TABLE agent_run_traces
    ADD COLUMN IF NOT EXISTS trace_complete BOOLEAN NOT NULL DEFAULT false;

-- Rows written by the pre-incremental writer with a public outcome were
-- complete when they were inserted.  Historical pending rows stay hidden and
-- unreconciled because their completeness cannot be proved retroactively.
UPDATE agent_run_traces
   SET trace_complete = true
 WHERE trace_complete = false
   AND outcome <> 'settlement_pending';

COMMENT ON COLUMN agent_run_traces.trace_complete IS
    'True only after the trace writer has durably persisted its terminal metadata and all buffered steps.';

-- Keep delayed derivation behind the same completion fence as public trace
-- reads.  The original trigger only watched outcome, so an incomplete row
-- could otherwise be queued if its outcome were repaired independently.
CREATE OR REPLACE FUNCTION company_enqueue_published_trace_derivations()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
DECLARE
    first_publication BOOLEAN := false;
BEGIN
    IF NEW.outcome = 'settlement_pending' OR NOT NEW.trace_complete THEN
        RETURN NEW;
    END IF;

    IF TG_OP = 'INSERT' THEN
        first_publication := true;
    ELSIF OLD.outcome = 'settlement_pending' OR NOT OLD.trace_complete THEN
        first_publication := true;
    END IF;

    IF first_publication THEN
        INSERT INTO company_trace_derivation_jobs(company_id, trace_id)
        VALUES (NEW.company_id, NEW.id)
        ON CONFLICT (company_id, trace_id) DO NOTHING;
    END IF;

    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS agent_run_traces_enqueue_derivations ON agent_run_traces;
CREATE TRIGGER agent_run_traces_enqueue_derivations
AFTER INSERT OR UPDATE OF outcome, trace_complete ON agent_run_traces
FOR EACH ROW
EXECUTE FUNCTION company_enqueue_published_trace_derivations();

CREATE OR REPLACE FUNCTION company_tasks_promote_terminal_run()
RETURNS trigger AS $$
DECLARE
    promoted BIGINT;
    snapshot_promoted BIGINT;
BEGIN
    IF OLD.state <> 'close_pending'
       OR NEW.state NOT IN ('done', 'closed') THEN
        RETURN NEW;
    END IF;

    UPDATE agent_runs
    SET status='success', finished_at=now()
    WHERE company_id=NEW.company_id
      AND task_id=NEW.id
      AND id=OLD.terminal_run_id
      AND status='settlement_pending'
      AND finished_at IS NULL;
    GET DIAGNOSTICS promoted = ROW_COUNT;
    IF promoted <> 1 THEN
        RAISE EXCEPTION USING
            ERRCODE = '23514',
            MESSAGE = 'terminal task promotion requires the exact settlement-pending run';
    END IF;

    UPDATE task_run_snapshots
    SET run_status='success', finished_at=now(), updated_at=now()
    WHERE company_id=NEW.company_id
      AND task_id=NEW.id
      AND run_id=OLD.terminal_run_id
      AND run_status='settlement_pending';
    GET DIAGNOSTICS snapshot_promoted = ROW_COUNT;
    IF snapshot_promoted = 0 AND EXISTS (
        SELECT 1
        FROM task_run_snapshots snapshot
        WHERE snapshot.company_id=NEW.company_id
          AND snapshot.task_id=NEW.id
    ) THEN
        RAISE EXCEPTION USING
            ERRCODE = '23514',
            MESSAGE = 'terminal task promotion requires an absent or exact settlement-pending snapshot';
    END IF;

    -- Only a completed pending trace may become public.  In-progress headers
    -- remain recoverable evidence for reconciliation.
    UPDATE agent_run_traces
    SET outcome='success'
    WHERE company_id=NEW.company_id
      AND task_id=NEW.id
      AND run_id=OLD.terminal_run_id
      AND outcome='settlement_pending'
      AND trace_complete;

    RETURN NEW;
END $$ LANGUAGE plpgsql;
