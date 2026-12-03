-- Company-wide safe/read-only control. This is a restrictive overlay over
-- existing policy; it never grants authority and every state transition is
-- linked to an immutable governance receipt.

CREATE TABLE public.company_runtime_controls (
    company_id UUID PRIMARY KEY REFERENCES public.companies(id) ON DELETE CASCADE,
    safe_mode BOOLEAN NOT NULL DEFAULT FALSE,
    safe_mode_generation BIGINT NOT NULL DEFAULT 0,
    reason TEXT,
    changed_by TEXT,
    changed_at TIMESTAMPTZ,
    last_receipt_id UUID,
    CONSTRAINT company_runtime_controls_generation_chk CHECK (safe_mode_generation >= 0),
    CONSTRAINT company_runtime_controls_reason_chk CHECK (
        reason IS NULL OR (btrim(reason) <> '' AND char_length(reason) <= 500)
    ),
    CONSTRAINT company_runtime_controls_actor_chk CHECK (
        changed_by IS NULL OR (btrim(changed_by) <> '' AND char_length(changed_by) <= 200)
    ),
    CONSTRAINT company_runtime_controls_state_chk CHECK (
        (safe_mode_generation = 0 AND safe_mode = FALSE AND reason IS NULL
            AND changed_by IS NULL AND changed_at IS NULL AND last_receipt_id IS NULL)
        OR
        (safe_mode_generation > 0 AND changed_by IS NOT NULL
            AND changed_at IS NOT NULL AND last_receipt_id IS NOT NULL)
    ),
    CONSTRAINT company_runtime_controls_receipt_fk
        FOREIGN KEY(company_id,last_receipt_id)
        REFERENCES public.governance_events_stored(company_id,id) ON DELETE RESTRICT
);

ALTER TABLE public.company_runtime_controls ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_runtime_controls
    USING (company_id=public.app_current_company_id())
    WITH CHECK (company_id=public.app_current_company_id());

REVOKE ALL ON public.company_runtime_controls FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT,INSERT,UPDATE ON public.company_runtime_controls TO hsm_company_runtime;
    END IF;
    IF EXISTS(SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON public.company_runtime_controls TO hsm_company_readonly;
    END IF;
END;
$$;

COMMENT ON TABLE public.company_runtime_controls IS
    'Company-wide restrictive runtime overlay. Safe mode invalidates new mutation authority without replacing canonical policy.';
