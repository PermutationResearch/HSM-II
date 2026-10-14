-- Durable, transactionally published trace-derivation work.
--
-- A trace captures the derivation policy in force when it is written.  The
-- publication trigger only makes that immutable input eligible for replay;
-- the worker owns all projections and completes the job atomically with them.

ALTER TABLE agent_run_traces
    ADD COLUMN IF NOT EXISTS skill_snapshot_body_excerpt TEXT,
    ADD COLUMN IF NOT EXISTS derivation_schema TEXT NOT NULL
        DEFAULT 'hsm.trace_derivations.v1',
    ADD COLUMN IF NOT EXISTS derivation_policy JSONB NOT NULL DEFAULT '{}';

ALTER TABLE agent_run_traces
    ADD CONSTRAINT agent_run_traces_skill_excerpt_bounded_chk CHECK (
        skill_snapshot_body_excerpt IS NULL
        OR char_length(skill_snapshot_body_excerpt) <= 4096
    ),
    ADD CONSTRAINT agent_run_traces_derivation_schema_bounded_chk CHECK (
        char_length(derivation_schema) BETWEEN 1 AND 128
    ),
    ADD CONSTRAINT agent_run_traces_derivation_policy_object_chk CHECK (
        jsonb_typeof(derivation_policy) = 'object'
        AND pg_column_size(derivation_policy) <= 16384
    );

COMMENT ON COLUMN agent_run_traces.skill_snapshot_body_excerpt IS
    'Bounded skill body excerpt captured with the trace for deterministic delayed trace2skill derivation.';
COMMENT ON COLUMN agent_run_traces.derivation_schema IS
    'Versioned schema interpreted by the durable trace-derivation reconciler.';
COMMENT ON COLUMN agent_run_traces.derivation_policy IS
    'Feature-policy snapshot captured when the trace is written; delayed derivation never consults current flags.';

-- The composite identity is the referenced tenant boundary for derivation
-- jobs.  The existing UUID primary key remains the public trace identity.
CREATE UNIQUE INDEX uq_agent_run_traces_company_id
    ON agent_run_traces(company_id, id);

-- Context-map proposals may carry pointers to the prior and promoted shared
-- memory rows. Bind those pointers to the proposal tenant at the database
-- boundary; UUID identity alone is not an authorization boundary.
CREATE UNIQUE INDEX uq_company_memory_entries_company_id
    ON company_memory_entries(company_id, id);

ALTER TABLE context_map_proposals
    DROP CONSTRAINT context_map_proposals_promoted_memory_id_fkey,
    DROP CONSTRAINT context_map_proposals_superseded_memory_id_fkey,
    ADD CONSTRAINT context_map_proposals_promoted_memory_company_fk
        FOREIGN KEY (company_id, promoted_memory_id)
        REFERENCES company_memory_entries(company_id, id)
        ON DELETE SET NULL (promoted_memory_id),
    ADD CONSTRAINT context_map_proposals_superseded_memory_company_fk
        FOREIGN KEY (company_id, superseded_memory_id)
        REFERENCES company_memory_entries(company_id, id)
        ON DELETE SET NULL (superseded_memory_id);

CREATE TABLE company_trace_derivation_jobs (
    company_id     UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    trace_id       UUID NOT NULL,
    status         TEXT NOT NULL DEFAULT 'pending',
    attempt_count  INTEGER NOT NULL DEFAULT 0,
    available_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_error     TEXT,
    result         JSONB NOT NULL DEFAULT '{}',
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    completed_at   TIMESTAMPTZ,
    PRIMARY KEY (company_id, trace_id),
    CONSTRAINT company_trace_derivation_jobs_trace_fk
        FOREIGN KEY (company_id, trace_id)
        REFERENCES agent_run_traces(company_id, id)
        ON DELETE CASCADE,
    CONSTRAINT company_trace_derivation_jobs_status_chk CHECK (
        status IN ('pending', 'completed')
    ),
    CONSTRAINT company_trace_derivation_jobs_attempt_count_chk CHECK (
        attempt_count >= 0
    ),
    CONSTRAINT company_trace_derivation_jobs_last_error_bounded_chk CHECK (
        last_error IS NULL OR char_length(last_error) <= 4096
    ),
    CONSTRAINT company_trace_derivation_jobs_result_object_chk CHECK (
        jsonb_typeof(result) = 'object' AND pg_column_size(result) <= 16384
    ),
    CONSTRAINT company_trace_derivation_jobs_completion_chk CHECK (
        (status = 'pending' AND completed_at IS NULL)
        OR (status = 'completed' AND completed_at IS NOT NULL)
    )
);

CREATE INDEX idx_company_trace_derivation_jobs_pending
    ON company_trace_derivation_jobs(available_at, created_at, company_id, trace_id)
    WHERE status = 'pending';

COMMENT ON TABLE company_trace_derivation_jobs IS
    'Durable, tenant-bound queue for idempotent projections derived from newly published traces.';

