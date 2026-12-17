-- Fail closed when a Company OS task linked to the external Beads ledger tries
-- to become done/closed before every exact external close is definitive.
--
-- The trigger is the database safety net. Ordinary callers should use the
-- shared Rust transaction helper, which takes the task row first and can bind
-- runtime completion to one expected run. The trigger deliberately has no
-- session/GUC bypass: exceptional completion requires durable, receipted,
-- same-transaction break-glass evidence.

-- Causal latest-close lookup, symmetric with the existing claim-admission
-- index. `ledger_sequence`, not a transaction timestamp, owns ordering.
CREATE INDEX IF NOT EXISTS idx_company_bead_outbox_close_terminal
    ON company_bead_outbox_operations (
        company_id,
        task_id,
        bead_id,
        ledger_sequence DESC
    )
    WHERE operation = 'close';

-- A locally successful linked execution is not terminal until every external
-- close settles. Keep that interval explicit on both the authoritative run and
-- its operator telemetry projection. `finished_at` remains NULL until the
-- canonical settlement transaction promotes the exact run.
ALTER TABLE agent_runs DROP CONSTRAINT agent_runs_status_chk;
ALTER TABLE agent_runs
    ADD CONSTRAINT agent_runs_status_chk CHECK (
        status IN (
            'running', 'waiting', 'settlement_pending',
            'success', 'error', 'cancelled'
        )
    ),
    ADD CONSTRAINT agent_runs_settlement_pending_chk CHECK (
        status <> 'settlement_pending'
        OR (task_id IS NOT NULL AND finished_at IS NULL)
    );

ALTER TABLE task_run_snapshots DROP CONSTRAINT task_run_snapshots_status_chk;
ALTER TABLE task_run_snapshots
    ADD CONSTRAINT task_run_snapshots_status_chk CHECK (
        run_status IN (
            'idle', 'running', 'waiting', 'settlement_pending',
            'success', 'error'
        )
    ),
    ADD CONSTRAINT task_run_snapshots_settlement_pending_chk CHECK (
        run_status <> 'settlement_pending'
        OR (run_id IS NOT NULL AND finished_at IS NULL)
    );

-- `task_id` is the authoritative tenant identity for a snapshot. Historical
-- rows could pair that task with an unrelated company because the original
-- schema only carried independent single-column foreign keys. Repair those
-- rows before installing the composite boundary used by every supported
-- telemetry path.
UPDATE task_run_snapshots snapshot
SET company_id = task.company_id
FROM tasks task
WHERE task.id = snapshot.task_id
  AND snapshot.company_id IS DISTINCT FROM task.company_id;

ALTER TABLE task_run_snapshots
    ADD CONSTRAINT task_run_snapshots_task_tenant_fk
        FOREIGN KEY (company_id, task_id)
        REFERENCES tasks(company_id, id)
        ON DELETE CASCADE;

-- The correlation writer historically omitted `origin` after the global
-- default became `external`. Only rows already FK-bound as the immutable
-- receipt of an exact authored correlation are eligible for this repair.
UPDATE governance_events receipt
SET origin = 'system'
WHERE receipt.origin = 'external'
  AND receipt.action IN ('authored_bead_link', 'authored_bead_completion')
  AND EXISTS (
      SELECT 1
      FROM bead_task_correlations correlation
      WHERE correlation.company_id = receipt.company_id
        AND correlation.receipt_id = receipt.id
        AND receipt.subject_type = 'bead'
        AND receipt.subject_id = correlation.bead_id
        AND receipt.payload ->> 'task_id' = correlation.task_id::text
        AND (
            correlation.phase = 'linked'
            OR (
                correlation.phase = 'completed'
                AND receipt.payload ->> 'run_id' = correlation.run_id::text
            )
        )
  );

-- `close_pending` is a durable hand-off to one exact successful run.  Keep
-- that run and a monotonically increasing generation on the task authority
-- row so a close prepared for run A cannot settle a later run B after the
-- task is reopened. Prefer the causally latest, receipt-backed close operation
-- when repairing historical rows; fall back to a single provable completion.
-- Refuse the migration rather than install an invalid, permanently stranded
-- close_pending row when neither proof is available.
ALTER TABLE tasks
    ADD COLUMN terminal_run_id UUID,
    ADD COLUMN terminal_generation BIGINT NOT NULL DEFAULT 0;

ALTER TABLE tasks
    ADD CONSTRAINT tasks_terminal_run_task_fk
        FOREIGN KEY (company_id, id, terminal_run_id)
        REFERENCES agent_runs(company_id, task_id, id),
    ADD CONSTRAINT tasks_close_pending_run_chk
        CHECK (state <> 'close_pending' OR terminal_run_id IS NOT NULL) NOT VALID,
    ADD CONSTRAINT tasks_terminal_generation_chk
        CHECK (terminal_generation >= 0);

