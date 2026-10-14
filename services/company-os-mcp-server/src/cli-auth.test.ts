import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import {
  chmodSync,
  mkdtempSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  CompanyOsCliAuth,
  PrivateFileCredentialStore,
  SystemKeychainCredentialStore,
  type BrowserAuthorization,
  type CommandRunner,
  type CredentialStore,
} from "./cli-auth.js";

class MemoryCredentialStore implements CredentialStore {
  value: string | undefined;

  async get(): Promise<string | undefined> {
    return this.value;
  }

  async set(value: string): Promise<void> {
    this.value = value;
  }

  async delete(): Promise<void> {
    this.value = undefined;
  }
}

test("MCP access uses a separate host-issued refresh credential and rotates only the child", async () => {
  const parent = new MemoryCredentialStore();
  const child = new MemoryCredentialStore();
  const origin = "http://127.0.0.1:3050";
  const apiBase = "http://127.0.0.1:3847";
  const envelope = {
    schema: "hsm.company_os.cli_refresh.v1", console_url: origin,
    session_id: "session-1", company_id: "company-1", company_slug: "company",
    principal: "companyos-cli-test", scopes: ["company_os:tools"],
    refresh_token: "cli-refresh", refresh_expires_at: new Date(Date.now() + 86_400_000).toISOString(),
    cached_access: { token: "cli-access", api_base: apiBase, expires_at: new Date(Date.now() + 3_600_000).toISOString() },
  };
  await parent.set(JSON.stringify(envelope));
  const presented: string[] = [];
  const auth = new CompanyOsCliAuth({
    credentialStore: parent, mcpCredentialStore: child,
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async (input, init) => {
      const path = new URL(String(input)).pathname;
      const body = JSON.parse(String(init?.body)) as { refresh_token: string };
      presented.push(`${path}:${body.refresh_token}`);
      if (path.endsWith("/mcp-credential")) {
        assert.equal(body.refresh_token, "cli-refresh");
        return Response.json({ session_id: "session-1", company_id: "company-1",
          refresh_token: "mcp-refresh-1", refresh_expires_at: envelope.refresh_expires_at });
      }
      assert.equal(path, "/api/company/cli-auth/refresh");
      assert.match(body.refresh_token, /^mcp-refresh-/);
      return Response.json({ token_type: "Bearer", access_token: "mcp-access", expires_in: 3600,
        refresh_token: "mcp-refresh-2", refresh_expires_at: envelope.refresh_expires_at,
        session_id: "session-1", company_id: "company-1", company_slug: "company",
        principal: "companyos-cli-test", scopes: ["company_os:tools"] });
    },
  });
  const options = { requireLocal: true, localHost: () => ({ apiBase, bearerToken: "host" }) };
  const first = await auth.mcpAccess(options);
  const second = await auth.mcpAccess(options);
  assert.equal(first.accessToken, "mcp-access");
  assert.equal(second.accessToken, "mcp-access");
  assert.deepEqual(presented, [
    "/api/company/cli-auth/mcp-credential:cli-refresh",
    "/api/company/cli-auth/refresh:mcp-refresh-1",
  ]);
  assert.equal(JSON.parse((await parent.get())!)["refresh_token"], "cli-refresh");
  assert.equal(JSON.parse((await child.get())!)["refresh_token"], "mcp-refresh-2");
});

