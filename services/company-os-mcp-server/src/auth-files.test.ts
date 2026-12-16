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
  await persistActiveCompanyBinding("22222222-2222-4222-8222-222222222222", "active-secret", env);

  const result = loadCompanyOsAuthFiles(env, { refreshHostBinding: true });
  assert.equal(result.host_binding_loaded, true);
  assert.equal(env.HSM_COMPANY_ID, "22222222-2222-4222-8222-222222222222");
  assert.equal(env.HSM_COMPANY_PRINCIPAL_COMPANY_ID, env.HSM_COMPANY_ID);
  assert.equal(env.HSM_COMPANY_PRINCIPAL_TOKEN, "active-secret");
  assert.doesNotMatch(JSON.stringify(result), /active-secret|legacy-secret/);
});

test("an explicit worker binding survives MCP auth refresh and follows credential rotation", async () => {
  const authDir = mkdtempSync(join(tmpdir(), "companyos-worker-auth-"));
  const companyId = "11111111-1111-4111-8111-111111111111";
  const binding = join(authDir, "desktop-worker.env");
  const env: Record<string, string | undefined> = {
    HSM_COMPANY_OS_AUTH_HOME: authDir,
    HSM_COMPANY_OS_BINDING_FILE: binding,
    HSM_COMPANY_ID: companyId,
    HSM_COMPANY_PRINCIPAL_TOKEN: "worker-secret",
  };
  await persistActiveCompanyBinding(companyId, "human-secret", env);
  writeFileSync(
    binding,
    `HSM_COMPANY_ID=${companyId}\nHSM_PRINCIPAL_TOKEN=worker-secret\nHSM_PRINCIPAL=desktop-worker\n`,
    { mode: 0o600 },
  );
  loadCompanyOsAuthFiles(env, { refreshHostBinding: true });
  assert.equal(
    env.HSM_COMPANY_PRINCIPAL_TOKEN,
    "worker-secret",
    "MCP refresh must retain admitted worker authority",
  );
  assert.equal(env.COMPANY_OS_ACTOR, "desktop-worker");
  writeFileSync(
    binding,
    `HSM_COMPANY_ID=${companyId}\nHSM_PRINCIPAL_TOKEN=rotated-worker-secret\nHSM_PRINCIPAL=desktop-worker\n`,
    { mode: 0o600 },
  );
  loadCompanyOsAuthFiles(env, { refreshHostBinding: true });
  assert.equal(env.HSM_COMPANY_PRINCIPAL_TOKEN, "rotated-worker-secret");
  assert.equal(env.HSM_COMPANY_PRINCIPAL_COMPANY_ID, companyId);
});

test("a missing or unsafe explicit worker binding never falls back to a human binding", async () => {
  const authDir = mkdtempSync(join(tmpdir(), "companyos-invalid-worker-auth-"));
  const binding = join(authDir, "missing-worker.env");
  const env: Record<string, string | undefined> = {
    HSM_COMPANY_OS_AUTH_HOME: authDir,
    HSM_COMPANY_OS_BINDING_FILE: binding,
  };
  await persistActiveCompanyBinding("11111111-1111-4111-8111-111111111111", "human-secret", env);
  assert.throws(
    () => loadCompanyOsAuthFiles(env, { refreshHostBinding: true }),
    /explicit.*binding.*missing/i,
  );
  writeFileSync(
    binding,
    "HSM_COMPANY_ID=11111111-1111-4111-8111-111111111111\nHSM_PRINCIPAL_TOKEN=worker-secret\n",
    { mode: 0o600 },
  );
  chmodSync(binding, 0o644); // A restrictive umask can mask the unsafe bits at creation.
  assert.throws(() => loadCompanyOsAuthFiles(env, { refreshHostBinding: true }), /mode 0600/);
});
