-- Finalize run-fork spend before Gate settlement.
--
-- The preceding run-fork spend migration binds branch rows to the exact
-- tenant/run/task tuple. This tail adds the missing finality boundary: branch
-- spend is immutable, Gate selection first records an ordered snapshot, and
-- every consequential Gate must cite that snapshot instead of recomputing
-- mutable or retention-filtered operational state.

ALTER TABLE public.company_os_run_fork_branches
    ADD CONSTRAINT company_os_run_fork_branch_company_id_id_run_budget_uq
        UNIQUE (company_id, id, branch_run_id, budget_scope);

ALTER TABLE public.company_os_run_fork_branches
    ADD CONSTRAINT company_os_run_fork_branch_company_id_id_fork_run_budget_uq
        UNIQUE (company_id, id, fork_id, branch_run_id, budget_scope);

ALTER TABLE public.spend_events
    ADD COLUMN budget_scope TEXT;

UPDATE public.spend_events spend
   SET budget_scope = branch.budget_scope
  FROM public.company_os_run_fork_branches branch
 WHERE spend.company_id = branch.company_id
   AND spend.run_fork_branch_id = branch.id
   AND spend.budget_scope IS NULL;

DO $$
BEGIN
    IF EXISTS (
        SELECT 1
          FROM public.spend_events spend
          JOIN public.company_os_run_fork_branches branch
            ON branch.company_id = spend.company_id
           AND branch.id = spend.run_fork_branch_id
         WHERE spend.run_fork_branch_id IS NOT NULL
           AND (spend.run_id IS DISTINCT FROM branch.branch_run_id
                OR spend.budget_scope IS DISTINCT FROM branch.budget_scope)
    ) THEN
        RAISE EXCEPTION 'existing fork spend cannot be proven to have the exact branch budget identity';
    END IF;
    IF EXISTS (
        SELECT 1
          FROM public.spend_events spend
          JOIN public.company_os_run_fork_branches branch
            ON branch.company_id = spend.company_id
           AND branch.branch_run_id = spend.run_id
         WHERE spend.run_id IS NOT NULL
           AND spend.run_fork_branch_id IS NULL
    ) THEN
        RAISE EXCEPTION 'existing branch spend is missing its fork branch identity';
    END IF;
END
$$;

ALTER TABLE public.spend_events
    ADD CONSTRAINT spend_events_fork_branch_budget_shape_chk
        CHECK ((run_fork_branch_id IS NULL AND budget_scope IS NULL)
            OR (run_fork_branch_id IS NOT NULL
                AND budget_scope IS NOT NULL
                AND length(btrim(budget_scope)) BETWEEN 1 AND 256)),
    ADD CONSTRAINT spend_events_fork_branch_budget_fk
        FOREIGN KEY (company_id, run_fork_branch_id, run_id, budget_scope)
        REFERENCES public.company_os_run_fork_branches(
            company_id, id, branch_run_id, budget_scope
        ) ON DELETE RESTRICT;

ALTER TABLE public.spend_events
    DROP CONSTRAINT IF EXISTS spend_events_budget_id_fkey,
    ADD CONSTRAINT spend_events_budget_id_fkey
        FOREIGN KEY (budget_id) REFERENCES public.budgets(id) ON DELETE RESTRICT;

CREATE OR REPLACE FUNCTION public.spend_events_validate_fork_branch_identity()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    branch_run_id UUID;
    branch_task_id UUID;
    branch_state TEXT;
    branch_budget_scope TEXT;
    branch_fork_id UUID;
    run_task_id UUID;
BEGIN
    IF TG_OP = 'UPDATE'
       AND (
           NEW.company_id IS DISTINCT FROM OLD.company_id
           OR NEW.task_id IS DISTINCT FROM OLD.task_id
           OR NEW.run_id IS DISTINCT FROM OLD.run_id
           OR NEW.run_fork_branch_id IS DISTINCT FROM OLD.run_fork_branch_id
           OR NEW.budget_scope IS DISTINCT FROM OLD.budget_scope
       ) THEN
        RAISE EXCEPTION 'spend event tenant, task, run, branch, and budget identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;

    IF NEW.run_fork_branch_id IS NULL THEN
        IF NEW.budget_scope IS NOT NULL THEN
            RAISE EXCEPTION 'non-branch spend cannot carry a fork budget scope'
                USING ERRCODE = 'check_violation';
        END IF;
        IF NEW.run_id IS NOT NULL AND EXISTS (
            SELECT 1
              FROM public.company_os_run_fork_branches branch
             WHERE branch.company_id = NEW.company_id
               AND branch.branch_run_id = NEW.run_id
        ) THEN
            RAISE EXCEPTION 'branch-scoped spend must carry the exact fork branch id'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN NEW;
    END IF;

    IF NEW.run_id IS NULL OR NEW.budget_scope IS NULL THEN
        RAISE EXCEPTION 'fork branch spend requires run and budget identities'
            USING ERRCODE = 'check_violation';
    END IF;

    -- Every direct writer takes the same company budget lock and branch lock
    -- used by finalization. This closes the late-write race even for callers
    -- that do not use the Rust spend helper.
    PERFORM pg_advisory_xact_lock(
        hashtext('hsm.company-budget.v1'), hashtext(NEW.company_id::text)
    );
    SELECT branch.branch_run_id, branch.state, branch.budget_scope, branch.fork_id
      INTO branch_run_id, branch_state, branch_budget_scope, branch_fork_id
      FROM public.company_os_run_fork_branches branch
     WHERE branch.company_id = NEW.company_id
       AND branch.id = NEW.run_fork_branch_id
     FOR UPDATE;
    IF NOT FOUND OR branch_run_id IS DISTINCT FROM NEW.run_id
       OR branch_budget_scope IS DISTINCT FROM NEW.budget_scope THEN
        RAISE EXCEPTION 'spend event branch, run, and budget identity do not match'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    IF EXISTS (
        SELECT 1
          FROM public.company_os_run_fork_budget_finalizations finalization
         WHERE finalization.company_id = NEW.company_id
           AND finalization.fork_id = branch_fork_id
    ) THEN
        RAISE EXCEPTION 'spend cannot be appended after fork budget finalization'
            USING ERRCODE = 'check_violation';
    END IF;
    IF TG_OP = 'INSERT' AND branch_state <> 'executing' THEN
        RAISE EXCEPTION 'spend cannot be appended after fork branch settlement'
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT run.task_id
      INTO run_task_id
      FROM public.agent_runs_stored run
     WHERE run.company_id = NEW.company_id
       AND run.id = NEW.run_id;
    IF NOT FOUND OR NEW.task_id IS DISTINCT FROM run_task_id THEN
        RAISE EXCEPTION 'fork branch spend must use the run task identity'
            USING ERRCODE = 'check_violation';
    END IF;

    SELECT intent.branch_task_id
      INTO branch_task_id
      FROM public.company_os_run_fork_branch_execution_intents intent
     WHERE intent.company_id = NEW.company_id
       AND intent.branch_id = NEW.run_fork_branch_id;
    IF FOUND AND NEW.task_id IS DISTINCT FROM branch_task_id THEN
        RAISE EXCEPTION 'fork branch spend must use the prepared branch task identity'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.spend_events_fork_branch_append_only_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND OLD.run_fork_branch_id IS NOT NULL THEN
        RAISE EXCEPTION 'fork branch spend events are append-only'
            USING ERRCODE = '42501';
    END IF;
    IF TG_OP = 'UPDATE'
       AND (OLD.run_fork_branch_id IS NOT NULL OR NEW.run_fork_branch_id IS NOT NULL) THEN
        RAISE EXCEPTION 'fork branch spend events are immutable'
            USING ERRCODE = '42501';
    END IF;
    IF TG_OP = 'DELETE' THEN
        RETURN OLD;
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS spend_events_fork_branch_append_only
    ON public.spend_events;
