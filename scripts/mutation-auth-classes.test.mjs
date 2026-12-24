import assert from "node:assert/strict";
import test from "node:test";
import {
  ADMISSION_PATH,
  assertGateRejects,
  checkSharedCopyIsClean,
  withFixture,
} from "./lib/mutation-auth-fixture.mjs";

test("gate fails closed when the admin-only class stops checking the owner/admin role", () => {
  withFixture(({ fixture, patch }) => {
    // The admin-only class exists so admission-control and canary routes are not
    // forced through the generic delegation triple. What makes it an authority
    // model at all is the ACTIVE owner/admin row check — delete that and the class
    // authenticates anyone, so it must stop qualifying.
    //
    // replaceAll, not replace: admission_control.rs carries this identical SQL in
    // two functions, and mutating only the first left `require_company_admin`'s own
    // check intact — the proof passed while testing nothing.
    patch("src/company_os/admission_control.rs", (source) =>
      source.replaceAll("lower(role) IN ('owner','admin')", "lower(role) IN ('anyone')"),
    );
    assertGateRejects(fixture, "revalidation class admin-only no longer holds");
  });
});

test("gate fails closed when the agent-principal class loses its row-locked identity binding", () => {
  withFixture(({ fixture, patch }) => {
    // D1 introduced named authority classes so daemons and admins are not forced through
    // the generic delegation triple. A class must be as unforgiving as the triple it
    // replaces: `require_company_agent_principal_tx` qualifies only while it still binds
    // the presented token to a LIVE agent row under a share lock. Drop that lock and the
    // identity can be revoked between the check and the mutation, so the class must stop
    // qualifying and take its routes with it.
    patch("src/company_os/work_package_governance.rs", (source) =>
      source.replace('"SELECT company_principal_agent_lock($1,$2,$3)"', '"SELECT NULL::uuid"'),
    );
    assertGateRejects(fixture, "revalidation class agent-principal no longer holds");
  });
});

test("gate fails closed when the agent-principal lock routine stops taking its share lock", () => {
  withFixture(({ fixture, patch }) => {
    // D1 introduced named authority classes so daemons and admins are not forced through
    // the generic delegation triple. A class must be as unforgiving as the triple it
    // replaces: `require_company_agent_principal_tx` qualifies only while it still binds
    // the presented token to a LIVE agent row under a share lock. That lock now lives in the
    // SECURITY DEFINER routine because the runtime role cannot take it directly; remove the SQL
    // proof in the latest hardening migration that the runtime actually installs.
    // Earlier definitions remain immutable historical inputs. Without the current
    // lock an identity can be revoked between check and mutation, so this class
    // must stop qualifying and take its routes with it.
    patch("migrations/20260810178000__authority_boundary_hardening.sql", (source) => {
      const routine = source.indexOf(
        "CREATE OR REPLACE FUNCTION public.company_principal_agent_lock",
      );
      assert.ok(routine >= 0, "company_principal_agent_lock migration must exist");
      return (
        source.slice(0, routine) + source.slice(routine).replace("FOR SHARE OF token, agent", "")
      );
    });
    assertGateRejects(fixture, "revalidation class agent-principal no longer holds");
  });
});

test("gate fails closed when the agent-principal class stops requiring a principal token", () => {
  withFixture(({ fixture, patch }) => {
    // The other half of the class: a transport bearer must not satisfy it. If the helper
    // stops insisting the auth mode is an actual principal token, the class is weaker than
    // the generic triple and must be refused.
    patch("src/company_os/work_package_governance.rs", (source) =>
      source.replace('!= Some("principal_token")', '!= Some("any_bearer_will_do")'),
    );
    assertGateRejects(fixture, "revalidation class agent-principal no longer holds");
  });
});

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

checkSharedCopyIsClean();
