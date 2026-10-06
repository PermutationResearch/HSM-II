import "server-only";

import { createDeviceKeyMaterial, persistDeviceIdentity, readDeviceIdentity, sha256Hex, signDeviceRequest, type DeviceIdentity } from "@/app/lib/device-key-store";
import { isRecordValue, isStringValue, type JsonObject } from "@/app/lib/json-value";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");
const COMPANY_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const MAX_RESPONSE_BYTES = 512 * 1024;
const MAX_CACHED_CREDENTIALS = 256;

type CachedCredential = {
  credential: string;
  principal: string;
  role: string | null;
  expiresAtMs: number;
};

type RegisteredIdentity = { deviceId: string; humanIdentityId: string; displayName: string };

const credentials = new Map<string, CachedCredential>();
const credentialRefreshes = new Map<string, Promise<CachedCredential>>();

function upstreamHeaders(init?: HeadersInit): Headers {
  const headers = new Headers(init);
  headers.delete("authorization");
  headers.delete("cookie");
  headers.delete("x-hsm-principal-token");
  const bearer = (process.env.HSM_COMPANY_API_BEARER_TOKEN ?? process.env.HSM_COMPANY_API_TOKEN ?? "").trim();
  if (bearer) headers.set("authorization", `Bearer ${bearer}`);
  headers.set("accept", "application/json");
  return headers;
}

async function readJson(response: Response): Promise<JsonObject> {
  const declared = Number(response.headers.get("content-length") ?? "0");
  if (Number.isFinite(declared) && declared > MAX_RESPONSE_BYTES) throw new Error("Company OS identity response was too large");
  const raw = await response.text();
  if (Buffer.byteLength(raw, "utf8") > MAX_RESPONSE_BYTES) throw new Error("Company OS identity response was too large");
  const parsed: unknown = raw ? JSON.parse(raw) : {};
  return isRecordValue(parsed) ? parsed : {};
}

async function directFetch(path: string, init: RequestInit = {}, internalPrincipalCredential?: string): Promise<Response> {
  if (!path.startsWith("/api/company/")) throw new Error("Company access path is outside the Company OS API");
  const headers = upstreamHeaders(init.headers);
  if (internalPrincipalCredential) headers.set("x-hsm-principal-token", internalPrincipalCredential);
  return fetch(`${UPSTREAM}${path}`, {
    ...init,
    headers,
    cache: "no-store",
    redirect: "error",
    signal: init.signal ?? AbortSignal.timeout(15_000),
  });
}

function safeIdentityResponse(body: JsonObject): RegisteredIdentity {
  const identity = isRecordValue(body.identity) ? body.identity : {};
  const device = isRecordValue(body.device) ? body.device : {};
  if (!isStringValue(identity.id) || !isStringValue(identity.displayName) || !isStringValue(device.id)) {
    throw new Error("Company OS returned an invalid device identity");
  }
  return { deviceId: device.id, humanIdentityId: identity.id, displayName: identity.displayName };
}

export async function ensureDeviceIdentity(displayName?: string): Promise<DeviceIdentity> {
  const existing = await readDeviceIdentity();
  if (existing) return existing;
  const material = createDeviceKeyMaterial(displayName);
  const response = await directFetch("/api/company/human-access/devices/register", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      displayName: material.displayName,
      deviceName: material.deviceName,
      publicKeyBase64: material.publicKeyBase64,
    }),
  });
  const body = await readJson(response);
  if (!response.ok) throw new Error(isStringValue(body.error) ? body.error : "Company OS could not register this device");
  const registered = safeIdentityResponse(body);
  const identity: DeviceIdentity = {
    ...material,
    deviceId: registered.deviceId,
    humanIdentityId: registered.humanIdentityId,
    displayName: registered.displayName,
  };
  await persistDeviceIdentity(identity);
  return identity;
}

export async function requireDeviceIdentity(expectedDeviceId?: string | null): Promise<DeviceIdentity> {
  const identity = await readDeviceIdentity(expectedDeviceId);
  if (!identity || (expectedDeviceId && identity.deviceId !== expectedDeviceId)) {
    throw new Error("This device needs authorization");
  }
  return identity;
}

async function signedFetch(
  identity: DeviceIdentity,
  method: string,
  path: string,
  bodyText = "",
  headers?: HeadersInit,
  options?: { internalPrincipalCredential?: string; proofBodyText?: string },
): Promise<Response> {
  const proof = signDeviceRequest(identity, method, path, sha256Hex(options?.proofBodyText ?? bodyText));
  const requestHeaders = upstreamHeaders(headers);
  Object.entries(proof).forEach(([name, value]) => requestHeaders.set(name, value));
  if (bodyText) requestHeaders.set("content-type", "application/json");
  return directFetch(
    path,
    { method, headers: requestHeaders, body: bodyText || undefined },
    options?.internalPrincipalCredential,
  );
}

