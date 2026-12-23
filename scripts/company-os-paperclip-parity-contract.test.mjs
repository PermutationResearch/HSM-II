import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");

function read(path) {
  return readFileSync(resolve(root, path), "utf8");
}

test("Company OS exposes productized Paperclip parity surfaces", () => {
  const module = read("src/company_os/mod.rs");
  const api = read("src/company_os/http_api.rs");
  const parity = read("src/company_os/paperclip_parity.rs");
  const migration = read("migrations/20260701120000__paperclip_parity_runtime.sql");
  const doc = read("docs/company-os/EXTERNAL_ADAPTER_LANE.md");
  const marketplace = read("web/company-console/app/workspace/marketplace/page.tsx");
  const squadsPage = read("web/company-console/app/workspace/squads/page.tsx");
  const shell = read("web/company-console/app/components/console/ConsoleAppShell.tsx");

  assert.match(module, /mod paperclip_parity/);
  assert.ok(api.includes(".merge(families::radar_routes())"));
  const families = read("src/company_os/http_api/families.rs");
  const radar = families.match(
    /#\[cfg\(feature = "radars"\)\]\s+pub\(super\) fn radar_routes\(\)[^{]+\{([^}]+)\}/,
  );
  assert.ok(
    radar?.[1].includes(".merge(os::paperclip_parity::router())"),
    "Paperclip parity must be mounted by the enabled radar router",
  );
  assert.match(read("Cargo.toml"), /^full = \[[^\]]*"radars"/m);

  [
    "/api/company/companies/:company_id/paperclip-parity/status",
    "/api/company/companies/:company_id/external-adapter/install",
    "/api/company/companies/:company_id/external-adapter/:install_id/migrate-agent",
    "/api/company/companies/:company_id/external-adapter/:install_id/verify",
    "/api/company/companies/:company_id/routines",
    "/api/company/companies/:company_id/routines/:routine_id/runs",
    "/api/company/companies/:company_id/squads",
    "/api/company/companies/:company_id/squads/:squad_id/members",
    "/api/company/companies/:company_id/squads/:squad_id/route",
    "/api/company/companies/:company_id/receipts",
    "/api/company/companies/:company_id/skills-store",
    "/api/company/companies/:company_id/skills-store/install",
    "/api/company/companies/:company_id/sandbox-providers",
    "/api/company/companies/:company_id/sandbox-providers/register",
    "/api/company/companies/:company_id/tenant-isolation/audit",
    "/api/company/companies/:company_id/agent-budgets/status",
  ].forEach((route) => assert.match(parity, new RegExp(route.replaceAll("/", "\\/"))));

  [
    "company_external_adapter_installs",
    "company_routines",
    "company_agent_squads",
    "company_agent_squad_members",
    "company_routine_runs",
    "company_skill_installs",
    "company_sandbox_providers",
    "company_tenant_jwt_keys",
  ].forEach((table) => assert.match(migration, new RegExp(`CREATE TABLE IF NOT EXISTS ${table}`)));

  [
    "install_package_register_adapter_migrate_agent_verify_registered",
    "role_instruction_contract",
    "routine_definition",
    "routine_run",
    "budget_warning_80",
    "budget_hard_pause_100",
    "unified_receipt_timeline",
    "skills_store_install",
    "sandbox_provider_plugin",
    "tenant_isolation_audit",
    "stranded_work_recovery",
    "squad_stable_routing",
  ].forEach((receipt) => assert.match(parity, new RegExp(receipt)));

  assert.match(doc, /Paperclip-Parity Runtime Surfaces/);
  assert.match(marketplace, /Skills Store/);
  assert.match(marketplace, /skills-store\/install/);
  assert.match(marketplace, /install_count/);
  assert.match(squadsPage, /Stable routing/);
  assert.match(squadsPage, /squads\/\$\{squadId\}\/route/);
  assert.match(squadsPage, /squad_stable_routing/);
  assert.match(shell, /label: "Squads"/);
  assert.match(shell, /label: "Skills"/);
});

test("Per-agent monthly budgets are enforced from roster budgets", () => {
  const parity = read("src/company_os/paperclip_parity.rs");
  const httpApi = read("src/company_os/http_api.rs");
  const httpTasks = read("src/company_os/http_tasks.rs");
  const worker = read("src/company_os/http_worker.rs");
  const externalDispatch = read("src/company_os/http_worker/external_dispatch.rs");

  assert.match(parity, /pub\(crate\) async fn enforce_resolved_agent_monthly_budget/);
  assert.match(parity, /budget_warning_80/);
  assert.match(parity, /budget_hard_pause_100/);
  assert.match(httpApi, /use super::http_ops::\{[^}]*\benforce_runtime_budget_stop\b/);
  const stop = read("src/company_os/http_ops.rs").match(
    /async fn enforce_runtime_budget_stop\([\s\S]*?\n\}/,
  );
  assert.ok(
    stop?.[0].includes(
      "paperclip_parity::enforce_resolved_agent_monthly_budget(pool, company_id, &identity).await?;",
    ),
    "budget errors must stop execution",
  );
  assert.match(httpTasks, /enforce_runtime_budget_stop/);
  assert.match(worker, /enforce_runtime_budget_stop/);
  assert.match(externalDispatch, /hsm\.company_os\.external_runner\.instructions\.v1/);
  assert.match(externalDispatch, /company_tenant_jwt_keys/);
  assert.match(externalDispatch, /role_instruction_contract/);
});
