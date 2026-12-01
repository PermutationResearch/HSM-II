import assert from "node:assert/strict";
import test from "node:test";
import {
  fetchMacWorkspaceSecurity,
  macSecurityQueryKey,
  parseMacWorkspaceSecurity,
} from "../app/lib/macos-workspace-security.ts";

const company = "11111111-1111-4111-8111-111111111111";
const other = "22222222-2222-4222-8222-222222222222";
const sha = "sha256:" + "a".repeat(64);
const fixture = () => ({
  schema: "company_os.macos_workspace_security_snapshot.v1",
  companyId: company,
  platform: "macos",
  runtimeIntegration: "blocked",
  activationAvailable: false,
  gate: { state: "pending", evidenceRef: null },
  desiredPolicies: [],
  sync: { status: "not_connected", acks: [] },
  telemetry: { status: "not_connected", events: [] },
  completeness: { limit: 100, returned: 0, truncated: false },
});

test("empty server snapshot preserves disconnected sources and blocked integration", () => {
  assert.deepEqual(parseMacWorkspaceSecurity(fixture(), company), fixture());
});

test("another company, unsupported schema, and activation claims are rejected", () => {
  for (const patch of [
    { companyId: other },
    { schema: "future" },
    { runtimeIntegration: "enabled" },
    { activationAvailable: true },
    { operatorSaysProtected: true },
  ]) {
    assert.throws(
      () => parseMacWorkspaceSecurity({ ...fixture(), ...patch }, company),
      /malformed contract/,
    );
  }
  assert.notDeepEqual(macSecurityQueryKey(company), macSecurityQueryKey(other));
  assert.notDeepEqual(macSecurityQueryKey(null), macSecurityQueryKey(company));
});

test("operator-reported sync acknowledgements cannot become enforcement evidence", () => {
  for (const sync of [
    { status: "reported", acks: [] },
    { status: "mismatch", acks: [] },
    { status: "not_connected", acks: [{ applied: true }] },
  ]) {
    assert.throws(
      () => parseMacWorkspaceSecurity({ ...fixture(), sync }, company),
      /malformed contract/,
    );
  }
});

test("desired policy validates exact hosts and digest identities without an applied label", () => {
  const desired = {
    policyId: company,
    workspaceId: company,
    hostId: company,
    revisionId: other,
    policyDigest: sha,
    profileDigest: null,
    proxyDigest: sha,
    allowedHttpsHosts: ["registry.npmjs.org"],
    httpsPort: 443,
    createdAt: "2026-11-28T12:00:00Z",
  };
  const value = { ...fixture(), desiredPolicies: [desired] };
  assert.deepEqual(parseMacWorkspaceSecurity(value, company).desiredPolicies, [desired]);
  for (const patch of [
    { applied: true },
    { allowedHttpsHosts: ["*.example.com"] },
    { allowedHttpsHosts: ["127.0.0.1"] },
    { policyDigest: "operator-approved" },
    { httpsPort: 80 },
  ]) {
    assert.throws(() =>
      parseMacWorkspaceSecurity({ ...value, desiredPolicies: [{ ...desired, ...patch }] }, company),
    );
  }
});

test("telemetry accepts only bounded server diagnostic receipts", () => {
  const receipt = {
    eventId: company,
    source: "server_diagnostic",
    kind: "workspace_baseline_tool_complete",
    decision: "observed",
    reasonCode: null,
    observedAt: "2026-11-28T12:00:00Z",
    taskId: other,
    runId: null,
    callId: null,
    dispatchGeneration: null,
  };
  const value = {
    ...fixture(),
    telemetry: { status: "server_receipts_only", events: [receipt] },
    completeness: { limit: 100, returned: 1, truncated: true },
  };
  assert.equal(parseMacWorkspaceSecurity(value, company).telemetry.events[0].decision, "observed");
  for (const patch of [
    { source: "proxy" },
    { kind: "file_access" },
    { decision: "allowed" },
    { runId: "operator-label" },
    { argv: ["untrusted"] },
  ]) {
    assert.throws(() =>
      parseMacWorkspaceSecurity(
        {
          ...value,
          telemetry: { status: "server_receipts_only", events: [{ ...receipt, ...patch }] },
        },
        company,
      ),
    );
  }
  assert.throws(() =>
    parseMacWorkspaceSecurity(
      { ...value, completeness: { limit: 100, returned: 0, truncated: false } },
      company,
    ),
  );
});

test("caller-posted dispatch_refused cannot become server diagnostic telemetry", () => {
  const receipt = {
    eventId: company,
    source: "server_diagnostic",
    kind: "dispatch_refused",
    decision: "denied",
    reasonCode: "workspace_baseline_selftest_disabled",
    observedAt: "2026-11-28T12:00:00Z",
    taskId: other,
    runId: null,
    callId: null,
    dispatchGeneration: null,
  };
  const value = {
    ...fixture(),
    telemetry: { status: "server_receipts_only", events: [receipt] },
    completeness: { limit: 100, returned: 1, truncated: false },
  };
  assert.throws(() => parseMacWorkspaceSecurity(value, company), /malformed contract/);
});

test("refresh client reads the selected same-origin company and awaits completion", async () => {
  const signal = new AbortController().signal;
  let release;
  let settled = false;
  const result = fetchMacWorkspaceSecurity(company, signal, async (url, init) => {
    assert.equal(url, `/api/company/companies/${company}/workspace-security`);
    assert.equal(init.method, "GET");
    assert.equal(init.cache, "no-store");
    assert.equal(init.signal, signal);
    assert.equal(init.body, undefined);
    assert.equal(init.headers, undefined, "browser must not carry transport or principal material");
    await new Promise((resolve) => {
      release = resolve;
    });
    return Response.json(fixture());
  }).then((value) => {
    settled = true;
    return value;
  });
  await Promise.resolve();
  assert.equal(settled, false);
  release();
  assert.equal((await result).companyId, company);
});

test("unavailable endpoint and crossed-company responses never become empty healthy data", async () => {
  await assert.rejects(
    fetchMacWorkspaceSecurity(
      company,
      undefined,
      async () => new Response("missing", { status: 404 }),
    ),
    /unavailable/,
  );
  await assert.rejects(
    fetchMacWorkspaceSecurity(company, undefined, async () =>
      Response.json({ ...fixture(), companyId: other }),
    ),
    /malformed contract/,
  );
});
