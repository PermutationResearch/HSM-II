-- The background bead-correlation reconciler uses its dedicated login/pool.
-- It needs the idempotent single-run completion procedure, but it must not
-- inherit the runtime finalizer's bulk stamping authority or raw ledger DML.

GRANT EXECUTE ON FUNCTION public.company_runtime_stamp_bead_completion(UUID,TEXT,UUID,TEXT)
TO hsm_company_reconciler;

REVOKE ALL ON FUNCTION public.company_runtime_stamp_linked_successes(UUID,UUID,UUID,TEXT)
FROM hsm_company_reconciler;

DO $$
BEGIN
    IF NOT has_function_privilege(
        'hsm_company_reconciler',
        'public.company_runtime_stamp_bead_completion(uuid,text,uuid,text)',
        'EXECUTE'
    ) THEN
        RAISE EXCEPTION 'reconciler lacks single-run bead completion execution';
    END IF;

    IF has_function_privilege(
        'hsm_company_reconciler',
        'public.company_runtime_stamp_linked_successes(uuid,uuid,uuid,text)',
        'EXECUTE'
    ) THEN
        RAISE EXCEPTION 'reconciler unexpectedly has bulk runtime completion execution';
    END IF;

    IF has_function_privilege(
        'hsm_company_readonly',
        'public.company_runtime_stamp_bead_completion(uuid,text,uuid,text)',
        'EXECUTE'
    ) THEN
        RAISE EXCEPTION 'readonly lane unexpectedly has bead completion execution';
    END IF;

    IF has_table_privilege('hsm_company_reconciler', 'public.bead_task_correlations', 'INSERT')
       OR has_table_privilege('hsm_company_reconciler', 'public.governance_events', 'INSERT') THEN
        RAISE EXCEPTION 'reconciler must not receive raw completion-ledger INSERT authority';
    END IF;
END
$$;
