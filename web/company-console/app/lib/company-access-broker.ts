import "server-only";

import { createDeviceKeyMaterial, persistDeviceIdentity, readDeviceIdentity, sha256Hex, signDeviceRequest, type DeviceIdentity } from "@/app/lib/device-key-store";
import { isRecordValue, isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";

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
const taskCredentials = new Map<string, CachedCredential>();
const taskCredentialRefreshes = new Map<string, Promise<CachedCredential>>();

export class CompanyCredentialExchangeError extends Error {
  readonly status: number;

  constructor(message: string, status: number) {
    super(message);
    this.name = "CompanyCredentialExchangeError";
    this.status = status;
  }
}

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
  // The secure store can outlive the host's database or contain an identity
  // from another host. Reconcile the same public key through the host's
  // idempotent registration seam instead of treating local IDs as sign-in.
  const material = existing ?? createDeviceKeyMaterial(displayName);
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
  if (existing && existing.deviceId === registered.deviceId
      && existing.humanIdentityId === registered.humanIdentityId
      && existing.displayName === registered.displayName) return existing;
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
  const identity = await readDeviceIdentity();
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

/** The desktop worker carries exactly these scopes; anything wider is refused. */
const DESKTOP_WORKER_SCOPES = ["company_os:tasks", "company_os:assignments"];

function isDesktopWorkerScopeList(scopes: JsonValue | undefined): boolean {
  return Array.isArray(scopes)
    && scopes.length === DESKTOP_WORKER_SCOPES.length
    && DESKTOP_WORKER_SCOPES.every((scope) => scopes.includes(scope));
}

function credentialKey(identity: DeviceIdentity, companyId: string): string {
  return `${identity.deviceId}:${companyId.toLowerCase()}`;
}

async function exchangeCompanyCredential(
  identity: DeviceIdentity,
  companyIdInput: string,
  taskExecution: boolean,
): Promise<CachedCredential> {
  const cache = taskExecution ? taskCredentials : credentials;
  const refreshes = taskExecution ? taskCredentialRefreshes : credentialRefreshes;
  const companyId = companyIdInput.trim().toLowerCase();
  if (!COMPANY_ID.test(companyId)) throw new Error("Company selection is invalid");
  const key = credentialKey(identity, companyId);
  const cached = cache.get(key);
  // A chat turn holds its task credential for up to maxDuration (360 s), so
  // task credentials are renewed earlier than human ones.
  const renewalMarginMs = taskExecution ? 7 * 60_000 : 60_000;
  if (cached && cached.expiresAtMs - Date.now() > renewalMarginMs) return cached;
  const refresh = refreshes.get(key);
  if (refresh) return refresh;

  const pending = (async () => {
    const exchange = taskExecution ? "desktop-agent-exchange" : "principal-exchange";
    const path = `/api/company/companies/${companyId}/human-access/${exchange}`;
    const response = await signedFetch(identity, "POST", path);
    const body = await readJson(response);
    if (!response.ok) {
      throw new CompanyCredentialExchangeError(
        isStringValue(body.error) ? body.error : "This device is not authorized for that company",
        response.status,
      );
    }
    const credential = isStringValue(body.credential) ? body.credential.trim() : "";
    const principal = isStringValue(body.principal) ? body.principal.trim() : "";
    const expiresAt = isStringValue(body.expires_at) ? Date.parse(body.expires_at) : Number.NaN;
    if (!credential.startsWith("hsmp_") || !principal || !Number.isFinite(expiresAt)
        || (taskExecution && (body.company_id !== companyId || body.role !== "worker"
          || body.scope !== "company_os:tasks" || !isDesktopWorkerScopeList(body.scopes)
          || expiresAt <= Date.now()))) {
      throw new Error("Company OS returned an invalid internal company credential");
    }
    const value: CachedCredential = {
      credential,
      principal,
      role: isStringValue(body.role) ? body.role : null,
      expiresAtMs: expiresAt,
    };
    cache.set(key, value);
    while (cache.size > MAX_CACHED_CREDENTIALS) {
      const oldest = [...cache.entries()]
        .sort(([, left], [, right]) => left.expiresAtMs - right.expiresAtMs)[0]?.[0];
      if (!oldest) break;
      cache.delete(oldest);
    }
    return value;
  })();
  refreshes.set(key, pending);
  try {
    return await pending;
  } finally {
    if (refreshes.get(key) === pending) refreshes.delete(key);
  }
}

export async function companyCredential(identity: DeviceIdentity, companyId: string): Promise<CachedCredential> {
  return exchangeCompanyCredential(identity, companyId, false);
}

/** Device-authorized task execution stays separate from human approval authority. */
export async function companyTaskCredential(identity: DeviceIdentity, companyId: string): Promise<CachedCredential> {
  return exchangeCompanyCredential(identity, companyId, true);
}

/**
 * Evict a credential only when it is still the credential that the upstream
 * rejected. Concurrent requests then share the normal single-flight exchange,
 * and a late 401 cannot evict a newer credential already installed by another
 * request.
 */
export async function refreshCompanyCredentialAfterRejection(
  identity: DeviceIdentity,
  companyIdInput: string,
  rejectedCredential: string,
): Promise<CachedCredential> {
  const companyId = companyIdInput.trim().toLowerCase();
  if (!COMPANY_ID.test(companyId)) throw new Error("Company selection is invalid");
  const key = credentialKey(identity, companyId);
  const cached = credentials.get(key);
  if (cached?.credential === rejectedCredential) credentials.delete(key);
  return companyCredential(identity, companyId);
}

/** Task-credential counterpart of `refreshCompanyCredentialAfterRejection`. */
export async function refreshCompanyTaskCredentialAfterRejection(
  identity: DeviceIdentity,
  companyIdInput: string,
  rejectedCredential: string,
): Promise<CachedCredential> {
  const companyId = companyIdInput.trim().toLowerCase();
  if (!COMPANY_ID.test(companyId)) throw new Error("Company selection is invalid");
  const key = credentialKey(identity, companyId);
  const cached = taskCredentials.get(key);
  if (cached?.credential === rejectedCredential) taskCredentials.delete(key);
  return companyTaskCredential(identity, companyId);
}

export function clearCompanyCredential(identity: DeviceIdentity, companyId?: string | null): void {
  if (companyId) {
    credentials.delete(credentialKey(identity, companyId));
    taskCredentials.delete(credentialKey(identity, companyId));
    return;
  }
  for (const cache of [credentials, taskCredentials]) {
    for (const key of cache.keys()) {
      if (key.startsWith(`${identity.deviceId}:`)) cache.delete(key);
    }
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
  companyId: string;
  code: ProxyRefusalCode;
  requestedPath: string;
  requestedCompanyId?: string | null;
}): Promise<void> {
  const companyId = input.companyId.trim().toLowerCase();
  if (!COMPANY_ID.test(companyId)) return;
  const identity = await readDeviceIdentity();
  if (!identity) return;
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
  const response = await signedFetch(identity, "POST", path, bodyText, undefined, { proofBodyText });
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

export type CliGrantExchange =
  | { kind: "device"; user_code: string }
  | { kind: "browser"; code_challenge: string; state: string };

export type HostCliDeviceAuthorizationResult = { status: number; body: JsonObject };

/** Create host-owned device state. The Console only adds its public verification URL. */
export async function createCliDeviceAuthorization(
  clientId: string,
  scopes: string[],
): Promise<HostCliDeviceAuthorizationResult> {
  const path = "/api/company/cli-auth/device-authorizations";
  const response = await directFetch(path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ client_id: clientId, scopes }),
  });
  return { status: response.status, body: await readJson(response).catch(() => ({})) };
}