WITH causal_latest AS (
    SELECT DISTINCT ON (operation.company_id, operation.task_id)
           operation.company_id,
           operation.task_id,
           operation.run_id
    FROM company_bead_outbox_operations operation
    JOIN governance_events receipt
      ON receipt.company_id = operation.company_id
     AND receipt.id = operation.receipt_id
    JOIN bead_task_correlations completion
      ON completion.company_id = operation.company_id
     AND completion.task_id = operation.task_id
     AND completion.bead_id = operation.bead_id
     AND completion.run_id = operation.run_id
     AND completion.phase = 'completed'
     AND completion.outcome = 'success'
    JOIN agent_runs run
      ON run.company_id = operation.company_id
     AND run.task_id = operation.task_id
     AND run.id = operation.run_id
     AND run.status = 'success'
     AND run.finished_at IS NOT NULL
    WHERE operation.operation = 'close'
      AND operation.run_id IS NOT NULL
      AND receipt.action = 'authored_bead_outbox_prepared'
      AND receipt.subject_type = 'bead'
      AND receipt.subject_id = operation.bead_id
      AND receipt.payload ->> 'operation' = 'close'
      AND receipt.payload ->> 'task_id' = operation.task_id::text
      AND receipt.payload ->> 'run_id' = operation.run_id::text
    ORDER BY operation.company_id, operation.task_id,
             operation.ledger_sequence DESC, operation.id DESC
)
UPDATE tasks task
SET terminal_run_id = causal_latest.run_id
FROM causal_latest
WHERE task.company_id = causal_latest.company_id
  AND task.id = causal_latest.task_id
  AND task.state = 'close_pending'
  AND task.terminal_run_id IS NULL;

WITH unambiguous AS (
    SELECT correlation.company_id,
           correlation.task_id,
           min(correlation.run_id::text)::uuid AS run_id
    FROM bead_task_correlations correlation
    JOIN agent_runs run
      ON run.company_id = correlation.company_id
     AND run.task_id = correlation.task_id
     AND run.id = correlation.run_id
    WHERE correlation.phase = 'completed'
      AND correlation.outcome = 'success'
      AND run.status = 'success'
      AND run.finished_at IS NOT NULL
    GROUP BY correlation.company_id, correlation.task_id
    HAVING count(DISTINCT correlation.run_id) = 1
)
UPDATE tasks task
SET terminal_run_id = unambiguous.run_id
FROM unambiguous
WHERE task.company_id = unambiguous.company_id
  AND task.id = unambiguous.task_id
  AND task.state = 'close_pending'
  AND task.terminal_run_id IS NULL;

DO $$
BEGIN
    IF EXISTS (
        SELECT 1
        FROM tasks
        WHERE state = 'close_pending'
          AND terminal_run_id IS NULL
    ) THEN
        RAISE EXCEPTION USING
            ERRCODE = '23514',
            MESSAGE = 'close_pending migration requires one causally provable terminal run';
    END IF;
END $$;

ALTER TABLE tasks VALIDATE CONSTRAINT tasks_close_pending_run_chk;

UPDATE agent_runs run
SET status='settlement_pending', finished_at=NULL
FROM tasks task
WHERE task.company_id=run.company_id
  AND task.id=run.task_id
  AND task.terminal_run_id=run.id
  AND task.state='close_pending'
  AND run.status='success'
  AND run.finished_at IS NOT NULL;

UPDATE task_run_snapshots snapshot
SET run_id=task.terminal_run_id,
    dispatch_generation=CASE
        WHEN snapshot.run_id=task.terminal_run_id THEN snapshot.dispatch_generation
        ELSE NULL
    END,
    run_status='settlement_pending',
    tool_calls=CASE WHEN snapshot.run_id=task.terminal_run_id THEN snapshot.tool_calls ELSE 0 END,
    log_tail=CASE WHEN snapshot.run_id=task.terminal_run_id THEN snapshot.log_tail ELSE '' END,
    finished_at=NULL,
    updated_at=now()
FROM tasks task
WHERE task.company_id=snapshot.company_id
  AND task.id=snapshot.task_id
  AND task.state='close_pending';

UPDATE agent_run_traces trace
SET outcome='settlement_pending'
FROM tasks task
WHERE task.company_id=trace.company_id
  AND task.id=trace.task_id
  AND task.terminal_run_id=trace.run_id
  AND task.state='close_pending'
  AND trace.outcome='success';

DO $$
BEGIN
    IF EXISTS (
        SELECT 1
        FROM tasks task
        LEFT JOIN agent_runs run
          ON run.company_id=task.company_id
         AND run.task_id=task.id
         AND run.id=task.terminal_run_id
        WHERE task.state='close_pending'
          AND (
              run.id IS NULL
              OR run.status <> 'settlement_pending'
              OR run.finished_at IS NOT NULL
              OR EXISTS (
                  SELECT 1
                  FROM task_run_snapshots snapshot
                  WHERE snapshot.company_id=task.company_id
                    AND snapshot.task_id=task.id
                    AND (
                        snapshot.run_id IS DISTINCT FROM task.terminal_run_id
                        OR snapshot.run_status <> 'settlement_pending'
                        OR snapshot.finished_at IS NOT NULL
                    )
              )
          )
    ) THEN
        RAISE EXCEPTION USING
            ERRCODE = '23514',
            MESSAGE = 'close_pending migration failed to stage the exact terminal run';
    END IF;
END $$;