CREATE TRIGGER spend_events_fork_branch_append_only
BEFORE UPDATE OR DELETE ON public.spend_events
FOR EACH ROW EXECUTE FUNCTION public.spend_events_fork_branch_append_only_guard();

-- Immutable snapshot rows. Direct runtime DML is intentionally not granted;
-- the SECURITY DEFINER finalizer is the only supported creation path.
CREATE TABLE public.company_os_run_fork_budget_finalizations (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL,
    fork_id         UUID NOT NULL,
    branch_count    BIGINT NOT NULL CHECK (branch_count >= 2),
    spend_event_count BIGINT NOT NULL CHECK (spend_event_count >= 0),
    snapshot        JSONB NOT NULL CHECK (jsonb_typeof(snapshot) = 'object'),
    snapshot_digest TEXT NOT NULL CHECK (snapshot_digest ~ '^[0-9a-f]{64}$'),
    finalized_by    TEXT NOT NULL CHECK (length(btrim(finalized_by)) BETWEEN 1 AND 256),
    finalized_at    TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_os_run_fork_budget_finalization_company_fork_uq
        UNIQUE (company_id, fork_id),
    CONSTRAINT company_os_run_fork_budget_finalization_company_id_uq
        UNIQUE (company_id, id),
    CONSTRAINT company_os_run_fork_budget_finalization_company_id_id_fork_uq
        UNIQUE (company_id, id, fork_id),
    CONSTRAINT company_os_run_fork_budget_finalization_fork_fk
        FOREIGN KEY (company_id, fork_id)
        REFERENCES public.company_os_run_forks(company_id, id)
        ON DELETE RESTRICT
);

