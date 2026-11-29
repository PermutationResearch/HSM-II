import assert from "node:assert/strict";
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { readFileSync, writeFileSync } from "node:fs";
import { basename } from "node:path";
import { fetchMacWorkspaceHostObservers, macHostObserversQueryKey, macObserverDisplayStatus,
  parseMacWorkspaceHostObservers } from "../app/lib/macos-workspace-host-observers.ts";
import { MacWorkspaceHostObservers } from "../app/components/console/MacWorkspaceHostObservers.tsx";
import { MacWorkspaceSecurityView } from "../app/components/console/MacWorkspaceSecurityPanel.tsx";
import { parseMacWorkspaceHostStatus } from "../app/lib/macos-workspace-host-status.ts";
import { MacWorkspaceHostStatus } from "../app/components/console/MacWorkspaceHostStatus.tsx";

const id = n => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
const company = id(1);
const stamp = "2026-11-29T12:00:00Z";
const ms = Date.parse(stamp);
const digest = "sha256:" + "a".repeat(64);
const hostRow = () => ({ workspaceId: id(2), hostId: id(3), credentialId: id(4), credentialActive: true,
  observedAtMs: ms, receivedAt: stamp, source: "authenticated_host_report" });
const source = () => ({ ...hostRow(), observerId: id(5), observerSource: "owned_process_lifecycle",
  reportedState: "observing", status: "reported", reason: null });
const lifecycle = () => ({ kind: "owned_process_lifecycle", observer_id: id(5), process_instance_id: id(6),
  role: "workspace_leader", phase: "spawned", pid: 123, spawned_executable_sha256: digest, exit_code: null });
const proxy = () => ({ kind: "proxy_decision", observer_id: id(5), proxy_instance_id: id(7), source_event_sha256: digest,
  destination_host: "registry.npmjs.org", destination_port: 443, outcome: "connect_completed", http_status: 200,
  request_bytes: 100, reply_bytes: 300 });
const observerStatus = () => ({ kind: "observer_status", observer_id: id(5), source: "explicit_proxy_decisions", state: "observing", reason: null });
const event = observation => ({ ...hostRow(), eventId: id(8), observation });
const snapshot = () => ({ schema: "company_os.macos_workspace_host_observer_status.v1", companyId: company,
  runtimeIntegration: "blocked", activationAvailable: false, sources: [source()], events: [event(lifecycle())],
  completeness: { limit: 100, sourceStatesReturned: 1, eventsReturned: 1, sourceStatesTruncated: false, eventsTruncated: false } });
const render = props => renderToStaticMarkup(React.createElement(MacWorkspaceHostObservers, {
  companyId: company, snapshot: snapshot(), loading: false, refreshing: false, error: null, nowMs: ms, ...props,
}));
const reject = change => {
  const value = snapshot(); change(value);
  assert.throws(() => parseMacWorkspaceHostObservers(value, company), /malformed contract/);
};

test("observer parser preserves each closed metadata variant and unavailable reasons", () => {
  const value = snapshot();
  for (const observation of [lifecycle(), { ...lifecycle(), phase: "exited", exit_code: -9 }, proxy(),
    { ...proxy(), outcome: "policy_denied", http_status: 403 },
    { ...proxy(), outcome: "authentication_denied", http_status: 407 },
    { ...proxy(), outcome: "proxy_failed", http_status: 500, destination_host: null, destination_port: null }, observerStatus()]) {
    value.events[0].observation = observation;
    assert.deepEqual(parseMacWorkspaceHostObservers(value, company), value);
  }
  for (const reason of ["source_missing", "source_stale", "source_scope_mismatch", "source_replaced", "source_truncated",
    "source_malformed", "source_limit_exceeded", "observer_failed"]) {
    value.events[0].observation = { ...observerStatus(), state: "unavailable", reason };
    assert.deepEqual(parseMacWorkspaceHostObservers(value, company), value);
  }
});

test("observer parser rejects unsafe metadata, unknown contracts and activation claims", () => {
  for (const observation of [{ ...lifecycle(), argv: ["secret"] }, { ...proxy(), url: "https://host/private" },
    { ...observerStatus(), token: "secret" }, { ...lifecycle(), kind: "system_process" },
    { kind: "server_diagnostic", receipt: {} }]) reject(value => { value.events[0].observation = observation; });
  for (const patch of [{ schema: "future" }, { companyId: id(90) }, { runtimeIntegration: "enabled" },
    { activationAvailable: true }, { arbitrary: "secret" }]) reject(value => Object.assign(value, patch));
  reject(value => { value.events[0].source = "server_diagnostic"; });
  reject(value => { value.sources[0].enforced = true; });
});

