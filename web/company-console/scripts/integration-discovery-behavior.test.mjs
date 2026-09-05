// Behavior tests for the integration-discovery + import lane.
// Unlike the grep-based contract tests, these call the real functions and
// assert the actual response/document shapes.
// Run with: node --disable-warning=ExperimentalWarning --experimental-strip-types --test <this file>
import test from "node:test";
import assert from "node:assert/strict";

const { discoverCompanyIntegrations } = await import("../app/lib/integration-discovery.ts");
const {
  buildIntegrationImportPlan,
  buildHealthCheckBeadArgs,
  executeIntegrationImport,
} = await import("../app/lib/integration-import.ts");

const SURFACE_KINDS = new Set(["http", "openapi", "graphql", "mcp", "cli", "webhook", "rss", "browser"]);
const BASIS_VALUES = new Set(["declared", "detected", "discovered", "seeded", "catalog"]);

function stripeDocument() {
  const document = discoverCompanyIntegrations({ query: "stripe" }).find(
    (candidate) => candidate.providerKey === "stripe",
  );
  assert.ok(document, "seeded catalog should resolve providerKey=stripe for query 'stripe'");
  return document;
}

test("seeded discovery returns a fully-shaped v1 document", () => {
  const document = stripeDocument();

  assert.equal(document.schema, "hsm.company_os.integration_discovery.v1");
  assert.ok(document.label.length > 0);
  assert.ok(document.confidence >= 0 && document.confidence <= 1);
  assert.ok(document.basis.length > 0);
  for (const basis of document.basis) assert.ok(BASIS_VALUES.has(basis), `unknown basis ${basis}`);

  assert.ok(document.surfaces.length > 0, "surfaces must not be empty");
  for (const surface of document.surfaces) {
    assert.ok(SURFACE_KINDS.has(surface.kind), `unknown surface kind ${surface.kind}`);
    assert.ok(surface.label.length > 0);
    assert.ok(BASIS_VALUES.has(surface.basis));
    assert.ok(["ready", "candidate", "needs_config", "unavailable"].includes(surface.status));
    if (surface.status === "unavailable") assert.ok(surface.unavailableReason?.length > 0);
  }

  assert.ok(document.credentials.length > 0);
  for (const credential of document.credentials) {
    assert.ok(Array.isArray(credential.envVars));
    assert.ok([true, false].includes(credential.required));
  }

  assert.ok(document.toolBlueprints.length > 0);
  assert.deepEqual(document.execution, {
    runtime: "executor",
    requestSchema: "hsm.company_os.integration_executor_request.v1",
    responseSchema: "hsm.company_os.integration_executor_response.v1",
    modelAgnostic: true,
    credentialMode: "reference_only",
    authority: "company_os",
  });
  for (const blueprint of document.toolBlueprints) {
    assert.ok(blueprint.toolKey.length > 0);
    assert.equal(blueprint.executorRequestSchema, document.execution.requestSchema);
    assert.ok(["openapi_http", "executor_mcp", "external_adapter"].includes(blueprint.executorAdapter));
    assert.ok(["policy", "required"].includes(blueprint.approvalMode));
    assert.ok(Array.isArray(blueprint.expectedReceipts));
  }

  assert.ok(["low", "medium", "high"].includes(document.policy.riskLevel));
  assert.ok(Array.isArray(document.policy.allowedHosts));
  assert.ok(document.policy.maxResponseBytes > 0);
  assert.ok(document.installPlan.length > 0);
  assert.ok(document.receipts.length > 0);
});

test("limit is honored and clamped; desired surfaces are respected", () => {
  const limited = discoverCompanyIntegrations({ query: "api", limit: 2 });
  assert.ok(limited.length <= 2, `limit=2 returned ${limited.length}`);

  const clamped = discoverCompanyIntegrations({ limit: 999 });
  assert.ok(clamped.length <= 25, `limit=999 should clamp, returned ${clamped.length}`);

  const openapiOnly = discoverCompanyIntegrations({ query: "stripe", desiredSurfaces: ["openapi"] });
  assert.ok(openapiOnly.length > 0);
  assert.ok(
    openapiOnly[0].surfaces.some((surface) => surface.kind === "openapi"),
    "desiredSurfaces=openapi should surface an openapi lane on the top result",
  );
});

test("GraphQL discovery is not advertised as an OpenAPI installation", () => {
  const [document] = discoverCompanyIntegrations({ query: "linear", desiredSurfaces: ["graphql"] });
  assert.ok(document, "GraphQL discovery should remain available as integration intelligence");
  const graphql = document.surfaces.find((surface) => surface.kind === "graphql");
  assert.ok(graphql, "expected a discoverable GraphQL surface");
  assert.equal(graphql.status, "unavailable");
  assert.match(graphql.unavailableReason, /runtime/i);
  assert.equal(
    document.toolBlueprints.some((blueprint) => blueprint.surfaceKind === "graphql"),
    false,
    "an unavailable GraphQL runtime must not produce an executable tool candidate",
  );
  assert.equal(
    document.toolBlueprints.some((blueprint) => blueprint.expectedReceipts.includes("tool_call_completed")),
    false,
    "GraphQL-only discovery must not promise execution receipts",
  );
  assert.equal(
    document.installPlan.some((step) => step.step === "Run health check" || step.step === "Attach to agent"),
    false,
    "an unavailable GraphQL runtime must not produce executable setup steps",
  );
  assert.ok(document.receipts.some((receipt) => receipt.type === "integration_runtime_unavailable"));
});

