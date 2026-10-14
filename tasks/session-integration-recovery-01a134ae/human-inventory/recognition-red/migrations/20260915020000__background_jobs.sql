-- Model-facing background jobs (bead hsm-runtime-parity-sagent-5pxt.2).
--
-- One row per job the `background_job` tool started, scheduled, foregrounded,
-- cancelled, or landed for a governed run. The row is the durable record and
-- receipt anchor; the running work itself is in-process detached tool work
-- keyed by (session_id, call_id), so a job that is still `scheduled` or
-- `running` after a server restart has no live host and is reconciled to
-- `lost` rather than silently re-run.
CREATE TABLE public.company_os_background_jobs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    -- agent_runs is a view over the run ledger, so no foreign key: the run id
    -- is bound by the tool's constructor-owned scope and the tenant policy.
    run_id UUID NOT NULL,
    task_id UUID,
    session_id TEXT NOT NULL CHECK(octet_length(session_id) BETWEEN 1 AND 256),
    -- The detached-work call id the landing is joined on (`bg-<uuid>`).
    call_id TEXT NOT NULL CHECK(call_id ~ '^bg-[0-9a-f-]{36}$'),
    tool_name TEXT NOT NULL CHECK(octet_length(tool_name) BETWEEN 1 AND 256),
    arguments JSONB NOT NULL DEFAULT '{}'::jsonb,
    requested_by TEXT NOT NULL CHECK(octet_length(requested_by) BETWEEN 1 AND 256),
    deliver_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    state TEXT NOT NULL CHECK(state IN ('scheduled','running','landed','failed','cancelled','lost')),
    result JSONB,
    error_code TEXT CHECK(error_code IS NULL OR octet_length(error_code) BETWEEN 1 AND 128),
    receipt_event_id UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(company_id,id),
    UNIQUE(company_id,run_id,call_id)
);
CREATE INDEX company_os_background_jobs_run_state_due
    ON public.company_os_background_jobs(run_id, state, deliver_at);
ALTER TABLE public.company_os_background_jobs ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_os_background_jobs FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_os_background_jobs
    USING(company_id=public.app_current_company_id()) WITH CHECK(company_id=public.app_current_company_id());

REVOKE ALL ON public.company_os_background_jobs FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT,INSERT,UPDATE ON public.company_os_background_jobs TO hsm_company_runtime;
    END IF;
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON public.company_os_background_jobs TO hsm_company_readonly;
    END IF;
END;
$$;
