// The capture worker's Company OS identity, obtained from this Mac's device
// session. Nobody issues or pastes a token.
//
// The Console registers one Ed25519 device identity per Mac and keeps it in the
// macOS Keychain (`com.hsmii.company-os.device-identity`), or, outside
// production, in `~/.hsmii/company-os-device-identity.json` (mode 0600). An
// owner or admin who signed in on this Mac has authorized that device for the
// company. Capture signs one request with the device key:
//
//   POST /api/company/companies/:id/human-access/crm-capture-agent-exchange
//
// Company OS re-checks the owner/admin membership and the device
// authorization, finds or creates this device's `crm-email-capture-*` worker
// agent, keeps its one `company_os:tasks` delegation from that person, and
// returns an access token of at most 60 minutes. Nothing is stored: every run
// exchanges again, and revoking the device or the membership revokes the
// worker.

import { createHash, randomUUID, sign } from "node:crypto";
import { execFile } from "node:child_process";
import { lstatSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { promisify } from "node:util";

const execFileAsync = promisify(execFile);
const KEYCHAIN_SERVICE = "com.hsmii.company-os.device-identity";
const KEYCHAIN_ACCOUNT = "primary";
const DEVICE_SCHEMA = "hsm.company_os.device_identity.v1";
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
export const MEMBERSHIPS_PATH = "/api/company/human-access/memberships";

export function captureExchangePath(companyId) {
  return `/api/company/companies/${companyId}/human-access/crm-capture-agent-exchange`;
}

/** Validate a stored device identity; never echoes its contents. */
export function parseDeviceIdentity(raw) {
  let value;
  try {
    value = JSON.parse(raw);
  } catch {
    throw new Error("the stored Company OS device identity is not valid JSON");
  }
  const ok =
    value &&
    typeof value === "object" &&
    value.schema === DEVICE_SCHEMA &&
    typeof value.deviceId === "string" &&
    UUID.test(value.deviceId) &&
    typeof value.privateKeyPkcs8Base64 === "string" &&
    value.privateKeyPkcs8Base64.length > 0;
  if (!ok) throw new Error("the stored Company OS device identity has an unsupported shape");
  return { deviceId: value.deviceId, privateKeyPkcs8Base64: value.privateKeyPkcs8Base64 };
}

async function readKeychain() {
  if (process.platform !== "darwin") return null;
  try {
    const { stdout } = await execFileAsync(
      "/usr/bin/security",
      ["find-generic-password", "-s", KEYCHAIN_SERVICE, "-a", KEYCHAIN_ACCOUNT, "-w"],
      { encoding: "utf8", maxBuffer: 128 * 1024 },
    );
    return stdout.trim() || null;
  } catch (error) {
    // 44: the item does not exist.
    if (Number(error?.code) === 44) return null;
    throw new Error("macOS Keychain could not read the Company OS device identity");
  }
}

function readDevelopmentFile(env) {
  const path = join(resolve(env.HSM_COMPANY_OS_AUTH_HOME ?? join(homedir(), ".hsmii")), "company-os-device-identity.json");
  let stat;
  try {
    stat = lstatSync(path);
  } catch (error) {
    if (error?.code === "ENOENT") return null;
    throw error;
  }
  if (!stat.isFile() || stat.isSymbolicLink() || (stat.mode & 0o077) !== 0) {
    throw new Error("the development device identity must be a private, non-symlink file");
  }
  if (process.getuid && stat.uid !== process.getuid()) throw new Error("the development device identity has the wrong owner");
  return readFileSync(path, "utf8");
}

/** This Mac's Console device identity, or null when the Console never signed in here. */
export async function readDeviceIdentity({ env = process.env, keychain = readKeychain } = {}) {
  const stored = await keychain();
  if (stored) return parseDeviceIdentity(stored);
  if (env.NODE_ENV === "production" || env.HSM_DEVICE_KEYCHAIN_REQUIRED === "1") return null;
  const file = readDevelopmentFile(env);
  return file ? parseDeviceIdentity(file) : null;
}

const sha256Hex = (value) => createHash("sha256").update(value).digest("hex");

/** Device proof headers for one request with an empty body (the Rust verifier's canonical form). */
export function signDeviceRequest(identity, method, path, { timestamp = Math.floor(Date.now() / 1000), nonce = randomUUID() } = {}) {
  const canonical = ["hsm.company_os.device_request.v1", identity.deviceId, String(timestamp), nonce, method.toUpperCase(), path, sha256Hex("")].join("\n");
  const key = { key: Buffer.from(identity.privateKeyPkcs8Base64, "base64"), format: "der", type: "pkcs8" };
  return {
    "x-hsm-device-id": identity.deviceId,
    "x-hsm-device-timestamp": String(timestamp),
    "x-hsm-device-nonce": nonce,
    "x-hsm-device-signature": sign(null, Buffer.from(canonical, "utf8"), key).toString("base64"),
  };
}

async function signedRequest({ apiUrl, apiBearer, identity, method, path, fetchImpl }) {
  const headers = { ...signDeviceRequest(identity, method, path) };
  if (apiBearer) headers.Authorization = `Bearer ${apiBearer}`;
  const res = await fetchImpl(`${apiUrl.replace(/\/+$/, "")}${path}`, { method, headers });
  const text = await res.text();
  let json = null;
  try {
    json = text ? JSON.parse(text) : null;
  } catch {
    json = null;
  }
  return { status: res.status, json };
}

/**
 * The company this device may capture into: the one active membership whose
 * slug or name contains `expected`. Refuses zero or several matches.
 */
export async function resolveCaptureCompany({ apiUrl, apiBearer, identity, expected, fetchImpl = fetch }) {
  const { status, json } = await signedRequest({ apiUrl, apiBearer, identity, method: "GET", path: MEMBERSHIPS_PATH, fetchImpl });
  if (status !== 200) throw new Error(`Company OS did not list this device's companies: HTTP ${status} ${json?.code ?? json?.error ?? ""}`.trim());
  const needle = String(expected ?? "").trim().toLowerCase();
  const matches = (json?.companies ?? []).filter((company) =>
    [company.slug, company.display_name].some((value) => typeof value === "string" && value.toLowerCase().includes(needle)),
  );
  if (!needle || matches.length !== 1) {
    const names = (json?.companies ?? []).map((company) => company.display_name).join(", ") || "none";
    throw new Error(`"${expected}" must match exactly one company this device is signed in to (signed in to: ${names})`);
  }
  return { id: String(matches[0].id), role: String(matches[0].role ?? "") };
}

/** Exchange the device session for the capture worker's short-lived principal token. */
export async function exchangeCaptureAgent({ apiUrl, apiBearer, identity, companyId, fetchImpl = fetch }) {
  const { status, json } = await signedRequest({ apiUrl, apiBearer, identity, method: "POST", path: captureExchangePath(companyId), fetchImpl });
  if (status !== 200 || typeof json?.credential !== "string" || !json.credential.startsWith("hsmp_")) {
    const reason = json?.code ?? json?.error ?? "";
    throw new Error(`Company OS refused the capture identity: HTTP ${status} ${reason}`.trim());
  }
  return { credential: json.credential, principal: String(json.principal ?? ""), expiresAt: String(json.expires_at ?? "") };
}