test("private-file credential store creates private permissions and rotates the envelope", async () => {
  const root = mkdtempSync(join(tmpdir(), "companyos-cli-credential-"));
  const directory = join(root, "Company OS");
  const path = join(directory, "cli-refresh.json");
  const store = new PrivateFileCredentialStore(path);
  try {
    await store.set("first-refresh-envelope");
    assert.equal(statSync(directory).mode & 0o777, 0o700);
    assert.equal(statSync(path).mode & 0o777, 0o600);
    assert.equal(await store.get(), "first-refresh-envelope");

    await store.set("rotated-refresh-envelope");
    assert.equal(await store.get(), "rotated-refresh-envelope");
    assert.deepEqual(readdirSync(directory), ["cli-refresh.json"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("private-file credential store refuses a group-readable envelope", async () => {
  const root = mkdtempSync(join(tmpdir(), "companyos-cli-credential-"));
  const directory = join(root, "Company OS");
  const path = join(directory, "cli-refresh.json");
  mkdirSync(directory, { mode: 0o700 });
  writeFileSync(path, "refresh-envelope", { mode: 0o600 });
  chmodSync(path, 0o644);
  try {
    await assert.rejects(
      new PrivateFileCredentialStore(path).get(),
      /credential must have mode 0600/,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("private-file credential store refuses a symlink envelope", async () => {
  const root = mkdtempSync(join(tmpdir(), "companyos-cli-credential-"));
  const directory = join(root, "Company OS");
  const target = join(directory, "target.json");
  const path = join(directory, "cli-refresh.json");
  mkdirSync(directory, { mode: 0o700 });
  writeFileSync(target, "refresh-envelope", { mode: 0o600 });
  symlinkSync(target, path);
  try {
    await assert.rejects(
      new PrivateFileCredentialStore(path).get(),
      /regular non-symlink file/,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("browser login uses PKCE and stores only the rotating refresh envelope", async () => {
  const store = new MemoryCredentialStore();
  let authorizationUrl = "";
  const browser: BrowserAuthorization = {
    async authorize(url, expectedState) {
      authorizationUrl = url;
      assert.equal(new URL(url).searchParams.get("state"), expectedState);
      return "one-time-code";
    },
  };
  let exchange: Record<string, unknown> | undefined;
  const fetchImpl: typeof fetch = async (input, init) => {
    assert.equal(input.toString(), "https://console.example/api/cli-auth/token");
    exchange = JSON.parse(String(init?.body));
    return Response.json({
      token_type: "Bearer",
      access_token: "short-lived-access",
      expires_in: 900,
      refresh_token: "rotating-refresh",
      refresh_expires_at: "2026-09-25T00:00:00Z",
      session_id: "session-1",
      company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
      company_slug: "acme",
      principal: "companyos-cli-session-1",
      scopes: ["company_os:tasks", "company_os:memory"],
    });
  };

  const auth = new CompanyOsCliAuth({ credentialStore: store, browserAuthorization: browser, fetchImpl });
  const result = await auth.login({
    consoleUrl: "https://console.example/",
    company: "acme",
  });

  const url = new URL(authorizationUrl);
  assert.equal(url.searchParams.get("scopes"), "company_os:tasks company_os:memory company_os:customers company_os:connectors company_os:tools company_os:workspace_files company_os:validation", "always the fixed CLI scope set");
  assert.equal(url.searchParams.has("reason"), false);
  assert.equal(url.pathname, "/cli/authorize");
  assert.equal(url.searchParams.get("company"), "acme");
  assert.equal(url.searchParams.get("code_challenge_method"), "S256");
  assert.match(url.searchParams.get("code_challenge") ?? "", /^[A-Za-z0-9_-]{43}$/);
  assert.equal(url.searchParams.has("code_verifier"), false);
  assert.equal(exchange?.grant_type, "authorization_code");
  assert.equal(exchange?.code, "one-time-code");
  assert.match(String(exchange?.code_verifier), /^[A-Za-z0-9_-]{43,128}$/);

  const stored = JSON.parse(store.value ?? "") as Record<string, unknown>;
  assert.equal(stored.refresh_token, "rotating-refresh");
  assert.equal(stored.access_token, undefined);
  assert.equal(JSON.stringify(result).includes("short-lived-access"), false);
  assert.equal(JSON.stringify(result).includes("rotating-refresh"), false);
  assert.deepEqual(result, {
    authenticated: true,
    company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
    company_slug: "acme",
    principal: "companyos-cli-session-1",
    scopes: ["company_os:tasks", "company_os:memory"],
    access_expires_in: 900,
    refresh_expires_at: "2026-09-25T00:00:00Z",
    credential_store: "os_keychain",
  });
});

test("status validates the keychain session and never returns its refresh credential", async () => {
  const store = new MemoryCredentialStore();
  store.value = JSON.stringify({
    schema: "hsm.company_os.cli_refresh.v1",
    console_url: "https://console.example",
    session_id: "session-1",
    company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
    company_slug: "acme",
    principal: "companyos-cli-session-1",
    scopes: ["company_os:tasks"],
    refresh_token: "rotating-refresh",
    refresh_expires_at: "2026-09-25T00:00:00Z",
  });
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async (input, init) => {
      assert.equal(input.toString(), "https://console.example/api/cli-auth/session");
      assert.deepEqual(JSON.parse(String(init?.body)), { company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", refresh_token: "rotating-refresh" });
      return Response.json({
        authenticated: true,
        company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
        company_slug: "acme",
        principal: "companyos-cli-session-1",
        scopes: ["company_os:tasks"],
        refresh_expires_at: "2026-09-25T00:00:00Z",
      });
    },
  });

  const status = await auth.status();
  assert.equal(JSON.stringify(status).includes("rotating-refresh"), false);
  assert.deepEqual(status, {
    authenticated: true,
    company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
    company_slug: "acme",
    principal: "companyos-cli-session-1",
    scopes: ["company_os:tasks"],
    refresh_expires_at: "2026-09-25T00:00:00Z",
    credential_store: "os_keychain",
  });
});

test("status clears an expired or revoked credential and gives a login recovery path", async () => {
  const store = new MemoryCredentialStore();
  storedSession(store);
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async () => Response.json({ error: "invalid, expired, or revoked CLI refresh credential" }, { status: 401 }),
  });

  assert.deepEqual(await auth.status(), {
    authenticated: false,
    session_expired: true,
    company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
    company_slug: "acme",
    credential_store: "os_keychain",
    message: "The saved Company OS session for acme has expired or was revoked. Run `companyos login` to sign in again.",
  });
  assert.equal(store.value, undefined);
});

test("status explains a forbidden check without deleting the stored credential", async () => {
  const store = new MemoryCredentialStore();
  storedSession(store);
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async () => Response.json({ error: "upstream authorization failed" }, { status: 403 }),
  });

  await assert.rejects(
    auth.status(),
    /could not validate the CLI session \(HTTP 403\).*companyos login --force/,
  );
  assert.notEqual(store.value, undefined);
});

test("logout revokes the server session and removes the keychain credential", async () => {
  const store = new MemoryCredentialStore();
  store.value = JSON.stringify({
    schema: "hsm.company_os.cli_refresh.v1",
    console_url: "https://console.example",
    session_id: "session-1",
    company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
    company_slug: "acme",
    principal: "companyos-cli-session-1",
    scopes: ["company_os:tasks"],
    refresh_token: "rotating-refresh",
    refresh_expires_at: "2026-09-25T00:00:00Z",
  });
  let revoked = false;
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async (input, init) => {
      assert.equal(input.toString(), "https://console.example/api/cli-auth/revoke");
      assert.deepEqual(JSON.parse(String(init?.body)), { company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", refresh_token: "rotating-refresh" });
      revoked = true;
      return Response.json({ revoked: true });
    },
  });

  assert.deepEqual(await auth.logout(), { authenticated: false, revoked: true, credential_store: "os_keychain" });
  assert.equal(revoked, true);
  assert.equal(store.value, undefined);
});

test("logout removes an already expired or revoked credential", async () => {
  const store = new MemoryCredentialStore();
  storedSession(store);
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async () => Response.json({ error: "invalid, expired, or revoked CLI refresh credential" }, { status: 401 }),
  });

  assert.deepEqual(await auth.logout(), {
    authenticated: false,
    revoked: false,
    already_ended: true,
    credential_store: "os_keychain",
    message: "The Company OS session was already expired or revoked; removed the saved credential.",
  });
  assert.equal(store.value, undefined);
});

test("logout keeps the stored credential when revocation is forbidden", async () => {
  const store = new MemoryCredentialStore();
  storedSession(store);
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async () => Response.json({ error: "upstream authorization failed" }, { status: 403 }),
  });

  await assert.rejects(
    auth.logout(),
    /could not revoke the CLI session \(HTTP 403\).*companyos login --force/,
  );
  assert.notEqual(store.value, undefined);
});

test("authenticated requests rotate the refresh credential and cache the access token beside it", async () => {
  const store = new MemoryCredentialStore();
  store.value = JSON.stringify({
    schema: "hsm.company_os.cli_refresh.v1",
    console_url: "https://console.example",
    session_id: "session-1",
    company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
    company_slug: "acme",
    principal: "companyos-cli-session-1",
    scopes: ["company_os:tasks"],
    refresh_token: "refresh-before",
    refresh_expires_at: "2026-09-25T00:00:00Z",
  });
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async (input, init) => {
      assert.equal(input.toString(), "https://console.example/api/cli-auth/token");
      assert.deepEqual(JSON.parse(String(init?.body)), {
        grant_type: "refresh_token",
        company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
        refresh_token: "refresh-before",
        client_id: "companyos-cli",
      });
      return Response.json({
        token_type: "Bearer",
        access_token: "access-after",
        expires_in: 900,
        refresh_token: "refresh-after",
        refresh_expires_at: "2026-09-26T00:00:00Z",
        session_id: "session-1",
        company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
        company_slug: "acme",
        principal: "companyos-cli-session-1",
        scopes: ["company_os:tasks"],
      });
    },
  });

  assert.deepEqual(await auth.access(), {
    accessToken: "access-after",
    apiBase: "https://console.example/api/cli-proxy",
    companyId: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
    principal: "companyos-cli-session-1",
    scopes: ["company_os:tasks"],
  });
  const stored = JSON.parse(store.value ?? "") as Record<string, unknown>;
  assert.equal(stored.refresh_token, "refresh-after");
  const cached = stored.cached_access as Record<string, unknown>;
  assert.equal(cached.token, "access-after");
  assert.equal(cached.api_base, "https://console.example/api/cli-proxy");
  const remaining = Date.parse(String(cached.expires_at)) - Date.now();
  assert.ok(remaining > 890_000 && remaining <= 900_000, `cached access must expire with the issued token, got ${remaining} ms`);
});

test("a local CLI session refreshes against the host without using the Console proxy", async () => {
  const store = new MemoryCredentialStore();
  store.value = JSON.stringify({
    schema: "hsm.company_os.cli_refresh.v1",
    console_url: "http://127.0.0.1:3050",
    session_id: "session-1",
    company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
    company_slug: "acme",
    principal: "companyos-cli-session-1",
    scopes: ["company_os:tools"],
    refresh_token: "refresh-before",
    refresh_expires_at: "2026-09-25T00:00:00Z",
  });
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async (input, init) => {
      assert.equal(input.toString(), "http://127.0.0.1:3847/api/company/cli-auth/refresh");
      assert.equal(new Headers(init?.headers).get("authorization"), "Bearer local-transport");
      assert.deepEqual(JSON.parse(String(init?.body)), {
        company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
        refresh_token: "refresh-before",
      });
      return Response.json({
        token_type: "Bearer", access_token: "access-after", expires_in: 3600,
        refresh_token: "refresh-after", refresh_expires_at: "2026-09-26T00:00:00Z",
        session_id: "session-1", company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
        company_slug: "acme", principal: "companyos-cli-session-1", scopes: ["company_os:tools"],
      });
    },
  });
  const access = await auth.access({ requireLocal: true, localHost: () => ({ apiBase: "http://127.0.0.1:3847", bearerToken: "local-transport" }) });
  assert.equal(access.apiBase, "http://127.0.0.1:3847");
  assert.equal(access.accessToken, "access-after");
  assert.equal(JSON.parse(store.value ?? "").refresh_token, "refresh-after");
});

test("refreshing an expired or revoked session clears the credential and directs the user to login", async () => {
  const store = new MemoryCredentialStore();
  storedSession(store);
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async () => Response.json({ error: "invalid, expired, or revoked CLI refresh credential" }, { status: 401 }),
  });

  await assert.rejects(
    auth.access(),
    /The Company OS session has expired or was revoked\. Run `companyos login` to sign in again\./,
  );
  assert.equal(store.value, undefined);
});

