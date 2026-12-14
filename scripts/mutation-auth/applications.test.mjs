import test from "node:test";
import { withFixture, assertGateRejects, ADMISSION_PATH } from "./fixture.mjs";

for (const [name, file, before, after, diagnostic] of [
  [
    "token-bound company",
    "src/company_os/extension_transport.rs",
    "invocation.token.company_id != self.company_id",
    "false",
    "/extensions/applications",
  ],
  [
    "state transaction authority",
    "src/company_os/extension_state.rs",
    "verify_capability_token_tx(tx, extension_row_id, context, token, Utc::now()).await?;",
    "unverified_state_token(tx, extension_row_id, context, token, Utc::now()).await?;",
    "authorize_state_tx",
  ],
  [
    "resource authority",
    "src/company_os/extension_state.rs",
    "require_token_resource(token, required_capability, effect, resource)?;",
    "unchecked_state_resource(token, required_capability, effect, resource)?;",
    "authorize_state_tx",
  ],
  [
    "refusal receipt",
    "src/company_os/extension_transport.rs",
    "extension_application_refused",
    "unreceipted_application_refusal",
    "extension_application_refused",
  ],
]) {
  test(`application invocation must retain ${name}`, () => {
    withFixture(({ fixture, patch }) => {
      patch(file, (source) => source.replaceAll(before, after));
      assertGateRejects(fixture, diagnostic);
    });
  });
}

test("application route cannot silently reacquire a central handler lifetime lock", () => {
  withFixture(({ fixture, patch }) => {
    patch(ADMISSION_PATH, (source) =>
      source.replace(
        '    MutationRoutePattern::method_template(\n        "POST",\n        "/api/company/companies/*/extensions/applications",\n    ),\n',
        "",
      ),
    );
    assertGateRejects(fixture, "lock lifetime regressed");
  });
});

test("memory candidate publication cannot retain handler-owned status without its transaction guard", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/memory_review.rs", (source) =>
      source.replace("memory_mutation_guard_tx(&mut tx,", "unreviewed_memory_guard(&mut tx,"),
    );
    assertGateRejects(fixture, "review_candidate_tx");
  });
});

test("gate fails closed when tenant authority is allowed to reach a global route", () => {
  withFixture(({ fixture, patch }) => {
    // Restores the older, weaker contract in which a delegated wildcard sufficed for a global
    // mutation instead of a separately registered platform principal.
    patch(ADMISSION_PATH, (source) =>
      source.replace(
        "configured platform authority required for global mutation",
        "wildcard delegation required",
      ),
    );
    assertGateRejects(fixture, "configured platform authority required for global mutation");
  });
});

test("gate fails closed when the separate platform principal path is removed", () => {
  withFixture(({ fixture, patch }) => {
    patch(ADMISSION_PATH, (source) =>
      source.replaceAll("verified_platform_principal(headers)", "platform_actor_stub()"),
    );
    assertGateRejects(fixture, "verified_platform_principal(headers)");
  });
});

test("gate fails closed when required evidence survives only in test code", () => {
  withFixture(({ fixture, patch }) => {
    // Deleting the production check while a #[cfg(test)] module still mentions the string used to
    // satisfy the gate, because evidence was matched against raw file contents.
    patch(
      ADMISSION_PATH,
      (source) =>
        `${source.replace(
          "configured platform authority required for global mutation",
          "PLACEHOLDER_DENY_MSG",
        )}\n#[cfg(test)]\nmod gate_bypass_probe {\n    const _S: &str = "configured platform authority required for global mutation";\n}\n`,
    );
    assertGateRejects(fixture, "configured platform authority required for global mutation");
  });
});