CREATE TABLE public.company_os_run_fork_budget_finalization_branches (
    id                  UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id          UUID NOT NULL,
    finalization_id     UUID NOT NULL,
    fork_id             UUID NOT NULL,
    branch_id           UUID NOT NULL,
    branch_run_id       UUID NOT NULL,
    task_id             UUID NOT NULL,
    budget_scope        TEXT NOT NULL CHECK (length(btrim(budget_scope)) BETWEEN 1 AND 256),
    terminal_receipt_id UUID NOT NULL,
    terminal_receipt_hash TEXT NOT NULL CHECK (terminal_receipt_hash ~ '^[0-9a-f]{64}$'),
    spend_event_count   BIGINT NOT NULL CHECK (spend_event_count >= 0),
    spend_total_amount  NUMERIC(18,4) NOT NULL CHECK (spend_total_amount >= 0),
    spend_by_unit       JSONB NOT NULL CHECK (jsonb_typeof(spend_by_unit) = 'object'),
    spend_snapshot      JSONB NOT NULL CHECK (jsonb_typeof(spend_snapshot) = 'array'),
    spend_digest        TEXT NOT NULL CHECK (spend_digest ~ '^[0-9a-f]{64}$'),
    branch_snapshot     JSONB NOT NULL CHECK (jsonb_typeof(branch_snapshot) = 'object'),
    created_at          TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_os_run_fork_budget_finalization_branch_uq
        UNIQUE (company_id, finalization_id, branch_id),
    CONSTRAINT company_os_run_fork_budget_finalization_branch_fk
        FOREIGN KEY (company_id, finalization_id)
        REFERENCES public.company_os_run_fork_budget_finalizations(company_id, id)
        ON DELETE RESTRICT,
    CONSTRAINT company_os_run_fork_budget_finalization_branch_identity_fk
        FOREIGN KEY (company_id, branch_id, fork_id, branch_run_id, budget_scope)
        REFERENCES public.company_os_run_fork_branches(
            company_id, id, fork_id, branch_run_id, budget_scope
        ) ON DELETE RESTRICT,
    CONSTRAINT company_os_run_fork_budget_finalization_branch_task_fk
        FOREIGN KEY (company_id, task_id)
        REFERENCES public.tasks(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_os_run_fork_budget_finalization_branch_finalization_fork_fk
        FOREIGN KEY (company_id, finalization_id, fork_id)
        REFERENCES public.company_os_run_fork_budget_finalizations(company_id, id, fork_id)
        ON DELETE RESTRICT,
    CONSTRAINT company_os_run_fork_budget_finalization_terminal_fk
        FOREIGN KEY (company_id, terminal_receipt_id)
        REFERENCES public.company_terminal_receipts(company_id, id)
        ON DELETE RESTRICT
);

CREATE INDEX company_os_run_fork_budget_finalization_branch_lookup
    ON public.company_os_run_fork_budget_finalization_branches(company_id, fork_id, branch_id);

ALTER TABLE public.company_os_run_fork_budget_finalizations
    ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_os_run_fork_budget_finalization_branches
    ENABLE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS company_isolation
    ON public.company_os_run_fork_budget_finalizations;
CREATE POLICY company_isolation
    ON public.company_os_run_fork_budget_finalizations
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

DROP POLICY IF EXISTS company_isolation
    ON public.company_os_run_fork_budget_finalization_branches;
CREATE POLICY company_isolation
    ON public.company_os_run_fork_budget_finalization_branches
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

-- The original Gate evidence function predates the retention view and reads
-- `agent_runs`, which can hide a finished branch. Rebind the authoritative
-- evidence query to the complete stored run ledger before any new Gate uses it.
CREATE OR REPLACE FUNCTION public.company_flywheel_choice_run_fork_evidence_digest(
    p_company_id UUID,
    p_fork_id UUID
) RETURNS TEXT
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    branch_count BIGINT;
    valid_count BIGINT;
    baseline_count BIGINT;
    parent_run_id UUID;
    fork_point_sequence BIGINT;
    branch_evidence JSONB;
    baseline_evidence JSONB;
BEGIN
    SELECT fork.parent_run_id, fork.fork_point_sequence
      INTO parent_run_id, fork_point_sequence
      FROM public.company_os_run_forks fork
      JOIN public.agent_runs_stored parent
        ON parent.company_id = fork.company_id
       AND parent.id = fork.parent_run_id
     WHERE fork.company_id = p_company_id
       AND fork.id = p_fork_id;
    IF NOT FOUND THEN
        RETURN NULL;
    END IF;

    SELECT count(*)
      INTO branch_count
      FROM public.company_os_run_fork_branches branch
     WHERE branch.company_id = p_company_id
       AND branch.fork_id = p_fork_id;

    SELECT count(*),
           count(DISTINCT ROW(
               evidence.repository_id, evidence.repository_generation,
               evidence.parent_workspace_slug, evidence.workspace_content_digest,
               evidence.parent_publication_id)),
           jsonb_agg(jsonb_build_object(
               'branchId', evidence.branch_id,
               'runId', evidence.branch_run_id,
               'terminalReceiptId', evidence.terminal_receipt_id,
               'terminalReceiptHash', evidence.terminal_receipt_hash,
               'workspaceSlug', evidence.workspace_slug,
               'workspaceContentDigest', evidence.workspace_content_digest,
               'budgetScope', evidence.budget_scope
           ) ORDER BY evidence.branch_id),
           jsonb_build_object(
               'repositoryId', min(evidence.repository_id::text),
               'repositoryGeneration', min(evidence.repository_generation),
               'parentWorkspaceSlug', min(evidence.parent_workspace_slug),
               'parentContentDigest', min(evidence.workspace_content_digest),
               'parentPublicationId', min(evidence.parent_publication_id::text))
      INTO valid_count, baseline_count, branch_evidence, baseline_evidence
      FROM (
        SELECT branch.id AS branch_id,
               branch.branch_run_id,
               branch.workspace_slug,
               branch.budget_scope,
               receipt.id AS terminal_receipt_id,
               receipt.receipt_hash AS terminal_receipt_hash,
               clone.content_digest AS workspace_content_digest,
               clone.repository_id,
               clone.repository_generation,
               clone.parent_workspace_slug,
               parent_publication.request_id AS parent_publication_id
          FROM public.company_os_run_fork_branches branch
          JOIN public.company_os_run_forks fork
            ON fork.company_id = branch.company_id
           AND fork.id = branch.fork_id
          JOIN public.agent_runs_stored run
            ON run.company_id = branch.company_id
           AND run.id = branch.branch_run_id
           AND run.task_id IS NOT NULL
           AND run.status = 'success'
           AND run.finished_at IS NOT NULL
          JOIN public.tasks task
            ON task.company_id = run.company_id
           AND task.id = run.task_id
           AND task.state IN ('done', 'closed')
           AND task.terminal_run_id = run.id
          JOIN LATERAL (
            SELECT terminal.id, terminal.sequence, terminal.receipt_hash
              FROM public.company_terminal_receipts terminal
             WHERE terminal.company_id = run.company_id
               AND terminal.run_id = run.id
               AND terminal.task_id = task.id
               AND terminal.terminal_generation = task.terminal_generation
               AND terminal.terminal_state = task.state
               AND terminal.receipt_kind = 'terminal_settled'
             ORDER BY terminal.sequence DESC
             LIMIT 1
          ) receipt ON TRUE
          JOIN public.company_vcs_broker_workspace_clones clone
            ON clone.company_id = branch.company_id
           AND clone.clone_workspace_slug = branch.workspace_slug
           AND clone.task_id = run.task_id
           AND clone.run_id = run.id
           AND clone.state = 'created'
          JOIN LATERAL (
            SELECT publication.request_id
              FROM public.company_vcs_broker_publications publication
             WHERE publication.company_id = fork.company_id
               AND publication.run_id = fork.parent_run_id
               AND publication.repository_id = clone.repository_id
               AND publication.repository_generation = clone.repository_generation
               AND publication.workspace_slug = clone.parent_workspace_slug
               AND publication.content_digest = clone.content_digest
               AND publication.state = 'completed'
             ORDER BY publication.completed_at DESC, publication.request_id DESC
             LIMIT 1
          ) parent_publication ON TRUE
         WHERE branch.company_id = p_company_id
           AND branch.fork_id = p_fork_id
           AND public.company_flywheel_verify_terminal_receipt_prefix(
                   p_company_id, receipt.sequence)
           AND EXISTS (
                SELECT 1
                  FROM public.company_vcs_broker_workspace_clone_events clone_event
                 WHERE clone_event.company_id = clone.company_id
                   AND clone_event.clone_workspace_slug = clone.clone_workspace_slug
                   AND clone_event.sequence = 1
                   AND clone_event.kind = 'created')
           AND EXISTS (
                SELECT 1
                  FROM public.governance_events_stored workspace_receipt
                 WHERE workspace_receipt.company_id = branch.company_id
                   AND workspace_receipt.origin = 'system'
                   AND workspace_receipt.action = 'run_fork_branch_workspace_provisioned'
                   AND workspace_receipt.subject_type = 'run_fork_branch'
                   AND workspace_receipt.subject_id = branch.id::text
                   AND workspace_receipt.payload->>'schema' =
                       'company_os.run_fork_branch_workspace.v1'
                   AND workspace_receipt.payload->>'branch_id' = branch.id::text
                   AND workspace_receipt.payload->>'clone_workspace_slug' =
                       branch.workspace_slug
                   AND workspace_receipt.payload->>'clone_backend' = clone.clone_backend
                   AND workspace_receipt.payload->>'content_digest' =
                       clone.content_digest)
      ) evidence;

    IF branch_count < 2 OR valid_count <> branch_count OR baseline_count <> 1 THEN
        RETURN NULL;
    END IF;
    RETURN encode(sha256(convert_to(jsonb_build_object(
        'schema', 'hsm.flywheel.choice-run-fork-evidence.v1',
        'companyId', p_company_id,
        'forkId', p_fork_id,
        'parentRunId', parent_run_id,
        'forkPointSequence', fork_point_sequence,
        'baseline', baseline_evidence,
        'branches', branch_evidence
    )::text, 'UTF8')), 'hex');
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_fork_budget_finalization_append_only_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    RAISE EXCEPTION 'run-fork budget finalization is immutable'
        USING ERRCODE = '42501';
END
$$;

CREATE TRIGGER company_run_fork_budget_finalization_append_only
BEFORE UPDATE OR DELETE ON public.company_os_run_fork_budget_finalizations
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_budget_finalization_append_only_guard();

CREATE TRIGGER company_run_fork_budget_finalization_branch_append_only
BEFORE UPDATE OR DELETE ON public.company_os_run_fork_budget_finalization_branches
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_budget_finalization_append_only_guard();

CREATE OR REPLACE FUNCTION public.company_finalize_run_fork_budget(
    p_company_id UUID,
    p_fork_id UUID,
    p_actor TEXT
) RETURNS UUID
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    fork_row RECORD;
    branch_row RECORD;
    run_task_id UUID;
    run_status TEXT;
    run_finished_at TIMESTAMPTZ;
    task_state TEXT;
    task_terminal_run_id UUID;
    terminal_generation BIGINT;
    terminal_receipt_id UUID;
    terminal_receipt_hash TEXT;
    spend_event_count BIGINT;
    spend_total_amount NUMERIC(18,4);
    spend_by_unit JSONB;
    spend_snapshot JSONB;
    spend_digest TEXT;
    branch_snapshot JSONB;
    snapshot_branches JSONB := '[]'::jsonb;
    snapshot JSONB;
    snapshot_digest TEXT;
    finalization_id UUID := gen_random_uuid();
    existing_id UUID;
    branch_count BIGINT := 0;
    total_spend_event_count BIGINT := 0;
BEGIN
    IF btrim(COALESCE(p_actor, '')) = '' OR char_length(p_actor) > 256 THEN
        RAISE EXCEPTION 'budget finalization actor is required and bounded'
            USING ERRCODE = '22023';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext('hsm.company-budget.v1'), hashtext(p_company_id::text)
    );
    SELECT fork.* INTO fork_row
      FROM public.company_os_run_forks fork
     WHERE fork.company_id = p_company_id
       AND fork.id = p_fork_id
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'run_fork not found for tenant' USING ERRCODE = '23503';
    END IF;
    SELECT finalization.id INTO existing_id
      FROM public.company_os_run_fork_budget_finalizations finalization
     WHERE finalization.company_id = p_company_id
       AND finalization.fork_id = p_fork_id;
    IF existing_id IS NOT NULL THEN
        RETURN existing_id;
    END IF;

    -- Lock every branch in deterministic id order before reading spend. The
    -- spend trigger takes the same company -> branch order.
    FOR branch_row IN
        SELECT branch.*
          FROM public.company_os_run_fork_branches branch
         WHERE branch.company_id = p_company_id
           AND branch.fork_id = p_fork_id
         ORDER BY branch.id
         FOR UPDATE
    LOOP
        branch_count := branch_count + 1;
        IF branch_row.state <> 'executing' OR branch_row.settled_at IS NOT NULL
           OR branch_row.branch_run_id IS NULL THEN
            RAISE EXCEPTION 'all fork branches must be executing, unsettled, and run-bound before budget finalization'
                USING ERRCODE = '23514';
        END IF;

        SELECT run.task_id, run.status, run.finished_at
          INTO run_task_id, run_status, run_finished_at
          FROM public.agent_runs_stored run
         WHERE run.company_id = p_company_id
           AND run.id = branch_row.branch_run_id
         FOR SHARE;
        IF NOT FOUND OR run_task_id IS NULL
           OR run_status <> 'success' OR run_finished_at IS NULL THEN
            RAISE EXCEPTION 'fork branch run lacks immutable successful settlement evidence'
                USING ERRCODE = '23514';
        END IF;

        SELECT task.state, task.terminal_run_id, task.terminal_generation
          INTO task_state, task_terminal_run_id, terminal_generation
          FROM public.tasks task
         WHERE task.company_id = p_company_id
           AND task.id = run_task_id
         FOR SHARE;
        IF NOT FOUND OR task_state NOT IN ('done', 'closed')
           OR task_terminal_run_id IS DISTINCT FROM branch_row.branch_run_id THEN
            RAISE EXCEPTION 'fork branch task is not terminal on the exact child run'
                USING ERRCODE = '23514';
        END IF;

        SELECT receipt.id, receipt.receipt_hash
          INTO terminal_receipt_id, terminal_receipt_hash
          FROM public.company_terminal_receipts receipt
         WHERE receipt.company_id = p_company_id
           AND receipt.task_id = run_task_id
           AND receipt.run_id = branch_row.branch_run_id
           AND receipt.terminal_generation = terminal_generation
           AND receipt.terminal_state = task_state
           AND receipt.receipt_kind = 'terminal_settled'
         ORDER BY receipt.sequence DESC
         LIMIT 1;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'fork branch lacks an immutable terminal receipt'
                USING ERRCODE = '23514';
        END IF;

        IF EXISTS (
            SELECT 1
              FROM public.company_os_run_fork_branch_execution_intents intent
             WHERE intent.company_id = p_company_id
               AND intent.branch_id = branch_row.id
               AND intent.branch_task_id IS DISTINCT FROM run_task_id
        ) THEN
            RAISE EXCEPTION 'fork branch run task does not match its prepared branch task'
                USING ERRCODE = '23514';
        END IF;

        SELECT count(*)::BIGINT,
               COALESCE(sum(spend.amount), 0)::NUMERIC(18,4),
               COALESCE(
                   jsonb_agg(jsonb_build_object(
                       'id', spend.id,
                       'companyId', spend.company_id,
                       'taskId', spend.task_id,
                       'runId', spend.run_id,
                       'branchId', spend.run_fork_branch_id,
                       'budgetScope', spend.budget_scope,
                       'companyAgentId', spend.company_agent_id,
                       'agentRef', spend.agent_ref,
                       'kind', spend.kind,
                       'amount', spend.amount,
                       'unit', spend.unit,
                       'externalRef', spend.external_ref,
                       'meta', spend.meta,
                       'createdAt', to_char(spend.created_at, 'YYYY-MM-DD"T"HH24:MI:SS.USOF')
                   ) ORDER BY spend.id), '[]'::jsonb)
          INTO spend_event_count, spend_total_amount, spend_snapshot
          FROM public.spend_events spend
         WHERE spend.company_id = p_company_id
           AND spend.run_fork_branch_id = branch_row.id
           AND spend.run_id = branch_row.branch_run_id
           AND spend.budget_scope = branch_row.budget_scope;

        SELECT COALESCE(jsonb_object_agg(unit, jsonb_build_object(
                   'eventCount', event_count,
                   'amount', unit_amount
               ) ORDER BY unit), '{}'::jsonb)
          INTO spend_by_unit
          FROM (
              SELECT spend.unit,
                     count(*)::BIGINT AS event_count,
                     sum(spend.amount)::NUMERIC(18,4) AS unit_amount
                FROM public.spend_events spend
               WHERE spend.company_id = p_company_id
                 AND spend.run_fork_branch_id = branch_row.id
                 AND spend.run_id = branch_row.branch_run_id
                 AND spend.budget_scope = branch_row.budget_scope
               GROUP BY spend.unit
          ) units;
        spend_digest := encode(sha256(convert_to(jsonb_build_object(
            'schema', 'hsm.company_os.run_fork.branch-spend.v2',
            'companyId', p_company_id,
            'forkId', p_fork_id,
            'branchId', branch_row.id,
            'runId', branch_row.branch_run_id,
            'taskId', run_task_id,
            'budgetScope', branch_row.budget_scope,
            'events', spend_snapshot
        )::text, 'UTF8')), 'hex');
        branch_snapshot := jsonb_build_object(
            'branchId', branch_row.id,
            'forkId', p_fork_id,
            'runId', branch_row.branch_run_id,
            'taskId', run_task_id,
            'budgetScope', branch_row.budget_scope,
            'terminalReceiptId', terminal_receipt_id,
            'terminalReceiptHash', terminal_receipt_hash,
            'spendEventCount', spend_event_count,
            'spendTotalAmount', spend_total_amount,
            'spendByUnit', spend_by_unit,
            'spendDigest', spend_digest,
            'events', spend_snapshot
        );
        snapshot_branches := snapshot_branches || jsonb_build_array(branch_snapshot);
        total_spend_event_count := total_spend_event_count + spend_event_count;
    END LOOP;
    IF branch_count < 2 THEN
        RAISE EXCEPTION 'run_fork budget finalization requires at least two branches'
            USING ERRCODE = '23514';
    END IF;

    snapshot := jsonb_build_object(
        'schema', 'hsm.company_os.run_fork.budget-finalization.v1',
        'companyId', p_company_id,
        'forkId', p_fork_id,
        'branches', snapshot_branches
    );
    snapshot_digest := encode(sha256(convert_to(snapshot::text, 'UTF8')), 'hex');
    INSERT INTO public.company_os_run_fork_budget_finalizations(
        id, company_id, fork_id, branch_count, spend_event_count,
        snapshot, snapshot_digest, finalized_by
    ) VALUES (
        finalization_id, p_company_id, p_fork_id, branch_count,
        total_spend_event_count, snapshot, snapshot_digest, btrim(p_actor)
    );
    INSERT INTO public.company_os_run_fork_budget_finalization_branches(
        company_id, finalization_id, fork_id, branch_id, branch_run_id,
        task_id, budget_scope, terminal_receipt_id, terminal_receipt_hash,
        spend_event_count, spend_total_amount, spend_by_unit, spend_snapshot,
        spend_digest, branch_snapshot
    )
    SELECT p_company_id, finalization_id, p_fork_id,
           (branch->>'branchId')::UUID,
           (branch->>'runId')::UUID,
           (branch->>'taskId')::UUID,
           branch->>'budgetScope',
           (branch->>'terminalReceiptId')::UUID,
           branch->>'terminalReceiptHash',
           (branch->>'spendEventCount')::BIGINT,
           (branch->>'spendTotalAmount')::NUMERIC(18,4),
           branch->'spendByUnit', branch->'events', branch->>'spendDigest', branch
      FROM jsonb_array_elements(snapshot_branches) branch;
    RETURN finalization_id;