test("a cached access token with time left is reused without rotating the refresh token", async () => {
  const store = new MemoryCredentialStore();
  storedSession(store, {
    cached_access: {
      token: "cached-access",
      expires_at: new Date(Date.now() + 30 * 60_000).toISOString(),
      api_base: "https://console.example/api/cli-proxy",
    },
  });
  const before = store.value;
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async () => {
      throw new Error("a live cached access token must not trigger a refresh");
    },
  });

  assert.deepEqual(await auth.access(), {
    accessToken: "cached-access",
    apiBase: "https://console.example/api/cli-proxy",
    companyId: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
    principal: "companyos-cli-session-1",
    scopes: ["company_os:tasks"],
  });
  assert.equal(store.value, before);
});

test("a cached access token close to expiry is replaced by a refresh", async () => {
  const store = new MemoryCredentialStore();
  storedSession(store, {
    cached_access: {
      token: "expiring-access",
      expires_at: new Date(Date.now() + 2 * 60_000).toISOString(),
      api_base: "https://console.example/api/cli-proxy",
    },
  });
  let refreshes = 0;
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async () => {
      refreshes += 1;
      return Response.json(rotatedToken("refresh-after", "access-after"));
    },
  });

  assert.equal((await auth.access()).accessToken, "access-after");
  assert.equal(refreshes, 1);
});

