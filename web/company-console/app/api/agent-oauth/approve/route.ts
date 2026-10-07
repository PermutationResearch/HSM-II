import type { NextRequest } from "next/server";

import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import {
  authorizationRedirect,
  isClientIdUrl,
  isHttpsOrLoopback,
  normalizeAgentAppScopes,
} from "@/app/lib/agent-app-oauth";
import { issueAgentAppGrant } from "@/app/lib/company-access-broker";
import { NO_STORE, readParams, requestOrigin, sameOrigin } from "@/app/lib/customer-agent-upstream";
import { humanDeviceId, requireHumanDeviceSession } from "@/app/lib/human-session";
import { isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

function refused(status: number, code: string): Response {
  return Response.json({ ok: false, code }, { status, headers: NO_STORE });
}

/**
 * Approve an outside agent for one company. The signed-in device signs the
 * exact client, redirect, resource, scopes and PKCE challenge; the host
 * re-checks the client's metadata, issues the session, and returns a
 * single-use code that this route hands back as the client's redirect.
 */
export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  if (!sameOrigin(req)) return refused(403, "cross_origin");
  if (!humanDeviceId(req)) return refused(401, "device_sign_in_required");
  const params = await readParams(req);
  if (!params || params instanceof URLSearchParams) return refused(400, "invalid_request");
  const { company_id, idempotency_key, client_id, redirect_uri, resource, code_challenge, state } = params;
  const scopes = Array.isArray(params.scopes) ? params.scopes.filter(isStringValue) : [];
  const normalized = normalizeAgentAppScopes(scopes);
  if (
    !isStringValue(company_id) || !UUID.test(company_id) ||
    !isStringValue(idempotency_key) || !UUID.test(idempotency_key) ||
    !isStringValue(client_id) || !isClientIdUrl(client_id) ||
    !isStringValue(redirect_uri) || !isHttpsOrLoopback(redirect_uri) ||
    !isStringValue(resource) || !isHttpsOrLoopback(resource) ||
    !isStringValue(code_challenge) || !/^[A-Za-z0-9_-]{43}$/.test(code_challenge) ||
    (state !== undefined && (!isStringValue(state) || state.length > 2048)) ||
    normalized.length === 0 || normalized.length !== new Set(scopes.map((scope) => scope.trim())).size
  ) {
    return refused(400, "invalid_request");
  }
  let identity;
  try {
    identity = await requireHumanDeviceSession(req);
  } catch {
    return refused(401, "device_sign_in_required");
  }
  let result;
  try {
    result = await issueAgentAppGrant(identity, company_id, idempotency_key, {
      clientId: client_id,
      redirectUri: redirect_uri,
      resource,
      scopes: normalized,
      codeChallenge: code_challenge,
    });
  } catch {
    return refused(504, "host_unreachable");
  }
  const code = result.body.authorization_code;
  if (result.status !== 201 || !isStringValue(code)) {
    const hostCode = isStringValue(result.body.code) ? result.body.code : "grant_failed";
    return refused(result.status >= 400 ? result.status : 502, hostCode);
  }
  return Response.json(
    {
      ok: true,
      redirect_to: authorizationRedirect(redirect_uri, requestOrigin(req), {
        code,
        state: isStringValue(state) ? state : undefined,
      }),
      scopes: result.body.scopes,
      receipt_id: result.body.receipt_id,
    },
    { headers: NO_STORE },
  );
}
