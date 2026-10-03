import assert from "node:assert/strict";
import {
  chmodSync,
  mkdtempSync,
  mkdirSync,
  readdirSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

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

test("authenticated requests rotate the refresh credential and keep the access token in memory", async () => {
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
  assert.equal(stored.access_token, undefined);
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
  const access = await auth.access({ localHost: () => ({ apiBase: "http://127.0.0.1:3847", bearerToken: "local-transport" }) });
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