function canonicalProofBody(domain: string, fields: string[]): string {
  return [domain, ...fields.map((value) => `${Buffer.byteLength(value, "utf8")}:${value}`)].join("\n");
}

export async function membershipProjection(identity: DeviceIdentity): Promise<JsonObject> {
  const path = "/api/company/human-access/memberships";
  const response = await signedFetch(identity, "GET", path);
  const body = await readJson(response);
  if (!response.ok) throw new Error(isStringValue(body.error) ? body.error : "Company memberships are unavailable");
  return body;
}

function credentialKey(identity: DeviceIdentity, companyId: string): string {
  return `${identity.deviceId}:${companyId.toLowerCase()}`;
}

export async function companyCredential(identity: DeviceIdentity, companyIdInput: string): Promise<CachedCredential> {
  const companyId = companyIdInput.trim().toLowerCase();
  if (!COMPANY_ID.test(companyId)) throw new Error("Company selection is invalid");
  const key = credentialKey(identity, companyId);
  const cached = credentials.get(key);
  if (cached && cached.expiresAtMs - Date.now() > 60_000) return cached;
  const refresh = credentialRefreshes.get(key);
  if (refresh) return refresh;

  const pending = (async () => {
    const path = `/api/company/companies/${companyId}/human-access/principal-exchange`;
    const response = await signedFetch(identity, "POST", path);
    const body = await readJson(response);
    if (!response.ok) throw new Error(isStringValue(body.error) ? body.error : "This device is not authorized for that company");
    const credential = isStringValue(body.credential) ? body.credential.trim() : "";
    const principal = isStringValue(body.principal) ? body.principal.trim() : "";
    const expiresAt = isStringValue(body.expires_at) ? Date.parse(body.expires_at) : Number.NaN;
    if (!credential.startsWith("hsmp_") || !principal || !Number.isFinite(expiresAt)) {
      throw new Error("Company OS returned an invalid internal company credential");
    }
    const value: CachedCredential = {
      credential,
      principal,
      role: isStringValue(body.role) ? body.role : null,
      expiresAtMs: expiresAt,
    };
    credentials.set(key, value);
    while (credentials.size > MAX_CACHED_CREDENTIALS) {
      const oldest = [...credentials.entries()]
        .sort(([, left], [, right]) => left.expiresAtMs - right.expiresAtMs)[0]?.[0];
      if (!oldest) break;
      credentials.delete(oldest);
    }
    return value;
  })();
  credentialRefreshes.set(key, pending);
  try {
    return await pending;
  } finally {
    if (credentialRefreshes.get(key) === pending) credentialRefreshes.delete(key);
  }
}

export function clearCompanyCredential(identity: DeviceIdentity, companyId?: string | null): void {
  if (companyId) {
    credentials.delete(credentialKey(identity, companyId));
    return;
  }
  for (const key of credentials.keys()) {
    if (key.startsWith(`${identity.deviceId}:`)) credentials.delete(key);
  }
}

export type ProxyRefusalCode = "cross_company_scope_refused" | "company_credential_refused";

/**
 * Ledger a Console-proxy refusal in the selected company's governance events
 * (no silent ledger zeros). Best-effort evidence, never control flow: callers
 * fire-and-forget, and a missing device identity simply means there is no
 * signer to attribute the report to.
 */
export async function recordProxyRefusal(input: {
  identity: DeviceIdentity;
  companyId: string;
  code: ProxyRefusalCode;
  requestedPath: string;
  requestedCompanyId?: string | null;
}): Promise<void> {
  const companyId = input.companyId.trim().toLowerCase();
  if (!COMPANY_ID.test(companyId)) return;
  const requestedPath = input.requestedPath.slice(0, 512);
  const requestedCompanyId = input.requestedCompanyId ?? null;
  const path = `/api/company/companies/${companyId}/human-access/proxy-refusals`;
  const bodyText = JSON.stringify({
    code: input.code,
    requestedPath,
    requestedCompanyId,
  });
  const proofBodyText = canonicalProofBody("hsm.company_os.console_proxy_refusal.v1", [
    input.code,
    requestedPath,
    requestedCompanyId ?? "",
  ]);
  const response = await signedFetch(input.identity, "POST", path, bodyText, undefined, { proofBodyText });
  if (!response.ok) {
    const body = await readJson(response).catch((): JsonObject => ({}));
    throw new Error(
      isStringValue(body.error) ? body.error : "Console proxy refusal receipt was not recorded",
    );
  }
}