test("observer process metadata enforces identity, integer bounds and phase/exit combinations", () => {
  for (const patch of [{ pid: 0 }, { pid: 2_147_483_648 }, { pid: 1.2 }, { pid: "123" },
    { role: "all_processes" }, { observer_id: "bad" }, { process_instance_id: "00000000-0000-0000-0000-000000000000" },
    { spawned_executable_sha256: "sha256:" + "A".repeat(64) }, { phase: "exec" },
    { phase: "spawned", exit_code: 0 }, { phase: "exited", exit_code: null }, { phase: "exited", exit_code: 256 }]) {
    reject(value => { value.events[0].observation = { ...lifecycle(), ...patch }; });
  }
  reject(value => { delete value.events[0].observation.exit_code; });
});

test("proxy metadata rejects credentials, raw targets, invalid decisions and byte bounds", () => {
  for (const patch of [{ destination_host: "user:password@example.org" }, { destination_host: "https://example.org/private" },
    { destination_host: "127.0.0.1" }, { destination_host: "UPPER.example.org" }, { destination_host: "*.example.org" },
    { destination_host: "a".repeat(64) + ".example.org" }, { destination_port: 0 }, { destination_port: 65536 },
    { destination_host: null }, { destination_port: null }, { outcome: "allowed" }, { http_status: 201 },
    { outcome: "policy_denied", http_status: 200 }, { outcome: "authentication_denied", http_status: 403 },
    { outcome: "proxy_failed", http_status: 399 }, { http_status: 600 }, { request_bytes: -1 },
    { reply_bytes: Number.MAX_SAFE_INTEGER + 1 }, { request_bytes: 1.2 }]) {
    reject(value => { value.events[0].observation = { ...proxy(), ...patch }; });
  }
  reject(value => { value.events[0].observation = proxy(); delete value.events[0].observation.destination_port; });
});

test("observer status preserves stopped/unavailable and inactive history without positive assessment", () => {
  for (const [reportedState, status, reason] of [["stopped", "stopped", null], ["unavailable", "unavailable", "source_missing"],
    ["observing", "stale", null]]) {
    const value = snapshot(); Object.assign(value.sources[0], { reportedState, status, reason });
    assert.deepEqual(parseMacWorkspaceHostObservers(value, company), value);
  }
  const value = snapshot(); value.sources[0].credentialActive = false; value.sources[0].status = "credential_inactive";
  value.events[0].credentialActive = false;
  assert.deepEqual(parseMacWorkspaceHostObservers(value, company), value);
  for (const patch of [{ credentialActive: false }, { status: "credential_inactive" }, { status: "unavailable" },
    { reportedState: "stopped" }, { reportedState: "unavailable", reason: null }, { reason: "source_missing" },
    { reportedState: "unavailable", status: "unavailable", reason: "arbitrary" },
    { reportedState: "stopped", status: "stale" }]) reject(value => Object.assign(value.sources[0], patch));
  for (const patch of [{ state: "unavailable" }, { state: "stopped", reason: "source_missing" },
    { source: "system_wide" }, { state: "ready" }]) {
    reject(value => { value.events[0].observation = { ...observerStatus(), ...patch }; });
  }
});

test("observer timestamps, collection bounds, duplicate identities and completeness fail closed", () => {
  for (const change of [
    value => { value.events[0].observedAtMs = 0; },
    value => { value.events[0].observedAtMs = ms + 15_001; },
    value => { value.sources[0].observedAtMs = Number.MAX_SAFE_INTEGER; },
    value => { value.events[0].receivedAt = "invalid"; },
    value => { value.sources.push(source()); value.completeness.sourceStatesReturned = 2; },
    value => { value.events.push(event(proxy())); value.completeness.eventsReturned = 2; },
    value => { value.sources = Array(101).fill(source()); value.completeness.sourceStatesReturned = 101; },
    value => { value.events = Array(101).fill(event(lifecycle())); value.completeness.eventsReturned = 101; },
    value => { value.completeness.eventsReturned = 0; },
    value => { value.completeness.limit = 200; },
    value => { value.completeness.eventsTruncated = "false"; },
  ]) reject(change);
  const value = snapshot(); value.events[0].observedAtMs = ms + 15_000;
  assert.deepEqual(parseMacWorkspaceHostObservers(value, company), value);
});

