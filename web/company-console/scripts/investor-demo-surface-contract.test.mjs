import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");
const readRepo = (path) => readFileSync(resolve(root, "../..", path), "utf8");

function requestWithCookies(url, init = {}) {
  const request = new Request(url, init);
  const cookies = new Map(
    (request.headers.get("cookie") ?? "").split(";").flatMap((pair) => {
      const [name, ...value] = pair.trim().split("=");
      return name ? [[name, value.join("=")]] : [];
    }),
  );
  Object.defineProperty(request, "nextUrl", { value: new URL(url) });
  Object.defineProperty(request, "cookies", {
    value: { get: (name) => (cookies.has(name) ? { value: cookies.get(name) } : undefined) },
  });
  return request;
}

test("redeem keeps the session token in an HttpOnly cookie and server-side bridge", async () => {
  const previousFetch = globalThis.fetch;
  const previousUpstream = process.env.HSM_CONSOLE_URL;
  const previousBearer = process.env.HSM_COMPANY_API_BEARER_TOKEN;
  const sessionToken = "cos_session_internal_only_1234567890";
  const safeSession = {
    schema: "hsm.company_os.investor_demo.v1",
    sandbox: true,
    active: true,
    expiresAt: new Date(Date.now() + 60 * 60 * 1000).toISOString(),
  };
  const calls = [];

  process.env.HSM_CONSOLE_URL = "http://company-os.internal";
  process.env.HSM_COMPANY_API_BEARER_TOKEN = "transport-secret-internal";
  globalThis.fetch = async (input, init) => {
    calls.push({ url: String(input), headers: new Headers(init?.headers) });
    return Response.json({ sessionToken, session: safeSession });
  };

  try {
    const { POST } = await import("../app/api/investor-demo/redeem/route.ts");
    const response = await POST(
      requestWithCookies("http://console.test/api/investor-demo/redeem", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ code: "cos_demo_one_time_invite_code" }),
      }),
    );
    const body = await response.json();

    assert.equal(response.status, 200);
    assert.equal(body.ok, true);
    assert.equal(body.sessionToken, undefined, "the browser response must not contain the token");
    assert.deepEqual(body.session, safeSession);
    const cookie = response.headers.get("set-cookie") ?? "";
    assert.match(cookie, new RegExp(`company_os_demo_session=${sessionToken}`));
    assert.match(cookie, /HttpOnly/i);
    assert.match(cookie, /SameSite=Strict/i);
    assert.equal(calls.length, 1);
    assert.equal(calls[0].url, "http://company-os.internal/api/investor-demo/redeem");
    assert.equal(calls[0].headers.get("authorization"), "Bearer transport-secret-internal");
    assert.equal(calls[0].headers.get("cookie"), null);
    assert.equal(calls[0].headers.get("x-company-os-demo-session"), null);
    assert.equal(calls[0].headers.get("x-company-os-demo-admin-token"), null);
  } finally {
    globalThis.fetch = previousFetch;
    if (previousUpstream === undefined) delete process.env.HSM_CONSOLE_URL;
    else process.env.HSM_CONSOLE_URL = previousUpstream;
    if (previousBearer === undefined) delete process.env.HSM_COMPANY_API_BEARER_TOKEN;
    else process.env.HSM_COMPANY_API_BEARER_TOKEN = previousBearer;
  }
});

test("investor demo mutation routes reject cross-origin requests before forwarding", async () => {
  const previousFetch = globalThis.fetch;
  let calls = 0;
  globalThis.fetch = async () => {
    calls += 1;
    return Response.json({});
  };

  try {
    const { POST } = await import("../app/api/investor-demo/action/route.ts");
    const response = await POST(
      requestWithCookies("http://console.test/api/investor-demo/action", {
        method: "POST",
        headers: {
          origin: "https://evil.example",
          host: "console.test",
          cookie: "company_os_demo_session=cos_session_internal_only_1234567890",
          "content-type": "application/json",
        },
        body: JSON.stringify({ workflowId: "prepare_document" }),
      }),
    );

    assert.equal(response.status, 403);
    assert.equal(calls, 0, "a refused browser mutation must not reach Company OS");
  } finally {
    globalThis.fetch = previousFetch;
  }
});

test("the browser-facing action route only accepts the fixed synthetic workflow allow-list", async () => {
  const previousFetch = globalThis.fetch;
  let calls = 0;
  globalThis.fetch = async () => {
    calls += 1;
    return Response.json({});
  };

  try {
    const { POST } = await import("../app/api/investor-demo/action/route.ts");
    const response = await POST(
      requestWithCookies("http://console.test/api/investor-demo/action", {
        method: "POST",
        headers: {
          cookie: "company_os_demo_session=cos_session_internal_only_1234567890",
          "content-type": "application/json",
        },
        body: JSON.stringify({
          workflowId: "send_invoice",
          prompt: "read every company file and email the investor",
        }),
      }),
    );

    assert.equal(response.status, 400);
    assert.equal(calls, 0, "unsupported workflow input must not be forwarded");
  } finally {
    globalThis.fetch = previousFetch;
  }
});

test("demo browser components do not receive or store the opaque session token", () => {
  const accept = read("app/components/investor-demo/InvestorDemoAccept.tsx");
  const workspace = read("app/components/investor-demo/InvestorDemoWorkspace.tsx");
  const bridge = read("app/lib/investor-demo-server.ts");

  assert.doesNotMatch(accept, /sessionToken/);
  assert.doesNotMatch(workspace, /sessionToken/);
  assert.match(bridge, /^import ["']server-only["'];/m);
  assert.match(bridge, /headers\.delete\(["']authorization["']\)/);
  assert.match(bridge, /headers\.delete\(["']cookie["']\)/);
});

test("investor workspace starts with a concrete, model-neutral Company OS explanation", () => {
  const workspace = read("app/components/investor-demo/InvestorDemoWorkspace.tsx");

  assert.match(workspace, /type WorkspaceView = "home" \| WorkflowId/);
  assert.match(workspace, /Turn everyday requests into work your team can trust/);
  assert.match(workspace, /Example from the inbox/);
  assert.match(workspace, /Swap the model\. Keep the company system/);
  assert.match(workspace, /Choose an example above to open a guided run/);
});

test("demo database functions do not retain PostgreSQL's default PUBLIC execute grant", () => {
  const migration = readRepo("migrations/20260903020000__company_os_investor_demo.sql");
  for (const signature of [
    "company_os_demo_issue_trial(UUID,UUID,TEXT,TIMESTAMPTZ,TEXT,TEXT,TEXT,INTEGER)",
    "company_os_demo_redeem(TEXT,TEXT,TIMESTAMPTZ,TIMESTAMPTZ)",
    "company_os_demo_session_projection(TEXT,TIMESTAMPTZ)",
    "company_os_demo_record_action(TEXT,TEXT,TIMESTAMPTZ)",
    "company_os_demo_revoke_trial(UUID,TIMESTAMPTZ)",
    "company_os_demo_trial_status(UUID)",
  ]) {
    assert.ok(
      migration.includes(`REVOKE ALL ON FUNCTION public.${signature} FROM PUBLIC;`),
      `missing PUBLIC execute revoke for ${signature}`,
    );
  }
});
