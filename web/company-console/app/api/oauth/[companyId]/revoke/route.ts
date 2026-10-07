import type { NextRequest } from "next/server";

import { normalizeCompanyIdParam, revokeRequestFromParams } from "@/app/lib/customer-agent-oauth";
import { customerAgentUpstream, NO_STORE, readParams, upstreamUnavailable } from "@/app/lib/customer-agent-upstream";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/** RFC 7009 revocation. Answers 200 for unknown tokens too. */
export async function POST(req: NextRequest, context: { params: Promise<{ companyId: string }> }) {
  const companyId = normalizeCompanyIdParam((await context.params).companyId);
  if (!companyId) return Response.json({ error: "invalid_request" }, { status: 404, headers: NO_STORE });
  const params = await readParams(req);
  const body = params ? revokeRequestFromParams(params) : null;
  if (!body) return Response.json({ error: "invalid_request" }, { status: 400, headers: NO_STORE });
  try {
    const upstream = await customerAgentUpstream(companyId, "oauth/revoke", { method: "POST", body });
    if (!upstream.ok) return upstreamUnavailable();
    return new Response(null, { status: 200, headers: NO_STORE });
  } catch {
    return upstreamUnavailable();
  }
}
