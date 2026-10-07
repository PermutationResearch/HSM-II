#!/usr/bin/env node
// A throwaway owner device for scripts/beads-outbox-worker-smoke.sh.
//
// The smoke seeds this device's public key into a scratch database as an
// owner's authorized device, then signs the enrollment list and approval
// requests exactly as the Console broker does. The key exists only in the
// smoke's work directory and is never a real person's device.
//
//   keygen <key.json>                                      -> prints "<publicKeyBase64> <thumbprintHex>"
//   approve-pending <apiBase> <companyId> <deviceId> <key.json> <bearer>
//                                                          -> approves the one pending request, prints JSON

import { createHash, generateKeyPairSync, randomUUID, sign } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";

function sha256Hex(value) {
  return createHash("sha256").update(value).digest("hex");
}

function canonicalProofBody(domain, fields) {
  return [domain, ...fields.map((value) => `${Buffer.byteLength(value, "utf8")}:${value}`)].join("\n");
}

function signedHeaders(key, deviceId, method, path, proofBodyText) {
  const timestamp = String(Math.floor(Date.now() / 1000));
  const nonce = randomUUID();
  const canonical = ["hsm.company_os.device_request.v1", deviceId, timestamp, nonce, method, path, sha256Hex(proofBodyText)].join("\n");
  const privateKey = { key: Buffer.from(key.privateKeyPkcs8Base64, "base64"), format: "der", type: "pkcs8" };
  return {
    "x-hsm-device-id": deviceId,
    "x-hsm-device-timestamp": timestamp,
    "x-hsm-device-nonce": nonce,
    "x-hsm-device-signature": sign(null, Buffer.from(canonical, "utf8"), privateKey).toString("base64"),
  };
}

async function call(apiBase, method, path, headers, bodyText) {
  const response = await fetch(`${apiBase}${path}`, {
    method,
    headers: { accept: "application/json", ...headers, ...(bodyText ? { "content-type": "application/json" } : {}) },
    body: bodyText || undefined,
  });
  const text = await response.text();
  let body = null;
  try { body = JSON.parse(text); } catch { body = { raw: text }; }
  return { status: response.status, body };
}

const [command, ...args] = process.argv.slice(2);
if (command === "keygen") {
  const [keyPath] = args;
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const raw = Buffer.from(publicKey.export({ format: "jwk" }).x, "base64url");
  writeFileSync(keyPath, JSON.stringify({
    publicKeyBase64: raw.toString("base64"),
    privateKeyPkcs8Base64: privateKey.export({ format: "der", type: "pkcs8" }).toString("base64"),
  }), { mode: 0o600 });
  process.stdout.write(`${raw.toString("base64")} ${sha256Hex(raw)}\n`);
} else if (command === "approve-pending") {
  const [apiBase, companyId, deviceId, keyPath, bearer] = args;
  const key = JSON.parse(readFileSync(keyPath, "utf8"));
  const base = `/api/company/companies/${companyId}/human-access/outbox-worker-enrollments`;
  const transport = { authorization: `Bearer ${bearer}` };
  const listed = await call(apiBase, "GET", base, { ...transport, ...signedHeaders(key, deviceId, "GET", base, "") });
  const pending = listed.body?.pending?.[0];
  if (listed.status !== 200 || !pending) {
    process.stdout.write(`${JSON.stringify({ step: "list", ...listed })}\n`);
    process.exit(1);
  }
  const path = `${base}/approve`;
  const bodyText = JSON.stringify({ enrollment_id: pending.enrollment_id, user_code: pending.user_code });
  const proof = canonicalProofBody("hsm.company_os.outbox_worker_approve.v1", [pending.enrollment_id, pending.user_code]);
  const approved = await call(apiBase, "POST", path, { ...transport, ...signedHeaders(key, deviceId, "POST", path, proof) }, bodyText);
  process.stdout.write(`${JSON.stringify({ step: "approve", user_code: pending.user_code, host_label: pending.host_label, ...approved })}\n`);
  process.exit(approved.status === 200 ? 0 : 1);
} else {
  process.stderr.write("usage: beads-outbox-smoke-device.mjs keygen <key.json> | approve-pending <apiBase> <companyId> <deviceId> <key.json> <bearer>\n");
  process.exit(2);
}