CREATE OR REPLACE FUNCTION company_tasks_guard_terminal_context()
RETURNS trigger AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        IF NEW.terminal_generation IS DISTINCT FROM 0 THEN
            RAISE EXCEPTION USING
                ERRCODE = '23514',
                MESSAGE = 'terminal generation is trigger-owned';
        END IF;
        IF NEW.state <> 'close_pending' THEN
            IF NEW.terminal_run_id IS NOT NULL THEN
                RAISE EXCEPTION USING
                    ERRCODE = '23514',
                    MESSAGE = 'terminal run context is trigger-owned';
            END IF;
            RETURN NEW;
        END IF;
    ELSE
        IF NEW.terminal_generation IS DISTINCT FROM OLD.terminal_generation THEN
            RAISE EXCEPTION USING
                ERRCODE = '23514',
                MESSAGE = 'terminal generation is trigger-owned';
        END IF;
        IF NEW.terminal_run_id IS DISTINCT FROM OLD.terminal_run_id
           AND NOT (OLD.state IS DISTINCT FROM 'close_pending'
                    AND NEW.state = 'close_pending') THEN
            RAISE EXCEPTION USING
                ERRCODE = '23514',
                MESSAGE = 'terminal run context is trigger-owned';
        END IF;
    END IF;

    IF TG_OP = 'UPDATE'
       AND OLD.state = 'close_pending'
       AND NEW.state NOT IN ('close_pending', 'done', 'closed') THEN
        RAISE EXCEPTION USING
            ERRCODE = '23514',
            MESSAGE = 'close_pending may only leave through terminal settlement';
    END IF;

    IF NEW.state = 'close_pending' THEN
        IF NEW.terminal_run_id IS NULL OR NOT EXISTS (
            SELECT 1
            FROM agent_runs run
            WHERE run.company_id = NEW.company_id
              AND run.task_id = NEW.id
              AND run.id = NEW.terminal_run_id
              AND run.status = 'settlement_pending'
              AND run.finished_at IS NULL
        ) THEN
            RAISE EXCEPTION USING
                ERRCODE = '23514',
                MESSAGE = 'close_pending requires an exact settlement-pending run';
        END IF;
        IF EXISTS (
            SELECT 1
            FROM task_run_snapshots snapshot
            WHERE snapshot.company_id=NEW.company_id
              AND snapshot.task_id=NEW.id
        ) AND NOT EXISTS (
            SELECT 1
            FROM task_run_snapshots snapshot
            WHERE snapshot.company_id=NEW.company_id
              AND snapshot.task_id=NEW.id
              AND snapshot.run_id=NEW.terminal_run_id
              AND snapshot.run_status='settlement_pending'
              AND snapshot.finished_at IS NULL
        ) THEN
            RAISE EXCEPTION USING
                ERRCODE = '23514',
                MESSAGE = 'close_pending requires an absent or exact settlement-pending snapshot';
        END IF;
        IF TG_OP = 'INSERT'
           OR OLD.state IS DISTINCT FROM 'close_pending'
        THEN
            NEW.terminal_generation = CASE
                WHEN TG_OP = 'INSERT' THEN 1
                ELSE OLD.terminal_generation + 1
            END;
        END IF;
    ELSIF TG_OP = 'UPDATE' AND OLD.state = 'close_pending'
          AND NEW.state IN ('done', 'closed') THEN
        -- Preserve the settled run identity on terminal projection so exact
        -- worker retries can still be acknowledged without reopening work.
        NEW.terminal_run_id = OLD.terminal_run_id;
        NEW.terminal_generation = OLD.terminal_generation;
    ELSIF NEW.state NOT IN ('done', 'closed') THEN
        NEW.terminal_run_id = NULL;
    ELSIF TG_OP = 'INSERT' OR OLD.state NOT IN ('close_pending', 'done', 'closed') THEN
        -- Ordinary unlinked terminal transitions cannot smuggle in a run.
        NEW.terminal_run_id = NULL;
    END IF;
    RETURN NEW;
END $$ LANGUAGE plpgsql;

CREATE TRIGGER company_tasks_terminal_context_insert
    BEFORE INSERT ON tasks
    FOR EACH ROW EXECUTE FUNCTION company_tasks_guard_terminal_context();
CREATE TRIGGER company_tasks_terminal_context_update
    BEFORE UPDATE OF state, terminal_run_id, terminal_generation ON tasks
    FOR EACH ROW EXECUTE FUNCTION company_tasks_guard_terminal_context();

-- Governance receipts are authority evidence, not mutable application rows.
-- Preserve company-level erasure while refusing direct rewrite or deletion.
CREATE OR REPLACE FUNCTION governance_events_forbid_mutation()
RETURNS trigger AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF EXISTS (SELECT 1 FROM companies WHERE id = OLD.company_id) THEN
            RAISE EXCEPTION 'governance_events is append-only; deletion is forbidden';
        END IF;
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'governance_events is append-only';
END $$ LANGUAGE plpgsql;

CREATE TRIGGER governance_events_append_only
    BEFORE UPDATE OR DELETE ON governance_events
    FOR EACH ROW EXECUTE FUNCTION governance_events_forbid_mutation();