test("a refused access token is never handed out again from the cache", async () => {
  const store = new MemoryCredentialStore();
  storedSession(store, {
    cached_access: {
      token: "replaced-access",
      expires_at: new Date(Date.now() + 30 * 60_000).toISOString(),
      api_base: "https://console.example/api/cli-proxy",
    },
  });
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async () => Response.json(rotatedToken("refresh-after", "access-after")),
  });

  assert.equal((await auth.access({ rejectAccessToken: "replaced-access" })).accessToken, "access-after");
  assert.equal(JSON.parse(store.value ?? "").cached_access.token, "access-after");
});

test("concurrent commands on an OS keychain credential refresh once and stay signed in", async () => {
  const root = mkdtempSync(join(tmpdir(), "companyos-cli-keychain-"));
  const lockPath = join(root, "state", "companyos", "cli-keychain.lock");
  // One secret-tool item shared by both commands.
  let item: string | undefined;
  const runner: CommandRunner = {
    run: async (_file, args, input) => {
      if (args[0] === "lookup") return item === undefined ? { stdout: "", stderr: "", code: 1 } : { stdout: item, stderr: "", code: 0 };
      if (args[0] === "store") item = input;
      if (args[0] === "clear") item = undefined;
      return { stdout: "", stderr: "", code: 0 };
    },
  };
  const seed = new MemoryCredentialStore();
  storedSession(seed);
  item = seed.value;
  let current = "rotating-refresh";
  let issued = 0;
  const fetchImpl: typeof fetch = async (_input, init) => {
    if (JSON.parse(String(init?.body)).refresh_token !== current) return Response.json(ENDED_SESSION, { status: 401 });
    issued += 1;
    current = `refresh-${issued}`;
    const token = rotatedToken(current, `access-${issued}`);
    // The winner's reply lands after an unserialized loser's 401.
    await new Promise((resolve) => setTimeout(resolve, 30));
    return Response.json(token);
  };
  const command = () => new CompanyOsCliAuth({
    credentialStore: new SystemKeychainCredentialStore({ platform: "linux", runner, account: "operator", lockPath }),
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl,
  }).access();
  try {
    const results = await Promise.allSettled([command(), command()]);

    assert.deepEqual(
      results.map((result) => result.status === "fulfilled" ? result.value.accessToken : String(result.reason)),
      ["access-1", "access-1"],
    );
    assert.equal(JSON.parse(item ?? "{}").refresh_token, current, "the keychain must hold the live rotated refresh token");
    assert.equal(statSync(dirname(lockPath)).mode & 0o777, 0o700);
    assert.deepEqual(readdirSync(dirname(lockPath)), [], "the refresh lock must be released");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("refreshing a forbidden session keeps the credential and explains recovery", async () => {
  const store = new MemoryCredentialStore();
  storedSession(store);
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async () => Response.json({ error: "upstream authorization failed" }, { status: 403 }),
  });

  await assert.rejects(
    auth.access(),
    /could not refresh the CLI session \(HTTP 403\).*companyos login --force/,
  );
  assert.notEqual(store.value, undefined);
});

test("terminal chat rejects loopback Company OS endpoints before refreshing credentials", async () => {
  const store = new MemoryCredentialStore();
  let requests = 0;
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async () => {
      requests += 1;
      return Response.json({});
    },
  });

  for (const consoleUrl of [
    "http://127.0.0.1:3050",
    "https://127.0.0.7:3050",
    "http://localhost:3050",
    "https://tern.localhost:3050",
    "http://[::1]:3050",
  ]) {
    store.value = JSON.stringify({
      schema: "hsm.company_os.cli_refresh.v1",
      console_url: consoleUrl,
      session_id: "session-1",
      company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
      company_slug: "acme",
      principal: "companyos-cli-session-1",
      scopes: ["company_os:tasks", "company_os:tools"],
      refresh_token: "refresh-token",
      refresh_expires_at: "2026-09-26T00:00:00Z",
    });
    await assert.rejects(auth.access({ requireRemote: true }), /non-loopback Company OS endpoint/);
  }
  assert.equal(requests, 0, "loopback endpoint must not receive a refresh request");
});

