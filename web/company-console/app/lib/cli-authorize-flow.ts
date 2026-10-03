import "server-only";

import { CLI_SCOPES } from "@/app/lib/cli-auth-scopes";
import type { CliGrantExchange, HostCliDeviceAuthorizationResult, HostCliGrantResult } from "@/app/lib/company-access-broker";
import type { DeviceIdentity } from "@/app/lib/device-key-store";
import { isNumberValue, isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";

/**
 * CLI authorization through the signed-in human device session.
 *
 * The browser makes one mutation, to this origin. This module calls only the
 * host `…/human-access/cli-grants` route through the device broker; it never
 * touches legacy principal cookies, the agent/delegation/principal-token
 * routes, or the legacy principal-session activation. The host encrypts the
 * grant response in its durable exchange ledger; this Console sees metadata
 * and, for loopback auth, the short-lived PKCE authorization code.
 */

export type CliAuthorizeDependencies = {
  /** Resolve the signed-in device identity for this request, or throw. */
  resolveDevice(req: Request): Promise<DeviceIdentity>;
  /** Load scopes for a user code from host-owned pending state. */
  lookupDeviceAuthorization(userCode: string): Promise<HostCliDeviceAuthorizationResult>;
  /** Issue or recover one host-owned exchange. Throws only when the outcome is unknown. */
  issueCliGrant(identity: DeviceIdentity, companyId: string, idempotencyKey: string, exchange: CliGrantExchange): Promise<HostCliGrantResult>;
};

const COMPANY_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const IDEMPOTENCY_KEY = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const CHALLENGE = /^[A-Za-z0-9_-]{43}$/;
const STATE = /^[A-Za-z0-9_-]{32,128}$/;
const DEVICE_CODE = /^[A-HJ-NP-Z2-9]{8}$/;
const FIXED_SCOPES = [...CLI_SCOPES].sort();

const DEVICE_PROOF_CODES = new Set([
  "device_proof_required",
  "device_proof_invalid",
  "device_proof_expired",
  "device_proof_replayed",
  "device_inactive",
]);

const STATE_BY_CODE = new Map([
  ["not_owner_admin", "S-DENIED-ROLE"],
  ["membership_inactive", "S-DENIED-MEMBERSHIP"],
  ["device_not_authorized", "S-DENIED-DEVICE"],
  ["owner_approval_required", "S-DENIED-DEVICE"],
  ["cli_grants_unavailable", "S-UNAVAILABLE"],
  ["grant_failed", "S-FAILED"],
  ["conflict_retry", "S-IN-PROGRESS"],
]);

function refusal(status: number, state: string, code: string, extra: JsonObject = {}): Response {
  return Response.json({ state, code, ...extra }, { status, headers: { "cache-control": "no-store" } });
}

/** True only when `value` names exactly the fixed CLI scope set. */
export function isFixedCliScopeSet(value: JsonValue | undefined): boolean {
  const requested = Array.isArray(value) ? value : isStringValue(value) ? value.split(/[ ,]+/) : [];
  const normalized = [...new Set(requested.filter(isStringValue).map((item) => item.trim()).filter(Boolean))].sort();
  return normalized.length === FIXED_SCOPES.length && normalized.every((scope, index) => scope === FIXED_SCOPES[index]);
}

function loopbackRedirect(raw: JsonValue | undefined): URL | null {
  if (!isStringValue(raw)) return null;
  try {
    const url = new URL(raw);
    const loopback = url.protocol === "http:" && ["127.0.0.1", "localhost", "[::1]"].includes(url.hostname);
    return loopback && url.pathname === "/callback" && !url.username && !url.password && !url.hash ? url : null;
  } catch {
    return null;
  }
}

function normalizeDeviceCode(raw: string): string | null {
  const compact = raw.trim().replaceAll("-", "").toUpperCase();
  return DEVICE_CODE.test(compact) ? `${compact.slice(0, 4)}-${compact.slice(4)}` : null;
}

/** Map a non-success host result to a page state. Codes win; HTTP class is the fallback. */
function hostRefusal(result: HostCliGrantResult): Response {
  const code = isStringValue(result.body.code) ? result.body.code : "";
  const requestId: JsonObject = isStringValue(result.body.request_id) ? { request_id: result.body.request_id } : {};
  if (DEVICE_PROOF_CODES.has(code)) return refusal(result.status, "S-DEVICE-PROOF", code);
  const mapped = STATE_BY_CODE.get(code);
  if (mapped) return refusal(result.status, mapped, code, code === "grant_failed" ? requestId : {});
  if (result.status === 404 || result.status === 405) return refusal(result.status, "S-UNAVAILABLE", "cli_grants_unavailable");
  if (result.status === 401) return refusal(401, "S-DEVICE-PROOF", code || "device_proof_invalid");
  if (result.status === 403) return refusal(403, "S-DENIED", code || "grant_refused");
  if (result.status === 409) return refusal(409, "S-INVARIANT", code || "grant_conflict");
  if (result.status >= 500) return refusal(result.status, "S-FAILED", code || "grant_failed", requestId);
  return refusal(result.status >= 400 ? result.status : 502, "S-INVARIANT", code || "unexpected_host_response");
}

type HostGrant = {
  companySlug: string;
  scopes: string[];
  receiptId: string;
  replacedSessions: number;
  replayed: boolean;
  authorizationCode: string | null;
};

/** A success exists only when the host committed the grant receipt and durable exchange. */
function hostGrant(result: HostCliGrantResult, companyId: string): HostGrant | null {
  const body = result.body;
  const text = (key: string) => (isStringValue(body[key]) && body[key].trim() ? body[key] : null);
  const scopes = Array.isArray(body.scopes) ? body.scopes.filter(isStringValue) : [];
  const refreshExpiresAt = text("refresh_expires_at");
  const companySlug = text("company_slug");
  const receiptId = text("receipt_id");
  if (
    result.status !== 201 || !receiptId || !refreshExpiresAt
    || !text("session_id") || !companySlug || !text("principal") || !isFixedCliScopeSet(scopes)
    || !isStringValue(body.company_id) || body.company_id.toLowerCase() !== companyId
  ) {
    return null;
  }
  return {
    receiptId,
    companySlug,
    scopes: [...CLI_SCOPES],
    replacedSessions: isNumberValue(body.replaced_sessions) ? body.replaced_sessions : 0,
    replayed: body.replayed === true,
    authorizationCode: text("authorization_code"),
  };
}

type CliRequest =
  | { kind: "device"; userCode: string }
  | { kind: "loopback"; redirect: URL; state: string; challenge: string };

export async function authorizeCli(req: Request, body: JsonObject | null, deps: CliAuthorizeDependencies): Promise<Response> {
  if (!body) return refusal(400, "S-REQ-INVALID", "invalid_request");
  const companyId = isStringValue(body.company_id) ? body.company_id.trim().toLowerCase() : "";
  const idempotencyKey = isStringValue(body.idempotency_key) ? body.idempotency_key.trim().toLowerCase() : "";
  if (!COMPANY_ID.test(companyId) || !IDEMPOTENCY_KEY.test(idempotencyKey)) {
    return refusal(400, "S-REQ-INVALID", "invalid_request");
  }

  let request: CliRequest;
  if (isStringValue(body.user_code)) {
    const userCode = normalizeDeviceCode(body.user_code);
    if (!userCode) return refusal(404, "S-REQ-INVALID", "device_code_invalid");
    let lookup: HostCliDeviceAuthorizationResult;
    try {
      lookup = await deps.lookupDeviceAuthorization(userCode);
    } catch {
      return refusal(504, "S-UNKNOWN", "host_unreachable");
    }
    if (lookup.status !== 200 || !["pending", "approved"].includes(String(lookup.body.state))) {
      return refusal(lookup.status === 410 ? 410 : 404, "S-REQ-INVALID", "device_code_invalid");
    }
    const scopes = Array.isArray(lookup.body.scopes) ? lookup.body.scopes.filter(isStringValue) : [];
    if (!isFixedCliScopeSet(scopes)) return refusal(400, "S-REQ-INVALID", "scope_set_mismatch");
    request = { kind: "device", userCode };
  } else {
    const redirect = loopbackRedirect(body.redirect_uri);
    const state = isStringValue(body.state) ? body.state : "";
    const challenge = isStringValue(body.code_challenge) ? body.code_challenge : "";
    if (body.client_id !== "companyos-cli" || !redirect || !STATE.test(state) || !CHALLENGE.test(challenge)) {
      return refusal(400, "S-REQ-INVALID", "invalid_request");
    }
    if (!isFixedCliScopeSet(body.scopes)) return refusal(400, "S-REQ-INVALID", "scope_set_mismatch");
    request = { kind: "loopback", redirect, state, challenge };
  }

  let identity: DeviceIdentity;
  try {
    identity = await deps.resolveDevice(req);
  } catch {
    return refusal(401, "S-SIGNIN", "device_session_required");
  }

  let result: HostCliGrantResult;
  try {
    const exchange: CliGrantExchange = request.kind === "device"
      ? { kind: "device", user_code: request.userCode }
      : { kind: "browser", code_challenge: request.challenge, state: request.state };
    result = await deps.issueCliGrant(identity, companyId, idempotencyKey, exchange);
  } catch {
    return refusal(504, "S-UNKNOWN", "host_unreachable");
  }
  if (result.status < 200 || result.status >= 300) return hostRefusal(result);
  const issued = hostGrant(result, companyId);
  if (!issued) return refusal(502, "S-UNKNOWN", "grant_unconfirmed");

  const granted = {
    state: "granted",
    company: { id: companyId, slug: issued.companySlug },
    scopes: issued.scopes,
    refresh_expires_at: result.body.refresh_expires_at,
    receipt_id: issued.receiptId,
    // A replay counts its own earlier attempt as replaced; only a genuine
    // replacement signs out a different session.
    replaced_previous_session: !issued.replayed && issued.replacedSessions > 0,
  };
  if (request.kind === "device") {
    return Response.json(granted, { headers: { "cache-control": "no-store" } });
  }
  const code = issued.authorizationCode;
  if (!code) return refusal(502, "S-UNKNOWN", "grant_unconfirmed", { receipt_id: issued.receiptId });
  request.redirect.searchParams.set("code", code);
  request.redirect.searchParams.set("state", request.state);
  return Response.json({ ...granted, redirect_to: request.redirect.toString() }, { headers: { "cache-control": "no-store" } });
}
