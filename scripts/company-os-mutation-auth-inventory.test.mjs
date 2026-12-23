import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  cpSync,
  mkdtempSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import test, { after } from "node:test";
import { dirname, join, resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const SCRIPT = "scripts/company-os-mutation-auth-inventory.mjs";
const ADMISSION_PATH = "src/company_os/http_ops.rs";

function runInventory(cwd = root, args = ["--summary", "--check"]) {
  const result = spawnSync(process.execPath, [SCRIPT, ...args], { cwd, encoding: "utf8" });
  return { status: result.status, stdout: result.stdout, stderr: result.stderr };
}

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

// A gate that only ever passes proves nothing. Each case below reproduces a real weakening of the
// runtime against an isolated copy of the tree and requires the gate to fail closed.
const FIXTURE_PATHS = [
  SCRIPT,
  "config/company-os-mutation-auth-classifications.json",
  "crates/company-os-api/src/http.rs",
  "migrations",
  "src/console/mod.rs",
  "src/company_os",
];

// One copy of the tree serves every case, as copying it is most of what a case costs. Each case
// undoes what it did; the last test proves that none left anything behind.
let shared;
function sharedFixture() {
  if (shared) return shared;
  shared = mkdtempSync(join(tmpdir(), "hsm-mutation-auth-gate-"));
  for (const path of FIXTURE_PATHS) {
    const target = join(shared, path);
    mkdirSync(dirname(target), { recursive: true });
    cpSync(join(root, path), target, { recursive: true });
  }
  // The fixture must start green, otherwise a later failure proves nothing.
  assert.equal(runInventory(shared).status, 0, "unmutated fixture should pass");
  return shared;
}
after(() => shared && rmSync(shared, { recursive: true, force: true }));

const ADDED_MIGRATION = "99999999999999__";

function withFixture(run) {
  const fixture = sharedFixture();
  const undo = [];
  const patch = (path, mutate) => {
    const target = join(fixture, path);
    const original = readFileSync(target, "utf8");
    const mutated = mutate(original);
    assert.notEqual(mutated, original, `adversarial mutation did not apply to ${path}`);
    writeFileSync(target, mutated);
    const restore = () => writeFileSync(target, original);
    undo.push(restore);
    return restore;
  };
  try {
    run({ fixture, patch });
  } finally {
    while (undo.length) undo.pop()();
    const migrations = join(fixture, "migrations");
    for (const name of readdirSync(migrations)) {
      if (name.startsWith(ADDED_MIGRATION)) rmSync(join(migrations, name));
    }
  }
}

function assertGateRejects(fixture, expected) {
  const result = runInventory(fixture);
  assert.equal(result.status, 1, `gate accepted a weakened runtime: ${result.stdout}`);
  const errors = JSON.parse(result.stdout).classification_errors;
  assert.ok(
    errors.some((error) => error.includes(expected)),
    `expected an error mentioning ${JSON.stringify(expected)}, got ${JSON.stringify(errors)}`,
  );
}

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

test("gate fails closed on an ungoverned route composed by string interpolation", () => {
  withFixture(({ fixture, patch }) => {
    // A route built with format! rather than written literally must still be resolved and scoped.
    patch("src/company_os/review_artifacts.rs", (source) =>
      source.replace(
        "    Router::new()\n        .route(artifact_path, get(get_review_artifact_http))",
        '    let rogue_base = "/api/rogue/probe";\n' +
          '    let rogue_path = format!("{rogue_base}/sneak");\n' +
          "    Router::new()\n" +
          "        .route(&rogue_path, post(deliver_review_artifact_annotation_http))\n" +
          "        .route(artifact_path, get(get_review_artifact_http))",
      ),
    );
    assertGateRejects(fixture, "/api/rogue/probe/sneak");
  });
});

test("gate fails closed when a handler-owned route stops taking the authority lock", () => {
  withFixture(({ fixture, patch }) => {
    // A route in HANDLER_OWNED_ADMISSION_ROUTES has no central guard, so losing its own lock
    // silently removes serialization entirely.
    patch(ADMISSION_PATH, (source) =>
      source.replace(
        "    lock_mutation_authority_tx(\n" +
          "        &mut tx,\n" +
          "        company_id,\n" +
          "        super::work_package_governance::SCOPE_SELF_IMPROVEMENT,\n" +
          "    )\n" +
          "    .await?;\n",
        "",
      ),
    );
    assertGateRejects(fixture, "does not take the canonical authority lock");
  });
});

test("gate fails closed when the handler-owned registry pattern is too wide", () => {
  withFixture(({ fixture, patch }) => {
    // The RLM repl bridge is intentionally a guard-release route: it issues no SQL of its own
    // and hands off to a governed tool that owns its admission, its leases and its receipts.
    // Registering it as handler-owned would release admission before a handler that has not
    // taken over the canonical lock contract.
    //
    // This adversary used to name `/openapi/execute` and assert on `execute_openapi_tool`. That
    // route was legitimately PROMOTED to handler-owned since — 1cfd7fdb registered it and
    // 1931dce8 gave `execute_openapi_tool` the canonical lock and revalidation — so the
    // mutation stopped describing a weakening and the case silently accepted a green gate. An
    // adversary has to name a route that still has the property it is asserting about.
    patch(ADMISSION_PATH, (source) =>
      source.replace(
        '    MutationRoutePattern::template("/api/company/companies/*/improvement-runs"),\n',
        '    MutationRoutePattern::template("/api/company/companies/*/improvement-runs"),\n' +
          "    MutationRoutePattern::template(" +
          '"/api/company/companies/*/tasks/*/rlm-tools/tools/call"),\n',
      ),
    );
    assertGateRejects(fixture, "does not take the canonical authority lock");
    assertGateRejects(fixture, "call_rlm_tool");
  });
});

test("gate fails closed when a shared authorization helper drops the authority lock", () => {
  withFixture(({ fixture, patch }) => {
    // Agent lifecycle routes resolve their evidence through one shared helper. Following that
    // delegate must not become a way to pass without the lock existing anywhere.
    patch("src/company_os/agents.rs", (source) =>
      source.replace(
        "    super::http_api::lock_mutation_authority_tx(\n" +
          "        tx,\n        company_id,\n" +
          "        super::work_package_governance::SCOPE_POLICY,\n    )\n    .await?;\n",
        "",
      ),
    );
    assertGateRejects(fixture, "does not take the canonical authority lock");
  });
});

test("gate fails closed on a handler-owned pattern that matches no route", () => {
  withFixture(({ fixture, patch }) => {
    // A dead registry entry must not pass silently: counting matched routes in aggregate hides
    // it, because another pattern matching two routes keeps the total looking correct.
    patch(ADMISSION_PATH, (source) =>
      source.replace(
        'MutationRoutePattern::template("/api/company/companies/*/thread-sessions")',
        'MutationRoutePattern::template("/api/company/companies/*/thread-sesions")',
      ),
    );
    assertGateRejects(fixture, "matches no mutation route");
  });
});

test("gate fails closed when an external-effect route starts writing to the database", () => {
  withFixture(({ fixture, patch }) => {
    // `external_effect_no_db_mutation` exempts a route on the premise that it has no DML for a
    // transaction to make atomic. A single write falsifies that premise.
    patch("src/company_os/workspace_files.rs", (source) =>
      source.replace(
        "    Json(body): Json<super::colgrep_bridge::ColgrepRequest>,\n" +
          ") -> Result<Json<Value>, (StatusCode, Json<Value>)> {\n",
        "    Json(body): Json<super::colgrep_bridge::ColgrepRequest>,\n" +
          ") -> Result<Json<Value>, (StatusCode, Json<Value>)> {\n" +
          '    let _ = sqlx::query("INSERT INTO governance_events (company_id) VALUES ($1)");\n',
      ),
    );
    assertGateRejects(fixture, "performs a database mutation");
  });
});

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

for (const [name, before, after] of [
  [
    "token lock",
    "FOR SHARE OF token,membership,identity,device_authorization,device",
    "FOR SHARE OF membership,identity,device_authorization,device",
  ],
  [
    "membership lock",
    "FOR SHARE OF token,membership,identity,device_authorization,device",
    "FOR SHARE OF token,identity,device_authorization,device",
  ],
  [
    "identity lock",
    "FOR SHARE OF token,membership,identity,device_authorization,device",
    "FOR SHARE OF token,membership,device_authorization,device",
  ],
  [
    "authorization lock",
    "FOR SHARE OF token,membership,identity,device_authorization,device",
    "FOR SHARE OF token,membership,identity,device",
  ],
  [
    "device lock",
    "FOR SHARE OF token,membership,identity,device_authorization,device",
    "FOR SHARE OF token,membership,identity,device_authorization",
  ],
  [
    "role projection",
    "SELECT membership.id, identity.id, membership.role",
    "SELECT membership.id, identity.id, 'owner'::text",
  ],
  ["device liveness", "AND device.status='active'", "AND true"],
  [
    "tenant assertion",
    "PERFORM public.company_authority_assert_tenant(p_company_id);",
    "PERFORM 1;",
  ],
  ["actor binding", "AND token.principal=p_actor", "AND true"],
  [
    "authorization version",
    "AND token.authorization_version=membership.authorization_version",
    "AND true",
  ],
  ["explicit revocation", "AND token.revoked_at IS NULL", ""],
  [
    "expiry mode",
    "NOT p_require_unexpired_token OR token.expires_at IS NULL OR token.expires_at>clock_timestamp()",
    "TRUE",
  ],
  [
    "definer boundary",
    "LANGUAGE plpgsql VOLATILE SECURITY DEFINER",
    "LANGUAGE plpgsql VOLATILE SECURITY INVOKER",
  ],
  [
    "safe search path",
    "SET search_path = pg_catalog, public",
    "SET search_path = public, attacker",
  ],
  [
    "PUBLIC revoke",
    "REVOKE ALL ON FUNCTION public.company_human_decider_authority_lock(UUID,UUID,TEXT,BOOLEAN) FROM PUBLIC;",
    "",
  ],
  ["runtime EXECUTE", "TO hsm_company_runtime;", "TO hsm_company_readonly;"],
]) {
  test(`protected human authority cannot lose its ${name}`, () => {
    withFixture(({ fixture, patch }) => {
      patch("migrations/20261013020300__human_decider_authority_lock.sql", (source) =>
        source.replace(before, after),
      );
      assertGateRejects(fixture, "human-membership-approval");
    });
  });
}

test("protected human authority rejects a later PUBLIC execution grant", () => {
  withFixture(({ fixture }) => {
    writeFileSync(
      join(fixture, "migrations/99999999999999__public_human_authority.sql"),
      "GRANT EXECUTE ON FUNCTION public.company_human_decider_authority_lock(UUID,UUID,TEXT,BOOLEAN) TO PUBLIC;\n",
    );
    assertGateRejects(fixture, "human-membership-approval");
  });
});

test("protected human authority cannot discard the caller expiry argument", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/tool_call_approvals/authority.rs", (source) =>
      source.replace(".bind(require_unexpired_token)", ".bind(false)"),
    );
    assertGateRejects(fixture, "human-membership-approval");
  });
});

