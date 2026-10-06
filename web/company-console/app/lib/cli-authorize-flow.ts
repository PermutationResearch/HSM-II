import "server-only";

import { CLI_SCOPES } from "@/app/lib/cli-auth-broker";
import type { CliAuthorizationTarget, HostCliGrantResult } from "@/app/lib/company-access-broker";
import type { DeviceIdentity } from "@/app/lib/device-key-store";
import { isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";

/**
 * CLI authorization through the signed-in human device session.
 *
 * The browser makes one mutation, to this origin. This module calls only the
 * host `…/human-access/cli-grants` route through the device broker; it never
 * touches legacy principal cookies, the agent/delegation/principal-token
 * routes, or the legacy principal-session activation. The host owns pending
 * authorizations and mints token material only when the CLI redeems its code.
 */

export type CliAuthorizeDependencies = {
  /** Resolve the signed-in device identity for this request, or throw. */
  resolveDevice(req: Request): Promise<DeviceIdentity>;
  /** Record the host authorization. Throws only when the outcome is unknown. */
  issueCliGrant(identity: DeviceIdentity, companyId: string, idempotencyKey: string, target: CliAuthorizationTarget): Promise<HostCliGrantResult>;
};

const COMPANY_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const IDEMPOTENCY_KEY = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const CHALLENGE = /^[A-Za-z0-9_-]{43}$/;
const STATE = /^[A-Za-z0-9_-]{32,128}$/;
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
  ["cli_auth_unavailable", "S-UNAVAILABLE"],
  ["cli_auth_capacity", "S-UNAVAILABLE"],
  ["device_code_expired", "S-EXPIRED"],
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

type HostAuthorization = { companySlug: string; receiptId: string; code?: string };

/** A success exists only when the host committed an authorization receipt. */
function hostAuthorization(result: HostCliGrantResult, companyId: string, kind: CliRequest["kind"]): HostAuthorization | null {
  const body = result.body;
  const text = (key: string) => (isStringValue(body[key]) && body[key].trim() ? body[key] : null);
  const scopes = Array.isArray(body.scopes) ? body.scopes.filter(isStringValue) : [];
  const companySlug = text("company_slug");
  const receiptId = text("receipt_id");
  const code = text("code");
  if (
    result.status !== 201 || !receiptId || !companySlug || !isFixedCliScopeSet(scopes)
    || !isStringValue(body.company_id) || body.company_id.toLowerCase() !== companyId
    || text("access_token") || text("refresh_token")
    || (kind === "loopback" && (!code || !/^[A-Za-z0-9_-]{32,128}$/.test(code)))
    || (kind === "device" && code)
  ) {
    return null;
  }
  return { receiptId, companySlug, ...(code ? { code } : {}) };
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
    const userCode = body.user_code.trim().toUpperCase();
    if (!/^[A-Z0-9_-]{4}-[A-Z0-9_-]{4}$/.test(userCode)) return refusal(400, "S-REQ-INVALID", "device_code_invalid");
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
    const target: CliAuthorizationTarget = request.kind === "device"
      ? { kind: "device", userCode: request.userCode }
      : { kind: "loopback", codeChallenge: request.challenge };
    result = await deps.issueCliGrant(identity, companyId, idempotencyKey, target);
  } catch {
    return refusal(504, "S-UNKNOWN", "host_unreachable");
  }
  if (result.status < 200 || result.status >= 300) return hostRefusal(result);
  const issued = hostAuthorization(result, companyId, request.kind);
  if (!issued) return refusal(502, "S-UNKNOWN", "authorization_unconfirmed");

  const authorized = {
    state: "authorized",
    company: { id: companyId, slug: issued.companySlug },
    scopes: [...CLI_SCOPES],
    receipt_id: issued.receiptId,
  };
  if (request.kind === "device") {
    return Response.json(authorized, { headers: { "cache-control": "no-store" } });
  }
  request.redirect.searchParams.set("code", issued.code!);
  request.redirect.searchParams.set("state", request.state);
  return Response.json({ ...authorized, redirect_to: request.redirect.toString() }, { headers: { "cache-control": "no-store" } });
}
