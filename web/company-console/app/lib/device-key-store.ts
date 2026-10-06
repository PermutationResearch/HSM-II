import "server-only";

import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { execFile } from "node:child_process";
import { chmod, lstat, mkdir, readFile, rename, writeFile } from "node:fs/promises";
import { homedir, hostname } from "node:os";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import { randomUUID } from "node:crypto";
import { isJsonObject, isJsonString, isStringValue, type JsonValue } from "@/app/lib/json-value";

const execFileAsync = promisify(execFile);
const KEYCHAIN_SERVICE = "com.hsmii.company-os.device-identity";
const KEYCHAIN_ACCOUNT = "primary";
const DEVELOPMENT_FILE = "company-os-device-identity.json";
const DEVICE_SCHEMA = "hsm.company_os.device_identity.v1";

type Environment = Record<string, string | undefined>;

export type DeviceIdentity = {
  schema: typeof DEVICE_SCHEMA;
  deviceId: string;
  humanIdentityId: string;
  displayName: string;
  deviceName: string;
  publicKeyBase64: string;
  privateKeyPkcs8Base64: string;
};

export type DeviceProof = {
  "x-hsm-device-id": string;
  "x-hsm-device-timestamp": string;
  "x-hsm-device-nonce": string;
  "x-hsm-device-signature": string;
};

type CanonicalDeviceProof = { canonical: string; timestamp: number; nonce: string };

function authHome(env: Environment = process.env): string {
  return resolve(env.HSM_COMPANY_OS_AUTH_HOME ?? join(homedir(), ".hsmii"));
}

function storageAccount(deviceId?: string | null): string {
  if (!deviceId) return KEYCHAIN_ACCOUNT;
  if (!validUuid(deviceId)) throw new Error("device identity ID is invalid");
  return `device:${deviceId.toLowerCase()}`;
}

function developmentPath(env: Environment, account: string): string {
  return join(authHome(env), account === KEYCHAIN_ACCOUNT
    ? DEVELOPMENT_FILE
    : `company-os-device-identity-${account.slice("device:".length)}.json`);
}

function validUuid(value: string): boolean {
  return /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(value);
}

function parseIdentity(raw: string): DeviceIdentity {
  // SAFETY: JSON.parse produces the JSON-domain values represented by JsonValue; the shape is validated below.
  const value = JSON.parse(raw) as JsonValue;
  if (!isJsonObject(value)) throw new Error("stored device identity is invalid");
  const record = value;
  if (
    record.schema !== DEVICE_SCHEMA ||
    !isJsonString(record.deviceId) || !validUuid(record.deviceId) ||
    !isJsonString(record.humanIdentityId) || !validUuid(record.humanIdentityId) ||
    !isJsonString(record.displayName) ||
    !isJsonString(record.deviceName) ||
    !isJsonString(record.publicKeyBase64) ||
    !isJsonString(record.privateKeyPkcs8Base64)
  ) {
    throw new Error("stored device identity has an unsupported shape");
  }
  return {
    schema: DEVICE_SCHEMA,
    deviceId: record.deviceId,
    humanIdentityId: record.humanIdentityId,
    displayName: record.displayName,
    deviceName: record.deviceName,
    publicKeyBase64: record.publicKeyBase64,
    privateKeyPkcs8Base64: record.privateKeyPkcs8Base64,
  };
}

async function readKeychain(account: string): Promise<string | null> {
  if (process.platform !== "darwin") return null;
  try {
    const { stdout } = await execFileAsync(
      "/usr/bin/security",
      ["find-generic-password", "-s", KEYCHAIN_SERVICE, "-a", account, "-w"],
      { encoding: "utf8", maxBuffer: 128 * 1024 },
    );
    return stdout.trim() || null;
  } catch (error) {
    // SAFETY: child_process.execFile rejects with NodeJS.ErrnoException-compatible errors; only the documented code is read.
    const code = Number((error as NodeJS.ErrnoException).code ?? -1);
    if (code === 44) return null;
    throw new Error("macOS Keychain could not read the Company OS device identity");
  }
}

async function writeKeychain(account: string, contents: string): Promise<void> {
  if (process.platform !== "darwin") throw new Error("macOS Keychain is unavailable");
  try {
    await execFileAsync(
      "/usr/bin/security",
      ["add-generic-password", "-U", "-s", KEYCHAIN_SERVICE, "-a", account, "-w", contents],
      { encoding: "utf8", maxBuffer: 128 * 1024 },
    );
  } catch {
    throw new Error("macOS Keychain could not store the Company OS device identity");
  }
}

async function assertPrivateFile(path: string): Promise<void> {
  const stat = await lstat(path);
  if (!stat.isFile() || stat.isSymbolicLink() || (stat.mode & 0o077) !== 0) {
    throw new Error("development device identity must be a private, non-symlink file");
  }
  const uid = process.getuid?.();
  if (uid !== undefined && stat.uid !== uid) throw new Error("development device identity has the wrong owner");
}

