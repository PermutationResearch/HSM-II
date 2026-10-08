import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { AttemptEvidence, decodeFrame, encodeFrame, MAX_LIFECYCLE_FRAME_BYTES, OutcomeEvidence, Session } from "../src/index.mjs";

const corpus = JSON.parse(readFileSync(new URL("../../../crates/hsm-extension-sdk/conformance/hsm-extension-sdk-conformance.v1.json", import.meta.url)));

function hostResponse(request, accepted = true, payload = {}) {
  return {
    schema: "hsm.extension.lifecycle.v1",
    requestId: request.requestId,
    method: request.method,
    accepted,
    terminal: accepted && ["cancel", "finalize"].includes(request.method),
    invocationId: request.invocationId,
    payload,
    ...(accepted ? {} : { error: { code: "test.rejected" } }),
  };
}

function negotiate(session, features) {
  const request = session.negotiate();
  session.applyResponse(request, hostResponse(request, true, {
    schema: "hsm.extension.negotiation.v1",
    extensionId: request.extensionId,
    extensionVersion: request.extensionVersion,
    protocolVersion: "hsm-extension/1",
    accepted: true,
    capabilities: [],
    features,
  }));
}

test("shared corpus covers every governed lifecycle boundary", () => {
  assert.equal(corpus.schema, "hsm.extension.sdk_conformance.v1");
  assert.equal(corpus.runner, "scripts/hsm-extension-full-conformance.sh");
  for (const name of ["negotiation", "cancellation", "resumability", "streaming", "tenant_isolation", "resource_isolation", "idempotency", "prepare_commit_verify", "reconciliation", "upgrade_invalidation", "rollback_invalidation", "typed_errors", "frame_bounds", "transport_parity", "outcome_evidence", "pareto_promotion"]) assert.equal(typeof corpus.cases[name], "string", name);
});

test("session constructs lifecycle requests without caller authority", () => {
  const session = new Session({ transport: "http", extensionId: "acme.crm", extensionVersion: "1.2.3" });
  const negotiation = session.negotiate(["crm.customer.read"]);
  assert.equal(negotiation.method, "negotiate");
  assert.equal(negotiation.payload.transport, "http");
  assert.equal("companyId" in negotiation.payload, false);
  negotiate(session, { cancellation: true });
  const invocationId = crypto.randomUUID();
  const invoke = session.invoke(invocationId, { token: { serverMinted: true } });
  assert.equal(invoke.invocationId, invocationId);
  session.applyResponse(invoke, hostResponse(invoke));
  assert.equal(session.cancel(invocationId, { token: {} }).method, "cancel");
});

test("promotion requires a Pareto gain across verified task outcomes", () => {
  const baseline = new OutcomeEvidence({ qualityMillis: 900, costMicrounits: 500, latencyMillis: 800, reliabilityMillis: 990, humanInterventions: 2, completedTasks: 100 });
  assert.equal(baseline.compare(new OutcomeEvidence({ qualityMillis: 910, costMicrounits: 450, latencyMillis: 700, reliabilityMillis: 995, humanInterventions: 1, completedTasks: 100 })), "promote");
  assert.equal(baseline.compare(new OutcomeEvidence({ qualityMillis: 890, costMicrounits: 300, latencyMillis: 600, reliabilityMillis: 995, humanInterventions: 1, completedTasks: 100 })), "reject_regression");
  assert.equal(baseline.compare(new OutcomeEvidence({ qualityMillis: 900, costMicrounits: 500, latencyMillis: 800, reliabilityMillis: 990, humanInterventions: 2, completedTasks: 200 })), "no_gain");
  assert.equal(baseline.compare(new OutcomeEvidence({ qualityMillis: 950, costMicrounits: 400, latencyMillis: 700, reliabilityMillis: 995, humanInterventions: 1, completedTasks: 9 })), "insufficient_evidence");
  assert.equal(baseline.compare(new OutcomeEvidence({ qualityMillis: 950, costMicrounits: 400, latencyMillis: 700, reliabilityMillis: 995, humanInterventions: 1, completedTasks: 100 }), 200), "insufficient_evidence");
});

