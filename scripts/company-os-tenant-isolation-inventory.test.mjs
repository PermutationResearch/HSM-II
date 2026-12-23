import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

import {
  COVERAGE_CLASSES,
  INVENTORY_PATH,
  LANE_ROLES,
  SCHEMA,
  classifyTable,
  diffInventories,
  policyIsTenantBound,
  repositoryMigrationHead,
  summarize,
} from "./company-os-tenant-isolation-inventory.mjs";

const root = resolve(new URL("..", import.meta.url).pathname);
const inventory = JSON.parse(readFileSync(resolve(root, INVENTORY_PATH), "utf8"));
const rlsDocument = readFileSync(resolve(root, "docs/security/multi-tenancy-rls.md"), "utf8");

const tenantPolicy = {
  name: "tenant",
  command: "*",
  permissive: true,
  roles: [],
  using: "(company_id = app_current_company_id())",
  with_check: null,
};
const openPolicy = {
  name: "open",
  command: "r",
  permissive: true,
  roles: [],
  using: "true",
  with_check: null,
};

test("coverage classification names exactly what PostgreSQL enforces", () => {
  const scoped = { company_id_column: "not_null" };
  assert.equal(
    classifyTable({ ...scoped, rls_enabled: true, policies: [tenantPolicy] }),
    "enforced",
  );
  assert.equal(classifyTable({ ...scoped, rls_enabled: false, policies: [] }), "structural_only");
  assert.equal(classifyTable({ ...scoped, rls_enabled: true, policies: [] }), "rls_without_policy");
  assert.equal(
    classifyTable({ ...scoped, rls_enabled: false, policies: [tenantPolicy] }),
    "policy_without_rls",
  );
  assert.equal(
    classifyTable({ company_id_column: "absent", rls_enabled: true, policies: [tenantPolicy] }),
    "derived_scope",
  );
});

test("a policy counts as tenant-bound only when the signed tenant context decides it", () => {
  assert.equal(policyIsTenantBound(tenantPolicy), true);
  assert.equal(policyIsTenantBound(openPolicy), false);
  assert.equal(
    policyIsTenantBound({ ...openPolicy, with_check: "(company_id = app_current_company_id())" }),
    true,
  );
});

test("the committed inventory is bound to the repository migration head and carries no authority", () => {
  assert.equal(inventory.schema, SCHEMA);
  assert.equal(inventory.release_authority, "none");
  assert.equal(inventory.evidence_class, "schema_inventory");
  assert.equal(
    inventory.source.migration_head,
    repositoryMigrationHead(),
    `inventory was generated at ${inventory.source.migration_head} but the tree is at ${repositoryMigrationHead()}; regenerate with node scripts/company-os-tenant-isolation-inventory.mjs --database-url <url> --write ${INVENTORY_PATH}`,
  );
  assert.match(inventory.source.tenant_context_function_sha256, /^[0-9a-f]{64}$/);
  const serialized = JSON.stringify(inventory);
  assert.doesNotMatch(
    serialized,
    /postgres(ql)?:\/\//,
    "the inventory must not record a database URL",
  );
  assert.doesNotMatch(serialized, /password/i, "the inventory must not record credentials");
});

test("every table row is internally consistent with the classifier and the summary", () => {
  const names = inventory.tables.map((table) => table.table);
  assert.deepEqual(names, [...names].sort(), "tables must be sorted by name");
  assert.equal(new Set(names).size, names.length, "table names must be unique");
  for (const table of inventory.tables) {
    assert.ok(
      COVERAGE_CLASSES.includes(table.coverage),
      `${table.table}: unknown coverage ${table.coverage}`,
    );
    assert.equal(
      table.coverage,
      classifyTable(table),
      `${table.table}: coverage does not match its RLS state`,
    );
    assert.deepEqual(
      Object.keys(table.grants).sort(),
      [...LANE_ROLES].sort(),
      `${table.table}: grants must cover every lane role`,
    );
    for (const policy of table.policies) {
      assert.equal(
        policy.tenant_bound,
        policyIsTenantBound(policy),
        `${table.table}.${policy.name}: tenant_bound flag is stale`,
      );
    }
  }
  assert.deepEqual(inventory.summary, summarize(inventory.tables, inventory.roles));
  assert.equal(
    inventory.summary.enforced +
      inventory.summary.structural_only +
      inventory.summary.rls_without_policy +
      inventory.summary.policy_without_rls +
      inventory.summary.derived_scope,
    inventory.summary.scoped_tables,
  );
});

