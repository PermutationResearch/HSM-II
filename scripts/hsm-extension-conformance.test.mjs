import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";
import test from "node:test";
import {
  validateEffect,
  validateEffectTransition,
  validateCapabilityToken,
  validateError,
  validateEvent,
  validateLifecycle,
  validateManifest,
  validateNegotiation,
  validateProviderResolution,
  validateInvocation,
  validateTelemetry,
  validateExtensionPolicyAdvice,
  composeExtensionPolicy,
  extensionPolicyInputDigest,
} from "./hsm-extension-conformance.mjs";

const fixture = (name) => JSON.parse(readFileSync(new URL(`../tests/fixtures/${name}`, import.meta.url), "utf8"));

test("extension policy advice is closed and can only tighten host policy", () => {
  const inputDigest = `sha256:${"a".repeat(64)}`;
  const valid = [
    {
      schema: "hsm.extension.policy_advice.v1",
      policyExtensionId: "policy.cost",
      policyExtensionVersion: "1.0.0",
      inputDigest,
      decision: "abstain",
      reasonCodes: [],
    },
    {
      schema: "hsm.extension.policy_advice.v1",
      policyExtensionId: "policy.cost",
      policyExtensionVersion: "1.0.0",
      inputDigest,
      decision: "require_human_approval",
      reasonCodes: ["extension.high_risk"],
    },
    {
      schema: "hsm.extension.policy_advice.v1",
      policyExtensionId: "policy.cost",
      policyExtensionVersion: "1.0.0",
      inputDigest,
      decision: "deny",
      reasonCodes: ["extension.policy_denied"],
    },
  ];
  for (const advice of valid) assert.deepEqual(validateExtensionPolicyAdvice(advice), []);

  for (const invalid of [
    { ...valid[0], decision: "allow" },
    { ...valid[0], skipReceipt: true },
    {
      ...valid[2],
      resourceAuthority: "tenant:*",
    },
    { ...valid[2], reasonCodes: [] },
    {
      ...valid[0],
      reasonCodes: ["extension.must_not_attach_a_reason"],
    },
  ]) {
    assert.ok(validateExtensionPolicyAdvice(invalid).length > 0, JSON.stringify(invalid));
  }
});