CREATE OR REPLACE FUNCTION company_enqueue_published_trace_derivations()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
DECLARE
    first_publication BOOLEAN := false;
BEGIN
    IF NEW.outcome = 'settlement_pending' THEN
        RETURN NEW;
    END IF;

    IF TG_OP = 'INSERT' THEN
        first_publication := true;
    ELSIF OLD.outcome = 'settlement_pending' THEN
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

CREATE TRIGGER agent_run_traces_enqueue_derivations
AFTER INSERT OR UPDATE OF outcome ON agent_run_traces
FOR EACH ROW
EXECUTE FUNCTION company_enqueue_published_trace_derivations();

-- A re-run projection must only settle the proposal that expected this exact
-- run.  The legacy task-only pointer remains for compatibility and display.
ALTER TABLE trace_skill_promotions
    ADD COLUMN IF NOT EXISTS re_run_expected_run_id UUID
        REFERENCES agent_runs(id) ON DELETE SET NULL;

-- Preserve only historical rerun claims whose trace proves the exact
-- company/task/run binding. A task-only success is not verification evidence;
-- clear it so the proposal must perform a new governed rerun.
UPDATE trace_skill_promotions promotion
SET re_run_expected_run_id = trace.run_id
FROM agent_run_traces trace
JOIN agent_runs run
  ON run.company_id = trace.company_id
 AND run.task_id = trace.task_id
 AND run.id = trace.run_id
WHERE promotion.company_id = trace.company_id
  AND promotion.re_run_task_id = trace.task_id
  AND promotion.re_run_trace_id = trace.id
  AND trace.run_id IS NOT NULL
  AND promotion.re_run_expected_run_id IS NULL;

UPDATE trace_skill_promotions
SET re_run_trace_id = NULL,
    re_run_outcome = NULL,
    re_run_at = NULL
WHERE re_run_outcome = 'success'
  AND re_run_expected_run_id IS NULL;

ALTER TABLE trace_skill_promotions
    ADD CONSTRAINT trace_skill_promotions_expected_run_task_fk
        FOREIGN KEY (company_id, re_run_task_id, re_run_expected_run_id)
        REFERENCES agent_runs(company_id, task_id, id),
    ADD CONSTRAINT trace_skill_promotions_success_exact_run_chk CHECK (
        re_run_outcome IS DISTINCT FROM 'success'
        OR (
            re_run_task_id IS NOT NULL
            AND re_run_trace_id IS NOT NULL
            AND re_run_expected_run_id IS NOT NULL
        )
    );

-- The legacy task/trace/run pointers intentionally use ON DELETE SET NULL so
-- ordinary task deletion and company cascades remain supported. Retire the
-- whole verification tuple before any one referenced identity is nulled; a
-- surviving `success` label without its exact evidence would be misleading
-- and would violate the exact-run check above.
CREATE OR REPLACE FUNCTION company_retire_deleted_trace_rerun_evidence()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
BEGIN
    IF OLD.re_run_outcome = 'success'
       AND (
           NEW.re_run_task_id IS NULL
           OR NEW.re_run_trace_id IS NULL
           OR NEW.re_run_expected_run_id IS NULL
       ) THEN
        NEW.re_run_task_id = NULL;
        NEW.re_run_trace_id = NULL;
        NEW.re_run_expected_run_id = NULL;
        NEW.re_run_outcome = NULL;
        NEW.re_run_at = NULL;
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER trace_skill_promotions_retire_deleted_rerun_evidence
BEFORE UPDATE OF re_run_task_id, re_run_trace_id, re_run_expected_run_id
ON trace_skill_promotions
FOR EACH ROW
EXECUTE FUNCTION company_retire_deleted_trace_rerun_evidence();

-- Fail the migration rather than silently choosing among historical
-- duplicates in the two system-governed proposal lanes.
DO $$
BEGIN
    IF EXISTS (
        SELECT 1
        FROM trace_skill_promotions
        WHERE proposed_by IN ('trace2skill_auto', 'trace2skill_reflex')
        GROUP BY company_id, trace_id
        HAVING count(*) > 1
    ) THEN
        RAISE EXCEPTION
            'duplicate governed trace-skill proposals exist for (company_id, trace_id)';
    END IF;

    IF EXISTS (
        SELECT 1
        FROM context_map_proposals
        WHERE proposed_by = 'peek_trace'
        GROUP BY company_id, trace_id
        HAVING count(*) > 1
    ) THEN
        RAISE EXCEPTION
            'duplicate governed context-map proposals exist for (company_id, trace_id)';
    END IF;
END;
$$;

CREATE UNIQUE INDEX uq_trace_skill_promotions_governed_trace
    ON trace_skill_promotions(company_id, trace_id)
    WHERE proposed_by IN ('trace2skill_auto', 'trace2skill_reflex');

CREATE UNIQUE INDEX uq_context_map_proposals_peek_trace
    ON context_map_proposals(company_id, trace_id)
    WHERE proposed_by = 'peek_trace';
