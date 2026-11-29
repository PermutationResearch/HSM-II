import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { fetchMacWorkspaceHostStatus, macHostStatusQueryKey, parseMacWorkspaceHostStatus } from "../app/lib/macos-workspace-host-status.ts";
import { MacWorkspaceHostStatus } from "../app/components/console/MacWorkspaceHostStatus.tsx";
import { MacWorkspaceSecurityView } from "../app/components/console/MacWorkspaceSecurityPanel.tsx";

const company = "11111111-1111-4111-8111-111111111111";
const host = "22222222-2222-4222-8222-222222222222";
const workspace = "33333333-3333-4333-8333-333333333333";
const credential = "44444444-4444-4444-8444-444444444444";
const revision = "55555555-5555-4555-8555-555555555555";
const eventId = "66666666-6666-4666-8666-666666666666";
const sha = "sha256:" + "a".repeat(64);
const stamp = "2026-11-29T07:00:00Z";
const ms = Date.parse(stamp);
const empty = () => ({
  schema: "company_os.macos_workspace_host_status.v1", companyId: company,
  runtimeIntegration: "blocked", activationAvailable: false,
  sync: { status: "not_connected", acks: [] }, telemetry: { status: "not_connected", events: [] },
  completeness: { limit: 100, acksReturned: 0, eventsReturned: 0, truncated: false },
});
const ack = () => ({ workspaceId: workspace, hostId: host, credentialId: credential, credentialActive: true,
  revisionId: revision, policyDigest: sha, pins: { artifact_sha256: sha, profile_sha256: sha, proxy_sha256: sha },
  reportedAtMs: ms, receivedAt: stamp, status: "reported" });
const event = () => ({ eventId, workspaceId: workspace, hostId: host, credentialId: credential,
  credentialActive: true, observedAtMs: ms, receivedAt: stamp,
  observation: { kind: "collector_heartbeat" }, source: "authenticated_host_report" });
const reported = () => ({ ...empty(), sync: { status: "reported", acks: [ack()] },
  telemetry: { status: "host_reports_only", events: [event()] },
  completeness: { limit: 100, acksReturned: 1, eventsReturned: 1, truncated: false } });
const render = props => renderToStaticMarkup(React.createElement(MacWorkspaceHostStatus, {
  companyId: company, snapshot: reported(), loading: false, refreshing: false, error: null, ...props,
}));

test("host status preserves disconnected or authenticated reported data without runtime authority", () => {
  assert.deepEqual(parseMacWorkspaceHostStatus(empty(), company), empty());
  const value = reported();
  assert.deepEqual(parseMacWorkspaceHostStatus(value, company), value);
  for (const observation of [{ kind: "policy_cached", revision_id: revision, policy_sha256: sha },
    { kind: "observation_gap", reason: "process_observation_unavailable" },
    { kind: "observation_gap", reason: "proxy_observation_unavailable" },
    { kind: "observation_gap", reason: "policy_fetch_failed" },
    { kind: "observation_gap", reason: "artifact_read_failed" },
    { kind: "observation_gap", reason: "upload_failed" }]) {
    value.telemetry.events[0].observation = observation;
    assert.deepEqual(parseMacWorkspaceHostStatus(value, company).telemetry.events[0].observation, observation);
  }
});

test("host parser rejects cross-company, unknown fields, unsupported schema and activation claims", () => {
  for (const patch of [{ companyId: host }, { schema: "future" }, { runtimeIntegration: "enabled" },
    { activationAvailable: true }, { protected: true }]) {
    assert.throws(() => parseMacWorkspaceHostStatus({ ...empty(), ...patch }, company), /malformed contract/);
  }
  assert.notDeepEqual(macHostStatusQueryKey(company), macHostStatusQueryKey(host));
  assert.notDeepEqual(macHostStatusQueryKey(null), macHostStatusQueryKey(company));
});

test("inactive credentials cannot retain a positive sync assessment; their history remains readable", () => {
  const value = reported();
  value.sync.acks[0].credentialActive = false;
  assert.throws(() => parseMacWorkspaceHostStatus(value, company), /malformed contract/);
  value.sync.status = "not_connected";
  value.sync.acks[0].status = "not_connected";
  value.telemetry.events[0].credentialActive = false;
  assert.deepEqual(parseMacWorkspaceHostStatus(value, company), value);
});

test("mismatch, stale and unknown pins stay explicit and cannot become reported readiness", () => {
  for (const status of ["mismatch", "stale"]) {
    const value = reported();
    value.sync.status = status;
    value.sync.acks[0].status = status;
    value.sync.acks[0].pins.profile_sha256 = null;
    assert.equal(parseMacWorkspaceHostStatus(value, company).sync.acks[0].status, status);
  }
  for (const patch of [{ status: "ready" }, { status: "applied" }, { status: "enforced" },
    { pins: { artifact_sha256: sha, profile_sha256: null, proxy_sha256: sha } }]) {
    const value = reported();
    Object.assign(value.sync.acks[0], patch);
    assert.throws(() => parseMacWorkspaceHostStatus(value, company), /malformed contract/);
  }
});

