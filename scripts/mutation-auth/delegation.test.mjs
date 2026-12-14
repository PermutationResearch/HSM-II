import test from "node:test";
import assert from "node:assert/strict";
import { withFixture, assertGateRejects } from "./fixture.mjs";

test("gate fails closed when a revalidation-equivalent helper stops enforcing delegation", () => {
  withFixture(({ fixture, patch }) => {
    // The task-mutation family is registered as handler-owned on the strength of
    // `task_mutation_guard_tx` revalidating inside the caller's transaction. That helper is
    // accepted for what it does, not for its name, so dropping any of the three checks must
    // disqualify it and take every route relying on it down with it.
    patch("src/company_os/http_tasks.rs", (source) =>
      source.replace("if delegation_enforced_tx(tx, company_id)", "if always_allowed(company_id)"),
    );
    assertGateRejects(fixture, "no longer resolves identity, scope and delegation");
  });
});

test("gate fails closed when the trace-promotion guard stops enforcing delegation", () => {
  withFixture(({ fixture, patch }) => {
    // Proposal creation and verification release the middleware guard because
    // `trace_mutation_guard_tx` owns the same identity/scope/delegation checks.
    // Prove that the newly registered family loses eligibility if its delegated
    // trace-promotion authority check is weakened.
    patch("src/company_os/trace_skill_promotion.rs", (source) =>
      source.replace(
        "if delegation_enforced_tx(tx, company_id)",
        "if trace_delegation_was_not_enforced(company_id)",
      ),
    );
    assertGateRejects(fixture, "trace_mutation_guard_tx");
  });
});

test("gate fails closed when the trace-rerun guard stops revalidating admission", () => {
  withFixture(({ fixture, patch }) => {
    // The route wraps its inner handler to retain refusals. That extra call
    // boundary must not let an unguarded inner handler retain its authority.
    patch("src/company_os/trace_skill_promotion.rs", (source) =>
      source.replace(
        "let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(",
        "let (actor, governance) = admission_was_not_revalidated(",
      ),
    );
    assertGateRejects(fixture, "revalidation class trace-rerun-admission no longer holds");
  });
});

test("gate fails closed when the executor-credential class stops checking the credential", () => {
  withFixture(({ fixture, patch }) => {
    // executor-credential composes agent-principal with a tenant-bound daemon
    // credential. The credential check is what makes it stronger rather than a
    // rename of the class it wraps, so removing it must disqualify the class —
    // otherwise any principal token would authenticate as the executor.
    patch("src/company_os/bead_outbox.rs", (source) =>
      source.replaceAll("trusted_executor_for_company(headers, company_id)", "true"),
    );
    assertGateRejects(fixture, "revalidation class executor-credential no longer holds");
  });
});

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