async function readDevelopmentFile(env: Environment, account: string): Promise<string | null> {
  const path = developmentPath(env, account);
  try {
    await assertPrivateFile(path);
    return await readFile(path, "utf8");
  } catch (error) {
    // SAFETY: fs/promises rejects with NodeJS.ErrnoException-compatible errors; only the documented code is read.
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return null;
    throw error;
  }
}

async function writeDevelopmentFile(contents: string, env: Environment, account: string): Promise<void> {
  const directory = authHome(env);
  await mkdir(directory, { recursive: true, mode: 0o700 });
  await chmod(directory, 0o700);
  const path = developmentPath(env, account);
  const temporary = `${path}.tmp.${process.pid}.${randomUUID()}`;
  await writeFile(temporary, contents, { encoding: "utf8", flag: "wx", mode: 0o600 });
  await chmod(temporary, 0o600);
  await rename(temporary, path);
}

function developmentFallbackAllowed(env: Environment): boolean {
  return env.NODE_ENV !== "production" && env.HSM_DEVICE_KEYCHAIN_REQUIRED !== "1";
}

function explicitDevelopmentStore(env: Environment): boolean {
  return Boolean(env.HSM_COMPANY_OS_AUTH_HOME) && developmentFallbackAllowed(env);
}

async function readStored(account: string, env: Environment): Promise<DeviceIdentity | null> {
  if (process.platform === "darwin" && !explicitDevelopmentStore(env)) {
    const raw = await readKeychain(account);
    return raw ? parseIdentity(raw) : null;
  }
  if (!developmentFallbackAllowed(env)) return null;
  const raw = await readDevelopmentFile(env, account);
  return raw ? parseIdentity(raw) : null;
}

/** Resolve a browser's own key; the primary account is only a legacy fallback. */
export async function readDeviceIdentity(
  expectedDeviceId?: string | null,
  env: Environment = process.env,
): Promise<DeviceIdentity | null> {
  const account = storageAccount(expectedDeviceId);
  const stored = await readStored(account, env);
  if (stored) return expectedDeviceId && stored.deviceId !== expectedDeviceId ? null : stored;
  if (!expectedDeviceId) return null;
  const legacy = await readStored(KEYCHAIN_ACCOUNT, env);
  return legacy?.deviceId === expectedDeviceId ? legacy : null;
}

export async function persistDeviceIdentity(
  identity: DeviceIdentity,
  options: { primary?: boolean; env?: Environment } = {},
): Promise<void> {
  const env = options.env ?? process.env;
  const contents = JSON.stringify(identity);
  const accounts = options.primary === false
    ? [storageAccount(identity.deviceId)]
    : [storageAccount(identity.deviceId), KEYCHAIN_ACCOUNT];
  if (process.platform === "darwin" && !explicitDevelopmentStore(env)) {
    for (const account of accounts) await writeKeychain(account, contents);
    return;
  }
  if (!developmentFallbackAllowed(env)) {
    throw new Error("This device needs secure Keychain authorization");
  }
  for (const account of accounts) await writeDevelopmentFile(contents, env, account);
}

export function createDeviceKeyMaterial(displayName?: string): Omit<DeviceIdentity, "deviceId" | "humanIdentityId"> {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const publicJwk = publicKey.export({ format: "jwk" });
  if (!isStringValue(publicJwk.x)) throw new Error("Ed25519 public key export did not include x");
  const publicKeyBase64 = Buffer.from(publicJwk.x, "base64url").toString("base64");
  return {
    schema: DEVICE_SCHEMA,
    displayName: displayName?.trim() || "Local operator",
    deviceName: hostname() || "This device",
    publicKeyBase64,
    privateKeyPkcs8Base64: privateKey.export({ format: "der", type: "pkcs8" }).toString("base64"),
  };
}

export function sha256Hex(value: string | Uint8Array): string {
  return createHash("sha256").update(value).digest("hex");
}

export function canonicalDeviceProof(
  identity: DeviceIdentity,
  method: string,
  path: string,
  requestBodyDigest: string,
  timestamp = Math.floor(Date.now() / 1000),
  nonce = randomUUID(),
): CanonicalDeviceProof {
  return {
    canonical: [
      "hsm.company_os.device_request.v1",
      identity.deviceId,
      String(timestamp),
      nonce,
      method.toUpperCase(),
      path,
      requestBodyDigest,
    ].join("\n"),
    timestamp,
    nonce,
  };
}

export function signDeviceRequest(
  identity: DeviceIdentity,
  method: string,
  path: string,
  requestBodyDigest: string,
): DeviceProof {
  const proof = canonicalDeviceProof(identity, method, path, requestBodyDigest);
  const privateKey = {
    key: Buffer.from(identity.privateKeyPkcs8Base64, "base64"),
    format: "der" as const,
    type: "pkcs8" as const,
  };
  const signature = sign(null, Uint8Array.from(Buffer.from(proof.canonical, "utf8")), privateKey).toString("base64");
  return {
    "x-hsm-device-id": identity.deviceId,
    "x-hsm-device-timestamp": String(proof.timestamp),
    "x-hsm-device-nonce": proof.nonce,
    "x-hsm-device-signature": signature,
  };
}
