import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { persistActiveCompanyBinding } from "./active-company-binding.js";
import { CompanyOsMcpClient } from "./client.js";
import { resolveTerminalChatClient, verifyTerminalChatCompany } from "./terminal-chat-client.js";
import type { CliAuthService } from "./cli-client.js";

const companyId = "33333333-3333-4333-8333-333333333333";

function noSavedSession(): CliAuthService {
  return {
    login: async () => ({}), loginDevice: async () => ({}),
    status: async () => ({}), logout: async () => ({}),
    access: async () => { throw new Error("Not logged in. Run `companyos login` first."); },
  };
}

test("terminal chat attaches directly to the local host with the active company identity", async () => {
  const authHome = mkdtempSync(join(tmpdir(), "company-os-terminal-local-"));
  const env = { HSM_COMPANY_OS_AUTH_HOME: authHome };
  await persistActiveCompanyBinding(companyId, "local-principal-token", env);
  writeFileSync(join(authHome, "company-os-api.bearer"), "local-transport-bearer\n", { mode: 0o600 });

  const { client, companyId: selectedCompany } = await resolveTerminalChatClient(noSavedSession(), env);
  assert.equal(client.apiBase, "http://127.0.0.1:3847");
  assert.equal(client.bearerToken, "local-transport-bearer");
  assert.equal(client.principalToken, "local-principal-token");
  assert.equal(selectedCompany, companyId);
});

test("terminal chat honors the shared API URL alias", async () => {
  const authHome = mkdtempSync(join(tmpdir(), "company-os-terminal-config-"));
  const env = {
    HSM_COMPANY_OS_AUTH_HOME: authHome,
    HSM_COMPANY_API_URL: "http://127.0.0.2:4847/",
    HSM_API_URL: "https://lower-priority.example",
  };
  await persistActiveCompanyBinding(companyId, "local-principal-token", env);
  writeFileSync(join(authHome, "company-os-api.bearer"), "local-transport-bearer\n", { mode: 0o600 });

  const { client } = await resolveTerminalChatClient(noSavedSession(), env);

  assert.equal(client.apiBase, "http://127.0.0.2:4847");
  assert.equal(client.bearerToken, "local-transport-bearer");
});

test("terminal chat refuses the remote endpoint configured through an API URL alias", async () => {
  const authHome = mkdtempSync(join(tmpdir(), "company-os-terminal-remote-alias-"));
  const env = { HSM_COMPANY_OS_AUTH_HOME: authHome, HSM_COMPANY_API_URL: "https://remote.example" };
  await persistActiveCompanyBinding(companyId, "local-principal-token", env);
  writeFileSync(join(authHome, "company-os-api.bearer"), "local-transport-bearer\n", { mode: 0o600 });

  await assert.rejects(() => resolveTerminalChatClient(noSavedSession(), env), /loopback Company OS host/);
});

test("remote terminal chat uses the scoped Company OS proxy session", async () => {
  const authHome = mkdtempSync(join(tmpdir(), "company-os-terminal-remote-session-"));
  const auth: CliAuthService = {
    ...noSavedSession(),
    access: async () => ({
      accessToken: "remote-cli-access",
      apiBase: "https://company.example/api/cli-proxy",
      companyId: "44444444-4444-4444-8444-444444444444",
      principal: "companyos-cli-remote",
      scopes: ["company_os:tools"],
    }),
  };

  const { client, companyId: selectedCompany } = await resolveTerminalChatClient(auth, {
    HSM_COMPANY_OS_AUTH_HOME: authHome,
  });

  assert.equal(client.apiBase, "https://company.example/api/cli-proxy");
  assert.equal(client.bearerToken, "remote-cli-access");
  assert.equal(client.principalToken, "remote-cli-access");
  assert.equal(client.principalCompanyId, "44444444-4444-4444-8444-444444444444");
  assert.equal(selectedCompany, "44444444-4444-4444-8444-444444444444");
});

test("terminal chat refuses to send local credentials to a non-loopback endpoint", async () => {
  const authHome = mkdtempSync(join(tmpdir(), "company-os-terminal-origin-"));
  const env = { HSM_COMPANY_OS_AUTH_HOME: authHome, HSM_COMPANY_API_BASE: "https://remote.example" };
  await persistActiveCompanyBinding(companyId, "local-principal-token", env);
  writeFileSync(join(authHome, "company-os-api.bearer"), "local-transport-bearer\n", { mode: 0o600 });
  await assert.rejects(() => resolveTerminalChatClient(noSavedSession(), env), /loopback Company OS host/);
});

test("saved local CLI session supplies a fresh principal to the direct host client", async () => {
  const authHome = mkdtempSync(join(tmpdir(), "company-os-terminal-session-"));
  const env = { HSM_COMPANY_OS_AUTH_HOME: authHome };
  await persistActiveCompanyBinding(companyId, "expired-binding-token", env);
  writeFileSync(join(authHome, "company-os-api.bearer"), "local-transport-bearer\n", { mode: 0o600 });
  const auth: CliAuthService = {
    ...noSavedSession(),
    access: async (options) => {
      const host = options?.localHost?.();
      assert.equal(host?.apiBase, "http://127.0.0.1:3847");
      assert.equal(host?.bearerToken, "local-transport-bearer");
      return {
        accessToken: "fresh-session-token",
        apiBase: host.apiBase,
        companyId,
        principal: "companyos-cli-test",
        scopes: ["company_os:tools"],
      };
    },
  };
  const { client } = await resolveTerminalChatClient(auth, env);
  assert.equal(client.apiBase, "http://127.0.0.1:3847");
  assert.equal(client.bearerToken, "local-transport-bearer");
  assert.equal(client.principalToken, "fresh-session-token");
});

