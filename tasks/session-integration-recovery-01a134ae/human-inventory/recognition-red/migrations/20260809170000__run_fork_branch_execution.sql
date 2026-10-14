-- Durable handoff between the run-fork ledger and the canonical task/runtime
-- path.  This table is an intent/recovery ledger, not a second scheduler:
-- branch tasks are ordinary Company OS tasks and branch runs are admitted by
-- the existing worker runtime before they are bound here.

CREATE TABLE company_os_run_fork_branch_execution_intents (
    id                      UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id              UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    fork_id                 UUID NOT NULL,
    branch_id               UUID NOT NULL,
    parent_run_id           UUID NOT NULL,
    parent_task_id          UUID NOT NULL,
    branch_task_id          UUID NOT NULL,
    fork_point_sequence     BIGINT NOT NULL CHECK (fork_point_sequence >= 0),
    parent_event_count      BIGINT NOT NULL CHECK (parent_event_count >= 0),
    parent_history_digest   TEXT NOT NULL CHECK (parent_history_digest ~ '^sha256:[0-9a-f]{64}$'),
    actor                   TEXT NOT NULL CHECK (length(btrim(actor)) BETWEEN 1 AND 256),
    branch_run_id           UUID,
    dispatch_generation     UUID,
    state                   TEXT NOT NULL DEFAULT 'prepared'
        CHECK (state IN ('prepared','dispatching','bound','failed')),
    failure_code            TEXT,
    created_at              TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    dispatch_started_at     TIMESTAMPTZ,
    bound_at                TIMESTAMPTZ,
    failed_at               TIMESTAMPTZ,
    CONSTRAINT company_os_run_fork_branch_execution_intent_branch_uq
        UNIQUE (company_id, branch_id),
    CONSTRAINT company_os_run_fork_branch_execution_intent_task_uq
        UNIQUE (company_id, branch_task_id),
    CONSTRAINT company_os_run_fork_branch_execution_intent_fork_fk
        FOREIGN KEY (company_id, fork_id)
        REFERENCES company_os_run_forks(company_id, id) ON DELETE CASCADE,
    CONSTRAINT company_os_run_fork_branch_execution_intent_branch_fk
        FOREIGN KEY (company_id, fork_id, branch_id)
        REFERENCES company_os_run_fork_branches(company_id, fork_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_os_run_fork_branch_execution_intent_parent_task_fk
        FOREIGN KEY (company_id, parent_task_id)
        REFERENCES tasks(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_os_run_fork_branch_execution_intent_branch_task_fk
        FOREIGN KEY (company_id, branch_task_id)
        REFERENCES tasks(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_os_run_fork_branch_execution_intent_parent_run_fk
        FOREIGN KEY (company_id, parent_run_id)
        REFERENCES agent_runs_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_os_run_fork_branch_execution_intent_branch_run_fk
        FOREIGN KEY (company_id, branch_run_id)
        REFERENCES agent_runs_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_os_run_fork_branch_execution_state_shape_chk CHECK (
        (state = 'prepared' AND branch_run_id IS NULL AND dispatch_generation IS NULL
            AND dispatch_started_at IS NULL AND bound_at IS NULL AND failed_at IS NULL
            AND failure_code IS NULL)
        OR (state = 'dispatching' AND branch_run_id IS NULL AND dispatch_generation IS NOT NULL
            AND dispatch_started_at IS NOT NULL AND bound_at IS NULL AND failed_at IS NULL)
        OR (state = 'bound' AND branch_run_id IS NOT NULL AND dispatch_generation IS NOT NULL
            AND dispatch_started_at IS NOT NULL AND bound_at IS NOT NULL AND failed_at IS NULL
            AND failure_code IS NULL)
        OR (state = 'failed' AND branch_run_id IS NULL AND dispatch_generation IS NOT NULL
            AND dispatch_started_at IS NOT NULL AND bound_at IS NULL AND failed_at IS NOT NULL
            AND failure_code IS NOT NULL)
    )
);

CREATE INDEX company_os_run_fork_branch_execution_fork_idx
    ON company_os_run_fork_branch_execution_intents(company_id, fork_id, state, created_at);
CREATE INDEX company_os_run_fork_branch_execution_parent_idx
    ON company_os_run_fork_branch_execution_intents(company_id, parent_run_id, fork_point_sequence);

-- The identity and parent-prefix proof are immutable.  Only the explicit
-- recovery state machine may advance; a failed dispatch never becomes bound.
CREATE OR REPLACE FUNCTION company_os_run_fork_branch_execution_intent_enforce_update()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        IF NEW.state <> 'prepared' THEN
            RAISE EXCEPTION 'run-fork branch execution intents must be inserted prepared';
        END IF;
        RETURN NEW;
    END IF;
    IF public.company_projection_rebuild_authorized('run_fork_branch_execution_intent') THEN
        RETURN NEW;
    END IF;
    IF ROW(
        NEW.company_id, NEW.fork_id, NEW.branch_id, NEW.parent_run_id,
        NEW.parent_task_id, NEW.branch_task_id, NEW.fork_point_sequence,
        NEW.parent_event_count, NEW.parent_history_digest, NEW.actor,
        NEW.created_at
    ) IS DISTINCT FROM ROW(
        OLD.company_id, OLD.fork_id, OLD.branch_id, OLD.parent_run_id,
        OLD.parent_task_id, OLD.branch_task_id, OLD.fork_point_sequence,
        OLD.parent_event_count, OLD.parent_history_digest, OLD.actor,
        OLD.created_at
    ) THEN
        RAISE EXCEPTION 'run-fork branch execution identity is immutable';
    END IF;
    IF NEW.state = OLD.state THEN
        IF ROW(
            NEW.branch_run_id, NEW.dispatch_generation,
            NEW.dispatch_started_at, NEW.bound_at, NEW.failed_at,
            NEW.failure_code
        ) IS DISTINCT FROM ROW(
            OLD.branch_run_id, OLD.dispatch_generation,
            OLD.dispatch_started_at, OLD.bound_at, OLD.failed_at,
            OLD.failure_code
        ) THEN
            RAISE EXCEPTION 'run-fork branch execution state transition fields are immutable';
        END IF;
        RETURN NEW;
    END IF;
    IF OLD.state = 'prepared' AND NEW.state = 'dispatching' THEN
        IF NEW.dispatch_generation IS NULL OR NEW.dispatch_started_at IS NULL
           OR NEW.branch_run_id IS NOT NULL OR NEW.failure_code IS NOT NULL THEN
            RAISE EXCEPTION 'dispatching branch intent requires a generation and start time';
        END IF;
    ELSIF OLD.state = 'dispatching' AND NEW.state = 'bound' THEN
        IF NEW.branch_run_id IS NULL OR NEW.dispatch_generation IS NULL
           OR NEW.dispatch_generation IS DISTINCT FROM OLD.dispatch_generation
           OR NEW.dispatch_started_at IS DISTINCT FROM OLD.dispatch_started_at
           OR NEW.bound_at IS NULL OR NEW.failure_code IS NOT NULL THEN
            RAISE EXCEPTION 'bound branch intent requires exact run and receipt times';
        END IF;
    ELSIF OLD.state = 'dispatching' AND NEW.state = 'failed' THEN
        IF NEW.branch_run_id IS NOT NULL THEN
            RAISE EXCEPTION 'failed branch intent cannot retain a bound run';
        END IF;
        IF NEW.dispatch_generation IS DISTINCT FROM OLD.dispatch_generation
           OR NEW.dispatch_started_at IS DISTINCT FROM OLD.dispatch_started_at
           OR NEW.bound_at IS NOT NULL
           OR NEW.failed_at IS NULL
           OR length(btrim(COALESCE(NEW.failure_code,'')))=0 THEN
            RAISE EXCEPTION 'failed branch intent requires a bounded failure code';
        END IF;
    ELSIF NEW.state <> OLD.state THEN
        RAISE EXCEPTION 'illegal run-fork branch execution transition: % -> %', OLD.state, NEW.state;
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER company_os_run_fork_branch_execution_intent_enforce_state_machine
BEFORE INSERT OR UPDATE ON company_os_run_fork_branch_execution_intents
FOR EACH ROW EXECUTE FUNCTION company_os_run_fork_branch_execution_intent_enforce_update();

ALTER TABLE company_os_run_fork_branch_execution_intents ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON company_os_run_fork_branch_execution_intents
    USING (company_id = app_current_company_id())
    WITH CHECK (company_id = app_current_company_id());

REVOKE ALL ON company_os_run_fork_branch_execution_intents FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON company_os_run_fork_branch_execution_intents TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON company_os_run_fork_branch_execution_intents TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON TABLE company_os_run_fork_branch_execution_intents IS
    'Crash-recoverable handoff from an append-only run-fork branch to a canonical child task/run; not a scheduler.';
