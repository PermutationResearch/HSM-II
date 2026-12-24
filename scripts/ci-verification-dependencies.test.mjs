import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";

test("impact report follows real dispatch, approval and field handlers without assuming receipts", () => {
  const field = "src/company_os/customer_intake/field_outcome.rs";
  const unrelated = "scripts/ci-budget.mjs";
  const report = JSON.parse(
    execFileSync(
      process.execPath,
      [
        "scripts/ci-verification-dependencies.mjs",
        field,
        "src/company_os/decision_action_bindings_http.rs",
        unrelated,
      ],
      { encoding: "utf8" },
    ),
  );
  const outcome = report.routes.find((x) => x.handlerFile === field);
  assert.deepEqual(outcome.entities, ["company_id", "request_id"]);
  assert.equal(outcome.scope, "company_os:customers");
  assert.equal(outcome.registration, "src/company_os/customer_intake.rs");
  assert.equal(outcome.receipt, "attest_field_outcome");
  assert.ok(
    report.routes.some((x) => x.entities.includes("episode_id") && x.path.endsWith("/executions")),
  );
  assert.deepEqual(report.unmapped, [unrelated]);
  for (const id of ["rust:app", "rust:crates"]) assert.ok(report.suites.includes(id), id);
});
