import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import {
  buildScopedUpstreamUrl,
  sanitizeProxyRequestHeaders,
} from "../app/lib/proxy-safety.ts";
import { workspaceNavActive } from "../app/lib/workspace-nav.ts";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("unrelated upstream proxies never receive browser credentials", () => {
  const headers = sanitizeProxyRequestHeaders(new Headers({
    authorization: "Bearer operator-secret",
    cookie: "hsm_principal_token=principal-secret; theme=dark",
    "x-hsm-principal-token": "principal-secret",
    accept: "application/json",
  }));

  assert.equal(headers.get("authorization"), null);
  assert.equal(headers.get("cookie"), null);
  assert.equal(headers.get("x-hsm-principal-token"), null);
  assert.equal(headers.get("accept"), "application/json");

  for (const route of ["app/api/paperclip/[[...path]]/route.ts", "app/api/console/[[...path]]/route.ts"]) {
    assert.match(read(route), /sanitizeProxyRequestHeaders/);
  }
});

test("production operator authentication has a same-origin HttpOnly session flow", () => {
  const auth = read("app/lib/auth.ts");
  const session = read("app/api/operator-session/route.ts");
  const login = read("app/operator-login/page.tsx");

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

test("privileged company proxy keeps the destination inside its route prefix", () => {
  assert.equal(
    buildScopedUpstreamUrl("http://127.0.0.1:3847", "/api/company", ["companies", "abc", "tasks"], "?limit=2"),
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

test("workspace family children activate their collapsed primary parent", () => {
  for (const path of ["/workspace/issues", "/workspace/my-work", "/workspace/approvals", "/workspace/beads/abc"]) {
    assert.equal(workspaceNavActive(path, "/workspace/issues"), true, path);
  }
  for (const path of ["/workspace/quality", "/workspace/runs", "/workspace/trace/abc", "/workspace/papercuts"]) {
    assert.equal(workspaceNavActive(path, "/workspace/quality"), true, path);
  }
  assert.equal(workspaceNavActive("/workspace/governance", "/workspace/operate"), true);
  assert.equal(workspaceNavActive("/workspace/daemons", "/workspace/operate"), true);
  assert.equal(workspaceNavActive("/workspace/issues", "/workspace/operate"), false);
  assert.equal(workspaceNavActive("/workspace/papercuts", "/workspace/operate"), false);
  assert.equal(workspaceNavActive("/workspace/dashboard", "/workspace/operate"), false);
  assert.match(read("app/components/console/ConsoleAppShell.tsx"), /import \{ workspaceNavActive \}/);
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

test("governance mount does not erase a valid shared principal session", () => {
  const panel = read("app/components/workspace/GovernanceAdminPanel.tsx");
  const companyResetEffect = panel.match(/useEffect\(\(\) => \{[\s\S]*?\}, \[companyId\]\)/)?.[0] ?? "";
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