test("governed terminal chat rejects a remote CLI session before refreshing credentials", async () => {
  const store = new MemoryCredentialStore();
  storedSession(store);
  let requests = 0;
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async () => {
      requests += 1;
      return Response.json({});
    },
  });

  await assert.rejects(
    auth.access({ requireLocal: true, localHost: () => ({ apiBase: "http://127.0.0.1:3847", bearerToken: "local" }) }),
    /requires a loopback Company OS CLI session/,
  );
  assert.equal(requests, 0, "remote CLI credentials must not be rotated for a local provider run");
});

test("macOS keychain writes secrets through stdin rather than process arguments", async () => {
  const calls: Array<{ file: string; args: string[]; input?: string }> = [];
  let stored = "";
  const runner: CommandRunner = {
    async run(file, args, input) {
      calls.push({ file, args, input });
      if (args[1] === "get") return { stdout: stored, stderr: "", code: stored ? 0 : 3 };
      if (args[1] === "set") stored = input ?? "";
      if (args[1] === "delete") stored = "";
      return { stdout: "", stderr: "", code: 0 };
    },
  };
  const store = new SystemKeychainCredentialStore({ platform: "darwin", runner, account: "test-user" });

  const longSecret = "secret-envelope".repeat(50);
  await store.set(longSecret);
  assert.equal(await store.get(), longSecret);
  await store.delete();

  assert.equal(calls[0].file, "/usr/bin/swift");
  assert.equal(calls[0].args[1], "set");
  assert.equal(calls[0].args.includes(longSecret), false);
  assert.equal(calls[0].input, longSecret);
  assert.equal(calls.some((call) => call.args.some((arg) => arg.includes(".hsm-ii"))), false);
});

test("device login displays a verification code and polls without a browser callback", async () => {
  const store = new MemoryCredentialStore();
  const notices: Array<{ verificationUrl: string; userCode: string }> = [];
  let calls = 0;
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { authorize: async () => { throw new Error("browser callback must not run"); } },
    wait: async () => {},
    onDeviceCode: (verificationUrl, userCode) => notices.push({ verificationUrl, userCode }),
    fetchImpl: async (input, init) => {
      calls += 1;
      if (calls === 1) {
        assert.equal(input.toString(), "https://console.example/api/cli-auth/device");
        return Response.json({
          device_code: "device-secret",
          user_code: "ABCD-EFGH",
          verification_uri: "https://console.example/cli/device",
          expires_in: 600,
          interval: 1,
        });
      }
      assert.equal(input.toString(), "https://console.example/api/cli-auth/token");
      assert.deepEqual(JSON.parse(String(init?.body)), {
        grant_type: "urn:ietf:params:oauth:grant-type:device_code",
        device_code: "device-secret",
        client_id: "companyos-cli",
      });
      if (calls === 2) return Response.json({ error: "authorization_pending" }, { status: 428 });
      return Response.json({
        token_type: "Bearer",
        access_token: "short-lived-access",
        expires_in: 900,
        refresh_token: "rotating-refresh",
        refresh_expires_at: "2026-09-25T00:00:00Z",
        session_id: "session-1",
        company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
        company_slug: "acme",
        principal: "companyos-cli-session-1",
        scopes: ["company_os:tasks"],
      });
    },
  });

  const result = await auth.loginDevice({ consoleUrl: "https://console.example" });
  assert.deepEqual(notices, [{ verificationUrl: "https://console.example/cli/device", userCode: "ABCD-EFGH" }]);
  assert.equal(result.authenticated, true);
  assert.equal(JSON.parse(store.value ?? "").refresh_token, "rotating-refresh");
});

function storedSession(store: MemoryCredentialStore, overrides: Record<string, unknown> = {}): void {
  store.value = JSON.stringify({
    schema: "hsm.company_os.cli_refresh.v1",
    console_url: "https://console.example",
    session_id: "session-1",
    company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
    company_slug: "acme",
    principal: "companyos-cli-session-1",
    scopes: ["company_os:tasks"],
    refresh_token: "rotating-refresh",
    refresh_expires_at: "2026-12-25T00:00:00Z",
    ...overrides,
  });
}

