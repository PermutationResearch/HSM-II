-- Preserve migration history while applying the runtime least-privilege
-- correction as a forward-only schema change.

REVOKE INSERT ON TABLE public.company_review_finding_outcomes
FROM hsm_company_runtime;

COMMENT ON TABLE public.company_review_finding_outcomes IS
    'Review finding outcome evidence. Runtime access is read-only; writes must use the governed review-ledger authority path.';
