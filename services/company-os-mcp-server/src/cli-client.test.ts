import assert from "node:assert/strict";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { persistActiveCompanyBinding } from "./active-company-binding.js";
import { resolveCliClient, type CliAuthService } from "./cli-client.js";

function stubAuth(access: () => Promise<{ accessToken: string; apiBase: string; companyId: string; principal: string }>): CliAuthService {
  return {
    login: async () => ({}),
    loginDevice: async () => ({}),
    logout: async () => ({}),
    status: async () => ({}),
    access,
  };
}

test("CLI client resolution honors the same auth files the MCP server honors", async () => {
  const authDir = mkdtempSync(join(tmpdir(), "companyos-cli-client-"));
  const env: Record<string, string | undefined> = { HSM_COMPANY_OS_AUTH_HOME: authDir };
  await persistActiveCompanyBinding("33333333-3333-4333-8333-333333333333", "hsmp_binding_secret", env);
  const auth = stubAuth(async () => {
    throw new Error("keychain must not be consulted when Company OS auth files exist");
  });
  const client = await resolveCliClient(auth, env);
  assert.equal(client.principalToken, "hsmp_binding_secret");
  assert.equal(client.defaultCompanyId, "33333333-3333-4333-8333-333333333333");
  assert.equal(client.principalCompanyId, "33333333-3333-4333-8333-333333333333");
  assert.equal(env.HSM_COMPANY_PRINCIPAL_TOKEN, undefined, "auth-file hydration must not turn into an environment override");
});

test("CLI client resolution falls back to keychain access when no auth files exist", async () => {
  const authDir = mkdtempSync(join(tmpdir(), "companyos-cli-client-empty-"));
  const env: Record<string, string | undefined> = { HSM_COMPANY_OS_AUTH_HOME: authDir };
  const auth = stubAuth(async () => ({
    accessToken: "keychain-access-token",
    apiBase: "https://console.example/api/cli-proxy",
    companyId: "44444444-4444-4444-8444-444444444444",
    principal: "operator@acme",
  }));
  const client = await resolveCliClient(auth, env);
  assert.equal(client.bearerToken, "keychain-access-token");
  assert.equal(client.apiBase, "https://console.example/api/cli-proxy");
  assert.equal(client.defaultCompanyId, "44444444-4444-4444-8444-444444444444");
});
