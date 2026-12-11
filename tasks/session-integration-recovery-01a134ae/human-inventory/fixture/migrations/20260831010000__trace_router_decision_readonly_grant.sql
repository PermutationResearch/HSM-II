-- Run Story reads trace-router decisions from their authoritative rows through
-- the tenant-scoped read-only pool. This is a read grant only; it creates no
-- mutation or decision authority.
GRANT SELECT ON TABLE public.trace_router_decisions TO hsm_company_readonly;
