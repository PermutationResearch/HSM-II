import test from "node:test";
import assert from "node:assert/strict";
import { runInventory, withFixture, assertGateRejects } from "./fixture.mjs";

test("gate fails closed when a classified handler drops its atomic receipt contract", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/self_improvement.rs", (source) =>
      source.replace(
        "    let operation = prepare_weekly_platform_operation(",
        "    let operation = legacy_unreceipted_prepare(",
      ),
    );
    assertGateRejects(fixture, "prepare_weekly_platform_operation");
  });
});

test("nested navigator admission still requires the actual scoped lock and revalidation", () => {
  withFixture(({ fixture, patch }) => {
    const restore = patch("src/company_os/company_navigator/lifecycle.rs", (source) =>
      source.replace(
        "crate::company_os::http_api::lock_mutation_authority_tx(tx, company_id, scope)",
        "removed_authority_lock(tx, company_id, scope)",
      ),
    );
    assertGateRejects(fixture, "admit_tx_with_scope");
    restore();
    patch("src/company_os/company_navigator/lifecycle.rs", (source) =>
      source.replace(
        "crate::company_os::http_api::revalidate_mutation_admission_tx(",
        "removed_principal_revalidation(",
      ),
    );
    assertGateRejects(fixture, "admit_tx_with_scope");
  });
});

test("surface pool admission loses its proof when principal revalidation is removed", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/surfaces.rs", (source) =>
      source.replace(
        "super::http_api::revalidate_mutation_admission_tx(&mut tx, headers, admission, SCOPE)",
        "removed_principal_revalidation(&mut tx, headers, admission, SCOPE)",
      ),
    );
    assertGateRejects(fixture, "admitted_tx");
  });
});

test("workflow frame scope wrapper cannot hide removal of its canonical lock", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/workflow_frames.rs", (source) =>
      source.replace(
        "super::http_api::lock_mutation_authority_tx(&mut tx, company_id, scope)",
        "removed_authority_lock(&mut tx, company_id, scope)",
      ),
    );
    assertGateRejects(fixture, "begin_write_with_scope");
  });
});

test("protected human authority preserves the existing public inventory boundary", () => {
  const result = runInventory();
  assert.equal(result.status, 0, result.stderr || result.stdout);
  assert.equal(JSON.parse(result.stdout).summary.classification_errors, 0);
});
