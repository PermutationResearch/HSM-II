-- Retire company_executor_credentials.
--
-- Bead hsm-verified-local-identity-ledger-convergence-tbh.1.2.5.6 created this
-- table plus src/company_os/executor_identity.rs to stop a caller from forging
-- the executor label persisted on a Beads outbox attempt. The bead closed with
-- its own closing comment recording the wiring as "REMAINING ARC, deliberately
-- not done", and the wiring never happened: resolve_executor had zero callers,
-- and the only INSERTs into this table were inside that module's #[cfg(test)]
-- block. Nothing in production ever read or wrote it. The live table held 0
-- rows.
--
-- The defect it targeted is already closed on the route, by a different and
-- fully wired mechanism:
--
--   * BeginBody (src/company_os/bead_outbox.rs) carries only execution_key and
--     executor_version. There is no caller-supplied identity field to forge.
--   * post_begin derives the identity from authenticate_executor ->
--     require_company_agent_principal_tx
--     (src/company_os/work_package_governance.rs), which requires
--     auth_mode = 'principal_token' and joins company_principal_tokens to
--     company_agents under token.status='active',
--     token.expires_at > clock_timestamp() and agent.status='active'.
--   * Retries therefore converge on one identity because identity is a pure
--     function of the presented principal token, and revoked or expired
--     credentials are refused at both the token and the agent level.
--   * Attempt identity in the event stream is the server-generated
--     company_bead_outbox_attempts.id, referenced by run events as
--     detail->>'attempt_id'.
--
-- That is a strictly stronger position than this table's design, which
-- deliberately allowed a mismatched label and merely overrode it. Keeping a
-- fourth credential table (alongside company_credentials,
-- company_principal_tokens and runtime_daemon_credentials) that no code reads
-- is a standing security-surface and audit liability, so it is removed rather
-- than wired.
--
-- Ordering note: 20260731120000 (which creates this table) is committed
-- alongside this migration deliberately. The already-committed
-- 20260731190000__runtime_grants_for_ungranted_tables.sql GRANTs on this table,
-- so on a fresh database the create must still run before that grant. This
-- migration then drops the table, and its grants go with it.

DROP TABLE IF EXISTS company_executor_credentials;

DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM pg_tables
         WHERE schemaname = 'public' AND tablename = 'company_executor_credentials'
    ) THEN
        RAISE EXCEPTION 'company_executor_credentials must not survive this migration';
    END IF;
END
$$;