test("no database authority lane can bypass row-level security", () => {
  assert.deepEqual(inventory.summary.lane_roles_with_bypass, []);
  for (const role of inventory.roles) {
    if (LANE_ROLES.includes(role.role)) {
      assert.equal(role.superuser, false, `${role.role} must not be a superuser`);
      assert.equal(role.bypass_rls, false, `${role.role} must not bypass RLS`);
    }
  }
  assert.deepEqual(
    inventory.summary.enforced_without_tenant_predicate,
    [],
    "every enforced table needs a tenant-bound policy",
  );
  // Policies that do not consult the signed tenant context widen reads across
  // companies. Two reasons are declared: the analytical read on spend_events
  // (migrations/20260911020000__spend_events_tenant_write_rls.sql), and two
  // tables whose runtime handlers do not all set a context yet, where only the
  // read-only lane is bound (migrations/20261209010000__analytics_source_tenant_rls.sql).
  // Adding another requires extending this allowlist in review.
  const declaredCrossTenantPolicies = [
    ["company_business_sources", "company_business_sources_unchanged_access"],
    ["company_orders", "company_orders_unchanged_access"],
    ["spend_events", "spend_events_global_read"],
  ];
  const crossTenantPolicies = inventory.tables.flatMap((table) =>
    table.policies
      .filter((policy) => !policy.tenant_bound)
      .map((policy) => [table.table, policy.name]),
  );
  assert.deepEqual(
    crossTenantPolicies,
    declaredCrossTenantPolicies,
    "undeclared policy without a tenant predicate",
  );
  // Permissive policies are ORed, so an open one for every command cancels a tenant-bound one beside it.
  const cancelled = inventory.tables
    .filter(
      (table) =>
        table.policies.some(
          (policy) => policy.permissive && policy.command === "*" && !policy.tenant_bound,
        ) && table.policies.some((policy) => policy.permissive && policy.tenant_bound),
    )
    .map((table) => table.table);
  assert.deepEqual(cancelled, [], "an open policy cancels this table's tenant isolation");
  assert.equal(
    inventory.summary.rls_without_policy,
    0,
    "an RLS table without a policy is an accidental deny-all",
  );
  assert.equal(inventory.summary.policy_without_rls, 0, "a policy on a table without RLS is inert");
});

test("drift detection reports new, changed, and removed scoped tables and posture changes", () => {
  const fresh = JSON.parse(JSON.stringify(inventory));
  assert.deepEqual(diffInventories(inventory, fresh), []);

  fresh.tables.push({ ...fresh.tables[0], table: "zz_new_table", coverage: "structural_only" });
  fresh.tables[1] = { ...fresh.tables[1], rls_enabled: !fresh.tables[1].rls_enabled };
  const removed = fresh.tables.splice(2, 1)[0];
  fresh.source.migration_head = "99999999999999";
  fresh.roles = fresh.roles.map((role) =>
    role.role === "hsm_company_runtime" ? { ...role, bypass_rls: true } : role,
  );

  const problems = diffInventories(inventory, fresh);
  assert.ok(
    problems.some((line) => line.includes("migration head")),
    problems.join("\n"),
  );
  assert.ok(
    problems.some((line) => line.includes("zz_new_table")),
    problems.join("\n"),
  );
  assert.ok(
    problems.some((line) => line.startsWith(`table drifted: ${fresh.tables[1].table}`)),
    problems.join("\n"),
  );
  assert.ok(
    problems.some((line) => line.includes(removed.table)),
    problems.join("\n"),
  );
  assert.ok(
    problems.some((line) => line.includes("role bypass")),
    problems.join("\n"),
  );
});

test("the tenancy document cites the inventory at the same head with the same counts", () => {
  assert.ok(
    rlsDocument.includes(INVENTORY_PATH),
    "multi-tenancy-rls.md must point at the inventory file",
  );
  assert.ok(
    rlsDocument.includes(inventory.source.migration_head),
    "multi-tenancy-rls.md must name the inventory's migration head",
  );
  assert.ok(
    rlsDocument.includes(`${inventory.summary.structural_only} `) &&
      rlsDocument.includes(`${inventory.summary.enforced} `),
    "multi-tenancy-rls.md must state the current enforced and structural-only counts",
  );
});