test("protected standing authority must preserve its expiry policy and human-owner role filter", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/tool_call_approvals/authority.rs", (source) =>
      source.replace(
        "human_decider_authority_tx(tx, company_id, actor, governance, false)",
        "human_decider_authority_tx(tx, company_id, actor, governance, true)",
      ),
    );
    assertGateRejects(fixture, "human-membership-approval");
  });
});

test("world grant child routes require their parent helper to revalidate live human authority", () => {
  withFixture(({ fixture, patch }) => {
    const restore = patch("src/company_os/world_http.rs", (source) =>
      source.replace("async fn human_decision_tx", "async fn removed_human_decision_tx"),
    );
    assertGateRejects(fixture, "human_decision_tx");
    restore();
    patch("src/company_os/world_http.rs", (source) =>
      source.replace("super::agent_oversight::role_is_owner_or_admin(&authority.role)", "true"),
    );
    assertGateRejects(fixture, "role_is_owner_or_admin");
  });
});

for (const [routine, migration] of [
  ["company_human_cli_session_issue", "migrations/20261002010000__cli_refresh_token_purpose.sql"],
  ["company_human_agent_app_session_issue", "migrations/20261007150000__agent_app_sessions.sql"],
]) {
  test(`gate rejects ${routine} when its SQL issuer loses authority locks`, () => {
    withFixture(({ fixture, patch }) => {
      patch(migration, (source) => {
        const start = source.indexOf(`CREATE OR REPLACE FUNCTION public.${routine}(`);
        assert.ok(start >= 0);
        return (
          source.slice(0, start) +
          source.slice(start).replace("FOR UPDATE OF device_auth, membership;", ";")
        );
      });
      assertGateRejects(fixture, `specialized issuer lacks live locked human authority`);
    });
  });
  test(`gate rejects ${routine} when its SQL issuer stops checking live membership`, () => {
    withFixture(({ fixture, patch }) => {
      patch(migration, (source) => {
        const start = source.indexOf(`CREATE OR REPLACE FUNCTION public.${routine}(`);
        assert.ok(start >= 0);
        return (
          source.slice(0, start) +
          source
            .slice(start)
            .replace("membership.status='active' AND membership.role IN ('owner','admin')", "TRUE")
        );
      });
      assertGateRejects(fixture, `specialized issuer lacks live locked human authority`);
    });
  });
}