test("reported observer rows age locally using both observation and receipt time", () => {
  assert.equal(macObserverDisplayStatus(source(), ms + 15_000), "reported");
  assert.equal(macObserverDisplayStatus(source(), ms + 15_001), "stale");
  assert.equal(macObserverDisplayStatus({ ...source(), observedAtMs: ms + 1 }, ms), "stale");
  assert.equal(macObserverDisplayStatus({ ...source(), observedAtMs: ms + 10_000 }, ms + 20_000), "stale");
  assert.equal(macObserverDisplayStatus({ ...source(), observedAtMs: ms - 20_000 }, ms), "stale");
  for (const status of ["stopped", "unavailable", "credential_inactive", "stale"]) {
    assert.equal(macObserverDisplayStatus({ ...source(), status }, ms + 60_000), status);
  }
  const html = render({ nowMs: ms + 15_001 });
  assert.match(html, /Report stale/);
  assert.doesNotMatch(html, /Observing · host reported/);
});

test("observer fetch awaits a company-scoped same-origin request and refuses HTTP/malformed responses", async () => {
  const signal = new AbortController().signal;
  let release; let done = false;
  const pending = fetchMacWorkspaceHostObservers(company, signal, async (url, init) => {
    assert.equal(url, `/api/company/companies/${company}/workspace-security/host-observer-status`);
    assert.equal(init.method, "GET"); assert.equal(init.cache, "no-store"); assert.equal(init.signal, signal);
    assert.equal(init.headers, undefined); assert.equal(init.body, undefined);
    await new Promise(resolve => { release = resolve; }); return Response.json(snapshot());
  }).then(value => { done = true; return value; });
  await Promise.resolve(); assert.equal(done, false); release(); assert.equal((await pending).companyId, company);
  await assert.rejects(fetchMacWorkspaceHostObservers(company, undefined, async () => new Response("missing", { status: 503 })), /unavailable/);
  await assert.rejects(fetchMacWorkspaceHostObservers(company, undefined, async () => Response.json({ ...snapshot(), companyId: id(90) })), /malformed contract/);
  assert.notDeepEqual(macHostObserversQueryKey(company), macHostObserversQueryKey(id(90)));
  assert.notDeepEqual(macHostObserversQueryKey(null), macHostObserversQueryKey(company));
});

test("rendered observers state exact source limits, provenance and blocked runtime", () => {
  const value = snapshot(); value.events.push({ ...event(proxy()), eventId: id(9) }); value.completeness.eventsReturned = 2;
  const html = render({ snapshot: value });
  for (const text of [/Owned leader lifecycle/, /Workspace leader spawned · PID 123/, /CONNECT completed · HTTP 200/,
    /registry.npmjs.org:443/, /Request 100 bytes · Reply 300 bytes/, /Authenticated host report/, /Runtime integration remains blocked/,
    /completed CONNECT requests through the owned proxy/, /Descendant exec\/fork and system-wide process, file and network coverage are excluded/, /do not attest enforcement/,
    /View limit: 100 source states and 100 events/]) assert.match(html, text);
  assert.doesNotMatch(html, /Enable runtime|Activate workspace|Protected|System-wide coverage active/);
  const legacy = { schema: "company_os.macos_workspace_security_snapshot.v1", companyId: company, platform: "macos",
    runtimeIntegration: "blocked", activationAvailable: false, gate: { state: "passed", evidenceRef: null },
    desiredPolicies: [], sync: { status: "not_connected", acks: [] }, telemetry: { status: "not_connected", events: [] },
    completeness: { limit: 100, returned: 0, truncated: false } };
  const integrated = renderToStaticMarkup(React.createElement(MacWorkspaceSecurityView, { snapshot: legacy, companySelected: true,
    companySlug: null, loading: false, refreshing: false, error: null, onRefresh() {},
    hostObservers: React.createElement(MacWorkspaceHostObservers, { companyId: company, snapshot: value, loading: false,
      refreshing: false, error: null, nowMs: ms }) }));
  assert.match(integrated, /Owned Mac observers/); assert.match(integrated, /Recorded server receipts/);
});

