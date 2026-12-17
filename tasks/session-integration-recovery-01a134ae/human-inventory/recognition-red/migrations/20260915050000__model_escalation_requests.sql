-- Governed model escalation requests (bead hsm-runtime-parity-sagent-5pxt.7).
--
-- An agent (or operator) asks for a stronger model or effort for a run. The
-- run's HostModelBinding is immutable, so an admitted request never mutates
-- the live run: it is recorded here as `pending` and becomes a successor
-- fork at the run's next terminal workflow frame, with one branch on the
-- incumbent binding and one on the escalated binding. A candidate that fails
-- swap parity is recorded as `refused` with a receipt and forks nothing.
CREATE TABLE public.company_os_model_escalations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL,
    run_id UUID NOT NULL,
    -- sha256 over provider/model/effort, the idempotency key per run.
    candidate_digest TEXT NOT NULL CHECK(candidate_digest ~ '^sha256:[0-9a-f]{64}$'),
    candidate_provider TEXT CHECK(candidate_provider IS NULL OR octet_length(candidate_provider) BETWEEN 1 AND 128),
    candidate_model TEXT NOT NULL CHECK(octet_length(candidate_model) BETWEEN 1 AND 256),
    candidate_effort TEXT CHECK(candidate_effort IS NULL OR candidate_effort IN ('low','medium','high','max')),
    baseline_model TEXT CHECK(baseline_model IS NULL OR octet_length(baseline_model) BETWEEN 1 AND 256),
    parity_verdict JSONB NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('pending','forked','refused','superseded')),
    requested_by TEXT NOT NULL CHECK(octet_length(requested_by) BETWEEN 1 AND 256),
    reason TEXT CHECK(reason IS NULL OR octet_length(reason) BETWEEN 1 AND 4096),
    fork_id UUID,
    receipt_event_id UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(company_id, run_id, candidate_digest)
);
CREATE INDEX company_os_model_escalations_run_state
    ON public.company_os_model_escalations(company_id, run_id, state);
ALTER TABLE public.company_os_model_escalations ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_os_model_escalations FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_os_model_escalations
    USING(company_id=public.app_current_company_id()) WITH CHECK(company_id=public.app_current_company_id());

REVOKE ALL ON public.company_os_model_escalations FROM PUBLIC;
DO $$
BEGIN
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT,INSERT,UPDATE ON public.company_os_model_escalations TO hsm_company_runtime;
    END IF;
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON public.company_os_model_escalations TO hsm_company_readonly;
    END IF;
END;
$$;
