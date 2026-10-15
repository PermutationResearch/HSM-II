import type { NextRequest } from "next/server";

import { bearerToken, normalizeCompanyIdParam, wwwAuthenticate } from "@/app/lib/customer-agent-oauth";
import {
  customerAgentUpstream,
  NO_STORE,
  requestOrigin,
  upstreamUnavailable,
} from "@/app/lib/customer-agent-upstream";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/**
 * Protected resource: the consenting customer's own request status. The
 * agent's bearer token travels to the host in a dedicated header that only the
 * customer-agent routes read; it is never presented as a company principal.
 */
export async function GET(req: NextRequest, context: { params: Promise<{ companyId: string }> }) {
  const companyId = normalizeCompanyIdParam((await context.params).companyId);
  if (!companyId) return Response.json({ error: "not_found" }, { status: 404 });
  const origin = requestOrigin(req);
  const token = bearerToken(req.headers.get("authorization"));
  if (!token) {
    return Response.json(
      { error: "invalid_token", error_description: "A bearer token is required" },
      { status: 401, headers: { ...NO_STORE, "www-authenticate": wwwAuthenticate(origin, companyId) } },
    );
  }
  let upstream: Response;
  try {
    upstream = await customerAgentUpstream(companyId, "v1/requests", {
      method: "GET",
      agentToken: token,
    });
  } catch {
    return upstreamUnavailable();
  }
  const headers = new Headers({ "content-type": "application/json", ...NO_STORE });
  if (upstream.status === 401) headers.set("www-authenticate", wwwAuthenticate(origin, companyId, "invalid_token"));
  if (upstream.status === 403) headers.set("www-authenticate", wwwAuthenticate(origin, companyId, "insufficient_scope"));
  return new Response(await upstream.text(), { status: upstream.status, headers });
}
