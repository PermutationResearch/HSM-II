-- Governed subagent spawn ledger (bead hsm-subagent-spawn-ledger-k4cn,
-- slice 1 of hsm-governed-subagent-delegation-5pp6).
--
-- A parent agent run delegates one focused unit of work to one child agent
-- run under a fixed role (scout/researcher/reviewer/oracle/worker).  This
-- ledger owns the durable parent->child lineage, the role the child was
-- spawned under, and the spawn-tree bounds (root run + depth stamped at
-- spawn time) that make cumulative per-tree budgets enforceable with a flat
-- indexed query instead of a recursive walk.
--
-- Like the run-fork execution intent ledger this is an intent/recovery
-- ledger, not a second scheduler: child tasks are ordinary Company OS tasks
-- and child runs are admitted by the existing worker runtime before they are
-- bound here.  Rows are append-only history — a spawn that fails is marked
-- 'failed', never deleted.

CREATE TABLE company_os_subagent_spawns (
    id                    UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id            UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    parent_run_id         UUID NOT NULL,
    parent_task_id        UUID NOT NULL,
    -- The run-tree root this spawn belongs to.  Equal to parent_run_id for a
    -- first-level spawn; inherited from the parent's own spawn row otherwise.
    root_run_id           UUID NOT NULL,
    spawn_depth           INTEGER NOT NULL CHECK (spawn_depth >= 1),
    role                  TEXT NOT NULL
        CHECK (role IN ('scout', 'researcher', 'reviewer', 'oracle', 'worker')),
    directive             TEXT NOT NULL
        CHECK (length(btrim(directive)) BETWEEN 1 AND 8192),
    -- Response-loss-safe idempotency key (mirrors the run-fork successor
    -- preparation key discipline).
    spawn_key             TEXT NOT NULL CHECK (spawn_key ~ '^sha256:[0-9a-f]{64}$'),
    actor                 TEXT NOT NULL CHECK (length(btrim(actor)) BETWEEN 1 AND 256),
    child_task_id         UUID NOT NULL,
    child_run_id          UUID,
    dispatch_generation   UUID,
    state                 TEXT NOT NULL DEFAULT 'prepared'
        CHECK (state IN ('prepared', 'dispatching', 'bound', 'failed', 'terminal')),
    failure_code          TEXT,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    dispatch_started_at   TIMESTAMPTZ,
    bound_at              TIMESTAMPTZ,
    failed_at             TIMESTAMPTZ,
    settled_at            TIMESTAMPTZ,
    CONSTRAINT company_os_subagent_spawns_key_uq
        UNIQUE (company_id, spawn_key),
    CONSTRAINT company_os_subagent_spawns_child_task_uq
        UNIQUE (company_id, child_task_id),
    CONSTRAINT company_os_subagent_spawns_parent_task_fk
        FOREIGN KEY (company_id, parent_task_id)
        REFERENCES tasks(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_os_subagent_spawns_child_task_fk
        FOREIGN KEY (company_id, child_task_id)
        REFERENCES tasks(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_os_subagent_spawns_parent_run_fk
        FOREIGN KEY (company_id, parent_run_id)
        REFERENCES agent_runs_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_os_subagent_spawns_root_run_fk
        FOREIGN KEY (company_id, root_run_id)
        REFERENCES agent_runs_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_os_subagent_spawns_child_run_fk
        FOREIGN KEY (company_id, child_run_id)
        REFERENCES agent_runs_stored(company_id, id) ON DELETE RESTRICT,
    -- A first-level spawn's root IS its parent; a deeper spawn's is not.
    CONSTRAINT company_os_subagent_spawns_root_shape_chk
        CHECK ((spawn_depth = 1) = (root_run_id = parent_run_id)),
    CONSTRAINT company_os_subagent_spawns_state_shape_chk CHECK (
        (state = 'prepared' AND dispatch_generation IS NULL
            AND dispatch_started_at IS NULL AND child_run_id IS NULL
            AND bound_at IS NULL AND failed_at IS NULL AND failure_code IS NULL
            AND settled_at IS NULL)
        OR (state = 'dispatching' AND dispatch_generation IS NOT NULL
            AND dispatch_started_at IS NOT NULL AND child_run_id IS NULL
            AND bound_at IS NULL AND failed_at IS NULL AND failure_code IS NULL
            AND settled_at IS NULL)
        OR (state = 'bound' AND dispatch_generation IS NOT NULL
            AND dispatch_started_at IS NOT NULL AND child_run_id IS NOT NULL
            AND bound_at IS NOT NULL AND failed_at IS NULL AND failure_code IS NULL
            AND settled_at IS NULL)
        OR (state = 'failed' AND dispatch_generation IS NOT NULL
            AND dispatch_started_at IS NOT NULL AND child_run_id IS NULL
            AND bound_at IS NULL AND failed_at IS NOT NULL AND failure_code IS NOT NULL
            AND settled_at IS NULL)
        OR (state = 'terminal' AND dispatch_generation IS NOT NULL
            AND dispatch_started_at IS NOT NULL AND child_run_id IS NOT NULL
            AND bound_at IS NOT NULL AND failed_at IS NULL AND failure_code IS NULL
            AND settled_at IS NOT NULL)
    )
);

CREATE INDEX idx_subagent_spawns_parent
    ON company_os_subagent_spawns (company_id, parent_run_id);
-- The per-tree budget query: count spawns under one root.
CREATE INDEX idx_subagent_spawns_root
    ON company_os_subagent_spawns (company_id, root_run_id);
-- One ledger row per child run, so depth/root resolution from a child run is
-- unambiguous.
CREATE UNIQUE INDEX uq_subagent_spawns_child_run
    ON company_os_subagent_spawns (company_id, child_run_id)
    WHERE child_run_id IS NOT NULL;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON company_os_subagent_spawns TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON company_os_subagent_spawns TO hsm_company_readonly;
    END IF;
END $$;
