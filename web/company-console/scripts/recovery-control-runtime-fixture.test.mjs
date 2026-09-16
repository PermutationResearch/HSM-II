import assert from "node:assert/strict";
import test from "node:test";

const upstream = "http://company-os.internal";

test("F-SEC-003 propagates the Company OS bearer to company and approval upstreams only", async () => {
  const previousFetch = globalThis.fetch;
  const previousUpstream = process.env.HSM_CONSOLE_URL;
  const previousBearer = process.env.HSM_COMPANY_API_BEARER_TOKEN;
  const calls = [];

  process.env.HSM_CONSOLE_URL = upstream;
  process.env.HSM_COMPANY_API_BEARER_TOKEN = "transport-secret";
  globalThis.fetch = async (input, init) => {
    calls.push({ url: String(input), headers: new Headers(init?.headers) });
    return Response.json({ ok: true });
  };

  try {
    const { companyOsServerFetch } = await import("../app/lib/company-os-server-auth.ts");
    await companyOsServerFetch(`${upstream}/api/company/companies/company-1/status`, {
      headers: {
        authorization: "Bearer caller-supplied-token",
        cookie: "op_token=browser-secret",
        "x-hsm-principal-token": "principal-secret",
      },
    });
    await companyOsServerFetch(`${upstream}/api/approvals/decide`, {
      headers: { authorization: "Bearer caller-supplied-token" },
    });
    await companyOsServerFetch("http://provider.internal/v1/chat/completions", {
      headers: { authorization: "Bearer provider-token" },
    });

    assert.equal(calls.length, 3);
    for (const call of calls.slice(0, 2)) {
      assert.equal(call.headers.get("authorization"), "Bearer transport-secret");
      assert.equal(call.headers.get("cookie"), null);
      assert.equal(call.headers.get("x-hsm-principal-token"), null);
    }
    assert.equal(calls[2].headers.get("authorization"), "Bearer provider-token");
  } finally {
    globalThis.fetch = previousFetch;
    process.env.HSM_CONSOLE_URL = previousUpstream;
    process.env.HSM_COMPANY_API_BEARER_TOKEN = previousBearer;
  }
});

test("F-SEC-003 leaves auth-on upstream refusal visible when the transport bearer is absent", async () => {
  const previousFetch = globalThis.fetch;
  const previousUpstream = process.env.HSM_CONSOLE_URL;
  const previousBearer = process.env.HSM_COMPANY_API_BEARER_TOKEN;
  const calls = [];

  process.env.HSM_CONSOLE_URL = upstream;
  delete process.env.HSM_COMPANY_API_BEARER_TOKEN;
  globalThis.fetch = async (input, init) => {
    const headers = new Headers(init?.headers);
    calls.push({ url: String(input), headers });
    return headers.has("authorization")
      ? Response.json({ ok: true })
      : Response.json({ error: "unauthorized" }, { status: 401 });
  };

  try {
    const { companyOsServerFetch } = await import("../app/lib/company-os-server-auth.ts");
    const response = await companyOsServerFetch(`${upstream}/api/approvals/decide`);
    assert.equal(response.status, 401);
    assert.equal(calls[0].headers.get("authorization"), null);
  } finally {
    globalThis.fetch = previousFetch;
    process.env.HSM_CONSOLE_URL = previousUpstream;
    process.env.HSM_COMPANY_API_BEARER_TOKEN = previousBearer;
  }
});
