-- Operator utilities (`company-os doctor`, `stats`, `operator-status`) run on
-- the read-only pool. Both tables predate the 20260728010000 grant reset, so the
-- read-only role's default SELECT never reached them and those commands failed
-- with "permission denied for table company_active_model" / "company_skills".
--
-- company_active_model holds no credentials and the doctor/status projections
-- read the whole row (row_to_json), so it gets table SELECT. company_skills is
-- only counted per company, so it gets the one column that count needs.
DO $$
BEGIN
    IF to_regrole('hsm_company_readonly') IS NOT NULL THEN
        GRANT SELECT ON public.company_active_model TO hsm_company_readonly;
        GRANT SELECT (company_id) ON public.company_skills TO hsm_company_readonly;
    END IF;
END $$;