-- The application locks before linking, but direct/dynamic SQL must preserve
-- the same invariant: a new external authority may attach only while the task
-- is open. Exact replay never inserts and remains unaffected.
CREATE OR REPLACE FUNCTION bead_task_link_requires_open_task()
RETURNS trigger AS $$
DECLARE
    task_state TEXT;
BEGIN
    IF NEW.phase <> 'linked' THEN
        RETURN NEW;
    END IF;
    SELECT state INTO task_state
    FROM tasks
    WHERE company_id = NEW.company_id AND id = NEW.task_id
    FOR UPDATE;
    IF task_state IS DISTINCT FROM 'open' THEN
        RAISE EXCEPTION USING
            ERRCODE = '23514',
            MESSAGE = 'new Beads link requires an open task',
            DETAIL = jsonb_build_object(
                'task_id', NEW.task_id,
                'state', task_state,
                'bead_id', NEW.bead_id
            )::text;
    END IF;
    RETURN NEW;
END $$ LANGUAGE plpgsql;

CREATE TRIGGER bead_task_link_requires_open_task
    BEFORE INSERT ON bead_task_correlations
    FOR EACH ROW EXECUTE FUNCTION bead_task_link_requires_open_task();

-- Operation identity is immutable after preparation. Only the explicit
-- execution-state projection may change, and direct deletion is forbidden
-- unless it is part of company-level cascading erasure.
CREATE OR REPLACE FUNCTION company_bead_outbox_guard_identity()
RETURNS trigger AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        IF NEW.status <> 'prepared'
           OR NEW.external_observation IS NOT NULL
           OR NEW.resolution_hash IS NOT NULL THEN
            RAISE EXCEPTION
                'new company_bead_outbox operation must start prepared without resolution evidence';
        END IF;
        RETURN NEW;
    END IF;
    IF TG_OP = 'DELETE' THEN
        IF EXISTS (SELECT 1 FROM companies WHERE id = OLD.company_id) THEN
            RAISE EXCEPTION 'company_bead_outbox_operations is append-only; deletion is forbidden';
        END IF;
        RETURN OLD;
    END IF;
    IF NEW.id IS DISTINCT FROM OLD.id
       OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.bead_id IS DISTINCT FROM OLD.bead_id
       OR NEW.task_id IS DISTINCT FROM OLD.task_id
       OR NEW.run_id IS DISTINCT FROM OLD.run_id
       OR NEW.operation IS DISTINCT FROM OLD.operation
       OR NEW.idempotency_key IS DISTINCT FROM OLD.idempotency_key
       OR NEW.request_hash IS DISTINCT FROM OLD.request_hash
       OR NEW.receipt_id IS DISTINCT FROM OLD.receipt_id
       OR NEW.created_by IS DISTINCT FROM OLD.created_by
       OR NEW.created_at IS DISTINCT FROM OLD.created_at
       OR NEW.ledger_sequence IS DISTINCT FROM OLD.ledger_sequence THEN
        RAISE EXCEPTION 'company_bead_outbox operation identity is immutable';
    END IF;

    IF NEW.status = OLD.status THEN
        IF NEW.external_observation IS DISTINCT FROM OLD.external_observation
           OR NEW.resolution_hash IS DISTINCT FROM OLD.resolution_hash
           OR NEW.updated_at IS DISTINCT FROM OLD.updated_at THEN
            RAISE EXCEPTION 'company_bead_outbox operation projection is immutable without a state transition';
        END IF;
        RETURN NEW;
    END IF;

    IF NOT (
        (OLD.status = 'prepared' AND NEW.status = 'executing')
        OR (
            OLD.status = 'executing'
            AND NEW.status IN ('applied', 'reconciliation_required', 'refused')
        )
        OR (
            OLD.status = 'reconciliation_required'
            AND NEW.status IN ('applied', 'refused')
        )
    ) THEN
        RAISE EXCEPTION 'illegal company_bead_outbox operation status transition: % -> %',
            OLD.status, NEW.status;
    END IF;

    IF NEW.status = 'executing' THEN
        IF OLD.external_observation IS NOT NULL
           OR OLD.resolution_hash IS NOT NULL
           OR NEW.external_observation IS NOT NULL
           OR NEW.resolution_hash IS NOT NULL THEN
            RAISE EXCEPTION 'executing outbox operation cannot carry resolution evidence';
        END IF;
    ELSIF jsonb_typeof(NEW.external_observation) IS DISTINCT FROM 'object'
          OR NEW.resolution_hash IS NULL
          OR NEW.resolution_hash !~ '^[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'settled outbox operation requires a canonical observation and resolution hash';
    END IF;

    IF NEW.status IN ('applied', 'reconciliation_required', 'refused')
       AND NOT EXISTS (
           SELECT 1
           FROM company_bead_outbox_attempts attempt
           JOIN company_bead_outbox_attempt_results result
             ON result.attempt_id=attempt.id
           WHERE attempt.operation_id=NEW.id
             AND result.resolution_hash=NEW.resolution_hash
             AND result.detail=NEW.external_observation
             AND result.classification=NEW.external_observation ->> 'classification'
             AND result.external_status IS NOT DISTINCT FROM
                   NEW.external_observation ->> 'external_status'
             AND result.gate_evidence_digest IS NOT DISTINCT FROM
                   NEW.external_observation ->> 'gate_evidence_digest'
       ) THEN
        RAISE EXCEPTION
            'settled outbox operation requires an exact immutable execution result';
    END IF;

    -- The legal transition itself owns projection time. Callers cannot rewrite
    -- timestamps to disguise when applied/refused evidence became definitive.
    NEW.updated_at = now();
    RETURN NEW;
