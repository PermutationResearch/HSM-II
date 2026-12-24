import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import test from "node:test";

import { drainOnce } from "./company-os-beads-outbox-worker.mjs";
import { createWorkerIdentity } from "./lib/beads-outbox-worker-identity.mjs";

const companyId = "11111111-1111-4111-8111-111111111111";
const base = `/api/company/companies/${companyId}/beads/outbox/enrollment`;
const HOUR = 60 * 60 * 1000;

function fixture() {
  const dir = mkdtempSync(resolve(tmpdir(), "outbox-identity-"));
  const config = {
    companyId,
    storePath: resolve(dir, "identity", `${companyId}.json`),
    principalToken: "",
    consoleUrl: "http://console.test",
    hostLabel: "test-host",
    executorToken: "executor-secret",
    instanceId: "worker-test",
    limit: 25,
    intervalMs: 250,
    reconcileGraceMs: 10_000,
  };
  return { dir, config, cleanup: () => rmSync(dir, { recursive: true, force: true }) };
}

// A fake host that follows the enrollment contract: request -> pending ->
// (approve) -> issued once; refresh rotates single-use; revoke refuses refresh.
function fakeHost({ now }) {
  const state = {
    approved: false,
    revoked: false,
    liveRefresh: null,
    issued: 0,
    calls: [],
    requests: 0,
  };
  const pair = (label) => {
    state.issued += 1;
    state.liveRefresh = `hsmp_refresh_${label}_${state.issued}`;
    return {
      principal: "beads-outbox-worker-0123456789abcdef0123",
      access_token: `hsmp_access_${label}_${state.issued}`,
      access_expires_at: new Date(now() + HOUR).toISOString(),
      refresh_token: state.liveRefresh,
      refresh_expires_at: new Date(now() + 90 * 24 * HOUR).toISOString(),
    };
  };
  const call = async (_config, path, body) => {
    state.calls.push({ path, body });
    if (path === `${base}/request`) {
      state.requests += 1;
      return {
        status: 201,
        body: {
          enrollment_id: `e-${state.requests}`,
          device_code: `hsmp_device_${state.requests}`,
          user_code: state.requests === 1 ? "ABCD-EFGH" : "JKLM-NPQR",
          expires_at: new Date(now() + 15 * 60 * 1000).toISOString(),
          approve_path: "/workspace/governance",
        },
      };
    }
    if (path === `${base}/redeem`) {
      if (!state.approved) return { status: 202, body: { status: "pending" } };
      if (state.issued > 0) return { status: 410, body: { status: "redeemed" } };
      return { status: 200, body: { status: "issued", ...pair("enroll") } };
    }
    if (path === `${base}/refresh`) {
      if (state.revoked || body.refresh_token !== state.liveRefresh) {
        return { status: 401, body: { code: "enrollment_required" } };
      }
      return { status: 200, body: pair("rotated") };
    }
    throw new Error(`unexpected call ${path}`);
  };
  return { state, call };
}

function clock(start = Date.parse("2026-10-07T12:00:00Z")) {
  let current = start;
  return {
    now: () => current,
    advance: (ms) => {
      current += ms;
    },
  };
}

test("an unenrolled worker opens one request, prints the code to approve, and touches no queue route", async () => {
  const { config, cleanup } = fixture();
  const time = clock();
  const host = fakeHost(time);
  const lines = [];
  const identity = createWorkerIdentity({
    config,
    call: host.call,
    log: (line) => lines.push(line),
    now: time.now,
  });
  try {
    const first = await drainOnce(config, {
      identity,
      request: () => assert.fail("queue touched before enrollment"),
    });
    const second = await drainOnce(config, {
      identity,
      request: () => assert.fail("queue touched before enrollment"),
    });

    assert.deepEqual(first, [
      { operation_id: null, outcome: "enrollment_pending", user_code: "ABCD-EFGH" },
    ]);
    assert.deepEqual(second, first, "a pending request is polled, not reopened");
    assert.equal(host.state.requests, 1);
    assert.match(
      lines.join("\n"),
      /Approve code ABCD-EFGH in Company OS → http:\/\/console\.test\/workspace\/governance/,
    );
    assert.equal(statSync(config.storePath).mode & 0o777, 0o600, "identity file is private");
    assert.equal(
      statSync(resolve(config.storePath, "..")).mode & 0o777,
      0o700,
      "identity directory is private",
    );
  } finally {
    cleanup();
  }
});

test("after approval the worker redeems once and calls the queue with its own access token", async () => {
  const { config, cleanup } = fixture();
  const time = clock();
  const host = fakeHost(time);
  const identity = createWorkerIdentity({ config, call: host.call, log: () => {}, now: time.now });
  const seen = [];
  const request = async (_config, path, options) => {
    seen.push({ path, token: await identity.accessToken() });
    return path.endsWith("/heartbeat") ? { accepted: true } : { operations: [] };
  };
  try {
    await drainOnce(config, { identity, request });
    host.state.approved = true;
    const results = await drainOnce(config, { identity, request });

    assert.deepEqual(results, []);
    assert.equal(host.state.issued, 1);
    assert.equal(seen[0].token, "hsmp_access_enroll_1");
    const stored = readFileSync(config.storePath, "utf8");
    assert.match(stored, /hsmp_refresh_enroll_1/);
    assert.doesNotMatch(
      stored,
      /hsmp_device_1/,
      "the one-time poll secret is dropped once redeemed",
    );
  } finally {
    cleanup();
  }
});

