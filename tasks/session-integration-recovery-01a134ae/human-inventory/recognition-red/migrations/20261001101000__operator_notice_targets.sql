-- Operator notice targets: gateway threads a human owner/admin registered as
-- places automated Company OS code may notify (proactive trigger checks).
-- Bead: hsm-operator-notice-targets-n5xe.
--
-- Automated code names a target by id and never an external address, so it
-- can only reach a thread a human chose. Delivery goes through the gateway
-- outbox with its existing connector policy and approval rules.

CREATE TABLE IF NOT EXISTS public.company_operator_notice_targets (
    id            UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id    UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    thread_id     UUID NOT NULL,
    label         TEXT NOT NULL CHECK (char_length(btrim(label)) BETWEEN 1 AND 120),
    status        TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'revoked')),
    registered_by TEXT NOT NULL,
    revoked_by    TEXT,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    revoked_at    TIMESTAMPTZ,
    CONSTRAINT company_operator_notice_targets_thread_fk
        FOREIGN KEY (company_id, thread_id)
        REFERENCES public.company_gateway_threads(company_id, id) ON DELETE CASCADE,
    CONSTRAINT company_operator_notice_targets_revocation_chk
        CHECK ((status = 'revoked') = (revoked_at IS NOT NULL AND revoked_by IS NOT NULL))
);

-- At most one active registration per thread; revoked rows stay as history.
CREATE UNIQUE INDEX IF NOT EXISTS company_operator_notice_targets_active_thread_uq
    ON public.company_operator_notice_targets(company_id, thread_id)
    WHERE status = 'active';

ALTER TABLE public.company_operator_notice_targets ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_operator_notice_targets FORCE ROW LEVEL SECURITY;

CREATE POLICY company_isolation ON public.company_operator_notice_targets
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

REVOKE ALL ON public.company_operator_notice_targets FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON public.company_operator_notice_targets TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_operator_notice_targets TO hsm_company_readonly;
    END IF;
END $$;
