import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import childProcess from "node:child_process";
import { syncBuiltinESMExports } from "node:module";
import { promisify } from "node:util";

import { NextRequest } from "next/server.js";

// Own the external macOS Keychain seam so route fixtures never touch a real device identity.
let keychainContents = "";
const originalExecFile = childProcess.execFile;
const keychainExecFile = () => { throw new Error("Unexpected callback Keychain access"); };
Object.defineProperty(keychainExecFile, promisify.custom, { configurable: true, value: async (command, args) => {
  assert.equal(command, "/usr/bin/security", "the fixture only replaces the Keychain command");
  if (args[0] === "add-generic-password") keychainContents = args.at(-1);
  return { stdout: keychainContents, stderr: "" };
} });
childProcess.execFile = keychainExecFile;
syncBuiltinESMExports();
test.after(() => { childProcess.execFile = originalExecFile; syncBuiltinESMExports(); });

const OPERATOR_SECRET = "company-access-recovery-test-secret";
const AUTH_HOME = mkdtempSync(join(tmpdir(), "hsm-company-access-recovery-"));
process.env.HSM_CONSOLE_URL = "http://company-os.test";
process.env.OPERATOR_SECRET = OPERATOR_SECRET;
process.env.HSM_COMPANY_OS_AUTH_HOME = AUTH_HOME;
// Keep the device identity in AUTH_HOME. Without this, macOS writes it to the
// one real Keychain item and replaces the developer's own device key.
process.env.HSM_DEVICE_IDENTITY_BACKEND = "file";
test.after(() => rmSync(AUTH_HOME, { recursive: true, force: true }));

const {
  canRetryCompanyPrincipalRead,
  companyAccessWasLost,
  retrySafeCompanyReadAfterUnauthorized,
} = await import("../app/lib/company-access-recovery.ts");
const { createDeviceKeyMaterial, persistDeviceIdentity } = await import("../app/lib/device-key-store.ts");
const broker = await import("../app/lib/company-access-broker.ts");
const companySessionRoute = await import("../app/api/company-session/route.ts");
const companyProxyRoute = await import("../app/api/company/[[...path]]/route.ts");

// The routes resolve the human device from the auth home; give them one.
const deviceIdentity = {
  ...createDeviceKeyMaterial("recovery route test"),
  deviceId: randomUUID(),
  humanIdentityId: randomUUID(),
};
await persistDeviceIdentity(deviceIdentity);

test("only safe Company OS reads are eligible for one principal refresh retry", () => {
  const companyId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";

  assert.equal(canRetryCompanyPrincipalRead("GET", ["companies", companyId, "traces", "stream"]), true);
  assert.equal(canRetryCompanyPrincipalRead("HEAD", ["companies", companyId, "tasks"]), true);
  assert.equal(canRetryCompanyPrincipalRead("POST", ["companies", companyId, "traces", "query"]), true);
  assert.equal(canRetryCompanyPrincipalRead("POST", ["companies", companyId, "tasks"]), false);
  assert.equal(canRetryCompanyPrincipalRead("PATCH", ["companies", companyId, "tasks", "task-1"]), false);
  assert.equal(canRetryCompanyPrincipalRead("POST", ["companies", "not-a-company", "traces", "query"]), false);
});

test("a rejected safe read is retried once after refresh, while a mutation is never replayed", async () => {
  let refreshCount = 0;
  let retryCount = 0;
  const recovered = await retrySafeCompanyReadAfterUnauthorized({
    response: Response.json({ error: "stale principal" }, { status: 401 }),
    safeRead: true,
    refreshCredential: async () => { refreshCount += 1; },
    retryRequest: async () => {
      retryCount += 1;
      return Response.json({ ok: true });
    },
  });
  assert.equal(recovered.retried, true);
  assert.equal(recovered.response.status, 200);
  assert.equal(refreshCount, 1);
  assert.equal(retryCount, 1);

  const mutationResponse = Response.json({ error: "unauthorized" }, { status: 401 });
  const notReplayed = await retrySafeCompanyReadAfterUnauthorized({
    response: mutationResponse,
    safeRead: false,
    refreshCredential: async () => { refreshCount += 1; },
    retryRequest: async () => {
      retryCount += 1;
      return Response.json({ ok: true });
    },
  });
  assert.equal(notReplayed.retried, false);
  assert.equal(notReplayed.response, mutationResponse);
  assert.equal(refreshCount, 1);
  assert.equal(retryCount, 1);
});