const liveSession = {
  authenticated: true,
  session_id: "session-1",
  company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
  company_slug: "acme",
  principal: "companyos-cli-session-1",
  scopes: ["company_os:tasks"],
  refresh_expires_at: "2026-12-25T00:00:00Z",
};

test("login with a live stored session reports it and never opens the browser", async () => {
  const store = new MemoryCredentialStore();
  storedSession(store);
  const opened: string[] = [];
  let requests = 0;
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { async authorize(url) { opened.push(url); return "unused"; } },
    fetchImpl: async (input) => {
      requests += 1;
      assert.equal(input.toString(), "https://console.example/api/cli-auth/session");
      return Response.json(liveSession);
    },
  });
  const result = await auth.login({ consoleUrl: "https://console.example", company: "acme" });
  assert.deepEqual(opened, []);
  assert.equal(requests, 1, "the preflight reuses its own status response");
  assert.equal(result.already_signed_in, true);
  assert.match(String(result.message), /Already signed in to acme until 2026-12-25T00:00:00Z/);
  assert.equal(JSON.stringify(result).includes("rotating-refresh"), false);
});

test("login after the stored session lapsed opens the browser with the lapsed hint", async () => {
  for (const status of [401, 403]) {
    const store = new MemoryCredentialStore();
    storedSession(store);
    let authorizationUrl = "";
    const auth = new CompanyOsCliAuth({
      credentialStore: store,
      browserAuthorization: { async authorize(url) { authorizationUrl = url; return "one-time-code"; } },
      fetchImpl: async (input) => {
        if (input.toString().endsWith("/api/cli-auth/session")) {
          return Response.json({ error: "invalid, expired, or revoked CLI refresh credential" }, { status });
        }
        return Response.json({
          token_type: "Bearer", access_token: "a", expires_in: 900, refresh_token: "new-refresh",
          refresh_expires_at: "2027-01-01T00:00:00Z", session_id: "session-2",
          company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", company_slug: "acme",
          principal: "companyos-cli-session-2", scopes: ["company_os:tasks"],
        });
      },
    });
    await auth.login({ consoleUrl: "https://console.example" });
    assert.equal(new URL(authorizationUrl).searchParams.get("reason"), "lapsed", `status ${status}`);
    assert.equal(JSON.parse(store.value ?? "").refresh_token, "new-refresh");
  }
});

test("login --force replaces a live session without the status preflight", async () => {
  const store = new MemoryCredentialStore();
  storedSession(store);
  const requested: string[] = [];
  let opened = false;
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { async authorize() { opened = true; return "one-time-code"; } },
    fetchImpl: async (input) => {
      requested.push(new URL(input.toString()).pathname);
      return Response.json({
        token_type: "Bearer", access_token: "a", expires_in: 900, refresh_token: "forced-refresh",
        refresh_expires_at: "2027-01-01T00:00:00Z", session_id: "session-3",
        company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", company_slug: "acme",
        principal: "companyos-cli-session-3", scopes: ["company_os:tasks"],
      });
    },
  });
  const result = await auth.login({ consoleUrl: "https://console.example", force: true });
  assert.equal(opened, true);
  assert.deepEqual(requested, ["/api/cli-auth/token", "/api/cli-auth/revoke"], "no status preflight; the replaced session is revoked");
  assert.equal(result.previous_session, "revoked");
});

test("device login with a live stored session never starts a device authorization", async () => {
  const store = new MemoryCredentialStore();
  storedSession(store);
  const requested: string[] = [];
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { async authorize() { throw new Error("unused"); } },
    fetchImpl: async (input) => {
      requested.push(new URL(input.toString()).pathname);
      return Response.json(liveSession);
    },
  });
  const result = await auth.loginDevice({ consoleUrl: "https://console.example" });
  assert.equal(result.already_signed_in, true);
  assert.equal(requested.includes("/api/cli-auth/device"), false);
});

function grantedToken(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    token_type: "Bearer", access_token: "a", expires_in: 900, refresh_token: "new-refresh",
    refresh_expires_at: "2027-01-01T00:00:00Z", session_id: "session-9",
    company_id: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb", company_slug: "other",
    principal: "companyos-cli-session-9", scopes: ["company_os:tasks"],
    ...overrides,
  };
}

