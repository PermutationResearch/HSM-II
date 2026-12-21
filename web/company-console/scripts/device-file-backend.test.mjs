import assert from "node:assert/strict";
import { tmpdir } from "node:os";
import { mkdtemp, mkdir, rm, stat, chmod, writeFile } from "node:fs/promises";
import { join } from "node:path";
import test from "node:test";
import {
  createDeviceKeyMaterial,
  persistDeviceIdentity,
  readDeviceIdentity,
} from "../app/lib/device-key-store.ts";

const identity = {
  ...createDeviceKeyMaterial("Isolated application proof"),
  deviceId: "22222222-2222-4222-8222-222222222222",
  humanIdentityId: "33333333-3333-4333-8333-333333333333",
};

test("explicit development identity persists in a private isolated file", async () => {
  const home = await mkdtemp(join(tmpdir(), "company-device-file-test-"));
  const env = {
    NODE_ENV: "development",
    HSM_DEVICE_IDENTITY_BACKEND: "file",
    HSM_COMPANY_OS_AUTH_HOME: home,
  };
  try {
    assert.equal(await readDeviceIdentity(env), null);
    await persistDeviceIdentity(identity, env);
    assert.deepEqual(await readDeviceIdentity(env), identity);
    const file = join(home, "company-os-device-identity.json");
    assert.equal((await stat(file)).mode & 0o077, 0);
    await chmod(file, 0o644);
    await assert.rejects(readDeviceIdentity(env), /private/);
  } finally {
    await rm(home, { recursive: true, force: true });
  }
});

test("file backend fails closed in production and mandatory Keychain configurations", async () => {
  const home = await mkdtemp(join(tmpdir(), "company-device-policy-test-"));
  try {
    for (const policy of [
      { NODE_ENV: "production" },
      { NODE_ENV: "development", HSM_DEVICE_KEYCHAIN_REQUIRED: "1" },
    ]) {
      const env = {
        ...policy,
        HSM_DEVICE_IDENTITY_BACKEND: "file",
        HSM_COMPANY_OS_AUTH_HOME: home,
      };
      await assert.rejects(readDeviceIdentity(env), /requires development/);
      await assert.rejects(persistDeviceIdentity(identity, env), /requires development/);
    }
  } finally {
    await rm(home, { recursive: true, force: true });
  }
});

// A fake `security` tool in its own directory, so these tests never touch the
// real Keychain. blind: every call fails, as it does for a console launched
// outside the login session.
async function fakeKeychain(directory, { blind = false } = {}) {
  await mkdir(directory, { recursive: true });
  const store = join(directory, "keychain-item");
  const tool = join(directory, "security");
  await writeFile(
    tool,
    `#!/bin/sh
${blind ? "exit 36" : ""}
case "$1" in
  find-generic-password) [ -f "${store}" ] && cat "${store}" && exit 0; exit 44 ;;
  add-generic-password) for last in "$@"; do :; done; printf '%s' "$last" > "${store}" ;;
esac
`,
    { mode: 0o700 },
  );
  return { tool, store };
}

const darwinOnly = {
  skip: process.platform !== "darwin" && "the Keychain path runs only on macOS",
};
const devFile = (home) => join(home, "company-os-device-identity.json");

test(
  "a Keychain hit is mirrored so a Keychain-blind launch keeps the same device",
  darwinOnly,
  async () => {
    const home = await mkdtemp(join(tmpdir(), "company-device-mirror-test-"));
    try {
      const session = await fakeKeychain(join(home, "login-session"));
      await writeFile(session.store, JSON.stringify(identity));
      const sessionEnv = {
        NODE_ENV: "development",
        HSM_COMPANY_OS_AUTH_HOME: home,
        HSM_DEVICE_KEYCHAIN_COMMAND: session.tool,
      };
      assert.deepEqual(await readDeviceIdentity(sessionEnv), identity);

      const blind = await fakeKeychain(join(home, "detached"), { blind: true });
      const blindEnv = {
        NODE_ENV: "development",
        HSM_COMPANY_OS_AUTH_HOME: home,
        HSM_DEVICE_KEYCHAIN_COMMAND: blind.tool,
      };
      assert.deepEqual(
        await readDeviceIdentity(blindEnv),
        identity,
        "the same authorized device, not a new one",
      );
      assert.equal((await stat(devFile(home))).mode & 0o077, 0);
    } finally {
      await rm(home, { recursive: true, force: true });
    }
  },
);

test(
  "a Keychain-blind development console stores its identity in the private file instead of failing",
  darwinOnly,
  async () => {
    const home = await mkdtemp(join(tmpdir(), "company-device-blind-test-"));
    try {
      const blind = await fakeKeychain(join(home, "detached"), { blind: true });
      const env = {
        NODE_ENV: "development",
        HSM_COMPANY_OS_AUTH_HOME: home,
        HSM_DEVICE_KEYCHAIN_COMMAND: blind.tool,
      };
      await persistDeviceIdentity(identity, env);
      assert.deepEqual(await readDeviceIdentity(env), identity);
    } finally {
      await rm(home, { recursive: true, force: true });
    }
  },
);

test(
  "mandatory Keychain configurations fail closed and never copy the key to a file",
  darwinOnly,
  async () => {
    const home = await mkdtemp(join(tmpdir(), "company-device-mandatory-test-"));
    try {
      const blind = await fakeKeychain(join(home, "detached"), { blind: true });
      const session = await fakeKeychain(join(home, "login-session"));
      await writeFile(session.store, JSON.stringify(identity));
      for (const policy of [
        { NODE_ENV: "production" },
        { NODE_ENV: "development", HSM_DEVICE_KEYCHAIN_REQUIRED: "1" },
      ]) {
        const blindEnv = {
          ...policy,
          HSM_COMPANY_OS_AUTH_HOME: home,
          HSM_DEVICE_KEYCHAIN_COMMAND: blind.tool,
        };
        await assert.rejects(persistDeviceIdentity(identity, blindEnv), /Keychain could not store/);
        await assert.rejects(readDeviceIdentity(blindEnv), /Keychain could not read/);
        const sessionEnv = {
          ...policy,
          HSM_COMPANY_OS_AUTH_HOME: home,
          HSM_DEVICE_KEYCHAIN_COMMAND: session.tool,
        };
        assert.deepEqual(await readDeviceIdentity(sessionEnv), identity);
        await assert.rejects(stat(devFile(home)), /ENOENT/);
      }
    } finally {
      await rm(home, { recursive: true, force: true });
    }
  },
);
