import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const read = (path) => readFileSync(resolve(root, path), "utf8");

test("governance administration exposes every lifecycle route", () => {
  const client = read("app/lib/governance-admin.ts");
  const panel = read("app/components/workspace/GovernanceAdminPanel.tsx");

  assert.match(client, /work-packages/);
  assert.match(client, /\$\{root\([^)]*\)\}\/policy/);
  assert.match(client, /\$\{root\([^)]*\)\}\/principal-tokens/);
  assert.match(client, /principal-tokens\/\$\{[^}]+\}\/revoke/);
  assert.match(client, /principal-tokens\/\$\{[^}]+\}\/rotate/);
  assert.match(client, /\$\{root\([^)]*\)\}\/delegations/);
  assert.match(client, /delegations\/\$\{[^}]+\}\/revoke/);
  assert.match(client, /delegation-expiry-warning-windows/);
  assert.match(client, /actionable:\s*boolean/);
  assert.match(client, /useGovernancePolicy/);
  assert.match(client, /usePrincipalTokens/);
  assert.match(client, /useDelegations/);
  assert.match(client, /useInfiniteQuery/);
  assert.match(client, /next_cursor/);
  assert.match(panel, /Load more tokens/);
  assert.match(panel, /Load more delegations/);
});

test("governance page supports policy, token, and delegation operations safely", () => {
  const page = read("app/workspace/governance/page.tsx");
  const panel = read("app/components/workspace/GovernanceAdminPanel.tsx");
  const client = read("app/lib/governance-admin.ts");

  assert.match(page, /GovernanceAdminPanel/);
  assert.match(panel, /Require principal tokens/);
  assert.match(panel, /Enforce scoped delegation/);
  assert.match(panel, /Issue principal token/);
  assert.match(panel, /Rotate/);
  assert.match(panel, /Revoke/);
  assert.match(panel, /Grant delegation/);
  assert.match(panel, /Warning windows/);
  assert.match(panel, /One-time token/);
  assert.match(panel, /Dismiss secret/);
  assert.match(panel, /status/i);
  assert.match(panel, /delegation_source/);
  assert.match(panel, /principal_token_source/);
  assert.match(panel, /Loading policy/);
  assert.match(panel, /Loading principal tokens/);
  assert.match(panel, /Loading delegations/);
  assert.match(panel, /setAdminPrincipal\(""\)/);
  assert.match(panel, /setAdminToken\(""\)/);
  assert.match(panel, /setRevealedToken\(null\)/);
  assert.match(panel, /actions\.issueToken\.reset\(\)/);
  assert.match(panel, /actions\.rotateToken\.reset\(\)/);
  assert.match(panel, /Administrative authority required/);
  assert.match(client, /effective:\s*boolean/);
  assert.match(panel, /delegation\.effective/);
  assert.match(panel, /historical \/ no longer actionable/);
  assert.match(panel, /expired\/ineffective/);
  assert.match(panel, /self-service or owner\/admin/i);
  assert.match(panel, /activeTokenCount/);
  assert.match(panel, /expires_at/);
  assert.match(panel, /company_os:workspace_files/);
});

test("governance is integrated into nav, breadcrumbs, and company search", () => {
  const shell = read("app/components/console/ConsoleAppShell.tsx");
  const search = read("app/lib/company-search.ts");

  assert.match(shell, /\/workspace\/governance/);
  assert.match(shell, /Governance/);
  assert.match(search, /route-governance/);
  assert.match(search, /\/workspace\/governance/);
});

test("governance contract runs in the normal console test suite", () => {
  const pkg = JSON.parse(read("package.json"));
  assert.match(pkg.scripts.test, /governance-admin-contract\.test\.mjs/);
});