END
$$;

-- Gate transition authorization is transaction-bound and exact-snapshot-bound.
-- Only the Gate function can create these rows; the existing projection repair
-- exception remains the separate recovery path.
CREATE TABLE public.company_os_run_fork_gate_transition_authorizations (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL,
    fork_id         UUID NOT NULL,
    branch_id       UUID,
    aggregate_kind  TEXT NOT NULL CHECK (aggregate_kind IN ('run_fork', 'run_fork_branch')),
    old_snapshot    JSONB NOT NULL,
    new_snapshot    JSONB NOT NULL,
    transaction_id   BIGINT NOT NULL DEFAULT txid_current(),
    consumed_at     TIMESTAMPTZ,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);

CREATE INDEX company_os_run_fork_gate_transition_auth_lookup
    ON public.company_os_run_fork_gate_transition_authorizations(
        company_id, fork_id, branch_id, transaction_id
    ) WHERE consumed_at IS NULL;

ALTER TABLE public.company_os_run_fork_gate_transition_authorizations
    ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS company_isolation
    ON public.company_os_run_fork_gate_transition_authorizations;
CREATE POLICY company_isolation
    ON public.company_os_run_fork_gate_transition_authorizations
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

CREATE OR REPLACE FUNCTION public.company_authorize_run_fork_gate_transition(
    p_company_id UUID,
    p_fork_id UUID,
    p_branch_id UUID,
    p_aggregate_kind TEXT,
    p_old_snapshot JSONB,
    p_new_snapshot JSONB
) RETURNS VOID
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_aggregate_kind NOT IN ('run_fork', 'run_fork_branch')
       OR (p_aggregate_kind = 'run_fork' AND p_branch_id IS NOT NULL)
       OR (p_aggregate_kind = 'run_fork_branch' AND p_branch_id IS NULL)
       OR p_old_snapshot IS NULL OR p_new_snapshot IS NULL THEN
        RAISE EXCEPTION 'invalid Gate transition authorization envelope'
            USING ERRCODE = '22023';
    END IF;
    INSERT INTO public.company_os_run_fork_gate_transition_authorizations(
        company_id, fork_id, branch_id, aggregate_kind, old_snapshot, new_snapshot
    ) VALUES (
        p_company_id, p_fork_id, p_branch_id, p_aggregate_kind,
        p_old_snapshot, p_new_snapshot
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_fork_gate_only_transition_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_fork_id UUID;
    v_branch_id UUID;
    v_aggregate_kind TEXT;
    authorization_id UUID;
BEGIN
    IF public.company_projection_rebuild_authorized(
           CASE WHEN TG_TABLE_NAME = 'company_os_run_forks'
                THEN 'run_fork' ELSE 'run_fork_branch' END
       ) THEN
        RETURN NEW;
    END IF;
    IF TG_TABLE_NAME = 'company_os_run_forks' THEN
        IF NEW.winner_branch_id IS NOT DISTINCT FROM OLD.winner_branch_id
           AND NEW.selection_rationale IS NOT DISTINCT FROM OLD.selection_rationale
           AND NEW.selected_at IS NOT DISTINCT FROM OLD.selected_at THEN
            RETURN NEW;
        END IF;
        v_fork_id := NEW.id;
        v_branch_id := NULL;
        v_aggregate_kind := 'run_fork';
    ELSE
        IF NEW.state IS NOT DISTINCT FROM OLD.state
           AND NEW.settled_at IS NOT DISTINCT FROM OLD.settled_at THEN
            RETURN NEW;
        END IF;
        v_fork_id := NEW.fork_id;
        v_branch_id := NEW.id;
        v_aggregate_kind := 'run_fork_branch';
    END IF;

    -- Historical pure-ledger projections and rows without a canonical
    -- execution intent retain their replay-only transition path. Once a
    -- fork has prepared an execution intent, state settlement is Gate-only.
    IF NOT EXISTS (
        SELECT 1
          FROM public.company_os_run_fork_budget_finalizations finalization
         WHERE finalization.company_id = NEW.company_id
           AND finalization.fork_id = v_fork_id
    ) AND NOT EXISTS (
        SELECT 1
          FROM public.company_os_run_fork_branch_execution_intents intent
         WHERE intent.company_id = NEW.company_id
           AND intent.fork_id = v_fork_id
    ) THEN
        RETURN NEW;
    END IF;

    SELECT authz.id
      INTO authorization_id
      FROM public.company_os_run_fork_gate_transition_authorizations authz
     WHERE authz.company_id = NEW.company_id
       AND authz.fork_id = v_fork_id
       AND authz.branch_id IS NOT DISTINCT FROM v_branch_id
       AND authz.aggregate_kind = v_aggregate_kind
       AND authz.transaction_id = txid_current()
       AND authz.consumed_at IS NULL
       AND authz.old_snapshot = to_jsonb(OLD)
       AND authz.new_snapshot = to_jsonb(NEW)
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'run-fork state transitions require an exact Gate authorization'
            USING ERRCODE = '42501';
    END IF;
    UPDATE public.company_os_run_fork_gate_transition_authorizations
       SET consumed_at = clock_timestamp()
     WHERE id = authorization_id;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS company_run_fork_gate_only_transition
    ON public.company_os_run_forks;
CREATE TRIGGER company_run_fork_gate_only_transition
BEFORE UPDATE ON public.company_os_run_forks
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_gate_only_transition_guard();

DROP TRIGGER IF EXISTS company_run_fork_branch_gate_only_transition
    ON public.company_os_run_fork_branches;
CREATE TRIGGER company_run_fork_branch_gate_only_transition
BEFORE UPDATE ON public.company_os_run_fork_branches
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_gate_only_transition_guard();

-- A new Gate cites the immutable finalization. The legacy nullable column is
-- retained only so historical rows remain readable; it cannot authorize new
-- policy or be inserted as a fresh consequential Gate.
ALTER TABLE public.company_flywheel_choice_run_fork_gates
    ADD COLUMN budget_finalization_id UUID,
    ADD CONSTRAINT flywheel_choice_run_fork_gate_finalization_fk
        FOREIGN KEY (company_id, budget_finalization_id)
        REFERENCES public.company_os_run_fork_budget_finalizations(company_id, id);

CREATE OR REPLACE FUNCTION public.company_flywheel_choice_run_fork_spend_evidence(
    p_company_id UUID,
    p_fork_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    finalization_snapshot JSONB;
BEGIN
    SELECT finalization.snapshot INTO finalization_snapshot
      FROM public.company_os_run_fork_budget_finalizations finalization
     WHERE finalization.company_id = p_company_id
       AND finalization.fork_id = p_fork_id;
    IF finalization_snapshot IS NOT NULL THEN
        RETURN COALESCE(finalization_snapshot->'branches', '[]'::jsonb);
    END IF;
    RETURN COALESCE((
        SELECT jsonb_agg(jsonb_build_object(
            'branchId', branch.id,
            'runId', branch.branch_run_id,
            'known', run.id IS NOT NULL AND run.finished_at IS NOT NULL
                     AND run.status = 'success',
            'resultWithheld', run.id IS NULL OR run.finished_at IS NULL
                              OR run.status <> 'success',
            'eventCount', COALESCE(spend.event_count, 0),
            'totalAmount', COALESCE(spend.total_amount, 0),
            'byUnit', COALESCE(spend.by_unit, '{}'::jsonb)
        ) ORDER BY branch.created_at, branch.id)
        FROM public.company_os_run_fork_branches branch
        LEFT JOIN public.agent_runs_stored run
          ON run.company_id = branch.company_id
         AND run.id = branch.branch_run_id
        LEFT JOIN LATERAL (
            SELECT count(*)::BIGINT AS event_count,
                   COALESCE(sum(event.amount), 0)::NUMERIC(18,4) AS total_amount,
                   COALESCE(jsonb_object_agg(event.unit, jsonb_build_object(
                       'eventCount', event.event_count, 'amount', event.amount
                   ) ORDER BY event.unit), '{}'::jsonb) AS by_unit
              FROM (
                  SELECT spend.unit, count(*)::BIGINT AS event_count,
                         sum(spend.amount)::NUMERIC(18,4) AS amount
                    FROM public.spend_events spend
                   WHERE spend.company_id = branch.company_id
                     AND spend.run_fork_branch_id = branch.id
                     AND spend.run_id = branch.branch_run_id
                   GROUP BY spend.unit
              ) event
        ) spend ON TRUE
       WHERE branch.company_id = p_company_id
         AND branch.fork_id = p_fork_id
    ), '[]'::jsonb);
END
$$;

CREATE OR REPLACE FUNCTION public.company_flywheel_choice_run_fork_spend_evidence_digest(
    p_company_id UUID,
    p_fork_id UUID
) RETURNS TEXT
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    finalization_digest TEXT;
    evidence JSONB;
BEGIN
    SELECT finalization.snapshot_digest INTO finalization_digest
      FROM public.company_os_run_fork_budget_finalizations finalization
     WHERE finalization.company_id = p_company_id
       AND finalization.fork_id = p_fork_id;
    IF finalization_digest IS NOT NULL THEN
        RETURN finalization_digest;
    END IF;
    evidence := public.company_flywheel_choice_run_fork_spend_evidence(
        p_company_id, p_fork_id);
    IF jsonb_array_length(evidence) < 2
       OR EXISTS (
           SELECT 1 FROM jsonb_array_elements(evidence) branch
            WHERE (branch->>'known')::BOOLEAN IS DISTINCT FROM TRUE
       ) THEN
        RETURN NULL;
    END IF;
    RETURN encode(sha256(convert_to(jsonb_build_object(
        'schema', 'hsm.flywheel.choice-run-fork-spend-evidence.legacy-live.v1',
        'companyId', p_company_id,
        'forkId', p_fork_id,
        'branches', evidence
    )::text, 'UTF8')), 'hex');
END
$$;

CREATE OR REPLACE FUNCTION public.company_select_flywheel_choice_run_fork_winner(
    p_company_id UUID,
    p_principal_token TEXT,
    p_fork_id UUID,
    p_winner_branch_id UUID,
    p_rationale TEXT
) RETURNS TABLE(selected_winner_branch_id UUID, archived_branch_ids UUID[])
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    now_at TIMESTAMPTZ := clock_timestamp();
    auth RECORD;
    fork_row RECORD;
    branch_row RECORD;
    old_snapshot JSONB;
    new_snapshot JSONB;
    existing_winner UUID;
    finalization_id UUID;
    finalization_digest TEXT;
    evidence_digest TEXT;
    archived UUID[] := ARRAY[]::UUID[];
    gate_id UUID := gen_random_uuid();
    receipt_id UUID := gen_random_uuid();
BEGIN
    SELECT * INTO auth FROM public.company_flywheel_sealed_admin(
        p_company_id, p_principal_token, now_at);
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE = '42501',
            MESSAGE = 'authenticated owner or admin gate selector required';
    END IF;
    IF btrim(COALESCE(p_rationale, '')) = '' OR char_length(p_rationale) > 1000 THEN
        RAISE EXCEPTION USING ERRCODE = '22023',
            MESSAGE = 'gate selection requires a bounded rationale';
    END IF;
    PERFORM pg_advisory_xact_lock(
        hashtext('hsm.company-budget.v1'), hashtext(p_company_id::text)
    );
    SELECT fork.* INTO fork_row
      FROM public.company_os_run_forks fork
     WHERE fork.company_id = p_company_id
       AND fork.id = p_fork_id
     FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE = '23503',
            MESSAGE = 'run_fork not found for tenant';
    END IF;
    existing_winner := fork_row.winner_branch_id;
    IF existing_winner IS NOT NULL THEN
        RAISE EXCEPTION USING ERRCODE = '23505',
            MESSAGE = 'run_fork winner is already selected';
    END IF;
    IF EXISTS (
        SELECT 1 FROM public.company_os_run_fork_branches branch
         WHERE branch.company_id = p_company_id
           AND branch.fork_id = p_fork_id
           AND (branch.state <> 'executing' OR branch.settled_at IS NOT NULL)
    ) THEN
        RAISE EXCEPTION USING ERRCODE = '23514',
            MESSAGE = 'all fork branches must be executing and unsettled before Gate selection';
    END IF;

    -- This is intentionally before any state transition. It locks all branch
    -- rows, proves immutable terminal/run identity, and freezes spend.
    finalization_id := public.company_finalize_run_fork_budget(
        p_company_id, p_fork_id, auth.actor);
    SELECT finalization.snapshot_digest INTO finalization_digest
      FROM public.company_os_run_fork_budget_finalizations finalization
     WHERE finalization.company_id = p_company_id
       AND finalization.id = finalization_id;
    evidence_digest := public.company_flywheel_choice_run_fork_evidence_digest(
        p_company_id, p_fork_id);
    IF evidence_digest IS NULL THEN
        RAISE EXCEPTION USING ERRCODE = '23514',
            MESSAGE = 'fork branches lack definitive workspace and terminal evidence';
    END IF;

    IF NOT EXISTS (
        SELECT 1 FROM public.company_os_run_fork_branches branch
         WHERE branch.company_id = p_company_id
           AND branch.fork_id = p_fork_id
           AND branch.id = p_winner_branch_id
           AND branch.state = 'executing'
    ) THEN
        RAISE EXCEPTION USING ERRCODE = '23503',
            MESSAGE = 'winner is not an executing branch of this fork';
    END IF;

    SELECT to_jsonb(branch) INTO old_snapshot
      FROM public.company_os_run_fork_branches branch
     WHERE branch.company_id = p_company_id
       AND branch.id = p_winner_branch_id
     FOR UPDATE;
    new_snapshot := jsonb_set(
        jsonb_set(old_snapshot, '{state}', to_jsonb('won'::TEXT)),
        '{settled_at}', to_jsonb(now_at)
    );
    PERFORM public.company_authorize_run_fork_gate_transition(
        p_company_id, p_fork_id, p_winner_branch_id,
        'run_fork_branch', old_snapshot, new_snapshot
    );
    UPDATE public.company_os_run_fork_branches
       SET state = 'won', settled_at = now_at
     WHERE company_id = p_company_id AND id = p_winner_branch_id;

    FOR branch_row IN
        SELECT branch.*
          FROM public.company_os_run_fork_branches branch
         WHERE branch.company_id = p_company_id
           AND branch.fork_id = p_fork_id
           AND branch.id <> p_winner_branch_id
         ORDER BY branch.id
         FOR UPDATE
    LOOP
        old_snapshot := to_jsonb(branch_row);
        new_snapshot := jsonb_set(
            jsonb_set(old_snapshot, '{state}', to_jsonb('archived'::TEXT)),
            '{settled_at}', to_jsonb(now_at)
        );
        PERFORM public.company_authorize_run_fork_gate_transition(
            p_company_id, p_fork_id, branch_row.id,
            'run_fork_branch', old_snapshot, new_snapshot
        );
        UPDATE public.company_os_run_fork_branches
           SET state = 'archived', settled_at = now_at
         WHERE company_id = p_company_id AND id = branch_row.id;
        archived := array_append(archived, branch_row.id);
    END LOOP;
    IF cardinality(archived) < 1 THEN
        RAISE EXCEPTION USING ERRCODE = '23514',
            MESSAGE = 'run_fork must settle at least two branches';
    END IF;

    SELECT to_jsonb(fork) INTO old_snapshot
      FROM public.company_os_run_forks fork
     WHERE fork.company_id = p_company_id AND fork.id = p_fork_id
     FOR UPDATE;
    new_snapshot := jsonb_set(
        jsonb_set(
            jsonb_set(old_snapshot, '{winner_branch_id}', to_jsonb(p_winner_branch_id)),
            '{selection_rationale}', to_jsonb(btrim(p_rationale))
        ),
        '{selected_at}', to_jsonb(now_at)
    );
    PERFORM public.company_authorize_run_fork_gate_transition(
        p_company_id, p_fork_id, NULL,
        'run_fork', old_snapshot, new_snapshot
    );
    UPDATE public.company_os_run_forks
       SET winner_branch_id = p_winner_branch_id,
           selection_rationale = btrim(p_rationale),
           selected_at = now_at
     WHERE company_id = p_company_id AND id = p_fork_id;

    INSERT INTO public.governance_events(
        id, company_id, actor, action, subject_type, subject_id,
        payload, severity, origin, created_at
    ) VALUES (
        receipt_id, p_company_id, auth.actor, 'run_fork_selected',
        'run_fork', p_fork_id::text,
        jsonb_build_object(
            'schema', 'company_os.run_fork_selection.v4',
            'winnerBranchId', p_winner_branch_id,
            'archivedBranchIds', archived,
            'rationale', btrim(p_rationale),
            'authenticatedPrincipalId', auth.principal_id,
            'branchEvidenceDigest', evidence_digest,
            'spendEvidenceDigest', finalization_digest,
            'budgetFinalizationId', finalization_id,
            'budgetFinalizationDigest', finalization_digest,
            'authority', 'gate_selection_only'
        ),
        'info', 'system', now_at
    );
    INSERT INTO public.company_flywheel_choice_run_fork_gates(
        id, company_id, fork_id, winner_branch_id, selected_by,
        selected_by_principal_id, selected_by_token_id,
        branch_evidence_digest, spend_evidence_digest,
        budget_finalization_id, receipt_id, created_at
    ) VALUES (
        gate_id, p_company_id, p_fork_id, p_winner_branch_id, auth.actor,
        auth.principal_id, auth.token_id, evidence_digest,
        finalization_digest, finalization_id, receipt_id, now_at
    );
    RETURN QUERY SELECT p_winner_branch_id, archived;
END
$$;

CREATE OR REPLACE FUNCTION public.company_flywheel_choice_run_fork_gate_validate_receipt()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
DECLARE
    finalization_digest TEXT;
BEGIN
    IF NEW.budget_finalization_id IS NULL THEN
        RAISE EXCEPTION 'legacy run-fork Gates cannot authorize new policy'
            USING ERRCODE = '23514';
    END IF;
    SELECT finalization.snapshot_digest INTO finalization_digest
      FROM public.company_os_run_fork_budget_finalizations finalization
     WHERE finalization.company_id = NEW.company_id
       AND finalization.fork_id = NEW.fork_id
       AND finalization.id = NEW.budget_finalization_id;
    IF finalization_digest IS NULL
       OR finalization_digest IS DISTINCT FROM NEW.spend_evidence_digest
       OR public.company_flywheel_choice_run_fork_evidence_digest(
              NEW.company_id, NEW.fork_id
          ) IS DISTINCT FROM NEW.branch_evidence_digest
       OR NOT EXISTS (
           SELECT 1 FROM public.governance_events event
            WHERE event.company_id = NEW.company_id
              AND event.id = NEW.receipt_id
              AND event.origin = 'system'
              AND event.action = 'run_fork_selected'
              AND event.subject_type = 'run_fork'
              AND event.subject_id = NEW.fork_id::text
              AND event.actor = NEW.selected_by
              AND event.payload->>'schema' = 'company_os.run_fork_selection.v4'
              AND event.payload->>'winnerBranchId' = NEW.winner_branch_id::text
              AND event.payload->>'authenticatedPrincipalId' = NEW.selected_by_principal_id::text
              AND event.payload->>'branchEvidenceDigest' = NEW.branch_evidence_digest
              AND event.payload->>'spendEvidenceDigest' = NEW.spend_evidence_digest
              AND event.payload->>'budgetFinalizationId' = NEW.budget_finalization_id::text
              AND event.payload->>'budgetFinalizationDigest' = finalization_digest
              AND event.payload->>'authority' = 'gate_selection_only'
       ) THEN
        RAISE EXCEPTION 'run-fork Gate lacks exact immutable v4 finalization receipt'
            USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_select_flywheel_choice_run_fork_winner_with_spend(
    p_company_id UUID,
    p_principal_token TEXT,
    p_fork_id UUID,
    p_winner_branch_id UUID,
    p_rationale TEXT
) RETURNS TABLE(selected_winner_branch_id UUID, archived_branch_ids UUID[])
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    RETURN QUERY SELECT selected.selected_winner_branch_id, selected.archived_branch_ids
      FROM public.company_select_flywheel_choice_run_fork_winner(
          p_company_id, p_principal_token, p_fork_id,
          p_winner_branch_id, p_rationale
      ) selected;
END
$$;

-- Consequential policy writes and approvals cannot bind a legacy nullable Gate.
CREATE OR REPLACE FUNCTION public.company_flywheel_choice_run_fork_finalization_policy_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    fork_id UUID;
BEGIN
    IF TG_TABLE_NAME = 'company_flywheel_choice_class_policies' THEN
        IF (NEW.choice_class = 'decomposition' OR NEW.consequential)
           AND NEW.run_fork_id IS NULL THEN
            RAISE EXCEPTION 'consequential choice policy requires a selected run-fork Gate'
                USING ERRCODE = '22023';
        END IF;
        fork_id := NEW.run_fork_id;
    ELSE
        SELECT policy.run_fork_id INTO fork_id
          FROM public.company_flywheel_choice_class_policies policy
         WHERE policy.company_id = NEW.company_id
           AND policy.id = NEW.policy_id;
        IF NEW.action = 'approve' AND fork_id IS NOT NULL THEN
            IF NOT EXISTS (
                SELECT 1
                  FROM public.company_flywheel_choice_run_fork_gates gate
                 WHERE gate.company_id = NEW.company_id
                   AND gate.fork_id = fork_id
                   AND gate.budget_finalization_id IS NOT NULL
            ) THEN
                RAISE EXCEPTION 'legacy run-fork Gate cannot authorize consequential policy approval'
                    USING ERRCODE = '23514';
            END IF;
        END IF;
        RETURN NEW;
    END IF;
    IF fork_id IS NOT NULL AND NOT EXISTS (
        SELECT 1
          FROM public.company_flywheel_choice_run_fork_gates gate
         WHERE gate.company_id = NEW.company_id
           AND gate.fork_id = fork_id
           AND gate.budget_finalization_id IS NOT NULL
    ) THEN
        RAISE EXCEPTION 'consequential policy must bind an immutable v4 Gate finalization'
            USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS company_flywheel_choice_run_fork_finalization_policy_guard
    ON public.company_flywheel_choice_class_policies;
CREATE TRIGGER company_flywheel_choice_run_fork_finalization_policy_guard
BEFORE INSERT ON public.company_flywheel_choice_class_policies
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_choice_run_fork_finalization_policy_guard();

DROP TRIGGER IF EXISTS company_flywheel_choice_run_fork_finalization_control_guard
    ON public.company_flywheel_choice_class_controls;
CREATE TRIGGER company_flywheel_choice_run_fork_finalization_control_guard
BEFORE INSERT ON public.company_flywheel_choice_class_controls
FOR EACH ROW EXECUTE FUNCTION public.company_flywheel_choice_run_fork_finalization_policy_guard();

-- Semantic terminal replay protection. The sequence/id/hash remain transport
-- details; the tuple below is the durable terminal identity.
DO $$
BEGIN
    IF EXISTS (
        SELECT company_id, task_id, run_id, terminal_generation,
               terminal_state, receipt_kind, count(*)
          FROM public.company_terminal_receipts
         GROUP BY company_id, task_id, run_id, terminal_generation,
                  terminal_state, receipt_kind
        HAVING count(*) > 1
    ) THEN
        RAISE EXCEPTION 'historical terminal receipts contain conflicting semantic identities';
    END IF;
END
$$;

CREATE UNIQUE INDEX company_terminal_receipts_terminal_identity_run_uq
    ON public.company_terminal_receipts(
        company_id, task_id, run_id, terminal_generation, terminal_state, receipt_kind
    ) WHERE run_id IS NOT NULL;

CREATE UNIQUE INDEX company_terminal_receipts_terminal_identity_null_run_uq
    ON public.company_terminal_receipts(
        company_id, task_id, terminal_generation, terminal_state, receipt_kind
    ) WHERE run_id IS NULL;

CREATE OR REPLACE FUNCTION public.company_terminal_receipt_replay_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing_payload JSONB;
BEGIN
    PERFORM pg_advisory_xact_lock(
        hashtext('hsm.terminal-receipt-replay.v1'),
        hashtext(
            NEW.company_id::text || ':' || NEW.task_id::text || ':' ||
            COALESCE(NEW.run_id::text, '<null>') || ':' ||
            NEW.terminal_generation::text || ':' || NEW.terminal_state || ':' ||
            NEW.receipt_kind
        )
    );
    IF NEW.run_id IS NULL THEN
        SELECT receipt.payload INTO existing_payload
          FROM public.company_terminal_receipts receipt
         WHERE receipt.company_id = NEW.company_id
           AND receipt.task_id = NEW.task_id
           AND receipt.run_id IS NULL
           AND receipt.terminal_generation = NEW.terminal_generation
           AND receipt.terminal_state = NEW.terminal_state
           AND receipt.receipt_kind = NEW.receipt_kind
         LIMIT 1;
    ELSE
        SELECT receipt.payload INTO existing_payload
          FROM public.company_terminal_receipts receipt
         WHERE receipt.company_id = NEW.company_id
           AND receipt.task_id = NEW.task_id
           AND receipt.run_id = NEW.run_id
           AND receipt.terminal_generation = NEW.terminal_generation
           AND receipt.terminal_state = NEW.terminal_state
           AND receipt.receipt_kind = NEW.receipt_kind
         LIMIT 1;
    END IF;
    IF FOUND THEN
        IF existing_payload IS DISTINCT FROM NEW.payload THEN
            RAISE EXCEPTION 'conflicting terminal receipt replay payload'
                USING ERRCODE = '23505';
        END IF;
        RETURN NULL;
    END IF;
    RETURN NEW;
END
$$;

DROP TRIGGER IF EXISTS company_terminal_receipt_replay_guard
    ON public.company_terminal_receipts;
CREATE TRIGGER company_terminal_receipt_replay_guard
BEFORE INSERT ON public.company_terminal_receipts
FOR EACH ROW EXECUTE FUNCTION public.company_terminal_receipt_replay_guard();

CREATE OR REPLACE FUNCTION public.company_append_terminal_receipt()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    head_sequence BIGINT;
    head_hash TEXT;
    next_sequence BIGINT;
    next_id UUID := gen_random_uuid();
    next_payload JSONB;
    next_hash TEXT;
    next_kind TEXT;
    existing_payload JSONB;
BEGIN
    IF NEW.state NOT IN ('done', 'closed')
       OR (OLD.state IN ('done', 'closed') AND NEW.state = OLD.state) THEN
        RETURN NEW;
    END IF;
    INSERT INTO public.company_terminal_receipt_heads(company_id)
    VALUES (NEW.company_id) ON CONFLICT (company_id) DO NOTHING;
    SELECT last_sequence, last_receipt_hash
      INTO STRICT head_sequence, head_hash
      FROM public.company_terminal_receipt_heads
     WHERE company_id = NEW.company_id
     FOR UPDATE;
    next_sequence := head_sequence + 1;
    next_kind := CASE WHEN OLD.state IN ('done', 'closed')
                      THEN 'terminal_rewritten' ELSE 'terminal_settled' END;
    next_payload := jsonb_build_object(
        'schema', 'company_os.terminal_receipt.v2',
        'from_state', OLD.state,
        'outbox_operation_id', (
            SELECT operation.id
              FROM public.company_bead_outbox_operations operation
             WHERE operation.company_id = NEW.company_id
               AND operation.task_id = NEW.id
               AND operation.operation = 'close'
               AND operation.run_id IS NOT DISTINCT FROM NEW.terminal_run_id
               AND operation.status = 'applied'
             ORDER BY operation.updated_at DESC, operation.id DESC
             LIMIT 1
        )
    );
    SELECT receipt.payload INTO existing_payload
      FROM public.company_terminal_receipts receipt
     WHERE receipt.company_id = NEW.company_id
       AND receipt.task_id = NEW.id
       AND receipt.run_id IS NOT DISTINCT FROM NEW.terminal_run_id
       AND receipt.terminal_generation = NEW.terminal_generation
       AND receipt.terminal_state = NEW.state
       AND receipt.receipt_kind = next_kind
     LIMIT 1;
    IF FOUND THEN
        IF existing_payload IS DISTINCT FROM next_payload THEN
            RAISE EXCEPTION 'conflicting terminal receipt replay payload'
                USING ERRCODE = '23505';
        END IF;
        RETURN NEW;
    END IF;
    next_hash := public.company_terminal_receipt_hash(
        next_id, NEW.company_id, next_sequence, NEW.id, NEW.terminal_run_id,
        NEW.terminal_generation, NEW.state, next_kind, head_hash, next_payload
    );
    INSERT INTO public.company_terminal_receipts(
        id, company_id, sequence, task_id, run_id, terminal_generation,
        terminal_state, receipt_kind, previous_hash, receipt_hash, payload
    ) VALUES (
        next_id, NEW.company_id, next_sequence, NEW.id, NEW.terminal_run_id,
        NEW.terminal_generation, NEW.state, next_kind, head_hash, next_hash,
        next_payload
    );
    UPDATE public.company_terminal_receipt_heads
       SET last_sequence = next_sequence,
           last_receipt_hash = next_hash,
           updated_at = clock_timestamp()
     WHERE company_id = NEW.company_id;
    INSERT INTO public.governance_events(
        company_id, actor, action, subject_type, subject_id,
        payload, severity, origin
    ) VALUES (
        NEW.company_id, 'database:settlement-trigger', 'terminal_receipt_appended',
        'task', NEW.id::text,
        jsonb_build_object(
            'schema', 'company_os.terminal_receipt_pointer.v2',
            'receipt_id', next_id,
            'sequence', next_sequence,
            'receipt_hash', next_hash,
            'terminal_generation', NEW.terminal_generation
        ), 'info', 'system'
    );
    RETURN NEW;
END
$$;

REVOKE ALL ON public.company_os_run_fork_budget_finalizations,
    public.company_os_run_fork_budget_finalization_branches,
    public.company_os_run_fork_gate_transition_authorizations
    FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_finalize_run_fork_budget(UUID, UUID, TEXT),
    public.company_authorize_run_fork_gate_transition(UUID, UUID, UUID, TEXT, JSONB, JSONB)
    FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_os_run_fork_budget_finalizations,
            public.company_os_run_fork_budget_finalization_branches
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_os_run_fork_budget_finalizations,
            public.company_os_run_fork_budget_finalization_branches
            TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON TABLE public.company_os_run_fork_budget_finalizations IS
    'Immutable per-fork ordered branch/run/task/budget/spend/terminal snapshot finalized before Gate settlement.';
COMMENT ON COLUMN public.company_flywheel_choice_run_fork_gates.budget_finalization_id IS
    'Authoritative immutable budget snapshot cited by v4 Gate receipts; NULL is legacy and cannot authorize consequential policy.';