test("a rejected cached credential is exchanged once and concurrent stale reads share recovery", async () => {
  const previousFetch = globalThis.fetch;
  const companyId = randomUUID();
  const material = createDeviceKeyMaterial("recovery test");
  const identity = {
    ...material,
    deviceId: randomUUID(),
    humanIdentityId: randomUUID(),
  };
  let exchangeCount = 0;
  globalThis.fetch = async (input) => {
    assert.match(String(input), /human-access\/principal-exchange$/);
    exchangeCount += 1;
    return Response.json({
      credential: exchangeCount === 1 ? "hsmp_stale" : "hsmp_refreshed",
      principal: "operator@example.test",
      role: "owner",
      expires_at: new Date(Date.now() + 60 * 60 * 1_000).toISOString(),
    });
  };

  try {
    const original = await broker.companyCredential(identity, companyId);
    assert.equal(original.credential, "hsmp_stale");

    const recovered = await Promise.all([
      broker.refreshCompanyCredentialAfterRejection(identity, companyId, original.credential),
      broker.refreshCompanyCredentialAfterRejection(identity, companyId, original.credential),
    ]);
    assert.deepEqual(recovered.map((value) => value.credential), ["hsmp_refreshed", "hsmp_refreshed"]);
    assert.equal(exchangeCount, 2, "the device exchanges a fresh company credential only once");

    const lateRejection = await broker.refreshCompanyCredentialAfterRejection(identity, companyId, original.credential);
    assert.equal(lateRejection.credential, "hsmp_refreshed");
    assert.equal(exchangeCount, 2, "a delayed rejection cannot evict a credential refreshed by another request");
  } finally {
    broker.clearCompanyCredential(identity, companyId);
    globalThis.fetch = previousFetch;
  }
});

