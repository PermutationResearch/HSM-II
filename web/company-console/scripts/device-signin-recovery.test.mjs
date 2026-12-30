import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { NextRequest } from "next/server.js";
import {
  createDeviceKeyMaterial,
  persistDeviceIdentity,
  readDeviceIdentity,
} from "../app/lib/device-key-store.ts";
import { ensureDeviceIdentity } from "../app/lib/company-access-broker.ts";
import { POST as signIn } from "../app/api/human-session/route.ts";

async function withStoredDevice(run) {
  const home = await mkdtemp(join(tmpdir(), "device-signin-recovery-"));
  const before = { ...process.env };
  const originalFetch = globalThis.fetch;
  process.env.NODE_ENV = "development";
  process.env.HSM_DEVICE_IDENTITY_BACKEND = "file";
  process.env.HSM_COMPANY_OS_AUTH_HOME = home;
  delete process.env.HSM_DEVICE_KEYCHAIN_REQUIRED;
  delete process.env.OPERATOR_SECRET;
  process.env.HSM_OPERATOR_AUTH_OPEN = "1";
  try {
    const stored = {
      ...createDeviceKeyMaterial("Local operator"),
      deviceId: randomUUID(),
      humanIdentityId: randomUUID(),
    };
    await persistDeviceIdentity(stored);
    await run(stored);
  } finally {
    globalThis.fetch = originalFetch;
    for (const key of Object.keys(process.env)) if (!(key in before)) delete process.env[key];
    Object.assign(process.env, before);
    await rm(home, { recursive: true, force: true });
  }
}

test("sign-in reconciles a stored device with the host registration while preserving its key", async () => {
  await withStoredDevice(async (stored) => {
    const deviceId = randomUUID();
    const humanIdentityId = randomUUID();
    globalThis.fetch = async (input, init) => {
      assert.ok(String(input).endsWith("/human-access/devices/register"));
      assert.equal(JSON.parse(init.body).publicKeyBase64, stored.publicKeyBase64);
      return Response.json({
        identity: { id: humanIdentityId, displayName: "Local operator" },
        device: { id: deviceId },
      });
    };
    const signedIn = await ensureDeviceIdentity();
    assert.equal(signedIn.deviceId, deviceId, "sign-in must use the host's current device record");
    assert.equal(signedIn.humanIdentityId, humanIdentityId);
    assert.equal(signedIn.privateKeyPkcs8Base64, stored.privateKeyPkcs8Base64);
    assert.deepEqual(await readDeviceIdentity(), signedIn);
  });
});

test("host refusal leaves the stored identity intact and does not report successful sign-in", async () => {
  await withStoredDevice(async (stored) => {
    globalThis.fetch = async () =>
      Response.json({ error: "Device registration refused" }, { status: 403 });
    await assert.rejects(ensureDeviceIdentity(), /Device registration refused/);
    assert.deepEqual(await readDeviceIdentity(), stored);
  });
});

test("browser sign-in refuses a rejected device proof before issuing a session cookie", async () => {
  await withStoredDevice(async (stored) => {
    globalThis.fetch = async (input) =>
      String(input).endsWith("/devices/register")
        ? Response.json({
            identity: { id: stored.humanIdentityId, displayName: stored.displayName },
            device: { id: stored.deviceId },
          })
        : Response.json({ error: "This device must sign in again" }, { status: 401 });
    const response = await signIn(
      new NextRequest("http://console.test/api/human-session", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: "{}",
      }),
    );
    assert.equal(response.status, 503);
    assert.equal(response.headers.get("set-cookie"), null);
  });
});
