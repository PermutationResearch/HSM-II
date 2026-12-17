-- Bind new advisory selections to immutable agent identity. Historical rows
-- remain NULL: the current name and creation timestamp cannot prove which
-- agent owned a display name when an old decision was recorded, so guessing a
-- backfill would reintroduce name-reuse impersonation.
ALTER TABLE company_flywheel_selection_decisions
    ADD COLUMN company_agent_id UUID,
    ADD COLUMN requested_agent_ref TEXT;

-- `company_agent_id` is an immutable historical identity snapshot, not a live
-- ownership relation. Deliberately omit an ON DELETE foreign key: deleting or
-- retiring an agent must not rewrite append-only decision evidence. Guided
-- claim validation still requires this UUID to equal an active authenticated
-- company-agent principal in the same tenant.
CREATE OR REPLACE FUNCTION company_flywheel_selection_decisions_validate_agent_identity()
RETURNS trigger AS $$
BEGIN
    IF NEW.company_agent_id IS NOT NULL THEN
        PERFORM 1 FROM company_agents agent
        WHERE agent.company_id=NEW.company_id
          AND agent.id=NEW.company_agent_id
          AND agent.name=NEW.agent_ref
          AND agent.status='active'
        FOR SHARE;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'selection decision agent identity is not an exact active tenant agent'
                USING ERRCODE='23503';
        END IF;
    END IF;
    RETURN NEW;
END $$ LANGUAGE plpgsql;

CREATE TRIGGER company_flywheel_selection_decisions_agent_identity
BEFORE INSERT ON company_flywheel_selection_decisions
FOR EACH ROW EXECUTE FUNCTION company_flywheel_selection_decisions_validate_agent_identity();

CREATE INDEX idx_company_flywheel_selection_decisions_agent
    ON company_flywheel_selection_decisions(company_id,company_agent_id,created_at DESC)
    WHERE company_agent_id IS NOT NULL;

-- New canonical running authorities are serialized on their exact tenant task
-- before inspecting AgentRuns. This is a forward-only backstop: existing
-- duplicate evidence remains untouched, and either member can still transition
-- away from `running`. Bead hsm-8ju owns governed historical reconciliation and
-- creation of the eventual partial unique index once the old duplicates are
-- resolved without silently selecting a winner.
CREATE OR REPLACE FUNCTION agent_runs_validate_single_canonical_running_task()
RETURNS trigger AS $$
DECLARE
    target_task_id tasks.id%TYPE;
    new_authority TEXT;
    old_authority TEXT;
BEGIN
    new_authority := COALESCE(NEW.meta->>'task_lifecycle_authority','canonical');

    -- UPDATE has already locked the AgentRun tuple before this row trigger can
    -- lock its task. Do not invert the canonical task -> run order for ordinary
    -- evidence/status metadata updates that leave the authority identity
    -- unchanged. Historical unknown systems receive the same safe no-op path
    -- because this migration has no evidence to reclassify their semantics.
    IF TG_OP='UPDATE' THEN
        old_authority := COALESCE(OLD.meta->>'task_lifecycle_authority','canonical');
        IF OLD.company_id IS NOT DISTINCT FROM NEW.company_id
           AND OLD.task_id IS NOT DISTINCT FROM NEW.task_id
           AND OLD.status IS NOT DISTINCT FROM NEW.status
           AND OLD.external_system IS NOT DISTINCT FROM NEW.external_system
           AND old_authority IS NOT DISTINCT FROM new_authority
        THEN
            RETURN NEW;
        END IF;
    END IF;

    IF NEW.status='running'
       AND NEW.task_id IS NOT NULL
       AND new_authority <> 'none'
    THEN
        -- The current canonical registry is deliberately closed. Live storage
        -- contains historical task-bound worker/chat rows whose missing
        -- authority metadata cannot be guessed here; new systems must either
        -- join the governed registry or explicitly declare themselves
        -- observational.
        IF NEW.external_system IS NULL
           OR NEW.external_system NOT IN ('hsm','hsm_auto','external_adapter')
        THEN
            RAISE EXCEPTION 'unregistered task-bound running AgentRun system % cannot acquire implicit lifecycle authority',
                COALESCE(NEW.external_system,'<null>')
                USING ERRCODE='23514',
                      HINT='Register the execution lane or set meta.task_lifecycle_authority to none for an observational row.';
        END IF;

        -- This must be the first database lock in the trigger. The task row is
        -- the common serialization point for INSERT and authority-identity
        -- transitions targeting the same company/task pair. Same-identity
        -- UPDATEs returned above because their row lock necessarily came first.
        SELECT task.id
        INTO target_task_id
        FROM tasks task
        WHERE task.company_id=NEW.company_id
          AND task.id=NEW.task_id
        FOR UPDATE;

        IF target_task_id IS NULL THEN
            RAISE EXCEPTION 'canonical running AgentRun targets missing tenant task %/%',
                NEW.company_id, NEW.task_id
                USING ERRCODE='23503',
                      HINT='Create or restore the exact tenant task before admitting a canonical running AgentRun.';
        END IF;

        IF EXISTS (
            SELECT 1
            FROM agent_runs existing
            WHERE existing.company_id=NEW.company_id
              AND existing.task_id=NEW.task_id
              AND existing.id IS DISTINCT FROM NEW.id
              AND existing.status='running'
              AND existing.external_system IN ('hsm','hsm_auto','external_adapter')
              AND COALESCE(existing.meta->>'task_lifecycle_authority','canonical') <> 'none'
        ) THEN
            RAISE EXCEPTION 'canonical running AgentRun already exists for tenant task %/%',
                NEW.company_id, NEW.task_id
                USING ERRCODE='23505',
                      HINT='Settle or explicitly remove task-lifecycle authority from the existing run before admitting another; hsm-8ju owns historical duplicate reconciliation.';
        END IF;
    END IF;

    RETURN NEW;
END $$ LANGUAGE plpgsql;

CREATE TRIGGER agent_runs_single_canonical_running_task
BEFORE INSERT OR UPDATE OF company_id,status,task_id,external_system,meta ON agent_runs
FOR EACH ROW EXECUTE FUNCTION agent_runs_validate_single_canonical_running_task();