/** Read device scopes from the host without retaining codes in this process. */
export async function lookupCliDeviceAuthorization(
  userCode: string,
): Promise<HostCliDeviceAuthorizationResult> {
  const path = "/api/company/cli-auth/device-authorizations/lookup";
  const response = await directFetch(path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ user_code: userCode }),
  });
  return { status: response.status, body: await readJson(response).catch(() => ({})) };
}

/**
 * Ask the host to issue or recover a human-owned CLI authorization exchange.
 * The device proof binds the idempotency key, exchange kind, user code or PKCE
 * challenge, and state. The host grants fixed CLI scopes, encrypts the token
 * response, and returns only receipt metadata plus the short-lived browser
 * code when one is needed. A network failure or timeout leaves the outcome
 * unknown; replaying the same exchange recovers the committed response.
 */
export async function issueCliGrant(
  identity: DeviceIdentity,
  companyIdInput: string,
  idempotencyKey: string,
  exchange: CliGrantExchange,
): Promise<HostCliGrantResult> {
  const companyId = companyIdInput.trim().toLowerCase();
  if (!COMPANY_ID.test(companyId)) throw new Error("Company selection is invalid");
  const path = `/api/company/companies/${companyId}/human-access/cli-grants`;
  const bodyText = JSON.stringify({ idempotencyKey, exchange });
  const fields = exchange.kind === "device"
    ? [idempotencyKey, "device", exchange.user_code, "", ""]
    : [idempotencyKey, "browser", "", exchange.code_challenge, exchange.state];
  const proofBodyText = canonicalProofBody("hsm.company_os.cli_grant.v3", fields);
  const response = await signedFetch(identity, "POST", path, bodyText, undefined, { proofBodyText });
  const body = await readJson(response).catch((): JsonObject => ({}));
  return { status: response.status, body };
}

