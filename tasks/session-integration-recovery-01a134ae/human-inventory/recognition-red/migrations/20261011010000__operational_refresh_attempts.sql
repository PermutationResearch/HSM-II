-- Secret-free terminal outcomes for Company OS operational health.
-- Only the winner of a connector refresh claim writes an attempt.
CREATE TABLE public.company_operational_refresh_attempts (
    attempt_id UUID PRIMARY KEY,
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    source TEXT NOT NULL CHECK (source IN ('connector', 'company_os_mcp_client')),
    provider TEXT NOT NULL CHECK (char_length(provider) BETWEEN 1 AND 100),
    account_id UUID,
    outcome TEXT NOT NULL CHECK (outcome IN ('success', 'failure', 'needs_reconsent', 'timeout')),
    reason_code TEXT CHECK (reason_code IS NULL OR char_length(reason_code) BETWEEN 1 AND 80),
    duration_ms INTEGER NOT NULL CHECK (duration_ms >= 0),
    started_at TIMESTAMPTZ NOT NULL,
    finished_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CHECK (finished_at >= started_at)
);
CREATE INDEX company_operational_refresh_attempts_window_idx
    ON public.company_operational_refresh_attempts(company_id, source, finished_at DESC);
CREATE INDEX company_operational_refresh_attempts_retention_idx
    ON public.company_operational_refresh_attempts(company_id, finished_at);

ALTER TABLE public.company_operational_refresh_attempts ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_operational_refresh_attempts FORCE ROW LEVEL SECURITY;
CREATE POLICY company_operational_refresh_attempts_tenant
    ON public.company_operational_refresh_attempts
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());
REVOKE ALL ON public.company_operational_refresh_attempts FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, DELETE ON public.company_operational_refresh_attempts TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_operational_refresh_attempts TO hsm_company_readonly;
    END IF;
END $$;
