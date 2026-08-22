import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");

test("delegation expiry warning migration is tenant-bound, append-only, and bounded", () => {
  const migration = read("migrations/20260813100000__company_delegation_expiry_alerts.sql");

  assert.match(migration, /CREATE TABLE IF NOT EXISTS public\.company_delegation_expiry_alerts/);
  assert.match(migration, /company_delegation_expiry_alerts_append_only/);
  assert.match(migration, /ALTER TABLE public\.company_delegation_expiry_alerts ENABLE ROW LEVEL SECURITY/);
  assert.match(migration, /company_id = app_current_company_id\(\)/);
  assert.match(migration, /threshold_seconds BETWEEN 1 AND 2592000/);
  assert.match(migration, /p_enabled IS NULL/);
  assert.match(migration, /VALUES \(p_company_id, 86400\)/);
  assert.match(migration, /at most four delegation expiry warning windows/);
  assert.match(migration, /pg_advisory_xact_lock/);
  assert.match(migration, /company_delegation_expiry_alert_sweep/);
  assert.match(migration, /'company_delegation_expiry_alert'/);
});

test("the supervised automation tick invokes the expiry sweep", () => {
  const ops = read("src/company_os/http_ops.rs");
  assert.match(ops, /async fn delegation_expiry_alert_tick/);
  assert.match(ops, /company_delegation_expiry_alert_sweep\(\$1\)/);
  assert.match(ops, /async fn automation_tick[\s\S]*delegation_expiry_alert_tick\(pool\)\.await\?/);
});

test("operator readback distinguishes immutable alerts from current authority", () => {
  const api = read("src/company_os/work_package_api.rs");
  const client = read("web/company-console/app/lib/governance-admin.ts");
  const panel = read("web/company-console/app/components/workspace/GovernanceAdminPanel.tsx");

  assert.match(api, /AS actionable/);
  assert.match(api, /"actionable": row\.get::<bool/);
  assert.match(client, /actionable:\s*boolean/);
  assert.match(panel, /historical \/ no longer actionable/);
});