test("trace streaming stops reconnecting on auth failures and bounds transient retries", async () => {
  const { consumeTraceStream, TraceStreamError, traceStreamFailureAction } = await import("../app/lib/trace-stream.ts");
  const originalFetch = globalThis.fetch;

  assert.deepEqual(traceStreamFailureAction(new TraceStreamError("unauthorized", 401), 0), { kind: "attention" });
  assert.deepEqual(traceStreamFailureAction(new Error("network down"), 0), { kind: "retry", delayMs: 1_500 });
  assert.deepEqual(traceStreamFailureAction(new Error("network down"), 5), { kind: "retry", delayMs: 30_000 });
  assert.deepEqual(traceStreamFailureAction(new Error("network down"), 6), { kind: "unavailable" });

  globalThis.fetch = async () => Response.json({
    error: "We couldn’t verify your access.",
    code: "company_session_reauthorization_required",
  }, { status: 401 });
  try {
    await assert.rejects(
      consumeTraceStream({
        apiBase: "http://console.test",
        companyId: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
        signal: new AbortController().signal,
        onEvent: () => undefined,
      }),
      (error) => error instanceof TraceStreamError
        && error.status === 401
        && error.code === "company_session_reauthorization_required",
    );
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("trace history does not repeat rejected auth requests but gets one transient retry", async () => {
  const { fetchTraceQuery, TraceQueryError, shouldRetryTraceQuery } = await import("../app/lib/trace-investigation.ts");
  const originalFetch = globalThis.fetch;

  assert.equal(shouldRetryTraceQuery(0, new TraceQueryError("session rejected", 401)), false);
  assert.equal(shouldRetryTraceQuery(0, new Error("service unavailable")), true);
  assert.equal(shouldRetryTraceQuery(1, new Error("service unavailable")), false);

  globalThis.fetch = async () => Response.json({
    error: "We couldn’t verify your access.",
    code: "company_session_reauthorization_required",
  }, { status: 401 });
  try {
    await assert.rejects(
      fetchTraceQuery({
        apiBase: "http://console.test",
        companyId: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
        statement: "source=otel-v1-apm-span-* | head 1",
      }),
      (error) => error instanceof TraceQueryError
        && error.status === 401
        && error.code === "company_session_reauthorization_required",
    );
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("a principal exchange refusal that cannot succeed on retry is lost access; outages are not", () => {
  for (const status of [400, 401, 403, 404, 410, 422]) {
    assert.equal(companyAccessWasLost(status), true, `${status} drops the selection`);
  }
  for (const status of [408, 429, 500, 502, 503, 504]) {
    assert.equal(companyAccessWasLost(status), false, `${status} keeps the selection`);
  }
});

/** Stub Company OS: the principal exchange answers `exchangeStatus`; anything else succeeds. */
async function withExchangeStatus(exchangeStatus, run) {
  const previousFetch = globalThis.fetch;
  globalThis.fetch = async (input) => {
    if (/human-access\/principal-exchange$/.test(String(input))) {
      return Response.json({ error: "Company not found" }, { status: exchangeStatus });
    }
    return Response.json({ ok: true });
  };
  try {
    return await run();
  } finally {
    // Let the proxy's fire-and-forget refusal receipt settle against the stub.
    await new Promise((resolve) => setTimeout(resolve, 20));
    globalThis.fetch = previousFetch;
  }
}

function selectedCompanyRequest(url, companyId) {
  return new NextRequest(url, {
    headers: {
      cookie: `op_token=${OPERATOR_SECRET}; hsm_human_device=${deviceIdentity.deviceId}; hsm_human_company_id=${companyId}`,
    },
  });
}

function clearsCompanySelection(response) {
  return /hsm_human_company_id=;[^,]*Max-Age=0/i.test(response.headers.get("set-cookie") ?? "");
}

test("a company that no longer exists ends the saved company session instead of 503ing forever", async () => {
  const deleted = randomUUID();
  const session = await withExchangeStatus(404, () =>
    companySessionRoute.GET(selectedCompanyRequest("http://console.test/api/company-session", deleted)));
  assert.equal(session.status, 401);
  assert.equal((await session.json()).code, "company_session_reauthorization_required");
  assert.ok(clearsCompanySelection(session), "company-session clears the deleted company's cookie");

  const proxied = await withExchangeStatus(404, () =>
    companyProxyRoute.GET(
      selectedCompanyRequest(`http://console.test/api/company/companies/${deleted}/tasks`, deleted),
      { params: Promise.resolve({ path: ["companies", deleted, "tasks"] }) },
    ));
  assert.equal(proxied.status, 401);
  assert.equal((await proxied.json()).code, "company_session_reauthorization_required");
  assert.ok(clearsCompanySelection(proxied), "the proxy clears the deleted company's cookie");
});

test("a Company OS outage during the principal exchange keeps the saved company selection", async () => {
  const companyId = randomUUID();
  const session = await withExchangeStatus(503, () =>
    companySessionRoute.GET(selectedCompanyRequest("http://console.test/api/company-session", companyId)));
  assert.equal(session.status, 503);
  assert.equal((await session.json()).code, "company_session_refresh_unavailable");
  assert.ok(!clearsCompanySelection(session), "an outage must not drop the selection");

  const proxied = await withExchangeStatus(503, () =>
    companyProxyRoute.GET(
      selectedCompanyRequest(`http://console.test/api/company/companies/${companyId}/tasks`, companyId),
      { params: Promise.resolve({ path: ["companies", companyId, "tasks"] }) },
    ));
  assert.equal(proxied.status, 503);
  assert.equal((await proxied.json()).code, "company_session_refresh_unavailable");
  assert.ok(!clearsCompanySelection(proxied), "an outage must not drop the selection");
});

// Company OS lists companies only to a principal bound to a company (review R1). Under a
// human session the proxy scopes the list read to the selected company and binds it
// server-side; a browser-supplied binding header is never forwarded.
test("a human session lists companies with its own exchanged credential bound to its company", async () => {
  const companyId = randomUUID();
  const otherCompanyId = randomUUID();
  const previousFetch = globalThis.fetch;
  const forwarded = [];
  globalThis.fetch = async (input, init) => {
    const url = String(input instanceof Request ? input.url : input);
    if (url.endsWith("/human-access/principal-exchange")) {
      return Response.json({
        credential: "hsmp_company_list_member",
        principal: "operator@example.test",
        role: "member",
        expires_at: new Date(Date.now() + 60 * 60 * 1_000).toISOString(),
      });
    }
    forwarded.push({ url, headers: new Headers(init?.headers) });
    return Response.json({ companies: [{ id: companyId }] });
  };
  try {
    for (const method of ["GET", "HEAD"]) {
      const request = new NextRequest("http://console.test/api/company/companies", {
        method,
        headers: {
          cookie: `op_token=${OPERATOR_SECRET}; hsm_human_device=${deviceIdentity.deviceId}; hsm_human_company_id=${companyId}`,
          "x-hsm-principal-company-id": otherCompanyId,
        },
      });
      const handler = method === "GET" ? companyProxyRoute.GET : companyProxyRoute.HEAD;
      const response = await handler(request, { params: Promise.resolve({ path: ["companies"] }) });
      assert.equal(response.status, 200, `${method} company list is not refused as cross-company`);
    }
    assert.equal(forwarded.length, 2);
    for (const { url, headers } of forwarded) {
      assert.equal(url, "http://company-os.test/api/company/companies");
      assert.equal(headers.get("x-hsm-principal-token"), "hsmp_company_list_member");
      assert.equal(headers.get("x-hsm-principal-company-id"), companyId);
    }
  } finally {
    broker.clearCompanyCredential(deviceIdentity, companyId);
    globalThis.fetch = previousFetch;
  }
});