test("outbox enrollment cannot trust an executor bound to another company", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/bead_outbox.rs", (source) =>
      source.replace("== Some(company_id)", "== Some(Uuid::nil())"),
    );
    assertGateRejects(fixture, "specialized outbox issuer lacks verified enrollment authority");
  });
});

test("outbox worker refresh cannot rotate credentials without authority locks", () => {
  withFixture(({ fixture, patch }) => {
    patch("migrations/20261007140000__beads_outbox_worker_enrollment.sql", (source) =>
      source.replace("FOR UPDATE OF token, agent;", ";"),
    );
    assertGateRejects(fixture, "specialized outbox issuer lacks verified enrollment authority");
  });
});

test("human write authority cannot delegate to the standing-grant expiry policy", () => {
  withFixture(({ fixture }) => {
    const baseline = JSON.parse(runInventory(fixture).stdout).classification_errors;
    const authorityError = (error) =>
      /human-membership-approval|live, share-locked human membership/.test(error);
    assert.ok(
      !baseline.some(authorityError),
      "live human authority must be proven before the mutation",
    );
    const path = join(fixture, "src/company_os/tool_call_approvals/authority.rs");
    const original = readFileSync(path, "utf8");
    const weakened = original.replace(
      "human_decider_authority_tx(tx, company_id, actor, governance, true).await",
      "human_decider_authority_tx(tx, company_id, actor, governance, false).await",
    );
    assert.notEqual(weakened, original, "expiry-policy mutation must apply");
    writeFileSync(path, weakened);
    const result = runInventory(fixture);
    assert.equal(result.status, 1, "inventory must reject the expired-token write policy");
    const errors = JSON.parse(result.stdout).classification_errors;
    assert.ok(errors.some(authorityError), "the human write authority proof must reject false");
    assert.deepEqual(
      errors.filter((error) => !authorityError(error) && baseline.includes(error)),
      baseline,
    );
    writeFileSync(path, original);
    assert.deepEqual(
      JSON.parse(runInventory(fixture).stdout).classification_errors,
      baseline,
      "restoring the true wrapper must restore the exact baseline",
    );
  });
});

