import assert from "node:assert/strict";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { executeCli, parseCliArgs, type CliAuthService } from "./cli.js";

test("login, status, and logout dispatch through the keychain-backed auth service", async () => {
  const calls: string[] = [];
  const auth: CliAuthService = {
    async login() { calls.push("login"); return { authenticated: true }; },
    async loginDevice() { calls.push("device"); return { authenticated: true }; },
    async status() { calls.push("status"); return { authenticated: true }; },
    async logout() { calls.push("logout"); return { authenticated: false, revoked: true }; },
    async access() { throw new Error("not used"); },
  };
  const env = { HSM_COMPANY_OS_AUTH_HOME: mkdtempSync(join(tmpdir(), "companyos-cli-auth-command-")) };

  await executeCli(parseCliArgs(["login"]), undefined, auth, env);
  await executeCli(parseCliArgs(["login", "--device"]), undefined, auth, env);
  await executeCli(parseCliArgs(["status"]), undefined, auth, env);
  await executeCli(parseCliArgs(["logout"]), undefined, auth, env);
  assert.deepEqual(calls, ["login", "device", "status", "logout"]);
});

test("CLI auth commands describe the effective direct source without exposing or validating its token", async () => {
  const calls: string[] = [];
  const auth: CliAuthService = {
    async login() { calls.push("login"); return { authenticated: true, credential_store: "os_keychain" }; },
    async loginDevice() { throw new Error("not used"); },
    async status() { throw new Error("shadowed keychain status must not be consulted"); },
    async logout() { calls.push("logout"); return { authenticated: false, revoked: true, credential_store: "os_keychain" }; },
    async access() { throw new Error("not used"); },
  };
  const env = { HSM_COMPANY_PRINCIPAL_TOKEN: "direct-secret" };
  const login = await executeCli(parseCliArgs(["login"]), undefined, auth, env) as Record<string, unknown>;
  const status = await executeCli(parseCliArgs(["status"]), undefined, auth, env) as Record<string, unknown>;
  const logout = await executeCli(parseCliArgs(["logout"]), undefined, auth, env) as Record<string, unknown>;
  assert.equal(login.effective_credential_source, "environment");
  assert.equal(status.effective_credential_source, "environment");
  assert.equal(status.authenticated, null);
  assert.equal(status.credential_validated, false);
  assert.equal(logout.revoked, true);
  assert.equal(logout.authenticated, null);
  assert.match(String(logout.message), /still use environment credentials/);
  assert.deepEqual(calls, ["login", "logout"]);
  assert.equal(JSON.stringify({ login, status, logout }).includes("direct-secret"), false);
});
