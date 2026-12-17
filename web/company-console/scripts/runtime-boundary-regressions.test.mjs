import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import * as proxySafety from "../app/lib/proxy-safety.ts";
import * as integrationImport from "../app/lib/integration-import.ts";
import { claimWork } from "../app/lib/company-control-v2.ts";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");
const assertFunction = (value, message) => assert.equal(value instanceof Function, true, message);

test("every catch-all proxy contains decoded path segments inside its upstream prefix", () => {
  for (const route of [
    "app/api/company/[[...path]]/route.ts",
    "app/api/console/[[...path]]/route.ts",
  ]) {
    assert.match(read(route), /buildScopedUpstreamUrl/, route);
  }
  assert.throws(
    () =>
      proxySafety.buildScopedUpstreamUrl(
        "http://127.0.0.1:3847",
        "/api/console",
        ["foo/../../company", "secrets"],
        "",
      ),
    /unsafe proxy path/,
  );
  assert.equal(
    proxySafety.buildScopedUpstreamUrl(
      "http://127.0.0.1:3847",
      "/api/console",
      ["coverage-100%"],
      "",
    ),
    "http://127.0.0.1:3847/api/console/coverage-100%25",
  );
});

test("proxy response headers cannot set console-origin cookies", () => {
  assertFunction(proxySafety.sanitizeProxyResponseHeaders, "sanitizeProxyResponseHeaders export");
  const headers = proxySafety.sanitizeProxyResponseHeaders(
    new Headers({
      "set-cookie": "op_token=attacker; HttpOnly",
      "content-type": "application/json",
      "transfer-encoding": "chunked",
    }),
  );
  assert.equal(headers.get("set-cookie"), null);
  assert.equal(headers.get("transfer-encoding"), null);
  assert.equal(headers.get("content-type"), "application/json");
});

test("company ids compare canonically without weakening UUID validation", () => {
  assertFunction(proxySafety.normalizeCompanyId, "normalizeCompanyId export");
  assert.equal(
    proxySafety.normalizeCompanyId("AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA"),
    "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
  );
  assert.equal(proxySafety.normalizeCompanyId("not-a-company"), null);
});

test("task-scoped principal forwarding requires an upstream task-company match", async () => {
  const companyId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
  const taskId = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
  const resolved = [];
  const match = await proxySafety.resolveProxyPrincipalCompany(
    ["tasks", taskId, "stigmergic-note"],
    companyId,
    async (id) => {
      resolved.push(id);
      return companyId;
    },
  );
  assert.equal(match, companyId);
  assert.deepEqual(resolved, [taskId]);

  const mismatch = await proxySafety.resolveProxyPrincipalCompany(
    ["tasks", taskId, "state"],
    companyId,
    async () => "cccccccc-cccc-4ccc-8ccc-cccccccccccc",
  );
  assert.equal(mismatch, null, "a cookie principal must not cross company ownership");
});

test("task ownership lookup is lightweight, bounded, and cannot recurse into Console", () => {
  assert.equal(
    proxySafety.upstreamSharesOrigin("http://127.0.0.1:3050", "http://127.0.0.1:3050"),
    true,
  );
  assert.equal(
    proxySafety.upstreamSharesOrigin("http://127.0.0.1:3847", "http://127.0.0.1:3050"),
    false,
  );
  const route = read("app/api/company/[[...path]]/route.ts");
  assert.match(route, /upstreamSharesOrigin\(UPSTREAM, req\.nextUrl\.origin\)/);
  assert.match(route, /lookupTaskCompanyId\(UPSTREAM, taskId\)/);
  assert.doesNotMatch(route, /response\.json\(\)/);
  // The Console and CLI proxies share one task-ownership lookup.
  const lookup = read("app/lib/task-company-lookup.ts");
  assert.match(lookup, /\["tasks", taskId, "company"\]/);
  assert.match(lookup, /readBoundedUtf8Body\(response\.body, TASK_COMPANY_LOOKUP_MAX_BYTES\)/);
  assert.doesNotMatch(lookup, /\["tasks", taskId, "llm-context"\]/);
  assert.doesNotMatch(lookup, /response\.json\(\)/);
});

test("flat workspace delete rejects null and array JSON shapes", () => {
  assert.equal(proxySafety.parseWorkspaceDeleteBody(null), null);
  assert.equal(proxySafety.parseWorkspaceDeleteBody([]), null);
  assert.deepEqual(
    proxySafety.parseWorkspaceDeleteBody({
      companyId: "AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA",
      path: "docs/plan.md",
    }),
    {
      companyId: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
      path: "docs/plan.md",
    },
  );
});