END $$ LANGUAGE plpgsql;

CREATE TRIGGER company_bead_outbox_identity_guard
    BEFORE INSERT OR UPDATE OR DELETE ON company_bead_outbox_operations
    FOR EACH ROW EXECUTE FUNCTION company_bead_outbox_guard_identity();

ALTER TABLE company_bead_outbox_attempt_results
    DROP CONSTRAINT company_bead_outbox_attempt_results_attempt_id_key,
    ADD CONSTRAINT uq_company_bead_outbox_attempt_resolution
        UNIQUE (attempt_id, resolution_hash);

-- Child evidence remains directly append-only, while company erasure may
-- cascade through operation -> event/attempt -> result. During that cascade
-- the company authority row is already absent; direct child/operation deletes
-- still see it and are refused.
CREATE OR REPLACE FUNCTION company_bead_outbox_events_forbid_mutation()
RETURNS trigger AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF EXISTS (
            SELECT 1
            FROM company_bead_outbox_operations operation
            JOIN companies company ON company.id = operation.company_id
            WHERE operation.id = OLD.operation_id
        ) THEN
            RAISE EXCEPTION 'company_bead_outbox_events is append-only';
        END IF;
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_bead_outbox_events is append-only';
END $$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION company_bead_outbox_attempts_forbid_mutation()
RETURNS trigger AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF EXISTS (
            SELECT 1
            FROM company_bead_outbox_operations operation
            JOIN companies company ON company.id = operation.company_id
            WHERE operation.id = OLD.operation_id
        ) THEN
            RAISE EXCEPTION 'company_bead_outbox_attempts is append-only';
        END IF;
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_bead_outbox_attempts is append-only';
END $$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION company_bead_outbox_attempt_results_forbid_mutation()
RETURNS trigger AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF EXISTS (
            SELECT 1
            FROM company_bead_outbox_attempts attempt
            JOIN company_bead_outbox_operations operation
              ON operation.id = attempt.operation_id
            JOIN companies company ON company.id = operation.company_id
            WHERE attempt.id = OLD.attempt_id
        ) THEN
            RAISE EXCEPTION 'company_bead_outbox_attempt_results is append-only';
        END IF;
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_bead_outbox_attempt_results is append-only';
END $$ LANGUAGE plpgsql;

-- One row is one explicit exceptional terminal transition. Rows never grant
-- authority by themselves: the application primitive must already have
-- resolved an authenticated owner/admin principal. `created_xid` binds the row
-- to the transaction whose task UPDATE consumes it, preventing stale evidence
-- from becoming a reusable bypass.
CREATE TABLE company_task_terminal_break_glass (
    id                      UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id              UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    task_id                 UUID NOT NULL,
    from_state              TEXT NOT NULL,
    to_state                TEXT NOT NULL,
    expected_run_id         UUID NOT NULL,
    terminal_generation     BIGINT NOT NULL,
    reason                  TEXT NOT NULL,
    actor                   TEXT NOT NULL,
    idempotency_key         TEXT NOT NULL,
    request_hash            TEXT NOT NULL,
    residual_inconsistency  JSONB NOT NULL,
    receipt_id              UUID NOT NULL,
    created_xid             XID8 NOT NULL DEFAULT pg_current_xact_id(),
    created_at              TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT uq_company_task_terminal_break_glass_company_id
        UNIQUE (company_id, id),
    CONSTRAINT company_task_terminal_break_glass_task_fk
        FOREIGN KEY (company_id, task_id) REFERENCES tasks(company_id, id),
    CONSTRAINT company_task_terminal_break_glass_receipt_fk
        FOREIGN KEY (company_id, receipt_id) REFERENCES governance_events(company_id, id),
    CONSTRAINT company_task_terminal_break_glass_run_fk
        FOREIGN KEY (company_id, task_id, expected_run_id)
        REFERENCES agent_runs(company_id, task_id, id),
    CONSTRAINT company_task_terminal_break_glass_transition_chk
        CHECK (
            from_state NOT IN ('done', 'closed')
            AND to_state IN ('done', 'closed')
        ),
    CONSTRAINT company_task_terminal_break_glass_generation_chk
        CHECK (terminal_generation >= 0),
    CONSTRAINT company_task_terminal_break_glass_reason_chk
        CHECK (btrim(reason) <> '' AND char_length(reason) <= 500),
    CONSTRAINT company_task_terminal_break_glass_actor_chk
        CHECK (btrim(actor) <> '' AND char_length(actor) <= 200),
    CONSTRAINT company_task_terminal_break_glass_idempotency_chk
        CHECK (btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 256),
    CONSTRAINT company_task_terminal_break_glass_request_hash_chk
        CHECK (request_hash ~ '^[0-9a-f]{64}$'),
    CONSTRAINT company_task_terminal_break_glass_residual_chk
        CHECK (
            jsonb_typeof(residual_inconsistency) = 'array'
            AND jsonb_array_length(residual_inconsistency) BETWEEN 1 AND 128
        )
);

