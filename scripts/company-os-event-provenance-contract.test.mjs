import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");

async function source(relativePath) {
  return readFile(join(root, relativePath), "utf8");
}

test("core tenant helper installs all event provenance settings locally", async () => {
  const tenant = await source("crates/company-os-core/src/tenant.rs");

  assert.match(tenant, /pub async fn set_event_provenance_guc\(/);
  assert.match(tenant, /set_config\('hsm\.event_causation_id',\$1,true\)/);
  assert.match(tenant, /set_config\('hsm\.event_correlation_id',\$2,true\)/);
  assert.match(tenant, /set_config\('hsm\.event_idempotency_key',\$3,true\)/);
  assert.match(
    tenant,
    /set_config\('hsm\.event_idempotency_key',\$3,true\)[\s\S]*\.execute\(&mut \*\*tx\)/,
  );
});

test("HTTP admission installs provenance after signed tenant binding", async () => {
  const httpOps = await source("src/company_os/http_ops.rs");
  const tenantBinding = httpOps.indexOf("company_set_tenant_context");
  const provenance = httpOps.indexOf("event_provenance::install_from_headers_tx");
  const principalBranch = httpOps.indexOf("if admission.platform_authority");

  assert.ok(tenantBinding >= 0, "mutation revalidation must bind the tenant");
  assert.ok(provenance > tenantBinding, "provenance must follow tenant binding");
  assert.ok(principalBranch > provenance, "provenance must precede principal revalidation");
});

test("task authority path installs the same envelope for task mutations", async () => {
  const tasks = await source("src/company_os/http_tasks.rs");
  const guardStart = tasks.indexOf("async fn task_mutation_guard_tx(");
  const guardEnd = tasks.indexOf("\n}\n", guardStart);
  const guard = tasks.slice(guardStart, guardEnd);

  assert.ok(guardStart >= 0, "task mutation guard must exist");
  assert.match(
    guard,
    /task_authority_guard_tx\(tx, company_id, headers, claimed_actor, default_actor, true\)\.await/,
  );
  const start = tasks.indexOf("async fn task_authority_guard_tx(");
  assert.ok(start >= 0);
  const authority = tasks.slice(start, tasks.indexOf("\n}\n", start));
  assert.match(
    authority,
    /event_provenance::install_from_headers_tx\(tx, headers\)\.await\?;[\s\S]*lock_mutation_authority_tx\(/,
  );
});

test("memory entry and edge authority path installs the same envelope", async () => {
  const memory = await source("src/company_os/company_memory.rs");
  const guardStart = memory.indexOf("async fn memory_mutation_guard_tx(");
  const guardEnd = memory.indexOf("\n}\n", guardStart);
  const guard = memory.slice(guardStart, guardEnd);

  assert.ok(guardStart >= 0, "memory mutation guard must exist");
  assert.match(guard, /event_provenance::install_from_headers_tx\(tx, headers\)/);
});

test("work-package authority path envelopes all authored operational writes", async () => {
  const workPackages = await source("src/company_os/work_package_api.rs");
  const guardStart = workPackages.indexOf("async fn work_package_mutation_guard_tx(");
  const guardEnd = workPackages.indexOf("\n}\n", guardStart);
  const guard = workPackages.slice(guardStart, guardEnd);

  assert.ok(guardStart >= 0, "work-package mutation guard must exist");
  assert.match(guard, /event_provenance::install_from_headers_tx\(tx, headers\)/);
});

test("authority administration guards preserve command provenance", async () => {
  const workPackages = await source("src/company_os/work_package_api.rs");
  for (const name of [
    "work_package_admin_principal_tx",
    "work_package_lifecycle_guard_tx",
    "signing_key_admin_guard_tx",
  ]) {
    const guardStart = workPackages.indexOf(`async fn ${name}(`);
    const guardEnd = workPackages.indexOf("\n}\n", guardStart);
    const guard = workPackages.slice(guardStart, guardEnd);
    assert.ok(guardStart >= 0, `${name} must exist`);
    assert.match(guard, /event_provenance::install_from_headers_tx\(tx, headers\)/);
  }
});

test("goal-graph materialization envelopes its goal and task writes", async () => {
  const goalGraph = await source("src/company_os/goal_graph.rs");
  const guardStart = goalGraph.indexOf("async fn goal_graph_mutation_guard_tx(");
  const guardEnd = goalGraph.indexOf("\n}\n", guardStart);
  const guard = goalGraph.slice(guardStart, guardEnd);

  assert.ok(guardStart >= 0, "goal graph mutation guard must exist");
  assert.match(guard, /event_provenance::install_from_headers_tx\(tx, headers\)/);
});

test("request-backed runtime mesh dispatch envelopes operational writes", async () => {
  const runtimeMesh = await source("src/company_os/runtime_mesh.rs");
  const guardStart = runtimeMesh.indexOf("async fn runtime_mesh_dispatch_guard_tx(");
  const guardEnd = runtimeMesh.indexOf("\n}\n", guardStart);
  const guard = runtimeMesh.slice(guardStart, guardEnd);

  assert.ok(guardStart >= 0, "runtime mesh dispatch guard must exist");
  assert.match(guard, /DispatchPrincipalSource::Request\(headers\)/);
  assert.match(guard, /event_provenance::install_from_headers_tx\(tx, headers\)/);
});

test("named goal and project routes retain the governed admission boundary", async () => {
  const goals = await source("src/company_os/http_goals.rs");
  const companies = await source("src/company_os/http_companies.rs");

  for (const route of ["create_goal", "patch_goal"]) {
    assert.match(
      goals,
      new RegExp(`async fn ${route}\\([\\s\\S]*?revalidate_mutation_admission_tx`),
    );
  }
  for (const route of ["create_project", "patch_project"]) {
    assert.match(
      companies,
      new RegExp(`async fn ${route}\\([\\s\\S]*?revalidate_mutation_admission_tx`),
    );
  }
});

test("Paperclip DRI sync keeps organization writes inside the governed transaction", async () => {
  const sync = await source("src/company_os/paperclip_sync.rs");
  const companies = await source("src/company_os/http_companies.rs");

  assert.match(sync, /pub async fn sync_paperclip_dris_in_tx\(/);
  assert.match(sync, /\.execute\(&mut \*\*transaction\)/);
  assert.match(companies, /sync_paperclip_dris_in_tx\(&mut tx, company_id, entries\)/);
  assert.doesNotMatch(companies, /sync_paperclip_dris\(pool, company_id, entries\)/);
});

test("HTTP envelope validates optional retry keys and supplies both request identifiers", async () => {
  const provenance = await source("src/company_os/event_provenance.rs");

  assert.match(provenance, /const IDEMPOTENCY_HEADER: &str = "idempotency-key"/);
  assert.match(provenance, /const CAUSATION_HEADER: &str = "x-causation-id"/);
  assert.match(provenance, /const CORRELATION_HEADER: &str = "x-correlation-id"/);
  assert.match(provenance, /MAX_IDEMPOTENCY_KEY_BYTES: usize = 512/);
  assert.match(provenance, /Uuid::new_v4/);
  assert.match(provenance, /let idempotency_key = header_text\(headers, IDEMPOTENCY_HEADER\)\?;/);
  assert.match(
    provenance,
    /if let Some\(key\) = idempotency_key\.as_deref\(\)\s*\{\s*if key\.len\(\) > MAX_IDEMPOTENCY_KEY_BYTES\s*\{\s*return Err\(invalid_header/,
  );
  assert.match(
    provenance,
    /parse_uuid\(causation, CAUSATION_HEADER\)\?\.unwrap_or_else\(Uuid::new_v4\)/,
  );
  assert.match(
    provenance,
    /parse_uuid\(correlation, CORRELATION_HEADER\)\?\.unwrap_or_else\(Uuid::new_v4\)/,
  );
});