test("logging in to another company revokes the stored session instead of orphaning it", async () => {
  const store = new MemoryCredentialStore();
  storedSession(store);
  const revoked: Array<Record<string, unknown>> = [];
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { async authorize() { return "one-time-code"; } },
    fetchImpl: async (input, init) => {
      const path = new URL(input.toString()).pathname;
      assert.notEqual(path, "/api/cli-auth/session", "a different company needs no status preflight");
      if (path === "/api/cli-auth/revoke") {
        revoked.push(JSON.parse(String(init?.body)));
        return Response.json({ revoked: true });
      }
      return Response.json(grantedToken());
    },
  });
  const result = await auth.login({ consoleUrl: "https://console.example", company: "other" });
  assert.deepEqual(revoked, [{ company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", refresh_token: "rotating-refresh" }]);
  assert.equal(result.previous_session, "revoked");
  assert.equal(JSON.parse(store.value ?? "").refresh_token, "new-refresh");
  assert.equal(JSON.stringify(result).includes("rotating-refresh"), false);
});

test("a failed revoke of the previous session is reported and does not block the new login", async () => {
  for (const failure of ["http", "network"] as const) {
    const store = new MemoryCredentialStore();
    storedSession(store);
    const auth = new CompanyOsCliAuth({
      credentialStore: store,
      browserAuthorization: { async authorize() { return "one-time-code"; } },
      fetchImpl: async (input) => {
        if (input.toString().endsWith("/api/cli-auth/revoke")) {
          if (failure === "network") throw new TypeError("fetch failed");
          return Response.json({ error: "unavailable" }, { status: 503 });
        }
        return Response.json(grantedToken());
      },
    });
    const result = await auth.login({ consoleUrl: "https://console.example", company: "other" });
    assert.equal(result.previous_session, "revoke_failed", failure);
    assert.equal(JSON.parse(store.value ?? "").refresh_token, "new-refresh", failure);
  }
});

test("an unreachable console fails the preflight with a clear message", async () => {
  const store = new MemoryCredentialStore();
  storedSession(store);
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { async authorize() { throw new Error("unused"); } },
    fetchImpl: async () => { throw new TypeError("fetch failed"); },
  });
  await assert.rejects(auth.login({ consoleUrl: "https://console.example" }), /Company OS Console at https:\/\/console\.example is unreachable/);
  assert.equal(JSON.parse(store.value ?? "").refresh_token, "rotating-refresh", "the stored session is untouched");
});

const ENDED_SESSION = { error: "invalid, expired, or revoked CLI refresh credential" };

function rotatedToken(refreshToken: string, accessToken: string): Record<string, unknown> {
  return {
    token_type: "Bearer", access_token: accessToken, expires_in: 900,
    refresh_token: refreshToken, refresh_expires_at: "2026-12-26T00:00:00Z",
    session_id: "session-1", company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
    company_slug: "acme", principal: "companyos-cli-session-1", scopes: ["company_os:tasks"],
  };
}

const CONCURRENT_CLI_CHILD = `
import { existsSync } from "node:fs";
import { pathToFileURL } from "node:url";
const [modulePath, credentialPath, goPath] = process.argv.slice(2);
const { CompanyOsCliAuth, PrivateFileCredentialStore } = await import(pathToFileURL(modulePath).href);
process.stdout.write("ready\\n");
while (!existsSync(goPath)) await new Promise((resolve) => setTimeout(resolve, 2));
const auth = new CompanyOsCliAuth({
  credentialStore: new PrivateFileCredentialStore(credentialPath),
  browserAuthorization: { authorize: async () => { throw new Error("no browser in this test"); } },
});
try {
  const access = await auth.access();
  process.stdout.write(JSON.stringify({ ok: true, accessToken: access.accessToken }) + "\\n");
} catch (error) {
  process.stdout.write(JSON.stringify({ ok: false, error: error instanceof Error ? error.message : String(error) }) + "\\n");
}
`;