test("world repair publication refuses a missing transaction-owned executor authentication", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/world_repairs/gates.rs", (source) =>
      source.replaceAll(
        "bead_outbox::authenticate_executor_tx(&mut tx, c, &h).await?",
        "unreviewed_executor(&mut tx, c, &h).await?",
      ),
    );
    assertGateRejects(fixture, "world repair executor transaction authority is not proven");
  });
});

test("world repair bypass refuses a widened runtime path predicate", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/http_ops/world_repair_admission.rs", (source) =>
      source.replace("_ => false,", "_ => true,"),
    );
    assertGateRejects(fixture, "reviewed exact UUID/path predicate");
  });
});

test("desktop exchange evidence cannot survive removal of its transaction-owned device authentication", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/human_access/desktop_agent.rs", (source) =>
      source.replace(
        "verify_device_request_tx(tx, headers,",
        "unreviewed_device_auth(tx, headers,",
      ),
    );
    assertGateRejects(fixture, "verify_device_request_tx(");
  });
});

test("a lock call preserved only in a comment cannot authorize the agent lifecycle family", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/agents.rs", (source) =>
      source.replace(
        "    super::http_api::lock_mutation_authority_tx(\n",
        "    // super::http_api::lock_mutation_authority_tx(tx, company_id, SCOPE_POLICY);\n    removed_authority_lock(\n",
      ),
    );
    assertGateRejects(fixture, "does not take the canonical authority lock");
  });
});

