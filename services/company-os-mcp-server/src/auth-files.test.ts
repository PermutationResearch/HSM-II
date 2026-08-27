import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { loadCompanyOsAuthFiles } from "./auth-files.js";
import { persistActiveCompanyBinding } from "./active-company-binding.js";
import { CompanyOsMcpClient } from "./client.js";

test("private install and host bindings hydrate MCP auth without returning secrets", () => {
  const authDir = mkdtempSync(join(tmpdir(), "companyos-auth-files-"));
  writeFileSync(join(authDir, ".env"), "COMPANY_OS_API_TOKEN=service-secret\n", { mode: 0o600 });
  writeFileSync(
    join(authDir, "company-os-host.binding.json"),
    JSON.stringify({
      schema: "hsm.company_os.host_binding.v1",
      company_id: "11111111-1111-4111-8111-111111111111",
      principal: "codex-host",
      principal_token: "hsmp_host_secret",
    }),
    { mode: 0o600 },
  );
  const env: Record<string, string | undefined> = { HSMII_HOME: authDir };
  const client = new CompanyOsMcpClient({ apiBase: "http://127.0.0.1:3847" });
  const result = loadCompanyOsAuthFiles(env);
  client.reloadAuthFromEnv(env);

  assert.deepEqual(result, { service_bearer_loaded: true, host_binding_loaded: true });
  assert.equal(env.HSM_COMPANY_API_BEARER_TOKEN, "service-secret");
  assert.equal(env.HSM_COMPANY_ID, "11111111-1111-4111-8111-111111111111");
  assert.equal(env.HSM_COMPANY_PRINCIPAL_COMPANY_ID, env.HSM_COMPANY_ID);
  assert.equal(env.HSM_COMPANY_PRINCIPAL_TOKEN, "hsmp_host_secret");
  assert.equal(client.principalToken, "hsmp_host_secret");
  assert.equal(client.defaultCompanyId, env.HSM_COMPANY_ID);
  assert.doesNotMatch(JSON.stringify(result), /secret/i);

  writeFileSync(
    join(authDir, "company-os-host.binding.json"),
    JSON.stringify({
      schema: "hsm.company_os.host_binding.v1",
      company_id: "22222222-2222-4222-8222-222222222222",
      principal: "claude-code-host",
      principal_token: "hsmp_refreshed_host_secret",
    }),
    { mode: 0o600 },
  );
  const refreshed = loadCompanyOsAuthFiles(env, { refreshHostBinding: true });
  client.reloadAuthFromEnv(env);
  assert.equal(refreshed.host_binding_loaded, true);
  assert.equal(env.HSM_COMPANY_ID, "22222222-2222-4222-8222-222222222222");
  assert.equal(env.HSM_COMPANY_PRINCIPAL_TOKEN, "hsmp_refreshed_host_secret");
  assert.equal(env.COMPANY_OS_ACTOR, "claude-code-host");
  assert.equal(client.defaultCompanyId, env.HSM_COMPANY_ID);
  assert.equal(client.principalToken, "hsmp_refreshed_host_secret");

  chmodSync(join(authDir, "company-os-host.binding.json"), 0o644);
  assert.throws(() => loadCompanyOsAuthFiles({ HSMII_HOME: authDir }), /mode 0600/);
});

test("the active tenant registry overrides a stale legacy host binding on refresh", async () => {
  const authDir = mkdtempSync(join(tmpdir(), "companyos-active-auth-files-"));
  writeFileSync(
    join(authDir, "company-os-host.binding.json"),
    JSON.stringify({
      schema: "hsm.company_os.host_binding.v1",
      company_id: "11111111-1111-4111-8111-111111111111",
      principal: "legacy-host",
      principal_token: "legacy-secret",
    }),
    { mode: 0o600 },
  );
  const env: Record<string, string | undefined> = { HSM_COMPANY_OS_AUTH_HOME: authDir };
  await persistActiveCompanyBinding(
    "22222222-2222-4222-8222-222222222222",
    "active-secret",
    env,
  );

  const result = loadCompanyOsAuthFiles(env, { refreshHostBinding: true });
  assert.equal(result.host_binding_loaded, true);
  assert.equal(env.HSM_COMPANY_ID, "22222222-2222-4222-8222-222222222222");
  assert.equal(env.HSM_COMPANY_PRINCIPAL_COMPANY_ID, env.HSM_COMPANY_ID);
  assert.equal(env.HSM_COMPANY_PRINCIPAL_TOKEN, "active-secret");
  assert.doesNotMatch(JSON.stringify(result), /active-secret|legacy-secret/);
});
