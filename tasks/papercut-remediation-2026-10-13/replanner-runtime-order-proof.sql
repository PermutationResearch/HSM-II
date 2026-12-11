-- Scoped SQL ordering proof, not Rust engine regression coverage.
-- Uses the source runtime guard and a temporary settlement simulation.
-- All changes are rolled back; no public company tables are modified.
\set ON_ERROR_STOP on
BEGIN;
SET LOCAL statement_timeout = '10s';
SET LOCAL lock_timeout = '1s';
CREATE TEMP TABLE papercut_replanner_tasks (
  id integer PRIMARY KEY,
  state text NOT NULL,
  requires_human boolean NOT NULL,
  status_reason text,
  terminal_run_id uuid,
  terminal_generation bigint NOT NULL DEFAULT 0,
  updated_at timestamptz NOT NULL DEFAULT now()
) ON COMMIT DROP;
CREATE OR REPLACE FUNCTION pg_temp.papercut_replanner_guard()
RETURNS trigger LANGUAGE plpgsql
SET search_path = pg_catalog, public AS $$
BEGIN
    IF current_user='hsm_company_runtime' THEN
        IF TG_OP='INSERT' AND (
            NEW.state IN ('close_pending','done','closed')
            OR NEW.terminal_run_id IS NOT NULL OR NEW.terminal_generation<>0
        ) THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='runtime terminal task insert is forbidden';
        ELSIF TG_OP='DELETE' THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='runtime task delete requires constrained procedure';
        ELSIF TG_OP='UPDATE'
          AND (OLD.state IN ('done','closed') OR NEW.state IN ('done','closed')) THEN
            RAISE EXCEPTION USING ERRCODE='42501',
                MESSAGE='runtime terminal task rewrite requires constrained procedure';
        END IF;
    END IF;
    IF TG_OP='DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER runtime_guard BEFORE INSERT OR UPDATE OR DELETE
ON papercut_replanner_tasks FOR EACH ROW EXECUTE FUNCTION pg_temp.papercut_replanner_guard();
INSERT INTO papercut_replanner_tasks (id,state,requires_human,status_reason)
VALUES (1,'in_progress',true,'approved'),(2,'in_progress',true,'approved');
GRANT SELECT,UPDATE ON papercut_replanner_tasks TO hsm_company_runtime;
-- Temp-only simulation of canonical security-definer settlement. This never
-- invokes the Rust engine or updates public tasks/receipts/company data.
CREATE FUNCTION pg_temp.papercut_replanner_settle(p_id integer,p_refuse boolean DEFAULT false)
RETURNS void LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
BEGIN
  IF p_refuse THEN RAISE EXCEPTION USING ERRCODE='23514',MESSAGE='simulated settlement refusal'; END IF;
  UPDATE pg_temp.papercut_replanner_tasks SET state='done' WHERE id=p_id AND state='in_progress';
END $$;
GRANT EXECUTE ON FUNCTION pg_temp.papercut_replanner_settle(integer,boolean) TO hsm_company_runtime;
SET LOCAL ROLE hsm_company_runtime;
SAVEPOINT old_order;
SELECT pg_temp.papercut_replanner_settle(1);
DO $$
BEGIN
  BEGIN
    UPDATE pg_temp.papercut_replanner_tasks SET requires_human=false,status_reason='replanner:approved_retry_applied' WHERE id=1;
    RAISE EXCEPTION 'old ordering unexpectedly accepted terminal metadata rewrite';
  EXCEPTION WHEN insufficient_privilege THEN
    RAISE NOTICE 'RED reproduced: old ordering rejects terminal metadata with SQLSTATE 42501';
  END;
END $$;
ROLLBACK TO SAVEPOINT old_order;
UPDATE pg_temp.papercut_replanner_tasks SET requires_human=false,status_reason='replanner:approved_retry_applied' WHERE id=1;
SELECT pg_temp.papercut_replanner_settle(1);
DO $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_temp.papercut_replanner_tasks WHERE id=1 AND state='done' AND requires_human=false AND status_reason='replanner:approved_retry_applied') THEN
    RAISE EXCEPTION 'new ordering did not preserve settled state and approval metadata';
  END IF;
  BEGIN
    UPDATE pg_temp.papercut_replanner_tasks SET status_reason='forbidden rewrite' WHERE id=1;
    RAISE EXCEPTION 'terminal guard was weakened';
  EXCEPTION WHEN insufficient_privilege THEN
    RAISE NOTICE 'GREEN: new ordering succeeds and subsequent terminal metadata rewrite remains forbidden';
  END;
  BEGIN
    UPDATE pg_temp.papercut_replanner_tasks SET requires_human=false,status_reason='replanner:approved_retry_applied' WHERE id=2;
    PERFORM pg_temp.papercut_replanner_settle(2,true);
    RAISE EXCEPTION 'expected simulated settlement refusal';
  EXCEPTION WHEN check_violation THEN
    IF NOT EXISTS (SELECT 1 FROM pg_temp.papercut_replanner_tasks WHERE id=2 AND state='in_progress' AND requires_human=true AND status_reason='approved') THEN
      RAISE EXCEPTION 'settlement refusal retained partial approval metadata';
    END IF;
    RAISE NOTICE 'GREEN: settlement refusal rolls back prior metadata within transaction';
  END;
END $$;
ROLLBACK;