test("host observations cannot impersonate server diagnostics or carry arbitrary commands and paths", () => {
  for (const observation of [{ kind: "server_diagnostic", receipt: {} }, { kind: "file_access", path: "/private" },
    { kind: "collector_heartbeat", argv: ["untrusted"] }, { kind: "observation_gap", reason: "operator_says_safe" },
    { kind: "policy_cached", revision_id: revision, policy_sha256: sha, token: "untrusted" }]) {
    const value = reported();
    value.telemetry.events[0].observation = observation;
    assert.throws(() => parseMacWorkspaceHostStatus(value, company), /malformed contract/);
  }
  const value = reported();
  value.telemetry.events[0].source = "server_diagnostic";
  assert.throws(() => parseMacWorkspaceHostStatus(value, company), /malformed contract/);
});

test("bounded collections, identities, timestamps and counts cannot silently truncate or duplicate evidence", () => {
  const cases = [
    value => { value.sync.acks = Array(101).fill(ack()); value.completeness.acksReturned = 101; },
    value => { value.telemetry.events = Array(101).fill(event()); value.completeness.eventsReturned = 101; },
    value => { value.sync.acks.push(ack()); value.completeness.acksReturned = 2; },
    value => { value.telemetry.events.push(event()); value.completeness.eventsReturned = 2; },
    value => { value.sync.acks[0].hostId = "00000000-0000-0000-0000-000000000000"; },
    value => { value.telemetry.events[0].observedAtMs = ms + 1; },
    value => { value.sync.acks[0].reportedAtMs = -1; },
    value => { value.completeness.eventsReturned = 0; },
    value => { value.telemetry.status = "not_connected"; },
  ];
  for (const change of cases) {
    const value = reported(); change(value);
    assert.throws(() => parseMacWorkspaceHostStatus(value, company), /malformed contract/);
  }
});

test("host refresh awaits a selected same-origin read without browser-held credentials", async () => {
  const signal = new AbortController().signal;
  let release;
  let done = false;
  const pending = fetchMacWorkspaceHostStatus(company, signal, async (url, init) => {
    assert.equal(url, `/api/company/companies/${company}/workspace-security/host-status`);
    assert.equal(init.method, "GET"); assert.equal(init.cache, "no-store"); assert.equal(init.signal, signal);
    assert.equal(init.headers, undefined); assert.equal(init.body, undefined);
    await new Promise(resolve => { release = resolve; });
    return Response.json(reported());
  }).then(value => { done = true; return value; });
  await Promise.resolve(); assert.equal(done, false); release();
  assert.equal((await pending).companyId, company);
  await assert.rejects(fetchMacWorkspaceHostStatus(company, undefined, async () => new Response("missing", { status: 404 })), /unavailable/);
  await assert.rejects(fetchMacWorkspaceHostStatus(company, undefined,
    async () => Response.json({ ...reported(), companyId: host })), /malformed contract/);
});

test("rendered host reports distinguish configuration and heartbeat from enforcement or server receipts", () => {
  const html = render({});
  assert.match(html, /Configuration reported/);
  assert.match(html, /Collector heartbeat/);
  assert.match(html, /do not establish that a Mac enforced them/);
  assert.match(html, /Runtime integration remains blocked/);
  assert.match(html, /coverage is not established by this transport/);
  assert.doesNotMatch(html, /Protected|Enable runtime|Activate workspace|Server diagnostic/);
  const legacy = { schema: "company_os.macos_workspace_security_snapshot.v1", companyId: company, platform: "macos",
    runtimeIntegration: "blocked", activationAvailable: false, gate: { state: "passed", evidenceRef: null },
    desiredPolicies: [], sync: { status: "not_connected", acks: [] },
    telemetry: { status: "not_connected", events: [] }, completeness: { limit: 100, returned: 0, truncated: false } };
  const integrated = renderToStaticMarkup(React.createElement(MacWorkspaceSecurityView, {
    snapshot: legacy, companySelected: true, companySlug: null, loading: false, refreshing: false,
    error: null, onRefresh() {}, hostStatus: React.createElement(MacWorkspaceHostStatus, {
      companyId: company, snapshot: reported(), loading: false, refreshing: false, error: null,
    }),
  }));
  assert.match(integrated, /Authenticated host reports/);
  assert.match(integrated, /Recorded server receipts/);
  assert.doesNotMatch(integrated, /Not connected. No authenticated host acknowledgement/);
});

test("rendered stale, mismatched, inactive and gap reports remain inspectable without success claims", () => {
  for (const [status, label] of [["stale", "Report stale"], ["mismatch", "Configuration mismatch"]]) {
    const value = reported(); value.sync.status = status; value.sync.acks[0].status = status;
    assert.match(render({ snapshot: value }), new RegExp(label));
  }
  const value = reported();
  value.sync.status = "not_connected"; value.sync.acks[0].status = "not_connected";
  value.sync.acks[0].credentialActive = false; value.telemetry.events[0].credentialActive = false;
  value.telemetry.events[0].observation = { kind: "observation_gap", reason: "proxy_observation_unavailable" };
  const html = render({ snapshot: value });
  assert.match(html, /credential inactive or expired/); assert.match(html, /Proxy observation unavailable/);
  assert.doesNotMatch(html, /Configuration reported/);
});

test("missing selection, company switch, refresh, loading and errors hide cached host successes", () => {
  for (const props of [{ companyId: null }, { companyId: revision }, { loading: true },
    { refreshing: true }, { error: "unavailable" }, { snapshot: undefined }]) {
    const html = render(props);
    assert.doesNotMatch(html, /Configuration reported|Collector heartbeat/);
    assert.doesNotMatch(html, new RegExp(host));
  }
  assert.match(render({ refreshing: true }), /Refreshing host reports/);
  assert.match(render({ error: "unavailable" }), /role="alert"/);
});
