import assert from "node:assert/strict";
import test from "node:test";
import {
  ADMISSION_PATH,
  assertGateRejects,
  checkSharedCopyIsClean,
  root,
  runInventory,
  withFixture,
} from "./lib/company-os-mutation-auth-fixture.mjs";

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

test("a route that stops using the shared transaction guard is named and refused", () => {
  withFixture(({ fixture, patch }) => {
    // The certification routes reach the guard through a `use crate::` path.
    patch("src/company_os/governed_analytics/certifications/handlers.rs", (source) =>
      source.replaceAll("compiled::compiled_mutation_tx(", "compiled::plain_tx("),
    );
    const result = runInventory(fixture);
    assert.equal(result.status, 1, "the central guard alone must not pass --check");
    const base = "POST /api/company/companies/:company_id/governed-analytics/certifications";
    assert.deepEqual(JSON.parse(result.stdout).central_lock_guard_only_routes, [
      `${base} -> create_certificate`,
      `${base}/:certificate_id/deprecate -> deprecate_certificate`,
    ]);
  });
});

test("outside-agent routes cannot borrow an unrelated same-named handler", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/outside_agents.rs", (source) =>
      source.replace("post(clients::register)", "post(unregistered::register)"),
    );
    assertGateRejects(fixture, "/outside-agents/clients");
  });
});

test("outside-agent special authority fails when its reachable bridge verifier is removed", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/outside_agents.rs", (source) =>
      source.replace(
        "verify_principal_token_read_only_tx(tx, company, token)",
        "unverified_bridge_principal(tx, company, token)",
      ),
    );
    assertGateRejects(fixture, "authenticate");
  });
});

test("outside-agent human consent cannot lose its protected authority row lock", () => {
  withFixture(({ fixture, patch }) => {
    patch("migrations/20261013020000__outside_agent_consent.sql", (source) =>
      source.replace("FOR SHARE OF m,h,a,d", ""),
    );
    assertGateRejects(fixture, "company_outside_agent_human_authority");
  });
});

test("outside-agent grant liveness cannot discard the sealed human authority epoch", () => {
  withFixture(({ fixture, patch }) => {
    patch("migrations/20261013020000__outside_agent_consent.sql", (source) =>
      source.replace("AND he.epoch=g.human_identity_epoch", ""),
    );
    assertGateRejects(fixture, "company_outside_agent_grant_is_live");
  });
});

for (const [name, before, after, diagnostic] of [
  [
    "PKCE",
    "URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())) == challenge",
    "true",
    "verify_pkce",
  ],
  ["action mode allowlist", 'mode == "manage_chats"', "true", "tool_allowed"],
]) {
  test(`outside-agent code exchange must retain ${name}`, () => {
    withFixture(({ fixture, patch }) => {
      patch("src/company_os/outside_agents/credentials.rs", (source) =>
        source.replace(before, after),
      );
      assertGateRejects(fixture, diagnostic);
    });
  });
}

test("CLI grant proof uses the newest SQL issuer definition rather than historical lock text", () => {
  withFixture(({ fixture, patch }) => {
    // The older issuer remains in the migration history. It must not lend its
    // lock to a weaker replacement that the runtime actually installs last.
    patch("migrations/20261002010000__cli_refresh_token_purpose.sql", (source) =>
      source.replace("FOR UPDATE OF device_auth, membership;", ";"),
    );
    assertGateRejects(fixture, "company_human_cli_session_issue");
  });
});

test("MCP credential issuance cannot lose its active session lock", () => {
  withFixture(({ fixture, patch }) => {
    patch(
      "src/company_os/cli_auth.rs",
      (source) =>
        source.slice(0, source.indexOf("async fn issue_mcp_credential(")) +
        source
          .slice(source.indexOf("async fn issue_mcp_credential("))
          .replace(
            "lock_cli_session_tx(&mut tx, body.company_id, agent_id).await?;",
            "unlocked_cli_session(&mut tx, body.company_id, agent_id).await?;",
          ),
    );
    assertGateRejects(fixture, "/cli-auth/mcp-credential");
  });
});

test("MCP credential issuance cannot lose its latest actor hash binding", () => {
  withFixture(({ fixture, patch }) => {
    patch(
      "migrations/20261007150000__agent_app_sessions.sql",
      (source) =>
        source.slice(
          0,
          source.indexOf("CREATE OR REPLACE FUNCTION public.company_cli_bind_refresh_actor("),
        ) +
        source
          .slice(
            source.indexOf("CREATE OR REPLACE FUNCTION public.company_cli_bind_refresh_actor("),
          )
          .replace(
            "(token.principal_kind = 'company_agent' AND agent.name = p_actor)",
            "(token.principal_kind = 'company_agent')",
          ),
    );
    assertGateRejects(fixture, "company_cli_bind_refresh_actor");
  });
});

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

checkSharedCopyIsClean();
