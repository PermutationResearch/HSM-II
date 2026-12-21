-- Runtime bridge for the exact successor-frame lineage function introduced by
-- the workflow-frame event-sourcing migration.  The runtime may record the
-- edge after canonical successor admission; it still cannot write the
-- append-only table directly or restore/schedule anything through this grant.

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_workflow_frame_bind_successor(
            UUID, UUID, UUID, UUID, BIGINT, BIGINT, TEXT
        ) TO hsm_company_runtime;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_workflow_frame_bind_successor(
    UUID, UUID, UUID, UUID, BIGINT, BIGINT, TEXT
) IS
    'Runtime may append one exact source-checkpoint to successor-frame edge; no workspace restore or scheduling authority.';

-- Branch spend is already attributed by the canonical run_id column on
-- spend_events.  Keep that evidence in the same bounded Gate decision seam:
-- a settled branch may have zero spend, but an unsettled/missing branch run is
-- not silently interpreted as a zero-cost branch.
CREATE OR REPLACE FUNCTION public.company_flywheel_choice_run_fork_spend_evidence(
    p_company_id UUID,
    p_fork_id UUID
) RETURNS JSONB
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT COALESCE(jsonb_agg(jsonb_build_object(
        'branchId', branch.id,
        'runId', branch.branch_run_id,
        'known', run.id IS NOT NULL AND run.status <> 'settlement_pending',
        'resultWithheld', run.status = 'settlement_pending',
        'eventCount', CASE WHEN run.id IS NOT NULL AND run.status <> 'settlement_pending'
                           THEN COALESCE(spend.event_count, 0) ELSE 0 END,
        'totalAmount', CASE WHEN run.id IS NOT NULL AND run.status <> 'settlement_pending'
                            THEN COALESCE(spend.total_amount, 0) ELSE NULL END,
        'byUnit', CASE WHEN run.id IS NOT NULL AND run.status <> 'settlement_pending'
                       THEN COALESCE(spend.by_unit, '[]'::jsonb)
                       ELSE '[]'::jsonb END
    ) ORDER BY branch.created_at, branch.id), '[]'::jsonb)
      FROM public.company_os_run_fork_branches branch
      LEFT JOIN public.agent_runs run
        ON run.company_id = branch.company_id
       AND run.id = branch.branch_run_id
      LEFT JOIN LATERAL (
          SELECT count(*)::BIGINT AS event_count,
                 sum(event.unit_amount) AS total_amount,
                 jsonb_agg(jsonb_build_object(
                     'unit', event.unit,
                     'eventCount', event.unit_count,
                     'amount', event.unit_amount
                 ) ORDER BY event.unit) AS by_unit
            FROM (
                SELECT spend.unit,
                       count(*)::BIGINT AS unit_count,
                       sum(spend.amount) AS unit_amount
                  FROM public.spend_events spend
                 WHERE spend.company_id = branch.company_id
                   AND spend.run_id = branch.branch_run_id
                 GROUP BY spend.unit
            ) event
      ) spend ON TRUE
     WHERE branch.company_id = p_company_id
       AND branch.fork_id = p_fork_id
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
DECLARE
    spend_evidence JSONB;
BEGIN
    spend_evidence := public.company_flywheel_choice_run_fork_spend_evidence(
        p_company_id, p_fork_id);
    IF spend_evidence IS NULL
       OR EXISTS (
           SELECT 1
             FROM jsonb_array_elements(spend_evidence) branch
            WHERE (branch->>'known')::BOOLEAN IS DISTINCT FROM TRUE
       ) THEN
        RAISE EXCEPTION USING ERRCODE = '23514',
            MESSAGE = 'fork branches lack settled run spend attribution evidence';
    END IF;
    RETURN QUERY
    SELECT selected.selected_winner_branch_id, selected.archived_branch_ids
      FROM public.company_select_flywheel_choice_run_fork_winner(
          p_company_id, p_principal_token, p_fork_id,
          p_winner_branch_id, p_rationale
      ) AS selected;
END
$$;

REVOKE ALL ON FUNCTION public.company_flywheel_choice_run_fork_spend_evidence(UUID, UUID) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_select_flywheel_choice_run_fork_winner_with_spend(UUID, TEXT, UUID, UUID, TEXT) FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_flywheel_choice_run_fork_spend_evidence(UUID, UUID),
            public.company_select_flywheel_choice_run_fork_winner_with_spend(UUID, TEXT, UUID, UUID, TEXT)
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION public.company_flywheel_choice_run_fork_spend_evidence(UUID, UUID)
            TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON FUNCTION public.company_flywheel_choice_run_fork_spend_evidence(UUID, UUID) IS
    'Bounded tenant-scoped branch spend evidence; missing/unsettled branch runs are known=false, never zeroed.';
