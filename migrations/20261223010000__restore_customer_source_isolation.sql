-- 20261212060000 added company_isolation to this table, but the open policy
-- from 20261209010000 was still on it. PostgreSQL ORs permissive policies, so
-- the open one won and every company's rows stayed readable. Drop it.
--
-- company_orders and company_business_sources keep theirs: they have no other
-- permissive policy, and some of their handlers set no tenant context yet.
DROP POLICY company_customer_source_records_unchanged_access
    ON public.company_customer_source_records;
