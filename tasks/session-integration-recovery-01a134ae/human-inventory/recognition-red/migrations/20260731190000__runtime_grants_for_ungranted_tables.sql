-- Bead hsm-hmd: runtime grants are not applied to tables created after
-- migration 20260728010000.
--
-- 20260728010000 grants runtime access with a one-time DO loop over the tables
-- that existed AT THAT MOMENT. It is not a default privilege and it does not
-- re-run, and pg_default_acl carries exactly one entry
-- (hsm_company_readonly=r/hsm_company_migration_owner), so hsm_company_runtime
-- receives nothing by default. Every table created afterwards has no runtime
-- grant unless its own migration adds one, and the gap is invisible to the test
-- suite by construction: sqlx::test runs as a rolcreatedb superuser that OWNS
-- every table it creates, so a missing grant never surfaces in any test. It
-- only appears in the role-separated runtime, after shipping — as it did when
-- run_wait_conditions degraded the sensor poller (fixed in 20260731180000).
--
-- Twenty tables were measured as ungranted. This migration grants the eight
-- with a demonstrated production consumer. Privileges are the exact verbs found
-- in non-test code (inline `#[cfg(test)]` modules excluded), not a blanket
-- grant. The other twelve are deliberately left ungranted and are recorded,
-- with their reasons, in config/company-os-runtime-grant-classifications.json —
-- one of them (company_tenant_context_guard) must never be granted.

-- Control plane: command + offer storage on the runtime pool.
-- src/company_os/control_plane.rs, control_plane/offers.rs,
-- control_plane/settlement_offers.rs, control_plane/command_storage.rs.
REVOKE ALL ON company_control_action_offers, company_control_commands FROM PUBLIC;
GRANT SELECT, INSERT ON company_control_action_offers TO hsm_company_runtime;
GRANT SELECT, INSERT ON company_control_commands TO hsm_company_runtime;

-- Executor identity: src/company_os/executor_identity.rs resolve_executor reads
-- the credential and stamps last_used_at. No production INSERT — registration is
-- an out-of-band admin path — so no INSERT is granted here.
GRANT SELECT, UPDATE ON company_executor_credentials TO hsm_company_runtime;

-- Region replay ledger: src/company_os/region_runtime.rs appends and reads.
-- No production UPDATE/DELETE path, so neither is granted.
GRANT SELECT, INSERT ON company_os_region_events TO hsm_company_runtime;

-- Daemon service identities: src/company_os/daemon_auth.rs authenticates
-- (SELECT), mints (INSERT) and revokes (UPDATE) on the runtime pool. Revocation
-- is an UPDATE, not a delete, so DELETE is withheld.
GRANT SELECT, INSERT, UPDATE ON runtime_daemon_credentials TO hsm_company_runtime;

-- VCS ledger read lanes. These tables are owned by hsm_vcs_ledger_owner and
-- mutated only through SECURITY DEFINER functions granted to
-- hsm_vcs_ledger_client; that capability boundary is unchanged here.
-- src/company_os/vcs_rewind.rs reads all three directly on the runtime pool, so
-- it needs SELECT and nothing more. This follows the precedent set by
-- 20260730140000 for company_vcs_broker_publications: read direct, mutate only
-- via the broker/ledger owner.
GRANT SELECT ON company_vcs_rewind_points TO hsm_company_runtime, hsm_company_readonly;
GRANT SELECT ON company_vcs_workspace_capabilities TO hsm_company_runtime, hsm_company_readonly;
GRANT SELECT ON company_vcs_workspace_intents TO hsm_company_runtime, hsm_company_readonly;
