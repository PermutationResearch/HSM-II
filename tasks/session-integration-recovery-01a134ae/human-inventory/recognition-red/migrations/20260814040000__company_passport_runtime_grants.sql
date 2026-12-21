-- Company Passport sessions begin before a company row exists, so the
-- authenticated onboarding API is their authorization perimeter. Grant only
-- the operations used by that API; no executor or reconciler access is needed.

REVOKE ALL ON TABLE public.company_passport_sessions FROM PUBLIC;
REVOKE ALL ON TABLE public.company_passport_evidence FROM PUBLIC;
REVOKE ALL ON TABLE public.company_passport_receipts FROM PUBLIC;

GRANT SELECT, INSERT, UPDATE
ON TABLE public.company_passport_sessions
TO hsm_company_runtime;

GRANT SELECT, INSERT, DELETE
ON TABLE public.company_passport_evidence
TO hsm_company_runtime;

GRANT SELECT, INSERT
ON TABLE public.company_passport_receipts
TO hsm_company_runtime;

GRANT SELECT
ON TABLE public.company_passport_sessions,
         public.company_passport_evidence,
         public.company_passport_receipts
TO hsm_company_readonly;

REVOKE ALL ON TABLE public.company_passport_sessions,
                    public.company_passport_evidence,
                    public.company_passport_receipts
FROM hsm_company_executor, hsm_company_reconciler;