export async function requestCompanyAccess(
  identity: DeviceIdentity,
  input: { companyLocator: string; requestedRole?: "member" | "viewer"; note?: string; idempotencyKey: string },
): Promise<JsonObject> {
  const path = "/api/company/human-access/access-requests";
  const bodyText = JSON.stringify({
    companyLocator: input.companyLocator,
    requestedRole: input.requestedRole ?? null,
    note: input.note ?? null,
    idempotencyKey: input.idempotencyKey,
  });
  const proofBodyText = canonicalProofBody("hsm.company_os.access_request.v1", [
    input.companyLocator,
    input.requestedRole ?? "",
    input.note ?? "",
    input.idempotencyKey,
  ]);
  const response = await signedFetch(identity, "POST", path, bodyText, undefined, { proofBodyText });
  const body = await readJson(response);
  if (!response.ok) throw new Error(isStringValue(body.error) ? body.error : "Access request could not be submitted");
  return body;
}

export async function acceptCompanyInvitation(
  identity: DeviceIdentity,
  input: { code: string; idempotencyKey: string },
): Promise<JsonObject> {
  const path = "/api/company/human-access/invitations/accept";
  const bodyText = JSON.stringify({ code: input.code, idempotencyKey: input.idempotencyKey });
  const proofBodyText = canonicalProofBody("hsm.company_os.invitation_accept.v1", [input.code, input.idempotencyKey]);
  const response = await signedFetch(identity, "POST", path, bodyText, undefined, { proofBodyText });
  const body = await readJson(response);
  if (!response.ok) throw new Error(isStringValue(body.error) ? body.error : "This invitation cannot be used");
  return body;
}

export async function adoptLegacyOwnerBinding(identity: DeviceIdentity, companyId: string, principalCredential: string): Promise<void> {
  const normalizedCompanyId = companyId.trim().toLowerCase();
  if (!COMPANY_ID.test(normalizedCompanyId)) throw new Error("Company selection is invalid");
  const path = `/api/company/companies/${normalizedCompanyId}/human-access/adopt-owner-device`;
  const response = await signedFetch(identity, "POST", path, "", undefined, {
    internalPrincipalCredential: principalCredential,
  });
  const body = await readJson(response);
  if (!response.ok) throw new Error(isStringValue(body.error) ? body.error : "Owner authorization could not be adopted");
}

export type HostCliGrantResult = { status: number; body: JsonObject };
export type CliAuthorizationTarget = { kind: "device"; userCode: string } | { kind: "loopback"; codeChallenge: string };

/**
 * Ask the host to record a short-lived, human-approved CLI authorization.
 * The signed proof binds the target terminal code or PKCE challenge. The host
 * mints credentials only when that terminal redeems the authorization.
 * The host's status and body are returned as-is
 * so the caller can map stable refusal codes. A network failure or timeout
 * throws: the outcome is then unknown, not refused.
 */
export async function issueCliGrant(
  identity: DeviceIdentity,
  companyIdInput: string,
  idempotencyKey: string,
  target: CliAuthorizationTarget,
): Promise<HostCliGrantResult> {
  const companyId = companyIdInput.trim().toLowerCase();
  if (!COMPANY_ID.test(companyId)) throw new Error("Company selection is invalid");
  const path = `/api/company/companies/${companyId}/human-access/cli-grants`;
  const bodyText = JSON.stringify(target.kind === "device"
    ? { idempotencyKey, userCode: target.userCode }
    : { idempotencyKey, codeChallenge: target.codeChallenge });
  const proofBodyText = canonicalProofBody("hsm.company_os.cli_grant.v3", [
    idempotencyKey, target.kind, target.kind === "device" ? target.userCode : target.codeChallenge,
  ]);
  const response = await signedFetch(identity, "POST", path, bodyText, undefined, { proofBodyText });
  const body = await readJson(response).catch((): JsonObject => ({}));
  return { status: response.status, body };
}

/** Validate an email sign-in cookie with the host before using a local device key. */
export async function validateEmailDeviceSession(
  deviceId: string,
  sessionSecret: string,
): Promise<{ identityId: string; deviceId: string }> {
  if (!COMPANY_ID.test(deviceId) || !/^[A-Za-z0-9_-]{32,256}$/.test(sessionSecret)) {
    throw new Error("Email device session is invalid");
  }
  const response = await directFetch("/api/company/human-access/email-signin/session", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ device_id: deviceId, session_secret: sessionSecret }),
  });
  const body = await readJson(response);
  if (!response.ok || body.ok !== true || !isStringValue(body.identity_id)
    || !COMPANY_ID.test(body.identity_id) || body.device_id !== deviceId) {
    throw new Error("Email device session is not authorized");
  }
  return { identityId: body.identity_id, deviceId };
}

/** A browser sign-out is complete only after the host revokes its live session. */
export async function revokeEmailDeviceSession(deviceId: string, sessionSecret: string): Promise<void> {
  if (!COMPANY_ID.test(deviceId) || !/^[A-Za-z0-9_-]{43}$/.test(sessionSecret)) {
    throw new Error("Email device session is invalid");
  }
  const response = await directFetch("/api/company/human-access/email-signin/revoke", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ device_id: deviceId, session_secret: sessionSecret }),
  });
  const body = await readJson(response);
  if (!response.ok || body.ok !== true) throw new Error("Email device session could not be revoked");
}
