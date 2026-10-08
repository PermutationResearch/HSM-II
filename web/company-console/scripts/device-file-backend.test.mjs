import assert from "node:assert/strict";
import { mkdtemp, rm, stat, chmod } from "node:fs/promises";
import { join } from "node:path";
import test from "node:test";
import { createDeviceKeyMaterial, persistDeviceIdentity, readDeviceIdentity } from "../app/lib/device-key-store.ts";

const identity = { ...createDeviceKeyMaterial("Isolated application proof"), deviceId: "22222222-2222-4222-8222-222222222222", humanIdentityId: "33333333-3333-4333-8333-333333333333" };

test("explicit development identity persists in a private isolated file", async () => {
  const home = await mkdtemp("/private/tmp/company-device-file-test-");
  const env = { NODE_ENV: "development", HSM_DEVICE_IDENTITY_BACKEND: "file", HSM_COMPANY_OS_AUTH_HOME: home };
  try {
    assert.equal(await readDeviceIdentity(env), null);
    await persistDeviceIdentity(identity, env);
    assert.deepEqual(await readDeviceIdentity(env), identity);
    const file = join(home, "company-os-device-identity.json");
    assert.equal((await stat(file)).mode & 0o077, 0);
    await chmod(file, 0o644);
    await assert.rejects(readDeviceIdentity(env), /private/);
  } finally { await rm(home, { recursive: true, force: true }); }
});

test("file backend fails closed in production and mandatory Keychain configurations", async () => {
  const home = await mkdtemp("/private/tmp/company-device-policy-test-");
  try {
    for (const policy of [{ NODE_ENV: "production" }, { NODE_ENV: "development", HSM_DEVICE_KEYCHAIN_REQUIRED: "1" }]) {
      const env = { ...policy, HSM_DEVICE_IDENTITY_BACKEND: "file", HSM_COMPANY_OS_AUTH_HOME: home };
      await assert.rejects(readDeviceIdentity(env), /requires development/);
      await assert.rejects(persistDeviceIdentity(identity, env), /requires development/);
    }
  } finally { await rm(home, { recursive: true, force: true }); }
});