test("negotiated features gate stream suspend resume and finalization", () => {
  const session = new Session({ transport: "websocket", extensionId: "acme.crm", extensionVersion: "1.2.3" });
  negotiate(session, { streaming: true, resumability: true });
  const id = crypto.randomUUID();
  const invoke = session.invoke(id, {});
  session.applyResponse(invoke, hostResponse(invoke));
  const event = session.event(id, { chunk: 1 });
  session.applyResponse(event, hostResponse(event));
  const suspend = session.suspend(id);
  assert.throws(() => session.event(id, {}), /active/);
  session.applyResponse(suspend, hostResponse(suspend));
  const resume = session.resume(id);
  session.applyResponse(resume, hostResponse(resume));
  const finalize = session.finalize(id, { verified: true });
  session.applyResponse(finalize, hostResponse(finalize));
  assert.throws(() => session.resume(id), /suspended/);
});

test("attempt evidence captures only digests, verifier evidence, and spend", () => {
  const attempt = new AttemptEvidence({ contextDigest: `sha256:${"a".repeat(64)}`, trajectoryDigest: `sha256:${"b".repeat(64)}`, correctionDigest: `sha256:${"c".repeat(64)}`, verifierDigest: `sha256:${"d".repeat(64)}`, spendMicrounits: 250 });
  assert.equal(attempt.spendMicrounits, 250);
  assert.throws(() => new AttemptEvidence({ contextDigest: "raw", trajectoryDigest: "raw", verifierDigest: "pass", spendMicrounits: 0 }), /digest/);
  assert.throws(() => new AttemptEvidence({ contextDigest: `sha256:${"a".repeat(64)}`, trajectoryDigest: `sha256:${"b".repeat(64)}`, verifierDigest: `sha256:${"d".repeat(64)}`, spendMicrounits: 0, rawContext: "tenant data" }), /unsupported/);
});

test("responses must correlate before client state changes", () => {
  const session = new Session({ transport: "http", extensionId: "acme.crm", extensionVersion: "1.2.3" });
  negotiate(session, { resumability: true });
  const invocationId = crypto.randomUUID();
  const invoke = session.invoke(invocationId, {});
  const response = hostResponse(invoke);
  response.requestId = crypto.randomUUID();
  assert.throws(() => session.applyResponse(invoke, response), /request/);
  assert.throws(() => session.suspend(invocationId), /active/);
  response.requestId = invoke.requestId;
  session.applyResponse(invoke, response);
  assert.throws(() => session.applyResponse(invoke, response), /pending/);
  const suspend = session.suspend(invocationId);
  session.applyResponse(suspend, hostResponse(suspend, false));
  assert.equal(session.suspend(invocationId).method, "suspend");
});

test("frames are bounded and renegotiation invalidates old invocations", () => {
  const session = new Session({ transport: "stdio", extensionId: "acme.crm", extensionVersion: "1.2.3" });
  negotiate(session, { resumability: true });
  const id = crypto.randomUUID();
  const invoke = session.invoke(id, {});
  assert.deepEqual(decodeFrame(encodeFrame(invoke)), invoke);
  assert.throws(() => encodeFrame(session.negotiate(["x".repeat(MAX_LIFECYCLE_FRAME_BYTES)])), /frame/);
  negotiate(session, { resumability: true });
  assert.throws(() => session.suspend(id), /active/);
  assert.throws(() => decodeFrame(new TextEncoder().encode(JSON.stringify({ schema: "wrong" }))), /schema/);
});

test("malformed renegotiation invalidates stale authority", () => {
  const session = new Session({ transport: "http", extensionId: "acme.crm", extensionVersion: "1.2.3" });
  negotiate(session, { cancellation: true });
  const request = session.negotiate();
  assert.throws(() => session.applyResponse(request, hostResponse(request, true, { schema: "wrong" })), /negotiation/);
  assert.throws(() => session.invoke(crypto.randomUUID(), {}), /negotiation/);
});

for (const transition of ["cancel", "finalize", "suspend"]) {
  test(`late event acknowledgement preserves ${transition} state`, () => {
    const session = new Session({ transport: "http", extensionId: "acme.crm", extensionVersion: "1.2.3" });
    negotiate(session, { streaming: true, cancellation: true, resumability: true });
    const invocation = session.invoke("late-event", {});
    session.applyResponse(invocation, hostResponse(invocation));
    const event = session.event("late-event", {});
    const operation = session[transition]("late-event", {});
    session.applyResponse(operation, hostResponse(operation));
    session.applyResponse(event, hostResponse(event));
    assert.throws(() => session.event("late-event", {}), /not active/);
    if (transition === "suspend") assert.equal(session.resume("late-event").method, "resume");
  });
}
