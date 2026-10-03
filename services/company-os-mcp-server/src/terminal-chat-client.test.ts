import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { persistActiveCompanyBinding } from "./active-company-binding.js";
import { resolveTerminalChatClient } from "./terminal-chat-client.js";
import type { CliAuthService } from "./cli-client.js";

const companyId = "33333333-3333-4333-8333-333333333333";

function unusedRemoteAuth(): CliAuthService {
  return {
    login: async () => ({}), loginDevice: async () => ({}),
    status: async () => ({}), logout: async () => ({}),
    access: async () => { throw new Error("remote login must not be used"); },
  };
}

test("terminal chat attaches directly to the local host with the active company identity", async () => {
  const authHome = mkdtempSync(join(tmpdir(), "company-os-terminal-local-"));
  const env = { HSM_COMPANY_OS_AUTH_HOME: authHome };
  await persistActiveCompanyBinding(companyId, "local-principal-token", env);
  writeFileSync(join(authHome, "company-os-api.bearer"), "local-transport-bearer\n", { mode: 0o600 });

  const { client, companyId: selectedCompany } = await resolveTerminalChatClient(unusedRemoteAuth(), env);
  assert.equal(client.apiBase, "http://127.0.0.1:3847");
  assert.equal(client.bearerToken, "local-transport-bearer");
  assert.equal(client.principalToken, "local-principal-token");
  assert.equal(selectedCompany, companyId);
});

test("terminal chat refuses to send local credentials to a non-loopback endpoint", async () => {
  const authHome = mkdtempSync(join(tmpdir(), "company-os-terminal-origin-"));
  const env = { HSM_COMPANY_OS_AUTH_HOME: authHome, HSM_COMPANY_API_BASE: "https://remote.example" };
  await persistActiveCompanyBinding(companyId, "local-principal-token", env);
  writeFileSync(join(authHome, "company-os-api.bearer"), "local-transport-bearer\n", { mode: 0o600 });
  await assert.rejects(() => resolveTerminalChatClient(unusedRemoteAuth(), env), /loopback Company OS host/);
});
