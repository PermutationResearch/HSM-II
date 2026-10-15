import type { NextRequest } from "next/server";

import { inviteCookieName, isInviteCode, normalizeCompanyIdParam } from "@/app/lib/customer-agent-oauth";
import {
  customerAgentUpstream,
  NO_STORE,
  readParams,
  sameOrigin,
  upstreamUnavailable,
} from "@/app/lib/customer-agent-upstream";
import { isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * The customer's "Allow". The invite comes from the HttpOnly cookie set by the
 * invite link, or from a code the customer pasted on the consent page. The
 * host consumes the invite, records the consent, and returns the redirect.
 */
export async function POST(req: NextRequest, context: { params: Promise<{ companyId: string }> }) {
  const companyId = normalizeCompanyIdParam((await context.params).companyId);
  if (!companyId) return Response.json({ error: "not_found" }, { status: 404, headers: NO_STORE });
  if (!sameOrigin(req)) return Response.json({ error: "cross_origin" }, { status: 403, headers: NO_STORE });
  const params = await readParams(req);
  if (!params || params instanceof URLSearchParams) {
    return Response.json({ error: "invalid_request" }, { status: 400, headers: NO_STORE });
  }
  const cookieName = inviteCookieName(companyId);
  const inviteCode = isInviteCode(params.inviteCode) ? params.inviteCode : req.cookies.get(cookieName)?.value;
  if (!isInviteCode(inviteCode)) {
    return Response.json({ error: "invite_required" }, { status: 400, headers: NO_STORE });
  }
  const fields = ["clientId", "redirectUri", "codeChallenge", "codeChallengeMethod"] as const;
  if (fields.some((field) => !isStringValue(params[field]))) {
    return Response.json({ error: "invalid_request" }, { status: 400, headers: NO_STORE });
  }
  let upstream: Response;
  try {
    upstream = await customerAgentUpstream(companyId, "oauth/authorize", {
      method: "POST",
      body: {
        clientId: params.clientId,
        redirectUri: params.redirectUri,
        scope: isStringValue(params.scope) ? params.scope : undefined,
        state: isStringValue(params.state) ? params.state : undefined,
        codeChallenge: params.codeChallenge,
        codeChallengeMethod: params.codeChallengeMethod,
        inviteCode,
      },
    });
  } catch {
    return upstreamUnavailable();
  }
  const response = new Response(await upstream.text(), {
    status: upstream.status,
    headers: { "content-type": "application/json", ...NO_STORE },
  });
  if (upstream.ok) {
    response.headers.append("set-cookie", `${cookieName}=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax`);
  }
  return response;
}
