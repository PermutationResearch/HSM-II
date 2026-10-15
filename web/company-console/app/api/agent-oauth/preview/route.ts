import type { NextRequest } from "next/server";

import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { isClientIdUrl, isHttpsOrLoopback } from "@/app/lib/agent-app-oauth";
import { agentAppUpstream } from "@/app/lib/agent-app-upstream";
import { NO_STORE, readParams, relayJson, sameOrigin, upstreamUnavailable } from "@/app/lib/customer-agent-upstream";
import { isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/** Consent preview: the client's own name and redirect, checked by the host against its metadata document. */
export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  if (!sameOrigin(req)) return Response.json({ error: "cross_origin" }, { status: 403, headers: NO_STORE });
  const params = await readParams(req);
  const clientId = params && !(params instanceof URLSearchParams) ? params.client_id : undefined;
  const redirectUri = params && !(params instanceof URLSearchParams) ? params.redirect_uri : undefined;
  if (!isStringValue(clientId) || !isClientIdUrl(clientId) || !isStringValue(redirectUri) || !isHttpsOrLoopback(redirectUri)) {
    return Response.json({ error: "invalid_request" }, { status: 400, headers: NO_STORE });
  }
  try {
    return await relayJson(await agentAppUpstream("client-metadata", { client_id: clientId, redirect_uri: redirectUri }));
  } catch {
    return upstreamUnavailable();
  }
}