export type AgentAppGrantRequest = {
  clientId: string;
  redirectUri: string;
  resource: string;
  /** Already normalized (trimmed, deduplicated, sorted); signed as sent. */
  scopes: string[];
  codeChallenge: string;
};

/**
 * Approve an outside agent's OAuth sign-in for this company. The device proof
 * binds every approved field, so the host issues exactly what the person saw.
 */
export async function issueAgentAppGrant(
  identity: DeviceIdentity,
  companyIdInput: string,
  idempotencyKey: string,
  grant: AgentAppGrantRequest,
): Promise<{ status: number; body: JsonObject }> {
  const companyId = companyIdInput.trim().toLowerCase();
  if (!COMPANY_ID.test(companyId)) throw new Error("Company selection is invalid");
  const path = `/api/company/companies/${companyId}/human-access/agent-app-grants`;
  const bodyText = JSON.stringify({
    idempotencyKey,
    client_id: grant.clientId,
    redirect_uri: grant.redirectUri,
    resource: grant.resource,
    scopes: grant.scopes,
    code_challenge: grant.codeChallenge,
    code_challenge_method: "S256",
  });
  const proofBodyText = canonicalProofBody("hsm.company_os.agent_app_grant.v1", [
    idempotencyKey,
    grant.clientId,
    grant.redirectUri,
    grant.resource,
    grant.scopes.join(" "),
    grant.codeChallenge,
  ]);
  const response = await signedFetch(identity, "POST", path, bodyText, undefined, { proofBodyText });
  return { status: response.status, body: await readJson(response).catch((): JsonObject => ({})) };
}

export type HostOutboxWorkerResult = { status: number; body: JsonObject };

function outboxWorkerEnrollmentsPath(companyIdInput: string): string {
  const companyId = companyIdInput.trim().toLowerCase();
  if (!COMPANY_ID.test(companyId)) throw new Error("Company selection is invalid");
  return `/api/company/companies/${companyId}/human-access/outbox-worker-enrollments`;
}

/** Pending Beads outbox worker enrollment requests and the live worker, read with this device's proof. */
export async function listOutboxWorkerEnrollments(
  identity: DeviceIdentity,
  companyId: string,
): Promise<HostOutboxWorkerResult> {
  const response = await signedFetch(identity, "GET", outboxWorkerEnrollmentsPath(companyId));
  return { status: response.status, body: await readJson(response).catch((): JsonObject => ({})) };
}

/**
 * Approve the outbox worker's enrollment request. The device proof binds the
 * enrollment id and the code the worker printed; no credential passes through
 * the browser or this server.
 */
export async function approveOutboxWorkerEnrollment(
  identity: DeviceIdentity,
  companyId: string,
  enrollmentId: string,
  userCode: string,
): Promise<HostOutboxWorkerResult> {
  const path = `${outboxWorkerEnrollmentsPath(companyId)}/approve`;
  const bodyText = JSON.stringify({ enrollment_id: enrollmentId, user_code: userCode });
  const proofBodyText = canonicalProofBody("hsm.company_os.outbox_worker_approve.v1", [enrollmentId, userCode]);
  const response = await signedFetch(identity, "POST", path, bodyText, undefined, { proofBodyText });
  return { status: response.status, body: await readJson(response).catch((): JsonObject => ({})) };
}