test("an access token near expiry is renewed by single-use rotation without a person", async () => {
  const { config, cleanup } = fixture();
  const time = clock();
  const host = fakeHost(time);
  host.state.approved = true;
  const identity = createWorkerIdentity({ config, call: host.call, log: () => {}, now: time.now });
  try {
    await identity.ensure();
    await identity.ensure();
    assert.equal(await identity.accessToken(), "hsmp_access_enroll_1");

    time.advance(HOUR - 60 * 1000);
    assert.equal(await identity.accessToken(), "hsmp_access_rotated_2", "renews inside the margin");
    assert.equal(await identity.accessToken(), "hsmp_access_rotated_2", "a fresh token is reused");
    const refreshes = host.state.calls.filter((call) => call.path.endsWith("/refresh"));
    assert.deepEqual(
      refreshes.map((call) => call.body.refresh_token),
      ["hsmp_refresh_enroll_1"],
    );
  } finally {
    cleanup();
  }
});

test("a revoked enrollment raises an alarm, drops the credentials, and opens a new request", async () => {
  const { config, cleanup } = fixture();
  const time = clock();
  const host = fakeHost(time);
  host.state.approved = true;
  const lines = [];
  const identity = createWorkerIdentity({
    config,
    call: host.call,
    log: (line) => lines.push(line),
    now: time.now,
  });
  try {
    await identity.ensure();
    await identity.ensure();
    host.state.revoked = true;
    time.advance(HOUR);

    // The real authorized request path: renewal is refused before any queue call leaves.
    const refused = await drainOnce(
      { ...config, apiBase: "http://company.test", bearerToken: "" },
      { identity, fetchImpl: () => assert.fail("queue called with a revoked enrollment") },
    );
    assert.deepEqual(refused, [{ operation_id: null, outcome: "enrollment_required" }]);
    assert.match(lines.join("\n"), /ALARM enrollment revoked or expired \(enrollment_required\)/);
    assert.doesNotMatch(
      readFileSync(config.storePath, "utf8"),
      /hsmp_refresh/,
      "revoked credentials are dropped",
    );

    const next = await drainOnce(config, {
      identity,
      request: () => assert.fail("queue touched while re-enrolling"),
    });
    assert.deepEqual(next, [
      { operation_id: null, outcome: "enrollment_pending", user_code: "JKLM-NPQR" },
    ]);
  } finally {
    cleanup();
  }
});

test("a queue call refused with 401 renews the token once and retries", async () => {
  const { config, cleanup } = fixture();
  const time = clock();
  const host = fakeHost(time);
  host.state.approved = true;
  const identity = createWorkerIdentity({ config, call: host.call, log: () => {}, now: time.now });
  const tokens = [];
  const fetchImpl = async (url, init) => {
    const token = new Headers(init.headers).get("x-hsm-principal-token");
    tokens.push(token);
    const fresh = token === "hsmp_access_rotated_2";
    const body = url.endsWith("/heartbeat") ? { accepted: true } : { operations: [] };
    return new Response(JSON.stringify(fresh ? body : { error: "expired principal token" }), {
      status: fresh ? 200 : 401,
    });
  };
  try {
    await identity.ensure();
    await identity.ensure();
    const results = await drainOnce(
      { ...config, apiBase: "http://company.test", bearerToken: "" },
      { identity, fetchImpl, command: () => assert.fail("no operations") },
    );

    assert.deepEqual(results, []);
    assert.deepEqual(tokens.slice(0, 2), ["hsmp_access_enroll_1", "hsmp_access_rotated_2"]);
  } finally {
    cleanup();
  }
});

// A refresh revokes every live access token of the worker, so when two
// processes are refused together only the first may rotate.
test("two workers refused together share one renewal instead of revoking each other", async () => {
  const { config, cleanup } = fixture();
  const time = clock();
  const host = fakeHost(time);
  host.state.approved = true;
  const open = () =>
    createWorkerIdentity({ config, call: host.call, log: () => {}, now: time.now });
  const outbox = open();
  const projection = open();
  let live = "hsmp_access_rotated_2";
  // Hold the first refusal until both workers have sent the same stale token.
  let arrived = 0;
  let release;
  const bothArrived = new Promise((done) => {
    release = done;
  });
  const send = async (token) => {
    if (token === "hsmp_access_enroll_1") {
      arrived += 1;
      if (arrived === 2) release();
      await bothArrived;
    }
    if (token !== live) throw Object.assign(new Error("expired principal token"), { status: 401 });
    return token;
  };
  try {
    await outbox.ensure();
    await outbox.ensure();
    const used = await Promise.all([outbox.withAccess(send), projection.withAccess(send)]);

    assert.deepEqual(used, [live, live]);
    assert.equal(host.state.calls.filter(({ path }) => path === `${base}/refresh`).length, 1);

    // A token the store still holds is renewed once, then the refusal is reported.
    live = "never-accepted";
    await assert.rejects(outbox.withAccess(send), { status: 401 });
    assert.equal(host.state.calls.filter(({ path }) => path === `${base}/refresh`).length, 2);
  } finally {
    cleanup();
  }
});

test("a break-glass principal token bypasses enrollment entirely", async () => {
  const { config, cleanup } = fixture();
  const host = fakeHost(clock());
  const identity = createWorkerIdentity({
    config: { ...config, principalToken: "hsmp_break_glass" },
    call: host.call,
  });
  try {
    assert.deepEqual(await identity.ensure(), { state: "enrolled" });
    assert.equal(await identity.accessToken(), "hsmp_break_glass");
    assert.equal(host.state.calls.length, 0);
  } finally {
    cleanup();
  }
});
