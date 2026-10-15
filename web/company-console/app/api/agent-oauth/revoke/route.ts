import type { NextRequest } from "next/server";

import { agentAppRevokeBody } from "@/app/lib/agent-app-oauth";
import { agentAppUpstream } from "@/app/lib/agent-app-upstream";
import { NO_STORE, readParams, upstreamUnavailable } from "@/app/lib/customer-agent-upstream";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/** RFC 7009 revocation: 200 whether or not the token was valid. */
export async function POST(req: NextRequest) {
  const params = await readParams(req);
  const body = params ? agentAppRevokeBody(params) : null;
  if (!body) return Response.json({ error: "invalid_request" }, { status: 400, headers: NO_STORE });
  try {
    const upstream = await agentAppUpstream("revoke", body);
    if (!upstream.ok) return upstreamUnavailable();
    return Response.json({}, { headers: NO_STORE });
  } catch {
    return upstreamUnavailable();
  }
}