test("concurrent CLI processes share one rotating refresh credential without logging out", { timeout: 60_000 }, async () => {
  const root = mkdtempSync(join(tmpdir(), "companyos-cli-concurrent-"));
  const directory = join(root, "Company OS");
  const credentialPath = join(directory, "cli-refresh.json");
  const goPath = join(root, "go");
  const childPath = join(root, "child.mjs");
  writeFileSync(childPath, CONCURRENT_CLI_CHILD);

  // Single-use rotation, as the Console enforces it: the first presenter of the
  // current token rotates it; any later presenter of that token is refused.
  let current = "refresh-0";
  let issued = 0;
  const refused: string[] = [];
  const server = createServer((request, response) => {
    if (request.method !== "POST" || request.url !== "/api/cli-auth/token") {
      response.writeHead(404).end();
      return;
    }
    let body = "";
    request.on("data", (chunk: Buffer) => { body += chunk.toString("utf8"); });
    request.on("end", () => {
      const presented = String(JSON.parse(body).refresh_token);
      if (presented !== current) {
        refused.push(presented);
        response.writeHead(401, { "content-type": "application/json" }).end(JSON.stringify(ENDED_SESSION));
        return;
      }
      issued += 1;
      current = `refresh-${issued}`;
      const token = rotatedToken(current, `access-${issued}`);
      // Hold the answer so every unserialized reader still holds the old token.
      setTimeout(() => {
        response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(token));
      }, 150);
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address === "object");

  try {
    await new PrivateFileCredentialStore(credentialPath).set(JSON.stringify({
      schema: "hsm.company_os.cli_refresh.v1",
      console_url: `http://127.0.0.1:${address.port}`,
      session_id: "session-1",
      company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
      company_slug: "acme",
      principal: "companyos-cli-session-1",
      scopes: ["company_os:tasks"],
      refresh_token: "refresh-0",
      refresh_expires_at: "2026-12-25T00:00:00Z",
    }));

    const modulePath = fileURLToPath(new URL("./cli-auth.js", import.meta.url));
    const processes = 4;
    let ready = 0;
    let releaseReady: () => void = () => {};
    const allReady = new Promise<void>((resolve) => { releaseReady = resolve; });
    const results = Array.from({ length: processes }, () => new Promise<Record<string, unknown>>((resolve, reject) => {
      const child = spawn(process.execPath, [childPath, modulePath, credentialPath, goPath], { stdio: ["ignore", "pipe", "pipe"] });
      let stdout = "";
      let stderr = "";
      child.stdout.on("data", (chunk: Buffer) => {
        const before = stdout;
        stdout += chunk.toString("utf8");
        if (!before.includes("ready\n") && stdout.includes("ready\n") && ++ready === processes) releaseReady();
      });
      child.stderr.on("data", (chunk: Buffer) => { stderr += chunk.toString("utf8"); });
      child.once("error", reject);
      child.once("close", (code) => {
        const line = stdout.split("\n").find((entry) => entry.startsWith("{"));
        if (code !== 0 || !line) reject(new Error(`CLI child exited ${code}: ${stderr || stdout}`));
        else resolve(JSON.parse(line) as Record<string, unknown>);
      });
    }));
    await allReady;
    writeFileSync(goPath, "");
    const outcomes = await Promise.all(results);

    assert.deepEqual(outcomes.filter((outcome) => outcome.ok !== true), [], "every concurrent CLI process gets an access token");
    assert.deepEqual(refused, [], "no process presents a refresh token another process already rotated");
    assert.ok(issued >= 1);
    assert.equal(JSON.parse(readFileSync(credentialPath, "utf8")).refresh_token, `refresh-${issued}`, "the newest credential survives");
    assert.deepEqual(readdirSync(directory), ["cli-refresh.json"], "no lock or temporary file is left behind");
  } finally {
    await new Promise<void>((resolve) => server.close(() => resolve()));
    rmSync(root, { recursive: true, force: true });
  }
});

test("a credential lock left by a dead process does not block the next command", { timeout: 10_000 }, async () => {
  const root = mkdtempSync(join(tmpdir(), "companyos-cli-stale-lock-"));
  const directory = join(root, "Company OS");
  const credentialPath = join(directory, "cli-refresh.json");
  const store = new PrivateFileCredentialStore(credentialPath);
  try {
    await store.set(JSON.stringify({
      schema: "hsm.company_os.cli_refresh.v1",
      console_url: "https://console.example",
      session_id: "session-1",
      company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
      company_slug: "acme",
      principal: "companyos-cli-session-1",
      scopes: ["company_os:tasks"],
      refresh_token: "refresh-before",
      refresh_expires_at: "2026-12-25T00:00:00Z",
    }));
    const exited = spawn(process.execPath, ["-e", ""], { stdio: "ignore" });
    const deadPid = exited.pid;
    await new Promise((resolve) => exited.once("close", resolve));
    writeFileSync(`${credentialPath}.lock`, JSON.stringify({ pid: deadPid, nonce: "crashed", acquired_at: new Date().toISOString() }), { mode: 0o600 });

    const auth = new CompanyOsCliAuth({
      credentialStore: store,
      browserAuthorization: { authorize: async () => "unused" },
      fetchImpl: async () => Response.json(rotatedToken("refresh-after", "access-after")),
    });
    assert.equal((await auth.access()).accessToken, "access-after");
    assert.equal(JSON.parse(readFileSync(credentialPath, "utf8")).refresh_token, "refresh-after");
    assert.deepEqual(readdirSync(directory), ["cli-refresh.json"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a refused refresh keeps a credential that another writer already rotated and uses it", async () => {
  const store = new MemoryCredentialStore();
  storedSession(store, { refresh_token: "refresh-stale" });
  const presented: string[] = [];
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async (_input, init) => {
      const token = String(JSON.parse(String(init?.body)).refresh_token);
      presented.push(token);
      if (token === "refresh-stale") {
        // A writer outside this process rotated the credential mid-flight.
        storedSession(store, { refresh_token: "refresh-rotated-elsewhere" });
        return Response.json(ENDED_SESSION, { status: 401 });
      }
      return Response.json(rotatedToken("refresh-after", "access-after"));
    },
  });

  assert.equal((await auth.access()).accessToken, "access-after");
  assert.deepEqual(presented, ["refresh-stale", "refresh-rotated-elsewhere"]);
  assert.equal(JSON.parse(store.value ?? "").refresh_token, "refresh-after");
});

test("status keeps a credential that was rotated while its stale token was being checked", async () => {
  const store = new MemoryCredentialStore();
  storedSession(store, { refresh_token: "refresh-stale" });
  const auth = new CompanyOsCliAuth({
    credentialStore: store,
    browserAuthorization: { authorize: async () => "unused" },
    fetchImpl: async (_input, init) => {
      if (JSON.parse(String(init?.body)).refresh_token === "refresh-stale") {
        storedSession(store, { refresh_token: "refresh-rotated-elsewhere" });
        return Response.json(ENDED_SESSION, { status: 401 });
      }
      return Response.json(liveSession);
    },
  });

  const status = await auth.status();
  assert.equal(status.authenticated, true);
  assert.equal(JSON.parse(store.value ?? "").refresh_token, "refresh-rotated-elsewhere");
});
