import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { persistActiveCompanyBinding } from "./active-company-binding.js";
import { CompanyOsMcpClient } from "./client.js";
import { CompanyOsCliAuth, PrivateFileCredentialStore } from "./cli-auth.js";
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

const GOVERNED_LOOPBACK_ERROR = /^Error: Governed terminal chat requires a loopback Company OS CLI session\. Run `companyos login` against the local Company OS host\.$/;

test("governed terminal chat refuses a remote CLI session that other CLI-bound callers still accept", async () => {
  const root = mkdtempSync(join(tmpdir(), "company-os-terminal-governed-remote-"));
  const credentialPath = join(root, "Company OS", "cli-refresh.json");
  mkdirSync(join(root, "Company OS"), { mode: 0o700 });
  writeFileSync(join(root, "company-os-api.bearer"), "local-transport-bearer\n", { mode: 0o600 });
  const remoteCompany = "44444444-4444-4444-8444-444444444444";
  writeFileSync(credentialPath, JSON.stringify({
    schema: "hsm.company_os.cli_refresh.v1",
    console_url: "https://company.example",
    session_id: "session-1",
    company_id: remoteCompany,
    company_slug: "acme",
    principal: "companyos-cli-remote",
    scopes: ["company_os:tools", "company_os:tasks"],
    refresh_token: "refresh-0",
    refresh_expires_at: "2026-12-25T00:00:00Z",
  }), { mode: 0o600 });
  const requests: string[] = [];
  const auth = new CompanyOsCliAuth({
    credentialStore: new PrivateFileCredentialStore(credentialPath),
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async (input) => {
      requests.push(input.toString());
      return Response.json({
        token_type: "Bearer", access_token: "remote-access", expires_in: 3600,
        refresh_token: "refresh-1", refresh_expires_at: "2026-12-25T00:00:00Z",
        session_id: "session-1", company_id: remoteCompany, company_slug: "acme",
        principal: "companyos-cli-remote", scopes: ["company_os:tools", "company_os:tasks"],
      });
    },
  });
  const env = { HSM_COMPANY_OS_AUTH_HOME: root };
  try {
    await assert.rejects(
      resolveTerminalChatClient(auth, env, { requireCliSession: true, requireLocal: true }),
      GOVERNED_LOOPBACK_ERROR,
    );
    assert.deepEqual(requests, [], "the governed path must not rotate a remote session");

    // OMP MCP and `companyos mcp` resolve with requireCliSession only.
    const { client, companyId: selected } = await resolveTerminalChatClient(auth, env, { requireCliSession: true });
    assert.equal(client.apiBase, "https://company.example/api/cli-proxy");
    assert.equal(client.bearerToken, "remote-access");
    assert.equal(selected, remoteCompany);
    assert.deepEqual(requests, ["https://company.example/api/cli-auth/token"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("governed terminal chat refuses remote access from an auth service that ignores requireLocal", async () => {
  const authHome = mkdtempSync(join(tmpdir(), "company-os-terminal-governed-mock-"));
  const auth: CliAuthService = {
    ...noSavedSession(),
    access: async () => ({
      accessToken: "remote-cli-access",
      apiBase: "https://company.example/api/cli-proxy",
      companyId,
      principal: "companyos-cli-remote",
      scopes: ["company_os:tools"],
    }),
  };
  try {
    await assert.rejects(
      resolveTerminalChatClient(auth, { HSM_COMPANY_OS_AUTH_HOME: authHome }, { requireCliSession: true, requireLocal: true }),
      GOVERNED_LOOPBACK_ERROR,
    );
  } finally {
    rmSync(authHome, { recursive: true, force: true });
  }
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

test("a launcher's client survives another process refreshing the shared CLI session", async () => {
  const root = mkdtempSync(join(tmpdir(), "company-os-terminal-shared-session-"));
  const credentialPath = join(root, "Company OS", "cli-refresh.json");
  mkdirSync(join(root, "Company OS"), { mode: 0o700 });
  const remoteCompany = "44444444-4444-4444-8444-444444444444";
  writeFileSync(credentialPath, JSON.stringify({
    schema: "hsm.company_os.cli_refresh.v1",
    console_url: "https://company.example",
    session_id: "session-1",
    company_id: remoteCompany,
    company_slug: "acme",
    principal: "companyos-cli-remote",
    scopes: ["company_os:tools", "company_os:tasks"],
    refresh_token: "refresh-0",
    refresh_expires_at: "2026-12-25T00:00:00Z",
  }), { mode: 0o600 });
  // Host semantics: one active access token per CLI session; each refresh
  // rotates the refresh token and revokes the previous access token.
  const host = { refresh: "refresh-0", access: "", serial: 0, agentRunTokens: [] as string[] };
  const fetchImpl: typeof fetch = async (input, init) => {
    const url = input.toString();
    if (url === "https://company.example/api/cli-auth/token") {
      const body = JSON.parse(String(init?.body)) as { refresh_token: string };
      if (body.refresh_token !== host.refresh) {
        return Response.json({ error: "invalid, expired, or revoked CLI refresh credential" }, { status: 401 });
      }
      host.serial += 1;
      host.refresh = `refresh-${host.serial}`;
      host.access = `access-${host.serial}`;
      return Response.json({
        token_type: "Bearer", access_token: host.access, expires_in: 3600,
        refresh_token: host.refresh, refresh_expires_at: "2026-12-25T00:00:00Z",
        session_id: "session-1", company_id: remoteCompany, company_slug: "acme",
        principal: "companyos-cli-remote", scopes: ["company_os:tools", "company_os:tasks"],
      });
    }
    const token = new Headers(init?.headers).get("x-hsm-principal-token") ?? "";
    host.agentRunTokens.push(token);
    if (token !== host.access) return Response.json({ error: "invalid principal token" }, { status: 401 });
    return Response.json({ renewed: true });
  };
  const auth = () => new CompanyOsCliAuth({
    credentialStore: new PrivateFileCredentialStore(credentialPath),
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl,
  });
  const realFetch = globalThis.fetch;
  globalThis.fetch = fetchImpl;
  try {
    const launcher = await resolveTerminalChatClient(auth(), { HSM_COMPANY_OS_AUTH_HOME: root }, { requireCliSession: true });
    const original = launcher.client.principalToken;
    // The MCP sidecar's token was rejected (expired), so it refreshed: the
    // host revoked the launcher's token.
    await auth().access({ rejectedAccessToken: original });
    assert.notEqual(host.access, original);

    const renewed = await launcher.client.post(`/api/company/companies/${remoteCompany}/agent-runs`, { renew: true });
    assert.deepEqual(renewed, { renewed: true });
    assert.deepEqual(host.agentRunTokens, [original, host.access]);
    assert.equal(host.serial, 2, "the launcher adopts the sidecar's token instead of refreshing again");
  } finally {
    globalThis.fetch = realFetch;
    rmSync(root, { recursive: true, force: true });
  }
});