CREATE UNIQUE INDEX uq_company_task_terminal_break_glass_idempotency
    ON company_task_terminal_break_glass(company_id, idempotency_key);
CREATE INDEX idx_company_task_terminal_break_glass_task
    ON company_task_terminal_break_glass(company_id, task_id, created_at DESC, id DESC);

CREATE OR REPLACE FUNCTION company_task_terminal_break_glass_forbid_mutation()
RETURNS trigger AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        -- Preserve company-level erasure while refusing direct evidence deletion.
        IF EXISTS (SELECT 1 FROM companies WHERE id = OLD.company_id) THEN
            RAISE EXCEPTION 'company_task_terminal_break_glass is append-only; deletion is forbidden';
        END IF;
        RETURN OLD;
    END IF;

    RAISE EXCEPTION 'company_task_terminal_break_glass is append-only';
END $$ LANGUAGE plpgsql;

CREATE TRIGGER company_task_terminal_break_glass_append_only
    BEFORE UPDATE OR DELETE ON company_task_terminal_break_glass
    FOR EACH ROW EXECUTE FUNCTION company_task_terminal_break_glass_forbid_mutation();

-- One canonical evidence projection is shared by the trigger and the Rust
-- transaction helper. A row is returned for every exact linked bead. No rows
-- means the task is unlinked and therefore retains the ordinary Company OS
-- completion behavior.
CREATE OR REPLACE FUNCTION company_task_terminal_settlement_evidence(
    p_company_id UUID,
    p_task_id UUID,
    p_expected_run_id UUID DEFAULT NULL
)
RETURNS TABLE (
    bead_id TEXT,
    close_operation_id UUID,
    close_run_id UUID,
    ledger_sequence BIGINT,
    operation_status TEXT,
    observation_classification TEXT,
    external_status TEXT,
    gate_evidence_digest TEXT,
    settlement_event_kind TEXT,
    exact_operation_receipt BOOLEAN,
    exact_completion BOOLEAN,
    violation TEXT
)
LANGUAGE sql
STABLE
AS $$
    WITH task_context AS (
        SELECT task.state AS task_state,
               task.terminal_run_id,
               task.terminal_generation
        FROM tasks task
        WHERE task.company_id = p_company_id
          AND task.id = p_task_id
    ),
    exact_links AS (
        SELECT correlation.bead_id
        FROM bead_task_correlations correlation
        WHERE correlation.company_id = p_company_id
          AND correlation.task_id = p_task_id
          AND correlation.phase = 'linked'
    ),
    latest_close AS (
        SELECT link.bead_id,
               operation.id AS close_operation_id,
               operation.run_id AS close_run_id,
               operation.receipt_id,
               operation.ledger_sequence,
               operation.status AS operation_status,
               operation.external_observation ->> 'classification'
                   AS observation_classification,
               operation.external_observation ->> 'external_status'
                   AS external_status,
               operation.external_observation ->> 'gate_evidence_digest'
                   AS gate_evidence_digest,
               task_context.task_state,
               task_context.terminal_run_id,
               task_context.terminal_generation,
               receipt.payload ->> 'task_terminal_generation'
                   AS receipt_terminal_generation
        FROM exact_links link
        CROSS JOIN task_context
        LEFT JOIN LATERAL (
            SELECT candidate.*
            FROM company_bead_outbox_operations candidate
            WHERE candidate.company_id = p_company_id
              AND candidate.task_id = p_task_id
              AND candidate.bead_id = link.bead_id
              AND candidate.operation = 'close'
            ORDER BY candidate.ledger_sequence DESC
            LIMIT 1
        ) operation ON TRUE
        LEFT JOIN governance_events receipt
          ON receipt.company_id = p_company_id
         AND receipt.id = operation.receipt_id
    ),
    evaluated AS (
        SELECT latest.*,
               settlement.kind AS settlement_event_kind,
               EXISTS (
                   SELECT 1
                   FROM company_bead_outbox_operations exact_operation
                   JOIN governance_events receipt
                     ON receipt.company_id = exact_operation.company_id
                    AND receipt.id = exact_operation.receipt_id
                   WHERE exact_operation.id = latest.close_operation_id
                     AND receipt.origin = 'system'
                     AND receipt.action = 'authored_bead_outbox_prepared'
                     AND receipt.subject_type = 'bead'
                     AND receipt.subject_id = latest.bead_id
                     AND receipt.payload ->> 'operation' = 'close'
                     AND receipt.payload ->> 'task_id' = p_task_id::text
                     AND receipt.payload ->> 'run_id' = latest.close_run_id::text
               ) AS exact_operation_receipt,
               EXISTS (
                   SELECT 1
                   FROM bead_task_correlations completion
                   JOIN governance_events receipt
                     ON receipt.company_id = completion.company_id
                    AND receipt.id = completion.receipt_id
                   WHERE completion.company_id = p_company_id
                     AND completion.task_id = p_task_id
                     AND completion.bead_id = latest.bead_id
                     AND completion.run_id = latest.close_run_id
                     AND completion.phase = 'completed'
                     AND completion.outcome = 'success'
                     AND receipt.origin = 'system'
                     AND receipt.action = 'authored_bead_completion'
                     AND receipt.subject_type = 'bead'
                     AND receipt.subject_id = latest.bead_id
                     AND receipt.payload ->> 'task_id' = p_task_id::text
                     AND receipt.payload ->> 'run_id' = latest.close_run_id::text
                     AND receipt.payload ->> 'outcome' = 'success'
               ) AS exact_completion,
               EXISTS (
                   SELECT 1
                   FROM company_bead_outbox_attempts attempt
                   JOIN company_bead_outbox_attempt_results result
                     ON result.attempt_id=attempt.id
                   WHERE attempt.operation_id=latest.close_operation_id
                     AND result.resolution_hash=(
                         SELECT operation.resolution_hash
                         FROM company_bead_outbox_operations operation
                         WHERE operation.id=latest.close_operation_id
                     )
                     AND result.detail=(
                         SELECT operation.external_observation
                         FROM company_bead_outbox_operations operation
                         WHERE operation.id=latest.close_operation_id
                     )
               ) AS exact_attempt_result
        FROM latest_close latest
        LEFT JOIN LATERAL (
            SELECT event.kind
            FROM company_bead_outbox_events event
            WHERE event.operation_id = latest.close_operation_id
              AND event.kind IN ('applied', 'reconciled_applied')
            ORDER BY event.sequence DESC
            LIMIT 1
        ) settlement ON TRUE
    )
    SELECT evaluated.bead_id,
           evaluated.close_operation_id,
           evaluated.close_run_id,
           evaluated.ledger_sequence,
           evaluated.operation_status,
           evaluated.observation_classification,
           evaluated.external_status,
           evaluated.gate_evidence_digest,
           evaluated.settlement_event_kind,
           evaluated.exact_operation_receipt,
           evaluated.exact_completion,
           CASE
               WHEN evaluated.close_operation_id IS NULL
                   THEN 'external_close_missing'
               WHEN evaluated.task_state NOT IN ('close_pending', 'done', 'closed')
                   THEN 'external_close_task_not_pending'
               WHEN evaluated.close_run_id IS DISTINCT FROM evaluated.terminal_run_id
                   THEN 'external_close_stale_run'
               WHEN evaluated.receipt_terminal_generation IS DISTINCT FROM
                    evaluated.terminal_generation::text
                   THEN 'external_close_stale_generation'
               WHEN NOT evaluated.exact_operation_receipt
                   THEN 'external_close_preparation_receipt_invalid'
               WHEN NOT evaluated.exact_attempt_result
                   THEN 'external_close_attempt_result_invalid'
               WHEN evaluated.operation_status IS DISTINCT FROM 'applied'
                   THEN 'external_close_not_applied'
               WHEN evaluated.observation_classification IS NULL
                 OR evaluated.observation_classification NOT IN ('applied', 'lost_success')
                   THEN 'external_close_observation_invalid'
               WHEN evaluated.external_status IS DISTINCT FROM 'closed'
                   THEN 'external_close_not_closed'
               WHEN evaluated.gate_evidence_digest IS NULL
                 OR evaluated.gate_evidence_digest !~ '^[0-9a-f]{64}$'
                   THEN 'external_close_gate_evidence_missing'
               WHEN evaluated.settlement_event_kind IS NULL
                   THEN 'external_close_settlement_event_missing'
               WHEN p_expected_run_id IS NOT NULL
                 AND evaluated.close_run_id IS DISTINCT FROM p_expected_run_id
                   THEN 'external_close_wrong_run'
               WHEN NOT evaluated.exact_completion
                   THEN 'external_close_completion_missing'
               ELSE NULL
           END AS violation
    FROM evaluated
    ORDER BY evaluated.bead_id;
