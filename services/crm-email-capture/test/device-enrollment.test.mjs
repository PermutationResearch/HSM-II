import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, verify } from "node:crypto";
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import {
  captureExchangePath,
  exchangeCaptureAgent,
  MEMBERSHIPS_PATH,
  parseDeviceIdentity,
  readDeviceIdentity,
  resolveCaptureCompany,
  signDeviceRequest,
} from "../src/device-enrollment.mjs";

const COMPANY = "083b7e62-ff0b-47aa-9c89-bf9e09ffd883";
const DEVICE = "a9089534-8c70-4902-88ec-318928fc8027";

function deviceIdentity() {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  return {
    publicKey,
    stored: JSON.stringify({
      schema: "hsm.company_os.device_identity.v1",
      deviceId: DEVICE,
      humanIdentityId: "11111111-1111-4111-8111-111111111111",
      displayName: "Owner",
      deviceName: "Mac",
      publicKeyBase64: "unused",
      privateKeyPkcs8Base64: privateKey.export({ format: "der", type: "pkcs8" }).toString("base64"),
    }),
  };
}

function fakeApi(routes) {
  const calls = [];
  const fetchImpl = async (url, init) => {
    calls.push({ url, method: init.method, headers: init.headers });
    const path = new URL(url).pathname;
    const route = routes[`${init.method} ${path}`];
    const [status, body] = route ? route() : [404, { error: "not found" }];
    return { status, text: async () => JSON.stringify(body) };
  };
  return { calls, fetchImpl };
}

test("the device proof verifies against the device's public key in the Rust canonical form", () => {
  const { publicKey, stored } = deviceIdentity();
  const identity = parseDeviceIdentity(stored);
  const path = captureExchangePath(COMPANY);
  const proof = signDeviceRequest(identity, "post", path, { timestamp: 1_790_000_000, nonce: "n-1" });
  const emptyBodyDigest = createHash("sha256").update("").digest("hex");
  const canonical = ["hsm.company_os.device_request.v1", DEVICE, "1790000000", "n-1", "POST", path, emptyBodyDigest].join("\n");
  assert.equal(proof["x-hsm-device-id"], DEVICE);
  assert.ok(verify(null, Buffer.from(canonical), publicKey, Buffer.from(proof["x-hsm-device-signature"], "base64")));
});

test("a malformed stored identity is refused without echoing it", () => {
  assert.throws(() => parseDeviceIdentity('{"schema":"other","privateKeyPkcs8Base64":"SECRET"}'), (error) => {
    assert.doesNotMatch(error.message, /SECRET/);
    return true;
  });
});

test("the keychain identity wins; outside production a private development file is the fallback", async () => {
  const { stored } = deviceIdentity();
  assert.equal((await readDeviceIdentity({ env: {}, keychain: async () => stored })).deviceId, DEVICE);

  const home = mkdtempSync(join(tmpdir(), "capture-device-"));
  try {
    const env = { HSM_COMPANY_OS_AUTH_HOME: home };
    assert.equal(await readDeviceIdentity({ env, keychain: async () => null }), null, "no identity anywhere");
    const file = join(home, "company-os-device-identity.json");
    writeFileSync(file, stored);
    chmodSync(file, 0o644);
    await assert.rejects(readDeviceIdentity({ env, keychain: async () => null }), /private/);
    chmodSync(file, 0o600);
    assert.equal((await readDeviceIdentity({ env, keychain: async () => null })).deviceId, DEVICE);
    assert.equal(await readDeviceIdentity({ env: { ...env, NODE_ENV: "production" }, keychain: async () => null }), null);
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test("the capture company is the one signed-in membership matching --expect-company", async () => {
  const identity = parseDeviceIdentity(deviceIdentity().stored);
  const { calls, fetchImpl } = fakeApi({
    [`GET ${MEMBERSHIPS_PATH}`]: () => [
      200,
      {
        companies: [
          { id: COMPANY, slug: "gestion-velora", display_name: "Gestion Velora Inc.", role: "owner" },
          { id: "22222222-2222-4222-8222-222222222222", slug: "other", display_name: "Other Co", role: "member" },
        ],
      },
    ],
  });
  const company = await resolveCaptureCompany({ apiUrl: "http://127.0.0.1:3847", apiBearer: "bearer-value-0123456789", identity, expected: "velora", fetchImpl });
  assert.deepEqual(company, { id: COMPANY, role: "owner" });
  assert.equal(calls[0].headers.Authorization, "Bearer bearer-value-0123456789");
  assert.equal(calls[0].headers["x-hsm-device-id"], DEVICE);
  await assert.rejects(
    resolveCaptureCompany({ apiUrl: "http://127.0.0.1:3847", identity, expected: "o", fetchImpl }),
    /exactly one company/,
    "an ambiguous match is refused",
  );
});

test("the exchange returns the worker token, and a refusal says why without a token", async () => {
  const identity = parseDeviceIdentity(deviceIdentity().stored);
  const ok = fakeApi({
    [`POST ${captureExchangePath(COMPANY)}`]: () => [
      200,
      { credential: "hsmp_worker", principal: "crm-email-capture-0123456789abcdef0123", expires_at: "2026-10-07T16:00:00Z" },
    ],
  });
  const worker = await exchangeCaptureAgent({ apiUrl: "http://127.0.0.1:3847", identity, companyId: COMPANY, fetchImpl: ok.fetchImpl });
  assert.deepEqual(worker, { credential: "hsmp_worker", principal: "crm-email-capture-0123456789abcdef0123", expiresAt: "2026-10-07T16:00:00Z" });

  const refused = fakeApi({ [`POST ${captureExchangePath(COMPANY)}`]: () => [403, { code: "not_owner_admin" }] });
  await assert.rejects(
    exchangeCaptureAgent({ apiUrl: "http://127.0.0.1:3847", identity, companyId: COMPANY, fetchImpl: refused.fetchImpl }),
    /HTTP 403 not_owner_admin/,
  );
});
