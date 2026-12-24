import assert from "node:assert/strict";
import test from "node:test";
import {
  ADMISSION_PATH,
  assertGateRejects,
  checkSharedCopyIsClean,
  withFixture,
} from "./lib/mutation-auth-fixture.mjs";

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

checkSharedCopyIsClean();
