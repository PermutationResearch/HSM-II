import test from "node:test";
import assert from "node:assert/strict";
import { runInventory, root } from "./mutation-auth/fixture.mjs";

test("mutation authorization inventory proves the executable runtime boundary", () => {
  const result = runInventory();
  assert.equal(result.status, 0, result.stderr || result.stdout);
  const inventory = JSON.parse(result.stdout);
  assert.equal(inventory.summary.review_required, 0);
  assert.equal(inventory.summary.global_object_id_review, 0);
  assert.equal(inventory.summary.classification_errors, 0);
  assert.equal(inventory.summary.unmatched_scope_routes, 0);
  // Every mutation route now carries its own transaction-owned authorization, or is a classified
  // exception with verified evidence. This asserted `> 0` while the migration was in flight; the
  // end state is zero, and holding it there is what stops a new route from shipping with the
  // central guard as its only authority.
  assert.equal(inventory.summary.central_lock_guard_only, 0);
  assert.ok(inventory.summary.principal_guarded > 0);
  assert.ok(inventory.summary.classified_exceptions > 0);
  // The central admission signal must be live. A single drifted evidence string once collapsed
  // this to zero for every route, which silently disabled the whole classification.
  assert.ok(inventory.summary.central_admission_guarded > 0);
});

test("inventory resolves local route constants and qualified child handlers", () => {
  const result = runInventory(root, ["--all"]);
  assert.equal(result.status, 0, result.stderr || result.stdout);
  const inventory = JSON.parse(result.stdout);
  const base = "/api/company/companies/:company_id/human-access/outside-agents";
  const register = inventory.routes.find((row) => row.path === `${base}/clients`);
  assert.ok(register, "served outside-agent client route must retain its tenant prefix");
  assert.equal(register.handler_file, "src/company_os/outside_agents/clients.rs");
  const revoke = inventory.routes.find((row) => row.path === `${base}/grants/:grant_id/revoke`);
  assert.equal(revoke?.handler_file, "src/company_os/outside_agents/consent.rs");
  assert.equal(register.route_scope, "company_os:policy");
});

test("inventory resolves the runtime template scope before broader sibling scope rules", () => {
  const result = runInventory(root, ["--all"]);
  const inventory = JSON.parse(result.stdout);
  const application = inventory.routes.find(
    (row) =>
      row.path === "/api/company/companies/:company_id/extensions/applications" &&
      row.method === "POST",
  );
  assert.equal(application?.route_scope, "company_os:tools");
  const siblings = inventory.routes.filter(
    (row) => row.path.includes("/extensions/") && !row.path.endsWith("/applications"),
  );
  assert.ok(siblings.length > 0);
  assert.ok(siblings.every((row) => row.route_scope === "company_os:policy"));
});

test("inventory follows OpenUI delegation to the parent Surface authorization", () => {
  const result = runInventory();
  const inventory = JSON.parse(result.stdout);
  assert.ok(
    !inventory.classification_errors.some((error) => error.includes("/openui handle")),
    "a child using super::* must reach the parent handlers that own its writes",
  );
});
