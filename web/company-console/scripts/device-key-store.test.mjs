import assert from "node:assert/strict";
import { mkdtemp, rm, unlink } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import {
  createDeviceKeyMaterial,
  persistDeviceIdentity,
  readDeviceIdentity,
} from "../app/lib/device-key-store.ts";

test("each email device keeps its own private key when another account signs in", async () => {
  const home = await mkdtemp(join(tmpdir(), "company-os-device-key-test-"));
  const env = { NODE_ENV: "test", HSM_COMPANY_OS_AUTH_HOME: home };
  const firstId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
  const secondId = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
  const first = { ...createDeviceKeyMaterial("First"), deviceId: firstId, humanIdentityId: firstId };
  const second = { ...createDeviceKeyMaterial("Second"), deviceId: secondId, humanIdentityId: secondId };
  try {
    await persistDeviceIdentity(first, { env });
    await persistDeviceIdentity(second, { env, primary: false });
    assert.equal((await readDeviceIdentity(firstId, env))?.privateKeyPkcs8Base64, first.privateKeyPkcs8Base64);
    assert.equal((await readDeviceIdentity(secondId, env))?.privateKeyPkcs8Base64, second.privateKeyPkcs8Base64);
    assert.equal((await readDeviceIdentity(undefined, env))?.deviceId, firstId,
      "email sign-in must not replace the legacy primary key");
    await unlink(join(home, `company-os-device-identity-${firstId}.json`));
    assert.equal((await readDeviceIdentity(firstId, env))?.deviceId, firstId,
      "an existing primary key remains readable after per-device migration");
    assert.equal(await readDeviceIdentity("cccccccc-cccc-4ccc-8ccc-cccccccccccc", env), null);
  } finally {
    await rm(home, { recursive: true, force: true });
  }
});