test("secure console proxy supplies Rust transport auth and principal session", () => {
  const proxy = read("app/api/company/[[...path]]/route.ts");
  const session = read("app/api/governance-session/route.ts");
  const apiBase = read("app/lib/console-api-base.ts");

  assert.match(proxy, /HSM_COMPANY_API_BEARER_TOKEN/);
  assert.match(proxy, /HSM_COMPANY_API_TOKEN/);
  assert.match(proxy, /headers\.set\(["']authorization["']/i);
  assert.match(proxy, /hsm_principal_token/);
  assert.match(proxy, /x-hsm-principal-token/);
  assert.match(session, /httpOnly:\s*true/);
  assert.match(session, /secure:/);
  assert.match(session, /sameSite:\s*["']strict["']/);
  assert.match(session, /maxAge/);
  assert.match(session, /path:\s*["']\/api["']/, "principal session must also reach AgentChat API routes");
  assert.doesNotMatch(apiBase, /return v;/, "browser Company OS calls must not bypass the authenticated proxy");
});

test("AgentChat and dedicated mutation proxies inherit server-only Company OS credentials", () => {
  const auth = read("app/lib/company-os-server-auth.ts");
  const chat = read("app/api/agent-chat-reply/route.ts");
  const stream = read("app/api/agent-chat-reply/stream/route.ts");
  const memoryDelete = read("app/api/company/companies/[companyId]/memory/[memoryId]/delete/route.ts");
  const workspaceDelete = read("app/api/company/companies/[companyId]/workspace/file/delete/route.ts");
  const flatWorkspaceDelete = read("app/api/company/delete-workspace-file/route.ts");

  assert.match(auth, /AsyncLocalStorage/);
  assert.match(auth, /target\.origin === upstream\.origin/);
  assert.match(auth, /target\.pathname\.startsWith\(["']\/api\/company\//);
  assert.match(auth, /HSM_COMPANY_API_BEARER_TOKEN/);
  assert.match(auth, /x-hsm-principal-token/);
  assert.match(chat, /withCompanyOsPrincipal/);
  assert.match(stream, /withCompanyOsPrincipal/);
  for (const proxy of [memoryDelete, workspaceDelete, flatWorkspaceDelete]) {
    assert.match(proxy, /companyOsServerFetch/);
    assert.match(proxy, /withCompanyOsPrincipal/);
    assert.match(proxy, /AbortController/);
  }
});

test("company creation surfaces and preserves the one-time bootstrap token", () => {
  const adapter = read("app/api-adapter/companies.ts");
  // The front door now redirects to /workspace. Company creation is exposed
  // by the workspace marketplace and its shared catalog adapter instead of
  // the retired root dashboard.
  const main = read("app/workspace/marketplace/page.tsx");
  const creation = read("app/lib/create-from-catalog.ts");
  const onboarding = read("app/components/workspace/CompanyPassportOnboarding.tsx");

  assert.match(adapter, /principal_token/);
  assert.match(adapter, /bootstrap/);
  assert.match(creation, /bootstrap[^\n]*governance[^\n]*principal_token|principal_token[^\n]*bootstrap/s);
  assert.match(main, /bootstrapSecret/);
  assert.match(main, /one-time owner token/i);
  assert.match(onboarding, /bootstrap[^\n]*governance[^\n]*principal_token|principal_token[^\n]*bootstrap/s);
  assert.match(onboarding, /oneTimeToken/);
  assert.match(onboarding, /\/api\/governance-session/);
});

test("governance UI protects policy loading and installs a shared principal session", () => {
  const panel = read("app/components/workspace/GovernanceAdminPanel.tsx");

  assert.match(panel, /policy\.isLoading/);
  assert.match(panel, /policy\.isFetching/);
  assert.match(panel, /policy\.isError/);
  assert.match(panel, /governance-session/);
  assert.match(panel, /Activate principal session/);
  assert.match(panel, /Clear principal session/);
});

test("Rust Console CORS admits the policy PATCH method", () => {
  const consoleMod = read("../../src/console/mod.rs");
  assert.match(consoleMod, /Method::PATCH/);
});
