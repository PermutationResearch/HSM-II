-- Trace Router decisions are immutable semantic snapshots. UPDATE is forbidden;
-- DELETE remains available to governed retention and company-cascade paths.

CREATE OR REPLACE FUNCTION public.trace_router_decision_reject_update()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION USING
        ERRCODE = '55000',
        MESSAGE = 'trace router decisions are immutable; insert a new decision';
END;
$$;

DROP TRIGGER IF EXISTS trace_router_decision_update_immutable
    ON public.trace_router_decisions;
CREATE TRIGGER trace_router_decision_update_immutable
BEFORE UPDATE ON public.trace_router_decisions
FOR EACH ROW EXECUTE FUNCTION public.trace_router_decision_reject_update();

REVOKE UPDATE ON TABLE public.trace_router_decisions
    FROM hsm_company_runtime, hsm_company_readonly;

CREATE INDEX IF NOT EXISTS idx_trace_router_decisions_company_run_time
    ON public.trace_router_decisions(company_id,run_id,created_at,id)
    WHERE run_id IS NOT NULL;

COMMENT ON TABLE public.trace_router_decisions IS
    'Immutable Trace Router decision snapshots. Semantic UPDATE is forbidden; governed retention and company deletion may delete rows.';