$$;

CREATE OR REPLACE FUNCTION company_tasks_require_terminal_settlement()
RETURNS trigger AS $$
DECLARE
    first_violation JSONB;
BEGIN
    IF OLD.state IN ('done', 'closed')
       OR NEW.state NOT IN ('done', 'closed') THEN
        RETURN NEW;
    END IF;

    SELECT jsonb_build_object(
               'bead_id', evidence.bead_id,
               'violation', evidence.violation,
               'close_operation_id', evidence.close_operation_id,
               'close_run_id', evidence.close_run_id,
               'ledger_sequence', evidence.ledger_sequence
           )
      INTO first_violation
      FROM company_task_terminal_settlement_evidence(
               NEW.company_id,
               NEW.id,
               NULL
           ) evidence
     WHERE evidence.violation IS NOT NULL
     ORDER BY evidence.bead_id
     LIMIT 1;

    -- No linked bead, or every latest exact close is definitive.
    IF first_violation IS NULL THEN
        RETURN NEW;
    END IF;

    -- Exceptional authority is a durable row plus a matching authored receipt
    -- created in this exact transaction. Nothing stored in session context can
    -- bypass the ordinary settlement predicate.
    IF EXISTS (
        SELECT 1
        FROM company_task_terminal_break_glass break_glass
        JOIN governance_events receipt
          ON receipt.company_id = break_glass.company_id
         AND receipt.id = break_glass.receipt_id
        WHERE break_glass.company_id = NEW.company_id
          AND break_glass.task_id = NEW.id
          AND break_glass.from_state = OLD.state
          AND break_glass.to_state = NEW.state
          AND break_glass.created_xid = pg_current_xact_id()
          AND receipt.action = 'authored_linked_terminal_break_glass'
          AND receipt.origin = 'system'
          AND receipt.actor = break_glass.actor
          AND receipt.subject_type = 'task'
          AND receipt.subject_id = NEW.id::text
          AND receipt.severity = 'warn'
          AND receipt.payload ->> 'schema' = 'company_os.linked_terminal_break_glass.v1'
          AND receipt.payload ->> 'task_id' = NEW.id::text
          AND receipt.payload ->> 'from_state' = OLD.state
          AND receipt.payload ->> 'to_state' = NEW.state
          AND receipt.payload ->> 'expected_run_id'
                IS NOT DISTINCT FROM break_glass.expected_run_id::text
          AND receipt.payload ->> 'terminal_generation'
                = break_glass.terminal_generation::text
          AND receipt.payload ->> 'reason' = break_glass.reason
          AND receipt.payload ->> 'request_hash' = break_glass.request_hash
          AND receipt.payload -> 'residual_inconsistency'
                = break_glass.residual_inconsistency
    ) THEN
        RETURN NEW;
    END IF;

    RAISE EXCEPTION USING
        ERRCODE = '23514',
        MESSAGE = 'linked task terminal settlement refused',
        DETAIL = first_violation::text,
        HINT = 'settle every causally latest exact Beads close, or use the explicit receipted break-glass operation';
