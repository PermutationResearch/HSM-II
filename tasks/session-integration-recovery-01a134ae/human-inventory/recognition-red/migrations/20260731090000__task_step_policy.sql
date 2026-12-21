-- Declarative per-step trigger rule and retry policy (bead
-- hsm-airflow-primitives-nwy.5).
--
-- Policy is DATA on the step, not behaviour spread across call sites. The
-- column is additive and defaults to an empty document, which decodes to
-- `StepPolicy::default()` — trigger_rule = all_done, the gate Company OS
-- already enforces via FRONTIER_DEPENDENCY_GATE_SQL. Every existing row and
-- every writer that never sets it therefore keeps today's behaviour exactly;
-- a stricter rule has to be opted into per task.
--
-- NOT NULL with a default rather than nullable: "no policy" and "the default
-- policy" are the same thing here, and collapsing them removes a NULL branch
-- from every reader.
ALTER TABLE tasks
    ADD COLUMN IF NOT EXISTS step_policy JSONB NOT NULL DEFAULT '{}'::jsonb;

-- The decision core refuses oversized/hostile documents, but the database is
-- the last line: a policy blob is small structured data, never a payload.
ALTER TABLE tasks
    DROP CONSTRAINT IF EXISTS tasks_step_policy_is_object;
ALTER TABLE tasks
    ADD CONSTRAINT tasks_step_policy_is_object
    CHECK (jsonb_typeof(step_policy) = 'object' AND pg_column_size(step_policy) <= 4096);

COMMENT ON COLUMN tasks.step_policy IS
    'Declarative step policy (hsm-airflow-primitives-nwy.5): {"trigger_rule":...,"retry":{...}}. '
    'Empty object = defaults = today''s all_done gate.';
