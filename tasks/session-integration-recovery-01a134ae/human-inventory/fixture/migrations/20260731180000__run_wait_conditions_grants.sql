-- Migration 20260731110000 created run_wait_conditions without any role grants,
-- so the sensor poller failed closed every tick with
-- `permission denied for table run_wait_conditions` (42501) and the
-- wait_poller worker stayed permanently `degraded`.
--
-- The poller owns the full lifecycle of a park record: it inserts the condition
-- when a run parks (wait_poller.rs INSERT), scans due rows (SELECT), stamps
-- evaluation progress (UPDATE), and removes the record once the condition
-- settles (delete_condition_tx DELETE). DELETE is therefore a runtime
-- privilege here, unlike append-only ledgers such as agent_runs.

REVOKE ALL ON run_wait_conditions FROM PUBLIC;

GRANT SELECT, INSERT, UPDATE, DELETE ON run_wait_conditions TO hsm_company_runtime;
GRANT SELECT ON run_wait_conditions TO hsm_company_reconciler;
GRANT ALL ON run_wait_conditions TO hsm_admin;