END $$ LANGUAGE plpgsql;

-- A close intent is valid only for the explicit post-run/pre-terminal state.
-- This prevents a new close from being born after terminalization (which would
-- otherwise become the causally latest row and retroactively stale the proof)
-- and prevents an old successful run from closing a reopened task.
CREATE OR REPLACE FUNCTION company_bead_close_requires_pending_task()
RETURNS trigger AS $$
DECLARE
    task_state TEXT;
    terminal_run_id UUID;
    terminal_generation BIGINT;
BEGIN
    IF NEW.operation <> 'close' THEN
        RETURN NEW;
    END IF;

    SELECT state, tasks.terminal_run_id, tasks.terminal_generation
      INTO task_state, terminal_run_id, terminal_generation
    FROM tasks
    WHERE company_id = NEW.company_id AND id = NEW.task_id
    FOR UPDATE;

    IF task_state IS DISTINCT FROM 'close_pending' THEN
        RAISE EXCEPTION USING
            ERRCODE = '23514',
            MESSAGE = 'Beads close preparation requires close_pending task state',
            DETAIL = jsonb_build_object(
                'task_id', NEW.task_id,
                'state', task_state,
                'run_id', NEW.run_id
            )::text;
    END IF;
    IF NEW.run_id IS DISTINCT FROM terminal_run_id THEN
        RAISE EXCEPTION USING
            ERRCODE = '23514',
            MESSAGE = 'Beads close preparation run is stale',
            DETAIL = jsonb_build_object(
                'task_id', NEW.task_id,
                'expected_run_id', terminal_run_id,
                'operation_run_id', NEW.run_id
            )::text;
    END IF;
    IF NOT EXISTS (
        SELECT 1
        FROM governance_events receipt
        WHERE receipt.company_id = NEW.company_id
          AND receipt.id = NEW.receipt_id
          AND receipt.payload ->> 'task_terminal_generation'
                = terminal_generation::text
    ) THEN
        RAISE EXCEPTION USING
            ERRCODE = '23514',
            MESSAGE = 'Beads close preparation generation is stale',
            DETAIL = jsonb_build_object(
                'task_id', NEW.task_id,
                'terminal_generation', terminal_generation
            )::text;
    END IF;
    RETURN NEW;
END $$ LANGUAGE plpgsql;

CREATE TRIGGER company_bead_close_requires_pending_task
    BEFORE INSERT ON company_bead_outbox_operations
    FOR EACH ROW EXECUTE FUNCTION company_bead_close_requires_pending_task();

CREATE TRIGGER tasks_require_terminal_settlement
    BEFORE UPDATE OF state ON tasks
    FOR EACH ROW EXECUTE FUNCTION company_tasks_require_terminal_settlement();

-- Publish the exact local result only as part of the terminal task statement.
-- Because this is an AFTER trigger, the run publication can verify the task's
-- final state without introducing a run->task lock inversion. Any later error
-- in the settlement transaction rolls all projections back together.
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

    -- Pending native traces are durable but invisible to public trace and
    -- learning queries. Publish them with the exact run in this transaction.
    UPDATE agent_run_traces
    SET outcome='success'
    WHERE company_id=NEW.company_id
      AND task_id=NEW.id
      AND run_id=OLD.terminal_run_id
      AND outcome='settlement_pending';

    RETURN NEW;
END $$ LANGUAGE plpgsql;

CREATE TRIGGER tasks_promote_terminal_run
    AFTER UPDATE OF state ON tasks
    FOR EACH ROW EXECUTE FUNCTION company_tasks_promote_terminal_run();
