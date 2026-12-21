-- Deferrable sensor steps (bead hsm-airflow-primitives-nwy.1).
--
-- Two parts, in order:
--   1. Admit a new NON-TERMINAL run status, 'deferred', to both status check
--      constraints.
--   2. Create run_wait_conditions, the durable park record.
--
-- Why 'deferred' rather than reusing 'waiting': 'waiting' is this system's
-- TERMINAL operator-handoff status. classify_rlm_terminal returns it beside
-- 'success' and 'error', settle_rlm_worker_run routes it through terminal
-- settlement, and the worker stamps finished_at for waiting|success|error. A
-- parked run that intends to continue must never enter that path, or it would
-- be recorded as finished and could reach linked close. 'deferred' is live
-- work: nothing may stamp finished_at on it and no settlement guard may treat
-- it as terminal.

DO $agent_runs_deferred_status$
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
       'CHECK ((status = ANY (ARRAY[''running''::text, ''waiting''::text, ''deferred''::text, ''settlement_pending''::text, ''success''::text, ''error''::text, ''cancelled''::text])))' THEN
        RETURN;
    END IF;

    IF current_definition <>
       'CHECK ((status = ANY (ARRAY[''running''::text, ''waiting''::text, ''settlement_pending''::text, ''success''::text, ''error''::text, ''cancelled''::text])))' THEN
        RAISE EXCEPTION 'agent_runs_status_chk exists with an incompatible definition: %',
            current_definition;
    END IF;

    ALTER TABLE agent_runs DROP CONSTRAINT agent_runs_status_chk;
    ALTER TABLE agent_runs
        ADD CONSTRAINT agent_runs_status_chk CHECK (
            status IN (
                'running', 'waiting', 'deferred', 'settlement_pending',
                'success', 'error', 'cancelled'
            )
        );

    SELECT pg_get_constraintdef(oid, false)
    INTO current_definition
    FROM pg_constraint
    WHERE conrelid = 'public.agent_runs'::regclass
      AND conname = 'agent_runs_status_chk'
      AND contype = 'c';

    IF current_definition <>
       'CHECK ((status = ANY (ARRAY[''running''::text, ''waiting''::text, ''deferred''::text, ''settlement_pending''::text, ''success''::text, ''error''::text, ''cancelled''::text])))' THEN
        RAISE EXCEPTION 'agent_runs_status_chk deferred definition is incompatible: %',
            current_definition;
    END IF;
END
$agent_runs_deferred_status$;

DO $task_run_snapshots_deferred_status$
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
       'CHECK ((run_status = ANY (ARRAY[''idle''::text, ''running''::text, ''waiting''::text, ''deferred''::text, ''settlement_pending''::text, ''success''::text, ''error''::text])))' THEN
        RETURN;
    END IF;

    IF current_definition <>
       'CHECK ((run_status = ANY (ARRAY[''idle''::text, ''running''::text, ''waiting''::text, ''settlement_pending''::text, ''success''::text, ''error''::text])))' THEN
        RAISE EXCEPTION 'task_run_snapshots_status_chk exists with an incompatible definition: %',
            current_definition;
    END IF;

    ALTER TABLE task_run_snapshots DROP CONSTRAINT task_run_snapshots_status_chk;
    ALTER TABLE task_run_snapshots
        ADD CONSTRAINT task_run_snapshots_status_chk CHECK (
            run_status IN (
                'idle', 'running', 'waiting', 'deferred', 'settlement_pending',
                'success', 'error'
            )
        );

    SELECT pg_get_constraintdef(oid, false)
    INTO current_definition
    FROM pg_constraint
    WHERE conrelid = 'public.task_run_snapshots'::regclass
      AND conname = 'task_run_snapshots_status_chk'
      AND contype = 'c';

    IF current_definition <>
       'CHECK ((run_status = ANY (ARRAY[''idle''::text, ''running''::text, ''waiting''::text, ''deferred''::text, ''settlement_pending''::text, ''success''::text, ''error''::text])))' THEN
        RAISE EXCEPTION 'task_run_snapshots_status_chk deferred definition is incompatible: %',
            current_definition;
    END IF;
END
$task_run_snapshots_deferred_status$;

-- The durable park record. One live condition per run: a run parked twice
-- would be re-admitted twice, so the uniqueness is the anti-double-resume
-- invariant, enforced here rather than trusted to the poller.
CREATE TABLE IF NOT EXISTS run_wait_conditions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    run_id UUID NOT NULL,
    -- Snapshot of the run's event sequence at park time. The poller abandons
    -- the condition when the observed value differs, which is what makes a
    -- crash between park and resume safe: the replayed decision sees the
    -- advanced sequence and declines rather than double-admitting the run.
    run_generation BIGINT NOT NULL,
    predicate TEXT NOT NULL,
    args JSONB NOT NULL DEFAULT '{}'::jsonb,
    schedule JSONB NOT NULL DEFAULT '{}'::jsonb,
    next_evaluation_at TIMESTAMPTZ NOT NULL,
    -- Mandatory: a sensor with no deadline is a hang with extra steps.
    deadline_at TIMESTAMPTZ NOT NULL,
    evaluation_count INTEGER NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT run_wait_conditions_run_fk
        FOREIGN KEY (run_id) REFERENCES agent_runs (id) ON DELETE CASCADE,
    -- One live condition per run.
    CONSTRAINT run_wait_conditions_run_uq UNIQUE (run_id),
    -- Closed predicate set, mirroring WaitPredicateKind. An unknown predicate
    -- fails closed at the database too, not only in the registry.
    CONSTRAINT run_wait_conditions_predicate_chk CHECK (
        predicate IN (
            'task_reaches_state', 'http_probe', 'workspace_artifact',
            'human_approval'
        )
    ),
    -- Bounded arguments, mirroring MAX_PREDICATE_ARGS_BYTES. Bounded input is
    -- a precondition for bounded evaluation.
    CONSTRAINT run_wait_conditions_args_bounded_chk CHECK (
        octet_length(args::text) <= 4096
    ),
    CONSTRAINT run_wait_conditions_evaluation_count_chk CHECK (
        evaluation_count >= 0
    ),
    CONSTRAINT run_wait_conditions_deadline_after_creation_chk CHECK (
        deadline_at > created_at
    ),
    -- A reschedule may not overshoot the deadline, mirroring the clamp in the
    -- decision core. Without this the poller could sleep past the deadline and
    -- the run would hang instead of expiring.
    CONSTRAINT run_wait_conditions_next_within_deadline_chk CHECK (
        next_evaluation_at <= deadline_at
    )
);

-- The poller's only query shape: due conditions, oldest first.
CREATE INDEX IF NOT EXISTS run_wait_conditions_due_idx
    ON run_wait_conditions (next_evaluation_at);

CREATE INDEX IF NOT EXISTS run_wait_conditions_company_idx
    ON run_wait_conditions (company_id, run_id);
