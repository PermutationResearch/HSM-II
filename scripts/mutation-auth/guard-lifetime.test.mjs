import test from "node:test";
import { withFixture, assertGateRejects, ADMISSION_PATH } from "./fixture.mjs";

test("gate fails closed when the work-package guard stops reading delegation policy", () => {
  withFixture(({ fixture, patch }) => {
    // Work-package handlers split the policy read from the receipt-authoring refusal because the
    // latter consumes and may commit the caller transaction. The shared guard must still read the
    // policy in that transaction and pass the result into `enforce_delegation_or_deny`; otherwise
    // all five handler-owned routes keep their lock but lose the delegation half of revalidation.
    patch("src/company_os/work_package_api.rs", (source) =>
      source.replace(
        "let enforced = delegation_enforced_tx(tx, company_id)",
        "let enforced = delegation_policy_was_not_read(company_id)",
      ),
    );
    assertGateRejects(fixture, "work_package_mutation_guard_tx");
  });
});

test("gate fails closed when a work-package handler discards the guard policy result", () => {
  withFixture(({ fixture, patch }) => {
    // Keeping the policy read while replacing its direct consumer with a literal used to leave
    // the inventory green. This mutation preserves the guard's shape and changes only the value
    // reaching denial enforcement, so the propagation invariant is the only thing that catches it.
    patch("src/company_os/work_package_api.rs", (source) =>
      source.replace("SCOPE_DAEMON, &governance, enforced)", "SCOPE_DAEMON, &governance, false)"),
    );
    assertGateRejects(fixture, "does not propagate delegation policy");
  });
});

test("gate fails closed when the task-mutation family loses its authority lock", () => {
  withFixture(({ fixture, patch }) => {
    // The whole family is registered on one shared lock call; losing it un-serializes all of them
    // at once, which is exactly the blast radius that makes the shared-helper approach worth
    // gating tightly.
    patch("src/company_os/http_tasks.rs", (source) =>
      source.replace(
        "    super::http_api::lock_mutation_authority_tx(\n" +
          "        tx,\n        company_id,\n" +
          "        super::work_package_governance::SCOPE_TASKS,\n    )\n    .await?;\n",
        "",
      ),
    );
    assertGateRejects(fixture, "does not take the canonical authority lock");
  });
});

test("gate fails closed when a route stops releasing the central guard", () => {
  withFixture(({ fixture, patch }) => {
    // Removing a pattern from NON_MUTATING_ADMISSION_ROUTES puts its route back under a guard held
    // across the handler. Nothing else in the gate notices — the route keeps its classification and
    // its evidence — so only the lock-lifetime ratchet stands between that and a silent return of
    // the deadlock this whole migration removed.
    patch(ADMISSION_PATH, (source) =>
      source.replace(
        '    MutationRoutePattern::template("/api/company/companies/*/workspace/document-parse"),\n',
        "",
      ),
    );
    assertGateRejects(fixture, "lock lifetime regressed");
  });
});

test("gate fails closed when the lock-lifetime ratchet is left slack", () => {
  withFixture(({ fixture, patch }) => {
    // An improvement that is not written down leaves room for a later regression to hide in, so
    // the ratchet refuses to sit above the real figure.
    patch("config/company-os-mutation-auth-classifications.json", (source) =>
      source.replace(
        /"guard_held_across_handler_baseline": \d+/,
        '"guard_held_across_handler_baseline": 400',
      ),
    );
    assertGateRejects(fixture, "lock lifetime improved");
  });
});

test("gate fails closed when a mutating route claims to be non-mutating", () => {
  withFixture(({ fixture, patch }) => {
    // A route in NON_MUTATING_ADMISSION_ROUTES loses the central guard with nothing re-taking the
    // authority lock. The only thing making that safe is its no-mutation classification, so a
    // route that writes must never be admitted to that registry.
    patch(ADMISSION_PATH, (source) =>
      source.replace(
        '    MutationRoutePattern::template("/api/company/companies/*/workspace/colgrep"),\n',
        '    MutationRoutePattern::template("/api/company/companies/*/workspace/colgrep"),\n' +
          '    MutationRoutePattern::template("/api/company/companies/*/thread-sessions"),\n',
      ),
    );
    assertGateRejects(fixture, "is not classified as performing no mutation");
  });
});

test("gate fails closed on a non-mutating pattern that matches no route", () => {
  withFixture(({ fixture, patch }) => {
    patch(ADMISSION_PATH, (source) =>
      source.replace(
        'MutationRoutePattern::template("/api/company/companies/*/workspace/colgrep")',
        'MutationRoutePattern::template("/api/company/companies/*/workspace/colgrepp")',
      ),
    );
    assertGateRejects(fixture, "non-mutating admission pattern matches no mutation route");
  });
});
