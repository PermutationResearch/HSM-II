import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import { buildScopedUpstreamUrl, sanitizeProxyRequestHeaders } from "../app/lib/proxy-safety.ts";
import { localDeviceLoginAvailable } from "../app/lib/operator-session-policy.ts";
import {
  OPERATOR_TICKET_TTL_MS,
  createOperatorTicketStore,
} from "../app/lib/operator-session-ticket.ts";
import { workspaceNavActive } from "../app/lib/workspace-nav.ts";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("unrelated upstream proxies never receive browser credentials", () => {
  const headers = sanitizeProxyRequestHeaders(
    new Headers({
      authorization: "Bearer operator-secret",
      cookie: "hsm_principal_token=principal-secret; theme=dark",
      "x-hsm-principal-token": "principal-secret",
      "x-hsm-principal-company-id": "11111111-1111-4111-8111-111111111111",
      accept: "application/json",
    }),
  );

  assert.equal(headers.get("authorization"), null);
  assert.equal(headers.get("cookie"), null);
  assert.equal(headers.get("x-hsm-principal-token"), null);
  assert.equal(headers.get("x-hsm-principal-company-id"), null);
  assert.equal(headers.get("accept"), "application/json");

  for (const route of ["app/api/console/[[...path]]/route.ts"]) {
    assert.match(read(route), /sanitizeProxyRequestHeaders/);
  }
});

