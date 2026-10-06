import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import test from "node:test";

process.env.HSM_CONSOLE_URL = "http://company-os.test";

const { canRetryCompanyPrincipalRead, retrySafeCompanyReadAfterUnauthorized } = await import("../app/lib/company-access-recovery.ts");
const { createDeviceKeyMaterial } = await import("../app/lib/device-key-store.ts");
const broker = await import("../app/lib/company-access-broker.ts");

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