test("generic protected helper proof follows the newest SQL definition", () => {
  withFixture(({ fixture, patch }) => {
    const path = "migrations/20260806170000__claim_principal_lock_definer.sql";
    const original = readFileSync(join(fixture, path), "utf8");
    const start = original.indexOf(
      "CREATE OR REPLACE FUNCTION public.company_principal_agent_lock",
    );
    const end = original.indexOf("$$;", original.indexOf("AS $$", start)) + 3;
    const replacement = original.slice(start, end).replace("FOR SHARE OF token, agent", "");
    writeFileSync(
      join(fixture, "migrations/99999999999999__weakened_principal_lock.sql"),
      replacement,
    );
    assertGateRejects(fixture, "company_principal_agent_lock");
  });
});

test("application authority cannot borrow an unrelated method named invoke", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/extension_transport.rs", (source) =>
      source.replace(
        "match host\n        .invoke(payload, &extension_id, &extension_version)",
        "match unrelated_host\n        .invoke(payload, &extension_id, &extension_version)",
      ),
    );
    assertGateRejects(fixture, "/extensions/applications");
  });
});

test("outside-agent human consent must retain expiring human authority", () => {
  withFixture(({ fixture, patch }) => {
    patch("migrations/20261013020000__outside_agent_consent.sql", (source) =>
      source.replace("AND t.expires_at>clock_timestamp()", ""),
    );
    assertGateRejects(fixture, "company_outside_agent_human_authority");
  });
});

test("protected human authority cannot acquire runtime ownership", () => {
  withFixture(({ fixture }) => {
    writeFileSync(
      join(fixture, "migrations/99999999999999__runtime_human_authority_owner.sql"),
      "ALTER FUNCTION public.company_human_decider_authority_lock(UUID,UUID,TEXT,BOOLEAN) OWNER TO hsm_company_runtime;\n",
    );
    assertGateRejects(fixture, "human-membership-approval");
  });
});

test("protected human authority proof follows its newest SQL body", () => {
  withFixture(({ fixture }) => {
    const source = readFileSync(
      join(fixture, "migrations/20261013020300__human_decider_authority_lock.sql"),
      "utf8",
    );
    writeFileSync(
      join(fixture, "migrations/99999999999999__weakened_human_authority.sql"),
      source
        .replace("CREATE FUNCTION", "CREATE OR REPLACE FUNCTION")
        .replace(
          "FOR SHARE OF token,membership,identity,device_authorization,device",
          "FOR SHARE OF token",
        ),
    );
    assertGateRejects(fixture, "human-membership-approval");
  });
});

test("protected human authority cannot borrow a comment-only active approval helper", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/http_ops.rs", (source) => {
      const start = source.indexOf("pub(crate) async fn require_human_approval_principal_tx(");
      const end = source.indexOf("fn mutation_path_is_membership_self_service(", start);
      const changed = source
        .slice(start, end)
        .replace(
          "super::tool_call_approvals::active_human_decider_authority_tx(",
          "unverified_human_authority_tx(",
        )
        .replace(
          "    Ok((actor, governance))",
          "    // active_human_decider_authority_tx(\n    Ok((actor, governance))",
        );
      return source.slice(0, start) + changed + source.slice(end);
    });
    assertGateRejects(fixture, "human-membership-approval");
  });
});

test("protected standing authority cannot borrow a comment-only owner filter", () => {
  withFixture(({ fixture, patch }) => {
    patch("src/company_os/tool_call_approvals/authority.rs", (source) =>
      source.replace(
        "super::super::agent_oversight::role_is_owner_or_admin(&authority.role)",
        "true /* role_is_owner_or_admin(&authority.role) */",
      ),
    );
    assertGateRejects(fixture, "human-membership-approval");
  });
});

test("protected human authority cannot hide runtime ownership behind a quoted role", () => {
  withFixture(({ fixture }) => {
    writeFileSync(
      join(fixture, "migrations/99999999999999__quoted_runtime_human_owner.sql"),
      'ALTER FUNCTION public.company_human_decider_authority_lock(UUID,UUID,TEXT,BOOLEAN) OWNER TO "hsm_company_runtime";\n',
    );
    assertGateRejects(fixture, "human-membership-approval");
  });
});

test("no case left a change in the shared copy", () => {
  const fixture = sharedFixture();
  const diff = spawnSync("diff", ["-rq", join(root, "migrations"), join(fixture, "migrations")], {
    encoding: "utf8",
  });
  assert.equal(diff.stdout, "");
  const source = spawnSync(
    "diff",
    ["-rq", join(root, "src/company_os"), join(fixture, "src/company_os")],
    { encoding: "utf8" },
  );
  assert.equal(source.stdout, "");
});