test("production operator authentication has a same-origin HttpOnly session flow", () => {
  const auth = read("app/lib/auth.ts");
  const session = read("app/api/operator-session/route.ts");
  const login = read("app/operator-login/OperatorLoginForm.tsx");

  assert.match(auth, /verifyOperatorCandidate/);
  assert.match(session, /sameOrigin/);
  assert.match(session, /x-forwarded-host/);
  assert.match(session, /parsedOrigin\.host === requestHost/);
  assert.match(session, /httpOnly:\s*true/);
  assert.match(session, /sameSite:\s*["']strict["']/);
  assert.match(session, /req\.nextUrl\.protocol === ["']https:["']/);
  assert.doesNotMatch(session, /NEXT_PUBLIC.*OPERATOR/i);
  assert.match(login, /type="password"/);
  assert.match(login, /credentials:\s*["']same-origin["']/);
  assert.doesNotMatch(login, /localStorage|sessionStorage/);
});

test("local-device sign-in never derives authority from request host headers", () => {
  const session = read("app/api/operator-session/route.ts");

  assert.equal(
    localDeviceLoginAvailable({ NODE_ENV: "development" }),
    false,
    "no secret and no opt-in: closed, like the routes",
  );
  assert.equal(
    localDeviceLoginAvailable({ NODE_ENV: "development", HSM_OPERATOR_AUTH_OPEN: "1" }),
    true,
  );
  assert.equal(
    localDeviceLoginAvailable({
      NODE_ENV: "development",
      HSM_OPERATOR_AUTH_OPEN: "1",
      OPERATOR_SECRET: "configured",
    }),
    false,
  );
  assert.equal(
    localDeviceLoginAvailable({
      NODE_ENV: "development",
      HSM_OPERATOR_AUTH_OPEN: "1",
      OPERATOR_SECRET: "  configured  ",
    }),
    false,
  );
  assert.equal(
    localDeviceLoginAvailable({ NODE_ENV: "production", HSM_OPERATOR_AUTH_OPEN: "1" }),
    false,
  );
  assert.equal(
    localDeviceLoginAvailable({
      NODE_ENV: "development",
      HSM_OPERATOR_AUTH_OPEN: "1",
      HSM_OPERATOR_LOCAL_LOGIN: "0",
    }),
    false,
  );
  assert.doesNotMatch(session, /isLoopbackRequest/);
  assert.doesNotMatch(session, /host === ["']localhost["']|host === ["']127\.0\.0\.1["']/);
  assert.match(session, /localDeviceLoginAvailable/);
});

test("a launcher sign-in ticket works once, expires, and never outnumbers its cap", () => {
  let clock = 1_000;
  const tickets = createOperatorTicketStore(() => clock);

  const first = tickets.mint();
  assert.match(first, /^[A-Za-z0-9_-]{43}$/, "256 random bits, URL-safe");
  assert.equal(tickets.redeem("not-a-ticket"), false);
  assert.equal(tickets.redeem(first), true);
  assert.equal(tickets.redeem(first), false, "a second use is refused");

  const stale = tickets.mint();
  clock += OPERATOR_TICKET_TTL_MS;
  assert.equal(tickets.redeem(stale), false, "refused at the moment it expires");

  const oldest = tickets.mint();
  const later = Array.from({ length: 8 }, () => tickets.mint());
  assert.equal(
    tickets.redeem(oldest),
    false,
    "the oldest outstanding ticket is dropped at the cap",
  );
  assert.equal(tickets.redeem(later[0]), true);
  assert.equal(tickets.redeem(later[7]), true);
});

test("a sign-in ticket is minted only for the secret in a header and redeemed only same-origin", () => {
  const session = read("app/api/operator-session/route.ts");
  const login = read("app/operator-login/OperatorLoginForm.tsx");

  const post = session.slice(
    session.indexOf("export async function POST"),
    session.indexOf("export async function DELETE"),
  );
  const mint = post.slice(
    post.indexOf('body.mode === "ticket"'),
    post.indexOf("isStringValue(body.ticket)"),
  );
  assert.ok(
    post.indexOf("sameOrigin(req)") < post.indexOf('body.mode === "ticket"'),
    "the origin check runs before any ticket step",
  );
  assert.match(mint, /verifyOperatorCandidate\(bearerCandidate\(req\)\)/);
  assert.doesNotMatch(mint, /verifyOperatorToken|cookie/i, "a browser session cannot mint tickets");
  assert.match(mint, /no-store/);
  assert.match(post, /operatorSessionTickets\.redeem\(body\.ticket\)/);
  assert.doesNotMatch(
    session,
    /searchParams/,
    "no ticket or secret is ever read from a URL by the route",
  );
  assert.match(
    login,
    /searchParams\.delete\("ticket"\)[\s\S]*replaceState[\s\S]*openSession\(\s*\{ ticket \}/,
    "the ticket leaves the address before it is used",
  );
});

test("privileged company proxy keeps the destination inside its route prefix", () => {
  assert.equal(
    buildScopedUpstreamUrl(
      "http://127.0.0.1:3847",
      "/api/company",
      ["companies", "abc", "tasks"],
      "?limit=2",
    ),
    "http://127.0.0.1:3847/api/company/companies/abc/tasks?limit=2",
  );
  for (const attack of [
    ["..", "console", "secrets"],
    ["%2e%2e", "console", "secrets"],
    ["%252e%252e", "console", "secrets"],
    ["companies%2f..%2fconsole", "secrets"],
    ["companies\\..\\console", "secrets"],
  ]) {
    assert.throws(
      () => buildScopedUpstreamUrl("http://127.0.0.1:3847", "/api/company", attack, ""),
      /unsafe proxy path/i,
      attack.join("/"),
    );
  }
  assert.match(read("app/api/company/[[...path]]/route.ts"), /buildScopedUpstreamUrl/);
});

test("company proxy refuses bearer-only mutations without an authenticated session", () => {
  const companyProxy = read("app/api/company/[[...path]]/route.ts");
  assert.match(companyProxy, /!safeHeaders\.has\("x-hsm-principal-token"\)/);
  assert.match(companyProxy, /req\.method !== "GET"/);
  assert.match(companyProxy, /req\.method !== "HEAD"/);
  assert.match(companyProxy, /an authenticated company session is required for this operation/);
});

test("workspace family children activate their collapsed primary parent", () => {
  for (const path of ["/workspace/issues", "/workspace/my-work", "/workspace/approvals"]) {
    assert.equal(workspaceNavActive(path, "/workspace/issues"), true, path);
  }
  // The four-step primary navigation groups the task graph under Work.
  for (const path of ["/workspace/beads", "/workspace/beads/abc"]) {
    assert.equal(workspaceNavActive(path, "/workspace/beads"), true, path);
    assert.equal(workspaceNavActive(path, "/workspace/issues"), true, path);
  }
  for (const path of [
    "/workspace/quality",
    "/workspace/runs",
    "/workspace/trace/abc",
    "/workspace/papercuts",
  ]) {
    assert.equal(workspaceNavActive(path, "/workspace/quality"), true, path);
  }
  assert.equal(workspaceNavActive("/workspace/governance", "/workspace/operate"), true);
  assert.equal(workspaceNavActive("/workspace/daemons", "/workspace/operate"), true);
  assert.equal(workspaceNavActive("/workspace/issues", "/workspace/operate"), false);
  assert.equal(workspaceNavActive("/workspace/papercuts", "/workspace/operate"), false);
  assert.equal(workspaceNavActive("/workspace/dashboard", "/workspace/operate"), false);
  assert.match(
    read("app/components/console/ConsoleAppShell.tsx"),
    /import \{ workspaceNavActive \}/,
  );
});

test("principal sessions are company-bound at every server-only fetch boundary", () => {
  const session = read("app/api/governance-session/route.ts");
  const companyProxy = read("app/api/company/[[...path]]/route.ts");
  const serverAuth = read("app/lib/company-os-server-auth.ts");

  assert.match(session, /companyId/);
  assert.match(session, /principal-session/);
  assert.match(session, /withCompanyOsPrincipal/);
  assert.match(session, /hsm_principal_company_id/);
  assert.match(session, /export async function GET/);
  assert.match(session, /(?:companyId|requestedCompanyId)\.toLowerCase\(\)/);
  assert.match(companyProxy, /hsm_principal_company_id/);
  assert.match(companyProxy, /boundCompanyId/);
  assert.match(serverAuth, /companyId/);
  assert.match(serverAuth, /targetCompanyId/);
  assert.match(serverAuth, /session\.companyId === companyId/);
  assert.match(serverAuth, /headers\.delete\(["']x-hsm-principal-token["']\)/);
});

test("a selected human company cannot fall back to another company's legacy principal", async () => {
  const humanCompanyId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
  const legacyCompanyId = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
  const operatorSecret = "cross-company-regression-secret";
  const previousOperatorSecret = process.env.OPERATOR_SECRET;
  const previousFetch = globalThis.fetch;
  const upstreamUrls = [];
  process.env.OPERATOR_SECRET = operatorSecret;
  globalThis.fetch = async (input) => {
    upstreamUrls.push(String(input instanceof Request ? input.url : input));
    return Response.json({ ok: true });
  };

  try {
    const { POST } = await import("../app/api/company/[[...path]]/route.ts");
    const url = `http://console.test/api/company/companies/${legacyCompanyId}/tasks`;
    const request = new Request(url, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        cookie: [
          `op_token=${operatorSecret}`,
          `hsm_human_company_id=${humanCompanyId}`,
          "hsm_human_device_id=device-a",
          "hsm_principal_token=legacy-company-b-token",
          `hsm_principal_company_id=${legacyCompanyId}`,
        ].join("; "),
      },
      body: JSON.stringify({ title: "must not cross tenants" }),
    });
    const cookieValues = new Map(
      request.headers
        .get("cookie")
        ?.split(";")
        .map((pair) => {
          const [name, ...value] = pair.trim().split("=");
          return [name, value.join("=")];
        }),
    );
    Object.defineProperties(request, {
      nextUrl: { value: new URL(url) },
      cookies: {
        value: {
          get: (name) => (cookieValues.has(name) ? { value: cookieValues.get(name) } : undefined),
        },
      },
    });
    const response = await POST(request, {
      params: Promise.resolve({ path: ["companies", legacyCompanyId, "tasks"] }),
    });

    assert.equal(response.status, 403);
    // Let the fire-and-forget refusal-receipt report settle: it is the one
    // permitted outbound call (to the selected company's ledger), and the
    // refused request itself must never be forwarded upstream.
    await new Promise((resolveSettle) => setTimeout(resolveSettle, 100));
    const forwarded = upstreamUrls.filter((url) => !url.includes("/human-access/proxy-refusals"));
    assert.deepEqual(
      forwarded,
      [],
      "the mismatched request must be refused before proxying upstream",
    );
  } finally {
    globalThis.fetch = previousFetch;
    if (previousOperatorSecret === undefined) delete process.env.OPERATOR_SECRET;
    else process.env.OPERATOR_SECRET = previousOperatorSecret;
  }
});

test("a selected human company can read global health without forwarding its company credential", async () => {
  const humanCompanyId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
  const operatorSecret = "global-health-regression-secret";
  const previousOperatorSecret = process.env.OPERATOR_SECRET;
  const previousFetch = globalThis.fetch;
  const forwarded = [];
  process.env.OPERATOR_SECRET = operatorSecret;
  globalThis.fetch = async (input, init) => {
    forwarded.push({
      url: String(input instanceof Request ? input.url : input),
      headers: new Headers(init?.headers),
    });
    return Response.json({ postgres_ok: true });
  };

  try {
    const { GET } = await import("../app/api/company/[[...path]]/route.ts");
    const url = "http://console.test/api/company/health";
    const request = new Request(url, {
      headers: { cookie: `op_token=${operatorSecret}; hsm_human_company_id=${humanCompanyId}` },
    });
    const cookieValues = new Map(
      request.headers
        .get("cookie")
        ?.split(";")
        .map((pair) => {
          const [name, ...value] = pair.trim().split("=");
          return [name, value.join("=")];
        }),
    );
    Object.defineProperties(request, {
      nextUrl: { value: new URL(url) },
      cookies: {
        value: {
          get: (name) => (cookieValues.has(name) ? { value: cookieValues.get(name) } : undefined),
        },
      },
    });

    const response = await GET(request, { params: Promise.resolve({ path: ["health"] }) });
    assert.equal(response.status, 200);
    assert.equal(forwarded.length, 1);
    assert.equal(forwarded[0].url, "http://127.0.0.1:3847/api/company/health");
    assert.equal(forwarded[0].headers.get("x-hsm-principal-token"), null);
  } finally {
    globalThis.fetch = previousFetch;
    if (previousOperatorSecret === undefined) delete process.env.OPERATOR_SECRET;
    else process.env.OPERATOR_SECRET = previousOperatorSecret;
  }
});

// Company OS lists companies only to a principal bound to a company, or to the host platform
// principal (review R1). The proxy must scope the list read to the session's own company and
// must never forward a browser-supplied binding header.
test("the company list read is scoped to the session's company or the platform principal", async () => {
  const boundCompanyId = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
  const otherCompanyId = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
  const operatorSecret = "company-list-scope-secret";
  const platformToken = "platform-principal-token-for-company-list-0001";
  const saved = {
    secret: process.env.OPERATOR_SECRET,
    platform: process.env.HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN,
    fetch: globalThis.fetch,
  };
  const forwarded = [];
  process.env.OPERATOR_SECRET = operatorSecret;
  globalThis.fetch = async (input, init) => {
    forwarded.push({
      url: String(input instanceof Request ? input.url : input),
      headers: new Headers(init?.headers),
    });
    return Response.json({ companies: [] });
  };
  const listRequest = (cookies, headers = {}) => {
    const url = "http://console.test/api/company/companies";
    const request = new Request(url, {
      headers: { cookie: [`op_token=${operatorSecret}`, ...cookies].join("; "), ...headers },
    });
    const cookieValues = new Map(
      request.headers
        .get("cookie")
        ?.split(";")
        .map((pair) => {
          const [name, ...value] = pair.trim().split("=");
          return [name, value.join("=")];
        }),
    );
    Object.defineProperties(request, {
      nextUrl: { value: new URL(url) },
      cookies: {
        value: {
          get: (name) => (cookieValues.has(name) ? { value: cookieValues.get(name) } : undefined),
        },
      },
    });
    return request;
  };

  try {
    const { GET } = await import("../app/api/company/[[...path]]/route.ts");
    const params = () => ({ params: Promise.resolve({ path: ["companies"] }) });

    // A legacy principal session lists its own company, bound server-side.
    const response = await GET(
      listRequest(
        ["hsm_principal_token=legacy-bound-token", `hsm_principal_company_id=${boundCompanyId}`],
        { "x-hsm-principal-company-id": otherCompanyId },
      ),
      params(),
    );
    assert.equal(response.status, 200);
    assert.equal(forwarded[0].url, "http://127.0.0.1:3847/api/company/companies");
    assert.equal(forwarded[0].headers.get("x-hsm-principal-token"), "legacy-bound-token");
    assert.equal(forwarded[0].headers.get("x-hsm-principal-company-id"), boundCompanyId);

    // An operator without a company session sends no principal unless the host exported one.
    delete process.env.HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN;
    await GET(listRequest([], { "x-hsm-principal-company-id": otherCompanyId }), params());
    assert.equal(forwarded[1].headers.get("x-hsm-principal-token"), null);
    assert.equal(forwarded[1].headers.get("x-hsm-principal-company-id"), null);

    process.env.HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN = platformToken;
    await GET(listRequest([]), params());
    assert.equal(forwarded[2].headers.get("x-hsm-principal-token"), platformToken);
  } finally {
    globalThis.fetch = saved.fetch;
    if (saved.secret === undefined) delete process.env.OPERATOR_SECRET;
    else process.env.OPERATOR_SECRET = saved.secret;
    if (saved.platform === undefined) delete process.env.HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN;
    else process.env.HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN = saved.platform;
  }
});

test("governance mount does not erase a valid shared principal session", () => {
  const panel = read("app/components/workspace/GovernanceAdminPanel.tsx");
  const companyResetEffect =
    panel.match(/useEffect\(\(\) => \{[\s\S]*?\}, \[companyId\]\)/)?.[0] ?? "";
  assert.ok(companyResetEffect, "company reset effect not found");
  assert.doesNotMatch(companyResetEffect, /governance-session[\s\S]*DELETE/);
});

test("operational and process-spawning routes require operator authentication", () => {
  for (const route of [
    "app/api/eval-run/route.ts",
    "app/api/apple-container-sandboxes/route.ts",
    "app/api/architecture/route.ts",
    "app/api/agent-chat-runtime/route.ts",
  ]) {
    const source = read(route);
    assert.match(source, /verifyOperatorToken/);
    assert.match(source, /unauthorizedResponse/);
  }
});
