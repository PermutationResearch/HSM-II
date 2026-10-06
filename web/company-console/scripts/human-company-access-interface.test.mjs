import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";
import { humanSessionProxyReadAllowed } from "../app/lib/proxy-safety.ts";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("ordinary workspace company selection is membership-scoped and tokenless", () => {
  const context = read("app/context/WorkspaceContext.tsx");
  const shell = read("app/components/console/ConsoleAppShell.tsx");

  assert.match(context, /\/api\/human-access\/memberships/);
  assert.match(context, /\/api\/company-session/);
  assert.match(context, /JSON\.stringify\(\{\s*companyId:\s*requestedCompanyId\s*\}\)/);
  assert.doesNotMatch(context, /principalToken|companyActivationToken/i);
  assert.doesNotMatch(shell, /Principal token|Activate and switch|type=["']password["']/i);
});

test("unknown-company states expose invitation and access-request actions in plain language", () => {
  const shell = read("app/components/console/ConsoleAppShell.tsx");

  assert.match(shell, /Request access/);
  assert.match(shell, /Accept invitation/);
  assert.match(shell, /pending/i);
  assert.doesNotMatch(shell, /principal token/i);
});

test("browser-visible company session routes never accept or return a principal bearer", () => {
  const routePath = "app/api/company-session/route.ts";
  assert.equal(existsSync(resolve(root, routePath)), true, `${routePath} must exist`);
  const route = read(routePath);

  assert.match(route, /companyId/);
  assert.match(route, /company-access-broker/);
  assert.doesNotMatch(route, /principalToken|hsm_principal_token|x-hsm-principal-token/i);
});

test("device identity and membership projections are server-owned", () => {
  const deviceStorePath = "app/lib/device-key-store.ts";
  const brokerPath = "app/lib/company-access-broker.ts";
  const membershipsPath = "app/api/human-access/memberships/route.ts";
  for (const path of [deviceStorePath, brokerPath, membershipsPath]) {
    assert.equal(existsSync(resolve(root, path)), true, `${path} must exist`);
  }

  const deviceStore = read(deviceStorePath);
  const broker = read(brokerPath);
  const memberships = read(membershipsPath);
  assert.match(deviceStore, /server-only/);
  assert.match(deviceStore, /device/i);
  assert.match(broker, /server-only/);
  assert.match(memberships, /requireHumanDeviceSession/);
  assert.match(read("app/lib/human-session.ts"), /validateEmailDeviceSession/);
  assert.doesNotMatch(deviceStore + broker + memberships, /localStorage|sessionStorage/);
});

test("email sessions get only explicit workspace reads through the Company proxy", () => {
  const company = "f18a8e36-c763-4889-8e5b-35ef606b0983";
  const other = "9797664c-3548-4c55-af53-bfac0c8aa080";
  assert.equal(humanSessionProxyReadAllowed("GET", ["health"], null), true);
  for (const leaf of ["agents", "setup-readiness", "tasks"]) {
    assert.equal(humanSessionProxyReadAllowed("GET", ["companies", company, leaf], company), true);
  }
  assert.equal(humanSessionProxyReadAllowed("GET", ["companies", other, "tasks"], company), false);
  assert.equal(humanSessionProxyReadAllowed("GET", ["companies", company, "credentials"], company), false);
  assert.equal(humanSessionProxyReadAllowed("POST", ["companies", company, "tasks"], company), false);
  assert.equal(humanSessionProxyReadAllowed("GET", ["companies"], company), false);
});

test("operator sign-in establishes the device identity without exposing credentials", () => {
  const login = read("app/operator-login/page.tsx");
  const humanSession = read("app/api/human-session/route.ts");

  assert.match(login, /fetch\(["']\/api\/human-session["']/);
  assert.match(humanSession, /httpOnly:\s*true/);
  assert.match(humanSession, /adoptLegacyOwnerBinding/);
  assert.doesNotMatch(login, /deviceId|privateKey|principal token/i);
});

test("ordinary and special-purpose proxies resolve company authority through the server broker", () => {
  const proxy = read("app/api/company/[[...path]]/route.ts");
  const humanSession = read("app/lib/human-session.ts");
  const agentChat = read("app/api/agent-chat-reply/route.ts");

  assert.match(proxy, /companyCredential/);
  assert.match(proxy, /isBrokerOnlyPath/);
  assert.match(humanSession, /resolveCompanyPrincipalSession/);
  assert.match(agentChat, /resolveCompanyPrincipalSession/);
  assert.doesNotMatch(agentChat, /hsm_principal_token/);
});

test("company owners can review and approve pending access without handling credentials", () => {
  const shell = read("app/components/console/ConsoleAppShell.tsx");
  const humanAccess = read(resolve(root, "../../src/company_os/human_access/mod.rs"));

  assert.match(humanAccess, /list_access_requests/);
  assert.match(humanAccess, /decide_access_request/);
  assert.match(shell, /Pending access requests/);
  assert.match(shell, /"Approve"/);
  assert.doesNotMatch(shell, /x-hsm-principal-token|principal token/i);
});
