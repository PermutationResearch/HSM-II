import assert from "node:assert/strict";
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

  await executeCli(parseCliArgs(["login"]), undefined, auth);
  await executeCli(parseCliArgs(["login", "--device"]), undefined, auth);
  await executeCli(parseCliArgs(["status"]), undefined, auth);
  await executeCli(parseCliArgs(["logout"]), undefined, auth);
  assert.deepEqual(calls, ["login", "device", "status", "logout"]);
});
