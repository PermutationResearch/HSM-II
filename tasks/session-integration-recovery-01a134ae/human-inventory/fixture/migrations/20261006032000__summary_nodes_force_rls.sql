-- FORCE tenant RLS on both binary summary trees.
--
-- 20261004010000 and 20261004020000 only ENABLEd row security. That already binds
-- hsm_company_runtime (not the owner, no BYPASSRLS), but leaves the table owner
-- (hsm_company_migration_owner) reading every tenant's summaries without a
-- tenant context. Every runtime path that touches these tables installs the
-- signed tenant context first (company_os_core::database::begin_tenant_transaction,
-- begin_read_only_tenant_transaction, or revalidate_mutation_admission_tx), so
-- forcing is safe and matches the posture of the other tenant tables added since
-- 20261001 (company_memory_consolidation_*, company_external_records,
-- company_worker_environment_leases, ...). Foreign-key cascades are unaffected:
-- PostgreSQL runs referential-integrity actions without row security.

ALTER TABLE public.chat_thread_summary_nodes FORCE ROW LEVEL SECURITY;
ALTER TABLE public.agent_channel_summary_nodes FORCE ROW LEVEL SECURITY;