test("governance session preserves cookies on transient validation failures", () => {
  const route = read("app/api/governance-session/route.ts");
  assert.match(route, /shouldClearSessionCookies/);
  assert.match(route, /upstreamStatus/);
  assert.doesNotMatch(route, /if \(!response\.ok\) clearSessionCookies/);
});

test("bootstrap activation includes company identity", () => {
  // The root route now redirects to /workspace; the retained classic
  // company-creation surface owns the direct bootstrap-session activation.
  const page = read("app/classic/page.tsx");
  const call =
    page.match(
      /fetch\(["']\/api\/governance-session[\s\S]{0,500}?JSON\.stringify\(\{[\s\S]{0,180}?\}\)/,
    )?.[0] ?? "";
  assert.match(call, /companyId\s*:/);
});

test("governance controls trust the validated HttpOnly session instead of plaintext token state", () => {
  const panel = read("app/components/workspace/GovernanceAdminPanel.tsx");
  assert.match(panel, /const tokenRequired = activeTokenCount > 0 && !principalSessionActive/);
  assert.doesNotMatch(panel, /const tokenRequired[^;]*adminToken/);
  assert.match(panel, /setAdminPrincipal\(body\.principal/);
  assert.doesNotMatch(panel, /const headers = auth\?\.token/);
});

test("failed integration imports preserve server receipts for partial-state recovery", () => {
  const panel = read("app/components/workspace/CompanyIntegrationDiscoveryPanel.tsx");
  assert.match(panel, /const result = isRecordValue\(body\.result\)/);
  assert.match(panel, /const receipts = Array\.isArray\(result\.receipts\)/);
  assert.match(panel, /if \(!response\.ok\)[\s\S]{0,220}receipts/);
});

test("request size enforcement measures UTF-8 bytes and checks declared length", () => {
  assertFunction(integrationImport.utf8ByteLength, "utf8ByteLength export");
  assert.equal(integrationImport.utf8ByteLength("😀"), 4);
  assertFunction(integrationImport.declaredBodyTooLarge, "declaredBodyTooLarge export");
  assert.equal(
    integrationImport.declaredBodyTooLarge(new Headers({ "content-length": "65537" }), 65536),
    true,
  );
  for (const route of [
    "app/api/integrations-discovery/route.ts",
    "app/api/integrations-discovery/import/route.ts",
  ]) {
    const source = read(route);
    assert.match(source, /declaredBodyTooLarge/);
    assert.match(source, /readBoundedUtf8Body/);
  }
});

test("chunked request bodies cancel as soon as they cross the byte limit", async () => {
  assertFunction(integrationImport.readBoundedUtf8Body, "readBoundedUtf8Body export");
  let cancelled = false;
  let emitted = 0;
  const stream = new ReadableStream({
    pull(controller) {
      emitted += 1;
      controller.enqueue(new Uint8Array(32 * 1024).fill(97));
    },
    cancel() {
      cancelled = true;
    },
  });

  const result = await integrationImport.readBoundedUtf8Body(stream, 64 * 1024);
  assert.deepEqual(result, { ok: false, reason: "too_large" });
  assert.equal(cancelled, true);
});

test("bounded request reader accepts an exact-limit UTF-8 body", async () => {
  assertFunction(integrationImport.readBoundedUtf8Body, "readBoundedUtf8Body export");
  const bytes = new TextEncoder().encode("😀".repeat(16 * 1024));
  const stream = new ReadableStream({
    start(controller) {
      controller.enqueue(bytes.subarray(0, 31_999));
      controller.enqueue(bytes.subarray(31_999));
      controller.close();
    },
  });

  const result = await integrationImport.readBoundedUtf8Body(stream, 64 * 1024);
  assert.equal(result.ok, true);
  assert.equal(result.ok && result.text, "😀".repeat(16 * 1024));
});

test("bounded raw reader preserves binary proxy bodies", async () => {
  assertFunction(integrationImport.readBoundedBody, "readBoundedBody export");
  const expected = Uint8Array.from([0, 255, 1, 254]);
  const stream = new ReadableStream({
    start(controller) {
      controller.enqueue(expected.subarray(0, 2));
      controller.enqueue(expected.subarray(2));
      controller.close();
    },
  });
  const result = await integrationImport.readBoundedBody(stream, expected.byteLength);
  assert.equal(result.ok, true);
  assert.deepEqual(result.ok && [...result.bytes], [...expected]);
});

test("discovery routes use the bounded stream reader instead of Request.text", () => {
  for (const route of [
    "app/api/integrations-discovery/route.ts",
    "app/api/integrations-discovery/import/route.ts",
  ]) {
    const source = read(route);
    assert.match(source, /readBoundedUtf8Body\(req\.body, MAX_REQUEST_BYTES\)/);
    assert.doesNotMatch(source, /req\.text\(\)/);
  }
});

test("principal-session validation canonicalizes the upstream company id", () => {
  const route = read("app/api/governance-session/route.ts");
  assert.match(route, /normalizeCompanyId\(isStringValue\(body\.company_id\)/);
  assert.doesNotMatch(route, /body\.company_id !== companyId/);
});

test("server principal reaches task-scoped Company OS mutations without widening to arbitrary paths", () => {
  const auth = read("app/lib/company-os-server-auth.ts");
  const chat = read("app/lib/agent-chat-server.ts");
  const workerStart = read("app/lib/worker-execute-start.ts");
  assert.match(auth, /function isTaskScopedCompanyRequest/);
  assert.match(auth, /company\\\/tasks/);
  assert.match(auth, /boundCompanyRequest \|\| taskScopedRequest/);
  assert.match(auth, /session && \(boundCompanyRequest \|\| taskScopedRequest\)/);
  assert.match(chat, /\/api\/company\/tasks\/\$\{encodeURIComponent\(taskId\)\}\/checkout/);
  // The execute-worker POST lives in worker-execute-start.ts; the chat server
  // hands it the active task and its server-principal fetch.
  assert.match(
    workerStart,
    /\/api\/company\/tasks\/\$\{encodeURIComponent\(params\.taskId\)\}\/execute-worker/,
  );
  assert.match(chat, /const fetch = companyOsServerFetch;/);
  assert.match(
    chat,
    /startWorkerExecute\(\{[^}]*taskId: params\.activeTaskId,[^}]*fetchImpl: fetch,/,
  );
});

test("integration import prefers the browser cookie principal binding", () => {
  assertFunction(
    integrationImport.selectImportPrincipalBinding,
    "selectImportPrincipalBinding export",
  );
  assert.deepEqual(
    integrationImport.selectImportPrincipalBinding({
      cookieToken: "cookie-token",
      cookieCompanyId: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
      headerToken: "header-token",
      requestedCompanyId: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
    }),
    {
      token: "cookie-token",
      companyId: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
    },
  );
});

test("authenticated server import can bind its principal header to the requested company", () => {
  assertFunction(
    integrationImport.selectImportPrincipalBinding,
    "selectImportPrincipalBinding export",
  );
  assert.deepEqual(
    integrationImport.selectImportPrincipalBinding({
      headerToken: "header-token",
      requestedCompanyId: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
    }),
    {
      token: "header-token",
      companyId: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
    },
  );
  assert.equal(
    integrationImport.selectImportPrincipalBinding({ headerToken: "header-token" }),
    null,
  );

  const route = read("app/api/integrations-discovery/import/route.ts");
  assert.match(route, /selectImportPrincipalBinding/);
  assert.match(route, /req\.headers\.get\(["']x-hsm-principal-token["']\)/);
  assert.ok(
    route.indexOf("verifyOperatorToken(req)") <
      route.indexOf('req.headers.get("x-hsm-principal-token")'),
    "operator authentication must run before the server principal header is consumed",
  );
});

test("dedicated delete proxies validate IDs, encode destinations, and strip response cookies", () => {
  const routes = [
    "app/api/company/companies/[companyId]/workspace/file/delete/route.ts",
    "app/api/company/companies/[companyId]/memory/[memoryId]/delete/route.ts",
    "app/api/company/delete-workspace-file/route.ts",
  ];
  for (const route of routes) {
    const source = read(route);
    assert.match(source, /buildScopedUpstreamUrl/);
    assert.match(source, /sanitizeProxyResponseHeaders/);
    assert.doesNotMatch(source, /const dest = `\$\{UPSTREAM\}/);
  }
  assert.match(read(routes[0]), /normalizeCompanyId/);
  assert.match(read(routes[1]), /normalizeCompanyId\((?:params\.)?memoryId\)/);
  assert.match(read(routes[2]), /parseWorkspaceDeleteBody/);
});

test("every body-forwarding proxy cancels an oversized stream before buffering it", () => {
  for (const route of [
    "app/api/company/[[...path]]/route.ts",
    "app/api/console/[[...path]]/route.ts",
    "app/api/company/companies/[companyId]/workspace/file/delete/route.ts",
    "app/api/company/companies/[companyId]/memory/[memoryId]/delete/route.ts",
  ]) {
    const source = read(route);
    assert.match(source, /MAX_(?:PROXY_)?BODY_BYTES\s*=\s*8 \* 1024 \* 1024/, route);
    assert.match(source, /declaredBodyTooLarge/, route);
    assert.match(source, /readBoundedBody\(req\.body, MAX_(?:PROXY_)?BODY_BYTES\)/, route);
    assert.doesNotMatch(source, /req\.arrayBuffer\(\)/, route);
  }

  const flatDelete = read("app/api/company/delete-workspace-file/route.ts");
  assert.match(flatDelete, /MAX_BODY_BYTES\s*=\s*8 \* 1024 \* 1024/);
  assert.match(flatDelete, /declaredBodyTooLarge/);
  assert.match(flatDelete, /readBoundedUtf8Body\(req\.body, MAX_BODY_BYTES\)/);
  assert.doesNotMatch(flatDelete, /req\.json\(\)/);
});

test("control.v2 Console traffic binds the HttpOnly principal to the body company", () => {
  const proxy = read("app/api/company/[[...path]]/route.ts");
  assert.match(proxy, /CONTROL_V2_PATHS/);
  assert.match(proxy, /controlV2RequestCompany\(pathSegments, forwardedBody\)/);
  assert.match(
    proxy,
    /principalToken && boundCompanyId && legacyRequestCompanyId === boundCompanyId/,
  );
  assert.ok(
    proxy.indexOf("readBoundedBody(req.body, MAX_PROXY_BODY_BYTES)") <
      proxy.indexOf("controlV2RequestCompany(pathSegments, forwardedBody)"),
    "the bounded body must be available before deriving its company binding",
  );
});

test("Flywheel claim handoff consumes typed control.v2 query and command routes", () => {
  const component = read("app/components/workspace/FlywheelClaimHandoff.tsx");
  const client = read("app/lib/company-control-v2.ts");
  assert.match(component, /queryOperatingContext/);
  assert.match(component, /claimWork/);
  assert.doesNotMatch(
    component,
    /selection-decisions\/\$\{encodeURIComponent\(selection\.decision_id\)\}\/prepare-claim/,
  );
  assert.match(client, /company_os\.control\.v2/);
  assert.match(client, /\/api\/company\/control\/v2\/query/);
  assert.match(client, /\/api\/company\/control\/v2\/command/);
  assert.match(client, /operation: "get_operating_context"/);
  assert.doesNotMatch(client, /x-hsm-principal-token/i);
});

test("Control v2 sends selection provenance only for a guided claim", async (t) => {
  const companyId = "11111111-1111-4111-8111-111111111111";
  const taskId = "22222222-2222-4222-8222-222222222222";
  const decisionId = "33333333-3333-4333-8333-333333333333";
  const offer = {
    offer_token: "fixture-offer",
    binding: { company_id: companyId, work_id: taskId, operation: "claim_work" },
    expires_at: new Date(Date.now() + 60_000).toISOString(),
    input: { input_type: "no_input" },
  };
  const requests = [];
  t.mock.method(globalThis, "fetch", async (url, options) => {
    assert.equal(url, "/api/company/control/v2/command");
    requests.push(JSON.parse(options.body));
    return Response.json({
      schema: "company_os.control.v2",
      company_id: companyId,
      work_id: taskId,
    });
  });

  await claimWork("", companyId, taskId, "fixture-direct", offer);
  await claimWork("", companyId, taskId, "fixture-guided", offer, decisionId);

  assert.deepEqual(
    requests.map(({ command }) => command),
    [{ operation: "claim_work" }, { operation: "claim_work", selection_decision_id: decisionId }],
  );
});

test("secret-field recognition covers common camelCase credential names", () => {
  assertFunction(integrationImport.findForbiddenSecretKey, "findForbiddenSecretKey export");
  for (const key of ["accessToken", "refreshToken", "authState", "clientSecret", "apiKey"]) {
    assert.equal(integrationImport.findForbiddenSecretKey({ nested: [{ [key]: "value" }] }), key);
  }
});

test("collapsed navigation renders active state from the shared route helper", () => {
  const shell = read("app/components/console/ConsoleAppShell.tsx");
  const collapsed = shell.slice(shell.indexOf('aria-label="Workspace navigation collapsed"'));
  assert.match(collapsed, /workspaceNavActive\(pathname, href\)/);
  assert.match(collapsed, /aria-current/);
  assert.match(collapsed, /nd-ws-nav-link--active/);
});