test("extension policy advice schema has no allow or authority escape hatch", () => {
  const schema = JSON.parse(readFileSync(
    new URL("../schemas/hsm_extension_policy_advice.v1.json", import.meta.url),
    "utf8",
  ));
  const encoded = JSON.stringify(schema);
  assert.equal(schema.$schema, "https://json-schema.org/draft/2020-12/schema");
  assert.match(encoded, /require_human_approval/);
  assert.doesNotMatch(encoded, /\"allow\"/);
  assert.doesNotMatch(encoded, /resourceAuthority|effectAuthority|skipReceipt/);
  for (const branch of schema.oneOf) assert.equal(branch.additionalProperties, false);
});

test("extension policy input and result schemas keep authority host-owned and receipts closed", () => {
  const input = JSON.parse(readFileSync(
    new URL("../schemas/hsm_extension_policy_input.v1.json", import.meta.url),
    "utf8",
  ));
  const result = JSON.parse(readFileSync(
    new URL("../schemas/hsm_extension_policy_result.v1.json", import.meta.url),
    "utf8",
  ));
  for (const schema of [input, result]) {
    assert.equal(schema.$schema, "https://json-schema.org/draft/2020-12/schema");
    assert.equal(schema.additionalProperties, false);
  }
  const encodedInput = JSON.stringify(input);
  assert.match(encodedInput, /coreDecision/);
  assert.match(encodedInput, /tenantDecision/);
  assert.match(encodedInput, /extensionRequirement/);
  assert.match(encodedInput, /taskDecision/);
  assert.doesNotMatch(encodedInput, /humanDecision/);
  assert.doesNotMatch(encodedInput, /credentials|headers|databaseHandle|token/);
  const encodedResult = JSON.stringify(result);
  assert.match(encodedResult, /inputDigest/);
  assert.match(encodedResult, /adviceDigest/);
  assert.match(encodedResult, /humanDecision/);
});

test("extension policy composition is monotone, digest-bound, and order independent", () => {
  const input = {
    schema: "hsm.extension.policy_input.v1",
    companyId: "11111111-1111-4111-8111-111111111111",
    taskId: "22222222-2222-4222-8222-222222222222",
    runId: "33333333-3333-4333-8333-333333333333",
    invocationId: "44444444-4444-4444-8444-444444444444",
    operationId: "55555555-5555-4555-8555-555555555555",
    extensionId: "acme.salesforce",
    extensionVersion: "2.1.0",
    capability: "crm.customer.write",
    effect: "external_mutation",
    resource: { scope: "exact", resourceType: "crm.customer", resourceId: "customer-1" },
    idempotencyKeyDigest: `sha256:${"1".repeat(64)}`,
    effectInputDigest: `sha256:${"2".repeat(64)}`,
    preparedEffectDigest: `sha256:${"3".repeat(64)}`,
    effectEnvelopeDigest: `sha256:${"4".repeat(64)}`,
    tenantPolicyStateVersion: 1,
    tenantPolicyDigest: `sha256:${"9".repeat(64)}`,
    taskAuthorityDigest: `sha256:${"a".repeat(64)}`,
    coreDecision: "allow",
    tenantDecision: "allow",
    extensionRequirement: "allow",
    taskDecision: "allow",
  };
  const inputDigest = extensionPolicyInputDigest(input);
  const approval = {
    schema: "hsm.extension.policy_advice.v1",
    policyExtensionId: "policy.cost",
    policyExtensionVersion: "1.0.0",
    inputDigest,
    decision: "require_human_approval",
    reasonCodes: ["policy.cost"],
  };
  const denial = {
    ...approval,
    policyExtensionId: "policy.residency",
    decision: "deny",
    reasonCodes: ["policy.residency"],
  };
  const forward = composeExtensionPolicy(input, "pending", [approval, denial]);
  const reverse = composeExtensionPolicy(input, "pending", [denial, approval]);
  assert.deepEqual(forward.errors, []);
  assert.deepEqual(forward, reverse);
  assert.equal(forward.result.decision, "deny");
  assert.ok(composeExtensionPolicy(input, "pending", [approval, approval]).errors.length > 0);
});

test("human approval changes the result without changing the challenge digest", () => {
  const input = {
    schema: "hsm.extension.policy_input.v1",
    companyId: "11111111-1111-4111-8111-111111111111",
    invocationId: "44444444-4444-4444-8444-444444444444",
    operationId: "55555555-5555-4555-8555-555555555555",
    extensionId: "acme.salesforce",
    extensionVersion: "2.1.0",
    capability: "crm.customer.write",
    effect: "external_mutation",
    resource: { scope: "exact", resourceType: "crm.customer", resourceId: "customer-1" },
    idempotencyKeyDigest: `sha256:${"1".repeat(64)}`,
    effectInputDigest: `sha256:${"2".repeat(64)}`,
    preparedEffectDigest: `sha256:${"3".repeat(64)}`,
    effectEnvelopeDigest: `sha256:${"4".repeat(64)}`,
    tenantPolicyStateVersion: 1,
    tenantPolicyDigest: `sha256:${"9".repeat(64)}`,
    taskAuthorityDigest: `sha256:${"a".repeat(64)}`,
    coreDecision: "allow",
    tenantDecision: "allow",
    extensionRequirement: "require_human_approval",
    taskDecision: "allow",
  };
  const pending = composeExtensionPolicy(input, "pending", []);
  const approved = composeExtensionPolicy(input, "approved", []);
  assert.deepEqual(pending.errors, []);
  assert.deepEqual(approved.errors, []);
  assert.equal(pending.result.inputDigest, approved.result.inputDigest);
  assert.equal(pending.result.adviceDigest, approved.result.adviceDigest);
  assert.equal(pending.result.decision, "require_human_approval");
  assert.equal(approved.result.decision, "allow");
  assert.equal(approved.result.humanDecision, "approved");
});

test("valid universal extension manifest passes cross-field conformance", () => {
  assert.deepEqual(validateManifest(fixture("hsm-extension-valid.json")), []);
});

test("invalid universal extension manifest fails closed on digest and governance", () => {
  const errors = validateManifest(fixture("hsm-extension-invalid.json"));
  assert.ok(errors.some((error) => error.includes("metadata.digest")));
  assert.ok(errors.some((error) => error.includes("idempotencyRequired")));
  assert.ok(errors.some((error) => error.includes("spec.entrypoint")));
});

test("event and error envelopes share the same conformance boundary", () => {
  const event = {
    schema: "hsm.extension.event.v1",
    extensionId: "acme.salesforce",
    extensionVersion: "2.1.0",
    companyId: "11111111-1111-4111-8111-111111111111",
    invocationId: "22222222-2222-4222-8222-222222222222",
    sequence: 1,
    eventType: "capability.completed",
    occurredAt: "2026-08-11T12:00:00.000Z",
    payloadSchema: "acme.salesforce.customer.v1",
    payload: { id: "customer-1" },
  };
  assert.deepEqual(validateEvent(event), []);
  assert.deepEqual(
    validateError({
      schema: "hsm.extension.error.v1",
      invocationId: event.invocationId,
      code: "external.outcome_unknown",
      message: "provider outcome requires reconciliation",
      retryable: false,
      reconciliationRequired: true,
      details: {},
    }),
    [],
  );
});

test("effect envelopes enforce prepare/commit/verify settlement evidence", () => {
  const effect = {
    schema: "hsm.extension.effect.v1",
    extensionId: "acme.salesforce",
    extensionVersion: "2.1.0",
    companyId: "11111111-1111-4111-8111-111111111111",
    invocationId: "22222222-2222-4222-8222-222222222222",
    operationId: "33333333-3333-4333-8333-333333333333",
    capability: "crm.customer.update",
    effect: "external_mutation",
    resource: {
      scope: "exact",
      resourceType: "crm.customer",
      resourceId: "customer-1",
    },
    state: "prepared",
    idempotencyKey: "effect-1",
    inputDigest: `sha256:${"a".repeat(64)}`,
    preparedEffect: { provider: "salesforce" },
    verification: {},
    failure: {},
    occurredAt: "2026-08-11T12:00:00.000Z",
  };
  assert.deepEqual(validateEffect(effect), []);
  const committedWithoutReference = { ...effect, state: "committed" };
  assert.ok(
    validateEffect(committedWithoutReference).some((error) => error.includes("externalReference")),
  );
  const committed = {
    ...committedWithoutReference,
    externalReference: "salesforce:contact:123",
  };
  const verified = {
    ...committed,
    state: "verified",
    verification: { status: "read_back" },
  };
  assert.deepEqual(validateEffect(verified), []);
  assert.deepEqual(validateEffectTransition(effect, committed), []);
  assert.deepEqual(validateEffectTransition(committed, verified), []);
  const reconciliation = {
    ...effect,
    state: "reconciliation_required",
    occurredAt: "2026-08-11T12:01:00.000Z",
  };
  assert.deepEqual(validateEffectTransition(effect, reconciliation), []);
  assert.deepEqual(
    validateEffectTransition(reconciliation, {
      ...committed,
      occurredAt: "2026-08-11T12:02:00.000Z",
    }),
    [],
  );
  assert.ok(
    validateEffectTransition(reconciliation, effect)
      .some((error) => error.includes("invalid effect transition")),
  );
  assert.ok(
    validateEffectTransition(verified, { ...verified, state: "committed", verification: {} })
      .some((error) => error.includes("invalid effect transition")),
  );
});

test("effect ledger migration binds receipts, events, tenants, and runtime grants", () => {
  const effectMigration = readFileSync(
    new URL("../migrations/20260811073000__extension_effect_operations.sql", import.meta.url),
    "utf8",
  );
  assert.match(effectMigration, /REFERENCES tasks\(company_id, id\)/);
  assert.match(effectMigration, /REFERENCES agent_runs_stored\(company_id, id\)/);
  assert.match(effectMigration, /BEFORE INSERT OR UPDATE OR DELETE ON company_extension_effect_operations/);
  assert.match(effectMigration, /CREATE CONSTRAINT TRIGGER trg_company_extension_effect_operation_requires_event/);
  assert.match(effectMigration, /DEFERRABLE INITIALLY DEFERRED/);
  assert.match(effectMigration, /REFERENCES governance_events_stored\(company_id, id\)/);
  assert.match(effectMigration, /GRANT SELECT, INSERT, UPDATE ON company_extension_effect_operations/);
  assert.doesNotMatch(
    effectMigration,
    /OLD\.state = 'reconciliation_required' AND NEW\.state IN \([^)]*'prepared'/s,
  );

  const tokenMigration = readFileSync(
    new URL("../migrations/20260811071000__extension_capability_tokens.sql", import.meta.url),
    "utf8",
  );
  assert.match(tokenMigration, /REFERENCES agent_runs_stored\(company_id, id\)/);
  assert.match(tokenMigration, /grants\s+JSONB NOT NULL/);
  assert.doesNotMatch(tokenMigration, /effect_ceiling\s+TEXT/);
  assert.match(tokenMigration, /GRANT SELECT, INSERT, UPDATE ON company_extension_capability_tokens/);

  const stateMigration = readFileSync(
    new URL("../migrations/20260811072000__extension_state_and_artifacts.sql", import.meta.url),
    "utf8",
  );
  assert.match(stateMigration, /GRANT SELECT, INSERT, UPDATE ON company_extension_state,/);
});

test("capability tokens support exact resources and multiple effect domains", () => {
  const token = {
    schema: "hsm.extension.capability_token.v1",
    tokenId: "44444444-4444-4444-8444-444444444444",
    companyId: "11111111-1111-4111-8111-111111111111",
    principalId: "55555555-5555-4555-8555-555555555555",
    extensionId: "acme.salesforce",
    extensionVersion: "2.1.0",
    grants: [
      {
        capability: "crm.customer.read",
        effect: "read_only",
        resources: [{ scope: "exact", resourceType: "crm.customer", resourceId: "customer-1" }],
      },
      {
        capability: "communication.email.send",
        effect: "communication_effect",
        resources: [{ scope: "tenant", resourceType: "email_recipient" }],
      },
    ],
    audience: "acme.salesforce",
    issuedAt: "2026-08-11T12:00:00.000Z",
    expiresAt: "2026-08-11T12:05:00.000Z",
    generationEpoch: 3,
    delegable: false,
  };
  assert.deepEqual(validateCapabilityToken(token), []);
  assert.deepEqual(validateCapabilityToken({
    ...token,
    grants: [{
      ...token.grants[0],
      resources: [{ scope: "exact", resourceType: "crm.customer", resourceId: "🙂".repeat(1024) }],
    }],
  }), []);
  assert.ok(validateCapabilityToken({
    ...token,
    grants: [{
      ...token.grants[0],
      resources: [{ scope: "exact", resourceType: "crm.customer", resourceId: "🙂".repeat(1025) }],
    }],
  }).some((error) => error.includes("exact bounded ID")));
  assert.ok(validateCapabilityToken({
    ...token,
    grants: [{
      ...token.grants[0],
      resources: [{ scope: "exact", resourceType: "crm.customer", resourceId: " customer-1" }],
    }],
  }).some((error) => error.includes("exact bounded ID")));

  const input = { customerId: "customer-1" };
  const inputDigest = `sha256:${createHash("sha256").update(JSON.stringify(input)).digest("hex")}`;
  const invocation = {
    schema: "hsm.extension.invocation.v1",
    invocationId: "22222222-2222-4222-8222-222222222222",
    capability: "crm.customer.read",
    resource: { scope: "exact", resourceType: "crm.customer", resourceId: "customer-1" },
    token,
    idempotencyKey: "read-customer-1",
    inputDigest,
    input,
  };
  assert.deepEqual(validateInvocation(invocation), []);
  assert.ok(
    validateInvocation({
      ...invocation,
      resource: { scope: "exact", resourceType: "crm.customer", resourceId: "customer-2" },
    }).some((error) => error.includes("not authorized")),
  );
  assert.ok(
    validateCapabilityToken({ ...token, capabilities: ["crm.customer.read"] })
      .some((error) => error.includes("legacy ambient")),
  );
});

test("provider resolution is host-gated, deterministic, and JSON-portable", () => {
  const common = {
    schema: "hsm.extension.provider_resolution.v1",
    companyId: "11111111-1111-4111-8111-111111111111",
    capability: "crm.customer.read",
    effect: "read_only",
    resource: { scope: "exact", resourceType: "crm.customer", resourceId: "customer-1" },
    resolvedAt: "2026-08-11T20:00:00.000Z",
    policyDigest: `sha256:${"a".repeat(64)}`,
  };
  const features = {
    streaming: true,
    cancellation: true,
    resumability: false,
    dryRun: true,
    idempotency: true,
    artifactUpload: false,
    prepareCommitVerify: false,
  };
  const candidate = (extensionId, preference, quality, cost) => ({
    extensionId,
    extensionVersion: "1.0.0",
    admissionStatus: "trusted",
    tenantEnabled: true,
    policyDenials: [],
    capability: "crm.customer.read",
    effect: "read_only",
    resources: [{ scope: "tenant", resourceType: "crm.customer" }],
    residency: "ca-central-1",
    healthStatus: "healthy",
    healthObservedAt: "2026-08-11T19:59:55.000Z",
    features,
    tenantPreferenceRank: preference,
    qualityMillis: quality,
    estimatedCostMicrounits: cost,
  });
  const request = {
    ...common,
    constraints: {
      allowedResidencies: ["ca-central-1"],
      acceptedHealth: ["healthy"],
      maxHealthAgeSeconds: 60,
      requiredFeatures: ["idempotency"],
      maxEstimatedCostMicrounits: 500,
      minimumQualityMillis: 700,
    },
    candidates: [
      candidate("provider.alpha", 10, 900, 100),
      candidate("provider.beta", 5, 800, 200),
    ],
  };
  assert.deepEqual(validateProviderResolution(request), []);
  assert.ok(validateProviderResolution({
    ...request,
    candidates: [candidate("provider.alpha", 10, 900, Number.MAX_SAFE_INTEGER + 1)],
  }).some((error) => error.includes("estimatedCostMicrounits")));

  const alphaRank = { tenantPreferenceRank: 10, qualityMillis: 900, estimatedCostMicrounits: 100 };
  const betaRank = { tenantPreferenceRank: 5, qualityMillis: 800, estimatedCostMicrounits: 200 };
  const resolution = {
    ...common,
    status: "selected",
    selected: { extensionId: "provider.beta", extensionVersion: "1.0.0", rank: betaRank },
    considered: [
      {
        extensionId: "provider.alpha",
        extensionVersion: "1.0.0",
        eligible: true,
        selected: false,
        rank: alphaRank,
        rejections: [],
      },
      {
        extensionId: "provider.beta",
        extensionVersion: "1.0.0",
        eligible: true,
        selected: true,
        rank: betaRank,
        rejections: [],
      },
    ],
  };
  assert.deepEqual(validateProviderResolution(resolution), []);
  const rerouted = structuredClone(resolution);
  rerouted.considered[0].selected = true;
  rerouted.considered[1].selected = false;
  rerouted.selected = {
    extensionId: "provider.alpha",
    extensionVersion: "1.0.0",
    rank: alphaRank,
  };
  assert.ok(validateProviderResolution(rerouted).some((error) => error.includes("deterministic best")));
});

test("tenant rollout ledger separates trust, admission, canary, and append-only evidence", () => {
  const migration = readFileSync(
    new URL("../migrations/20260811074000__extension_tenant_rollouts.sql", import.meta.url),
    "utf8",
  );
  assert.match(migration, /WHERE status = 'active'/);
  assert.match(migration, /WHERE status = 'canary'/);
  assert.match(migration, /canary_traffic_bps BETWEEN 1 AND 9999/);
  assert.match(migration, /extension_row\.status <> 'trusted'/);
  assert.match(migration, /extension_row\.generation_epoch <> NEW\.admitted_generation_epoch/);
  assert.match(migration, /conformance_expires_at <= clock_timestamp\(\)/);
  assert.match(migration, /predecessor_row\.extension_id <> NEW\.extension_id/);
  assert.match(migration, /extension rollout events are append-only/);
  assert.match(migration, /DEFERRABLE INITIALLY DEFERRED/);
  assert.match(migration, /GRANT SELECT, INSERT, UPDATE ON company_extension_tenant_rollouts/);
  assert.doesNotMatch(migration, /canary_traffic_bps BETWEEN 0 AND 10000/);
});

test("registry manifest hashes are explicitly SHA-256 across language boundaries", () => {
  const migration = readFileSync(
    new URL(
      "../migrations/20260811075000__extension_manifest_hash_algorithm.sql",
      import.meta.url,
    ),
    "utf8",
  );
  assert.match(migration, /'sha256:' \|\| lower\(manifest_hash\)/);
  assert.match(migration, /\^sha256:\[A-Fa-f0-9\]\{64\}\$/);
  assert.match(migration, /VALIDATE CONSTRAINT company_extensions_manifest_hash_chk/);
});

test("tenant-routed tokens retain exact rollout and resolution authority", () => {
  const migration = readFileSync(
    new URL(
      "../migrations/20260811076000__extension_token_rollout_binding.sql",
      import.meta.url,
    ),
    "utf8",
  );
  assert.match(migration, /rollout_state_version BIGINT/);
  assert.match(migration, /provider_resolution_receipt_id UUID/);
  assert.match(migration, /REFERENCES company_extension_tenant_rollouts\(company_id, rollout_id\)/);
  assert.match(migration, /REFERENCES governance_events_stored\(company_id, id\)/);
  assert.match(migration, /company_extension_tokens_rollout_binding_chk/);
});

test("provider resolution operational facts come only from receipt-bound tenant ledgers", () => {
  const migration = readFileSync(
    new URL(
      "../migrations/20260811077000__extension_provider_authority_ledgers.sql",
      import.meta.url,
    ),
    "utf8",
  );
  const rollout = readFileSync(
    new URL("../src/company_os/extension_rollout.rs", import.meta.url),
    "utf8",
  );
  assert.match(migration, /company_extension_provider_policies/);
  assert.match(migration, /company_extension_provider_authority/);
  assert.match(migration, /health_observed_at\s+TIMESTAMPTZ NOT NULL/);
  assert.match(migration, /estimated_cost_microunits BIGINT NOT NULL/);
  assert.match(migration, /DEFERRABLE INITIALLY DEFERRED/);
  assert.match(migration, /ENABLE ROW LEVEL SECURITY/g);
  assert.match(migration, /extension provider authority events are append-only/);
  assert.match(migration, /projection has no exact event/);
  assert.match(rollout, /ExtensionProviderResolutionIntent/);
  assert.match(rollout, /load_provider_policy/);
  assert.match(rollout, /project_provider_candidates/);
  assert.doesNotMatch(
    rollout,
    /resolve_tenant_extension_provider\([\s\S]{0,220}ProviderResolutionRequest/,
  );
  assert.doesNotMatch(
    rollout,
    /project_authoritative_provider_candidates\([\s\S]{0,260}operational_candidates:\s*Vec/,
  );
});

test("negotiation envelopes reject unsupported or internally inconsistent features", () => {
  const request = {
    schema: "hsm.extension.negotiation.v1",
    protocolVersions: ["hsm-extension/1"],
    transport: "https",
    requestedCapabilities: ["crm.customer.read"],
  };
  assert.deepEqual(validateNegotiation(request), []);
  const response = {
    schema: "hsm.extension.negotiation.v1",
    extensionId: "acme.salesforce",
    extensionVersion: "2.1.0",
    protocolVersion: "hsm-extension/1",
    accepted: true,
    capabilities: ["crm.customer.read"],
    features: {
      streaming: true,
      cancellation: true,
      resumability: false,
      dryRun: true,
      idempotency: true,
      artifactUpload: false,
      prepareCommitVerify: true,
    },
  };
  assert.deepEqual(validateNegotiation(response), []);
  const rejected = { ...response, accepted: false };
  assert.ok(validateNegotiation(rejected).some((error) => error.includes("rejectionReason")));
});

test("lifecycle envelopes require invocation identity for invocation-scoped verbs", () => {
  const initialize = {
    schema: "hsm.extension.lifecycle.v1",
    requestId: "11111111-1111-4111-8111-111111111111",
    method: "initialize",
    extensionId: "acme.salesforce",
    extensionVersion: "2.1.0",
    payload: { host: "company-os" },
  };
  assert.deepEqual(validateLifecycle(initialize), []);

  const invoke = {
    ...initialize,
    method: "invoke",
    invocationId: "22222222-2222-4222-8222-222222222222",
  };
  assert.deepEqual(validateLifecycle(invoke), []);
  assert.ok(validateLifecycle({ ...invoke, invocationId: undefined }).some((error) => error.includes("invocationId")));

  const rejected = {
    ...invoke,
    accepted: false,
    terminal: true,
    error: { code: "policy.denied" },
  };
  assert.deepEqual(validateLifecycle(rejected), []);
  assert.ok(validateLifecycle({ ...rejected, error: undefined }).some((error) => error.includes("error")));
  assert.ok(validateLifecycle({ ...rejected, error: null }).some((error) => error.includes("error")));
});

test("extension telemetry captures outcome economics with digest-only evidence", () => {
  const telemetry = {
    schema: "hsm.extension.telemetry.v1",
    eventId: "77777777-7777-4777-8777-777777777777",
    companyId: "11111111-1111-4111-8111-111111111111",
    taskId: "88888888-8888-4888-8888-888888888888",
    runId: "99999999-9999-4999-8999-999999999999",
    invocationId: "22222222-2222-4222-8222-222222222222",
    extensionId: "acme.salesforce",
    extensionVersion: "2.1.0",
    sequence: 7,
    attempt: 2,
    eventType: "invocation_completed",
    capability: "crm.customer.read",
    effect: "read_only",
    routingMode: "tool",
    occurredAt: "2026-08-12T12:00:00.000Z",
    latencyMicros: 125000,
    costMicrounits: 42,
    retryCount: 1,
    humanInterventionCount: 0,
    terminalStatus: "succeeded",
    qualityMillis: 930,
    verifierStatus: "passed",
    verifierEvidenceDigest: `sha256:${"a".repeat(64)}`,
    contextDigest: `sha256:${"b".repeat(64)}`,
    trajectoryDigest: `sha256:${"c".repeat(64)}`,
    correctionDigest: `sha256:${"d".repeat(64)}`,
  };
  assert.deepEqual(validateTelemetry(telemetry), []);
});

test("extension telemetry rejects raw evidence, secret-shaped fields, and false terminal claims", () => {
  const base = {
    schema: "hsm.extension.telemetry.v1",
    eventId: "77777777-7777-4777-8777-777777777777",
    companyId: "11111111-1111-4111-8111-111111111111",
    taskId: "88888888-8888-4888-8888-888888888888",
    runId: "99999999-9999-4999-8999-999999999999",
    invocationId: "22222222-2222-4222-8222-222222222222",
    extensionId: "acme.salesforce",
    extensionVersion: "2.1.0",
    sequence: 1,
    attempt: 1,
    eventType: "invocation_started",
    capability: "crm.customer.read",
    effect: "read_only",
    routingMode: "tool",
    occurredAt: "2026-08-12T12:00:00.000Z",
    latencyMicros: 0,
    costMicrounits: 0,
    retryCount: 0,
    humanInterventionCount: 0,
    terminalStatus: "non_terminal",
    verifierStatus: "not_run",
    contextDigest: `sha256:${"b".repeat(64)}`,
    trajectoryDigest: `sha256:${"c".repeat(64)}`,
  };

  assert.ok(validateTelemetry({ ...base, rawContext: { customer: "secret" } })
    .some((error) => error.includes("not permitted")));
  assert.ok(validateTelemetry({ ...base, authorization: "Bearer secret" })
    .some((error) => error.includes("secret-shaped")));
  assert.ok(validateTelemetry({ ...base, terminalStatus: "succeeded" })
    .some((error) => error.includes("terminalStatus")));
  assert.ok(validateTelemetry({
    ...base,
    eventType: "invocation_failed",
    terminalStatus: "failed",
  }).some((error) => error.includes("failureCode")));
  assert.ok(validateTelemetry({
    ...base,
    verifierStatus: "passed",
  }).some((error) => error.includes("verifierEvidenceDigest")));
  assert.ok(validateTelemetry({ ...base, runId: undefined })
    .some((error) => error.includes("runId")));
  assert.ok(validateTelemetry({ ...base, capability: `x${"y".repeat(256)}` })
    .some((error) => error.includes("capability")));
  assert.ok(validateTelemetry({ ...base, occurredAt: 0 })
    .some((error) => error.includes("occurredAt")));
  assert.ok(validateTelemetry({ ...base, occurredAt: "2026-08-12" })
    .some((error) => error.includes("occurredAt")));
  assert.deepEqual(validateTelemetry({
    ...base,
    qualityMillis: null,
    failureCode: null,
    correctionDigest: null,
    verifierEvidenceDigest: null,
  }), []);
});

test("extension telemetry has a closed schema and host-only append path", () => {
  const schema = readFileSync(
    new URL("../schemas/hsm_extension_telemetry.v1.json", import.meta.url),
    "utf8",
  );
  const migration = readFileSync(
    new URL("../migrations/20260812030000__extension_telemetry.sql", import.meta.url),
    "utf8",
  );
  const transport = readFileSync(
    new URL("../src/company_os/extension_transport.rs", import.meta.url),
    "utf8",
  );
  const recorder = readFileSync(
    new URL("../src/company_os/extension_telemetry.rs", import.meta.url),
    "utf8",
  );
  assert.match(schema, /"additionalProperties": false/);
  assert.match(schema, /"costMicrounits"/);
  assert.match(schema, /"humanInterventionCount"/);
  const parsedSchema = JSON.parse(schema);
  for (const field of [
    "qualityMillis",
    "failureCode",
    "correctionDigest",
    "verifierEvidenceDigest",
  ]) {
    assert.ok(
      parsedSchema.properties[field].anyOf.some((candidate) => candidate.type === "null"),
      `${field} must share Rust's absent-or-null optional semantics`,
    );
  }
  assert.doesNotMatch(schema, /"payload"\s*:/);
  assert.match(migration, /extension telemetry is append-only/);
  assert.match(migration, /evidence_authority/);
  assert.match(migration, /promotion_eligible/);
  assert.match(migration, /company_append_extension_telemetry/);
  assert.match(migration, /company_record_extension_telemetry/);
  assert.match(migration, /provider_resolution_receipt_id/);
  assert.match(migration, /company_extension_tenant_rollouts/);
  assert.match(migration, /REVOKE INSERT ON company_extension_telemetry FROM hsm_company_runtime/);
  assert.match(migration, /REVOKE INSERT, UPDATE, DELETE ON company_extension_telemetry FROM hsm_admin/);
  assert.doesNotMatch(migration, /GRANT SELECT, INSERT ON company_extension_telemetry TO hsm_company_runtime/);
  assert.match(recorder, /verify_capability_token_tx/);
  assert.match(recorder, /company_set_tenant_context/);
  assert.match(recorder, /company_record_extension_telemetry/);
  assert.doesNotMatch(recorder, /fetch_one\(pool\)/);
  assert.doesNotMatch(recorder, /set_config\('app\.current_company_id'/);
  assert.doesNotMatch(transport, /TelemetryRecord|ExtensionTelemetry/);
});

test("CLI returns machine-readable success and failure exit codes", () => {
  const runner = new URL("./hsm-extension-conformance.mjs", import.meta.url);
  const valid = new URL("../tests/fixtures/hsm-extension-valid.json", import.meta.url);
  const invalid = new URL("../tests/fixtures/hsm-extension-invalid.json", import.meta.url);
  const ok = spawnSync(process.execPath, [fileURLToPath(runner), fileURLToPath(valid)], { encoding: "utf8" });
  assert.equal(ok.status, 0);
  assert.equal(JSON.parse(ok.stdout).ok, true);
  const bad = spawnSync(process.execPath, [fileURLToPath(runner), fileURLToPath(invalid)], { encoding: "utf8" });
  assert.equal(bad.status, 1);
  assert.equal(JSON.parse(bad.stdout).ok, false);
});
