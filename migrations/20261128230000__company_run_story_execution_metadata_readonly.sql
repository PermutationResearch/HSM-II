-- Run stories read governed-effect metadata through the readonly database lane.
-- Keep execution arguments, resume credentials, and all writes inaccessible.
GRANT SELECT (
    company_id, id, tool_key, status, flow, idempotency_key, created_at, updated_at
) ON public.company_tool_executions TO hsm_company_readonly;