test("CLI-bound OMP ignores a stale ambient transport bearer", async () => {
  const authHome = mkdtempSync(join(tmpdir(), "company-os-omp-transport-"));
  const env = {
    HSM_COMPANY_OS_AUTH_HOME: authHome,
    HSM_COMPANY_API_BEARER_TOKEN: "stale-omp-bearer",
    HSM_COMPANY_API_BASE: "http://127.0.0.2:4847",
  };
  writeFileSync(join(authHome, "company-os-api.bearer"), "current-host-bearer\n", { mode: 0o600 });
  const auth: CliAuthService = {
    ...noSavedSession(),
    access: async (options) => {
      assert.equal(options?.requireLocal, true);
      const host = options?.localHost?.();
      assert.ok(host);
      assert.equal(host?.bearerToken, "current-host-bearer");
      assert.equal(host?.apiBase, "http://127.0.0.1:3847");
      return {
        accessToken: "fresh-session-token",
        apiBase: host.apiBase,
        companyId,
        principal: "companyos-cli-test",
        scopes: ["company_os:tools"],
      };
    },
  };

  const { client } = await resolveTerminalChatClient(auth, env, { requireCliSession: true });
  assert.equal(client.bearerToken, "current-host-bearer");
});

test("terminal chat confirms the selected company name before a turn", async () => {
  const client = new CompanyOsMcpClient({
    apiBase: "http://127.0.0.1:3847",
    principalCompanyId: companyId,
    principalToken: "selected-principal",
    fetchImpl: async (input, init) => {
      assert.equal(input.toString(), `http://127.0.0.1:3847/api/company/companies/${companyId}`);
      assert.equal(new Headers(init?.headers).get("x-hsm-principal-company-id"), companyId);
      return Response.json({ company: { id: companyId, display_name: "Gestion Velora" } });
    },
  });
  assert.equal(await verifyTerminalChatCompany(client, companyId), "Gestion Velora");
});

test("terminal chat refuses a contradictory company identity", async () => {
  const client = new CompanyOsMcpClient({
    apiBase: "http://127.0.0.1:3847",
    fetchImpl: async () => Response.json({ company: { id: "another-company", display_name: "Call It" } }),
  });
  await assert.rejects(() => verifyTerminalChatCompany(client, companyId), /did not confirm the selected company identity/);
});

test("terminal chat explains how to recover an expired selected principal", async () => {
  const client = new CompanyOsMcpClient({
    apiBase: "http://127.0.0.1:3847",
    fetchImpl: async () => Response.json({ error: "principal_token_invalid" }, { status: 401 }),
  });
  await assert.rejects(() => verifyTerminalChatCompany(client, companyId), /signed-in owner or admin on an approved device/);
});

test("a long local chat renews its principal on a 401 and keeps the host transport bearer", async () => {
  const authHome = mkdtempSync(join(tmpdir(), "company-os-terminal-renew-"));
  const env = { HSM_COMPANY_OS_AUTH_HOME: authHome };
  writeFileSync(join(authHome, "company-os-api.bearer"), "local-transport-bearer\n", { mode: 0o600 });
  const refused: Array<string | undefined> = [];
  const auth: CliAuthService = {
    ...noSavedSession(),
    access: async (options) => {
      refused.push(options?.rejectAccessToken);
      const host = options?.localHost?.();
      assert.ok(host, "renewal must refresh against the same local host");
      return {
        accessToken: options?.rejectAccessToken ? "renewed-principal" : "first-principal",
        apiBase: host.apiBase,
        companyId,
        principal: "companyos-cli-test",
        scopes: ["company_os:tools"],
      };
    },
  };
  const presented: Array<[string | null, string | null]> = [];
  const originalFetch = globalThis.fetch;
  globalThis.fetch = async (_input, init) => {
    const headers = new Headers(init?.headers);
    presented.push([headers.get("authorization"), headers.get("x-hsm-principal-token")]);
    return headers.get("x-hsm-principal-token") === "renewed-principal"
      ? Response.json({ company: { id: companyId, display_name: "Call It" } })
      : Response.json({ error: "principal_token_invalid" }, { status: 401 });
  };
  try {
    const { client } = await resolveTerminalChatClient(auth, env);
    assert.equal(await verifyTerminalChatCompany(client, companyId), "Call It");
  } finally {
    globalThis.fetch = originalFetch;
  }
  assert.deepEqual(refused, [undefined, "first-principal"]);
  assert.deepEqual(presented, [
    ["Bearer local-transport-bearer", "first-principal"],
    ["Bearer local-transport-bearer", "renewed-principal"],
  ]);
});
