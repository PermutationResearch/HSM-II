-- Hard USD ceiling per run tree (bead hsm-runtime-parity-sagent-5pxt.6).
--
-- One row per root run: the ceiling, in USD micros, that the root run and
-- every subagent run spawned under it share. It is consulted at two points:
-- when a subagent spawn is prepared (alongside the env-level default) and,
-- decisively, when any run of the tree acquires provider capacity for its
-- next model call. Spend lands asynchronously, so the cap refuses the NEXT
-- call once recorded spend has reached the ceiling; it never interrupts a
-- call in flight. It is a separate table, not `agent_runs.meta` (mutable by
-- run authors) and not the sealed per-run guardrail contract (which child
-- runs cannot read).
CREATE TABLE public.company_os_run_tree_budgets (
    company_id UUID NOT NULL,
    root_run_id UUID NOT NULL,
    ceiling_micros BIGINT NOT NULL CHECK(ceiling_micros > 0),
    created_by TEXT NOT NULL CHECK(octet_length(created_by) BETWEEN 1 AND 256),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(company_id, root_run_id)
);
ALTER TABLE public.company_os_run_tree_budgets ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_os_run_tree_budgets FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_os_run_tree_budgets
    USING(company_id=public.app_current_company_id()) WITH CHECK(company_id=public.app_current_company_id());

REVOKE ALL ON public.company_os_run_tree_budgets FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT,INSERT,UPDATE ON public.company_os_run_tree_budgets TO hsm_company_runtime;
    END IF;
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON public.company_os_run_tree_budgets TO hsm_company_readonly;
    END IF;
END;
$$;
