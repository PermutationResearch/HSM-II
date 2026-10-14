import assert from "node:assert/strict";
import test from "node:test";
import childProcess from "node:child_process";
import { syncBuiltinESMExports } from "node:module";
import { promisify } from "node:util";

const identity = {
  schema: "hsm.company_os.device_identity.v1",
  deviceId: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
  humanIdentityId: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
  displayName: "Isolated integration fixture", deviceName: "Fixture",
  publicKeyBase64: "fixture-public", privateKeyPkcs8Base64: "fixture-private",
};

test("production identity reads and writes use only the explicitly selected private keychain", { skip: process.platform !== "darwin" }, async () => {
  const calls = [];
  const originalExecFile = childProcess.execFile;
  const fakeExecFile = () => { throw new Error("Use the asynchronous command seam"); };
  fakeExecFile[promisify.custom] = async (file, args) => {
    // Inspect routing only; never retain or print the password argument.
    calls.push({ file, operation: args[0], keychain: args.length > (args[0] === "add-generic-password" ? 8 : 6) ? args.at(-1) : null, count: args.length });
    return { stdout: JSON.stringify(identity), stderr: "" };
  };
  childProcess.execFile = fakeExecFile;
  syncBuiltinESMExports();
  try {
    const { readDeviceIdentity, persistDeviceIdentity } = await import("../app/lib/device-key-store.ts");
    const path = "/private/tmp/private integration.keychain-db";
    const env = { NODE_ENV: "production", HSM_DEVICE_KEYCHAIN_PATH: path };
    await persistDeviceIdentity(identity, env);
    assert.equal((await readDeviceIdentity(env))?.deviceId, identity.deviceId);
    assert.deepEqual(calls, [
      { file: "/usr/bin/security", operation: "add-generic-password", keychain: path, count: 9 },
      { file: "/usr/bin/security", operation: "find-generic-password", keychain: path, count: 7 },
    ]);
    calls.length = 0;
    await readDeviceIdentity({ NODE_ENV: "production" });
    assert.deepEqual(calls, [{ file: "/usr/bin/security", operation: "find-generic-password", keychain: null, count: 6 }], "default keychain behavior remains unchanged");
  } finally {
    childProcess.execFile = originalExecFile;
    syncBuiltinESMExports();
  }
});
