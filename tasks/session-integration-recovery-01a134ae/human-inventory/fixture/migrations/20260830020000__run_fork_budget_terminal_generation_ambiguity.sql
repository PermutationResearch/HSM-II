-- Repair an ambiguous column reference in `company_finalize_run_fork_budget`.
--
-- WHAT WAS BROKEN. The function declared a PL/pgSQL variable named
-- `terminal_generation` -- the same name as `tasks.terminal_generation` and
-- `..._receipts.terminal_generation`. The comparison
--
--     AND receipt.terminal_generation = terminal_generation
--
-- is then ambiguous: PostgreSQL cannot tell the variable from the column and
-- aborts the whole call with 42702 `column reference "terminal_generation" is
-- ambiguous`. Every authenticated fork-winner selection that reached this
-- function failed, and because the caller surfaces it as a generic gate refusal
-- it read as a governance decision rather than a SQL defect.
--
-- The sibling variables in the same DECLARE block are already `task_state` and
-- `task_terminal_run_id`, so the collision looks like a naming slip rather than
-- intent. Renaming the variable to `task_terminal_generation` matches them and
-- removes the ambiguity without changing a single query's semantics.
--
-- The body below is reproduced verbatim from 20260812060000 apart from that
-- rename, so the two can be diffed directly.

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
    task_terminal_generation BIGINT;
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
          INTO task_state, task_terminal_run_id, task_terminal_generation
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
           AND receipt.terminal_generation = task_terminal_generation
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
