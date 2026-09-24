import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

import { judge, LANE_ROLES, OWNER_ROLE, parseProbeOutput, SCHEMA } from "./company-os-tenant-isolation-probe.mjs";

test("probe output skips psql command tags and requires the effective role", () => {
  const out = "BEGIN\nSET\nCREATE FUNCTION\nSET\nhsm_company_runtime\tbootstrap\nfirst_table\t2\nsecond_table\t0\nROLLBACK\n";
  const parsed = parseProbeOutput(out, "hsm_company_runtime", ["first_table", "second_table"]);
  assert.equal(parsed.currentUser, "hsm_company_runtime");
  assert.equal(parsed.sessionUser, "bootstrap");
  assert.equal(parsed.counts.get("first_table"), 2);
  assert.throws(() => parseProbeOutput(out, "hsm_company_executor", ["first_table"]), /identity missing/);
});

const root = resolve(new URL("..", import.meta.url).pathname);
const evidenceDir = resolve(root, "docs/company-os/evidence/tenant-isolation");
const inventory = JSON.parse(readFileSync(resolve(root, "config/company-os-tenant-isolation-inventory.v1.json"), "utf8"));

const tenantPolicy = { name: "tenant", command: "*", permissive: true, tenant_bound: true };
const inv = new Map([
  ["enforced_t", { coverage: "enforced", rls_forced: false, policies: [tenantPolicy] }],
  ["forced_t", { coverage: "enforced", rls_forced: true, policies: [tenantPolicy] }],
  ["open_t", { coverage: "enforced", rls_forced: false, policies: [tenantPolicy, { name: "global", command: "r", permissive: true, tenant_bound: false }] }],
  ["structural_t", { coverage: "structural_only", rls_forced: false, policies: [] }],
]);
const tables = [...inv.keys()];
const baseline = new Map([["enforced_t", 12], ["forced_t", 3], ["open_t", 5], ["structural_t", 9]]);

function counts(map) {
  return { currentUser: "x", sessionUser: "hsm", counts: new Map(Object.entries(map)) };
}

test("a leak under absent or forged context, or a signed mismatch, fails the lane", () => {
  const clean = {
    absent: counts({ enforced_t: 0, forced_t: 0, open_t: 7, structural_t: 9 }),
    forged: counts({ enforced_t: 0, forced_t: 0, open_t: 7, structural_t: 9 }),
    signed: counts({ enforced_t: 12, forced_t: 3, open_t: 5, structural_t: 9 }),
  };
  const ok = judge({ tables, inventoryById: inv, baseline, results: { hsm_company_runtime: clean } }).hsm_company_runtime;
  assert.equal(ok.verdict, "pass");
  assert.deepEqual(ok.declared_cross_tenant_reads, ["open_t"], "the declared global read is reported, not counted as a leak");
  assert.equal(ok.structural_readable_without_context, 1);
  assert.equal(ok.enforced_signed_rows_seen, 2);

  const leaky = JSON.parse(JSON.stringify({ ...clean }), (k, v) => v);
  leaky.absent = counts({ enforced_t: 4, forced_t: 0, open_t: 7, structural_t: 9 });
  leaky.forged = counts({ enforced_t: 0, forced_t: 2, open_t: 7, structural_t: 9 });
  leaky.signed = counts({ enforced_t: 11, forced_t: 3, open_t: 5, structural_t: 9 });
  const bad = judge({ tables, inventoryById: inv, baseline, results: { hsm_company_runtime: leaky } }).hsm_company_runtime;
  assert.equal(bad.verdict, "fail");
  assert.deepEqual(bad.enforced_absent_leaks, [{ table: "enforced_t", rows: 4 }]);
  assert.deepEqual(bad.enforced_forged_leaks, [{ table: "forced_t", rows: 2 }]);
  assert.deepEqual(bad.enforced_signed_mismatches, [{ table: "enforced_t", signed: 11, expected: 12 }]);
});

test("owner bypass on NO FORCE tables is reported for the migration owner, never for a lane", () => {
  const ownerReads = {
    absent: counts({ enforced_t: 12, forced_t: 0, open_t: 7, structural_t: 9 }),
    forged: counts({ enforced_t: 12, forced_t: 0, open_t: 7, structural_t: 9 }),
    signed: counts({ enforced_t: 12, forced_t: 3, open_t: 5, structural_t: 9 }),
  };
  const owner = judge({ tables, inventoryById: inv, baseline, results: { [OWNER_ROLE]: ownerReads } })[OWNER_ROLE];
  assert.equal(owner.verdict, "pass");
  assert.deepEqual(owner.owner_bypass_without_force, ["enforced_t"]);
  const lane = judge({ tables, inventoryById: inv, baseline, results: { hsm_company_runtime: ownerReads } }).hsm_company_runtime;
  assert.equal(lane.verdict, "fail", "the same reads from a serving lane are a leak");
});

test("the newest committed probe evidence passes for every lane at the inventory head", () => {
  const files = readdirSync(evidenceDir).filter((name) => name.endsWith("-database-layer-probe.json")).sort();
  assert.ok(files.length > 0, "no probe evidence committed");
  const evidence = JSON.parse(readFileSync(resolve(evidenceDir, files.at(-1)), "utf8"));
  assert.equal(evidence.schema, SCHEMA);
  assert.equal(evidence.release_authority, "none");
  assert.equal(evidence.source.migration_head, inventory.source.migration_head, "probe evidence must be at the inventory's migration head");
  assert.equal(evidence.summary.lane_verdict, "pass");
  for (const role of LANE_ROLES) {
    assert.equal(evidence.roles[role].verdict, "pass", `${role} must pass`);
    assert.equal(evidence.roles[role].current_user, role, `${role} must be the effective database role`);
    assert.equal(typeof evidence.roles[role].session_user, "string", `${role} must record its login role`);
    assert.ok(evidence.roles[role].session_user.length > 0, `${role} login role must be nonempty`);
    assert.deepEqual(evidence.roles[role].enforced_absent_leaks, []);
    assert.deepEqual(evidence.roles[role].enforced_forged_leaks, []);
  }
  assert.ok(evidence.roles.hsm_company_runtime.enforced_signed_rows_seen > 0, "the signed case must actually read rows, or the positive proof is vacuous");
  assert.ok(evidence.roles.hsm_company_runtime.structural_readable_without_context > 0, "the structural gap must be recorded honestly");
});