test("unknown providers still produce a well-formed synthetic document", () => {
  const results = discoverCompanyIntegrations({ query: "totally-unknown-internal-service-xyz" });
  assert.ok(results.length > 0, "unknown query should fall back to a synthetic document");
  const [document] = results;
  assert.equal(document.schema, "hsm.company_os.integration_discovery.v1");
  assert.ok(document.providerKey.length > 0);
  assert.ok(document.surfaces.length > 0);
});

test("import plan is secret-free and bead argv matches the br create contract", () => {
  const plan = buildIntegrationImportPlan(stripeDocument());

  assert.equal(plan.connectorAccountDraft.status, "needs_credentials");
  assert.equal(plan.connectorAccountDraft.provider, "stripe");
  assert.equal(plan.execution.modelAgnostic, true);
  assert.equal(
    plan.connectorAccountDraft.config_meta.executorRequestSchema,
    "hsm.company_os.integration_executor_request.v1",
  );
  assert.ok(plan.toolCandidates.every((candidate) => candidate.executorAdapter));
  const draftKeys = Object.keys(plan.connectorAccountDraft).map((key) => key.toLowerCase());
  for (const forbidden of ["token", "secret", "password", "auth_state", "refresh_token"]) {
    assert.ok(!draftKeys.includes(forbidden), `draft must not carry ${forbidden}`);
  }

  assert.ok(plan.healthCheckBead.title.includes("Stripe"));
  assert.ok(plan.healthCheckBead.labels.split(",").includes("stripe"));

  const args = buildHealthCheckBeadArgs(plan.healthCheckBead, "behavior-test");
  assert.equal(args[0], "create");
  assert.equal(args[1], plan.healthCheckBead.title);
  assert.ok(args.includes("--json"));
  const actorIndex = args.indexOf("--actor");
  assert.ok(actorIndex > 0 && args[actorIndex + 1] === "behavior-test");
});

test("executeIntegrationImport dry run plans everything and performs no IO", async () => {
  const io = {
    runBr: () => {
      throw new Error("dry run must not invoke br");
    },
    putConnectorAccount: async () => {
      throw new Error("dry run must not call the connector-accounts API");
    },
  };
  const result = await executeIntegrationImport(
    stripeDocument(),
    { companyId: "11111111-1111-1111-1111-111111111111", dryRun: true },
    io,
  );
  assert.equal(result.dryRun, true);
  assert.equal(result.createdBeadId, null);
  assert.equal(result.plan.execution.runtime, "executor");
  assert.equal(result.plan.execution.modelAgnostic, true);
  const statuses = Object.fromEntries(result.receipts.map((receipt) => [receipt.type, receipt.status]));
  assert.equal(statuses.health_check_bead, "planned");
  assert.equal(statuses.connector_account_draft, "planned");
  assert.equal(statuses.tool_candidates, "planned");
});

test("executeIntegrationImport creates a bead and connector draft through injected IO", async () => {
  const calls = { br: [], put: [] };
  const io = {
    runBr: (args) => {
      calls.br.push(args);
      return { ok: true, command: "br create", data: { id: "hsm-test-1" } };
    },
    putConnectorAccount: async (companyId, draft) => {
      calls.put.push({ companyId, draft });
      return { ok: true, status: 200 };
    },
  };
  const result = await executeIntegrationImport(
    stripeDocument(),
    { companyId: "22222222-2222-2222-2222-222222222222", actor: "behavior-test" },
    io,
  );
  assert.equal(result.createdBeadId, "hsm-test-1");
  const statuses = Object.fromEntries(result.receipts.map((receipt) => [receipt.type, receipt.status]));
  assert.equal(statuses.health_check_bead, "created");
  assert.equal(statuses.connector_account_draft, "created");
  assert.equal(statuses.tool_candidates, "planned");
  assert.equal(calls.br.length, 1);
  assert.equal(calls.put.length, 1);
  assert.equal(calls.put[0].companyId, "22222222-2222-2222-2222-222222222222");
  assert.equal(calls.put[0].draft.status, "needs_credentials");
});

test("executeIntegrationImport reports honest failure and skip receipts", async () => {
  const io = {
    runBr: () => ({ ok: false, command: "br create", error: "spawn br ENOENT" }),
    putConnectorAccount: async () => ({ ok: false, status: 0, error: "unreachable" }),
  };
  const noCompany = await executeIntegrationImport(stripeDocument(), {}, io);
  const statuses = Object.fromEntries(noCompany.receipts.map((receipt) => [receipt.type, receipt.status]));
  assert.equal(statuses.health_check_bead, "failed");
  assert.equal(statuses.connector_account_draft, "skipped");
  assert.equal(noCompany.createdBeadId, null);
});

test("connector authorization failure aborts before creating a bead", async () => {
  const calls = [];
  const result = await executeIntegrationImport(
    stripeDocument(),
    { companyId: "33333333-3333-3333-3333-333333333333" },
    {
      runBr: () => {
        calls.push("br");
        return { ok: true, command: "br create", data: { id: "orphan" } };
      },
      putConnectorAccount: async () => {
        calls.push("connector");
        return { ok: false, status: 401, error: "principal token required" };
      },
    },
  );

  assert.deepEqual(calls, ["connector"]);
  assert.equal(result.ok, false);
  assert.equal(result.createdBeadId, null);
  assert.equal(result.receipts.find((receipt) => receipt.type === "health_check_bead")?.status, "skipped");
  assert.equal(result.receipts.find((receipt) => receipt.type === "connector_account_draft")?.status, "failed");
});