test("stopped/unavailable/inactive and truncated observer reports remain explicit", () => {
  for (const [state, status, reason, label] of [["stopped", "stopped", null, /Observer stopped/],
    ["unavailable", "unavailable", "source_replaced", /Observer unavailable/],
    ["observing", "credential_inactive", null, /Credential inactive or expired/]]) {
    const value = snapshot(); Object.assign(value.sources[0], { reportedState: state, status, reason, credentialActive: status !== "credential_inactive" });
    const html = render({ snapshot: value, nowMs: ms + 60_000 });
    assert.match(html, label); assert.doesNotMatch(html, /Observing · host reported/);
  }
  const value = snapshot(); Object.assign(value.completeness, { sourceStatesTruncated: true, eventsTruncated: true });
  const html = render({ snapshot: value });
  assert.match(html, /More source states are outside this bounded view/); assert.match(html, /Older events are outside this bounded view/);
  value.sources = []; value.completeness.sourceStatesReturned = 0;
  assert.match(render({ snapshot: value }), /No current observer report is available. Event history alone does not establish coverage/);
});

test("portable timestamps outside the Date range remain renderable historical metadata", () => {
  const value = snapshot();
  Object.assign(value.sources[0], { reportedState: "unavailable", status: "unavailable", reason: "source_stale",
    observedAtMs: Number.MAX_SAFE_INTEGER });
  value.events[0].observedAtMs = Number.MAX_SAFE_INTEGER;
  const html = render({ snapshot: value });
  assert.match(html, /9007199254740991 ms \(outside displayable date range\)/);
  assert.match(html, /Observer unavailable/);
  assert.doesNotMatch(html, /dateTime="9007199254740991"|Observing · host reported/);
});

test("selection changes, refresh, loading and errors hide cached observer successes and history", () => {
  for (const props of [{ companyId: null }, { companyId: id(90) }, { refreshing: true }, { loading: true },
    { error: "unavailable" }, { snapshot: undefined }]) {
    const html = render(props);
    assert.doesNotMatch(html, /Observing · host reported|Workspace leader spawned|CONNECT completed/);
    assert.doesNotMatch(html, new RegExp(id(3)));
  }
  assert.match(render({ refreshing: true }), /Refreshing observer reports/);
  assert.match(render({ error: "unavailable" }), /role="alert"/);
});

// Run this entry directly with repeated --capture <path> to parse and render real API evidence.
for (let index = 2; index < process.argv.length; index += 1) {
  if (process.argv[index] !== "--capture" || !process.argv[index + 1] || process.argv[index + 1].startsWith("--")) {
    throw new Error("Use repeated --capture <API JSON path> arguments.");
  }
  const path = process.argv[++index];
  test(`actual API capture parses and renders: ${basename(path)}`, () => {
    const value = JSON.parse(readFileSync(path, "utf8"));
    let html;
    if (value.schema === "company_os.macos_workspace_host_status.v1") {
      const parsed = parseMacWorkspaceHostStatus(value, value.companyId);
      html = renderToStaticMarkup(React.createElement(MacWorkspaceHostStatus, {
        companyId: value.companyId, snapshot: parsed, loading: false, refreshing: false, error: null,
      }));
      assert.equal(parsed.runtimeIntegration, "blocked");
    } else {
      const parsed = parseMacWorkspaceHostObservers(value, value.companyId);
      const nowMs = Math.max(...[...parsed.sources, ...parsed.events].flatMap(row => [row.observedAtMs, Date.parse(row.receivedAt)]), 0);
      html = render({ companyId: value.companyId, snapshot: parsed, nowMs });
      assert.match(html, /Runtime integration remains blocked/);
      const name = basename(path);
      if (name.includes("connected")) {
        assert.equal(new Set(parsed.sources.filter(row => row.status === "reported").map(row => row.observerSource)).size, 2);
        assert.ok(parsed.events.some(row => row.observation.kind === "owned_process_lifecycle"));
        assert.ok(parsed.events.some(row => row.observation.kind === "proxy_decision"));
      }
      if (name.includes("stopped")) {
        assert.ok(parsed.sources.some(row => row.status === "stopped")); assert.match(html, /Observer stopped/);
      }
      if (name.includes("stale")) {
        assert.ok(parsed.sources.some(row => row.status === "stale")); assert.match(html, /Report stale/);
      }
      if (name.includes("inactive")) {
        assert.ok(parsed.sources.length > 0 && parsed.sources.every(row => row.status === "credential_inactive"));
        assert.doesNotMatch(html, /Observing · host reported/);
      }
      if (name.includes("capped")) assert.equal(parsed.completeness.eventsTruncated, true);
      if (name.includes("other-company")) {
        assert.equal(parsed.sources.length, 0); assert.equal(parsed.events.length, 0);
      }
    }
    assert.doesNotMatch(html, /Enable runtime|Activate workspace/);
    writeFileSync(path + ".rendered.html", html, { mode: 0o600 });
  });
}
