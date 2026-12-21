-- The source tables predate the ledger role migration, which revoked their
-- readonly privileges. Restore only the columns used by the recorded-orders
-- compiler and its source-ownership admission check. The compiler projects
-- explicit columns and supplies company/source predicates on every scan.
GRANT SELECT (company_id, id)
    ON TABLE public.company_business_sources TO hsm_company_readonly;

GRANT SELECT (
    company_id, source_id, customer_external_id, status, total_amount,
    currency, last_seen_at, created_at
)
    ON TABLE public.company_orders TO hsm_company_readonly;

-- Source identity and provider segment live in this mirror after the customer
-- identity split. Its existing default SELECT grant is left intact; declare
-- the compiler's minimal dependency explicitly rather than relying on it.
GRANT SELECT (company_id, source_id, external_id, segment)
    ON TABLE public.company_customer_source_records TO hsm_company_readonly;

-- Read-only principal classification also serves legitimate human-membership
-- and delegated binding actors. A missing company_agents match reaches this
-- lookup even when no binding row exists. Endpoint/configuration stay private.
GRANT SELECT (id, company_id, label, runtime_kind, status)
    ON TABLE public.agent_bindings TO hsm_company_readonly;
