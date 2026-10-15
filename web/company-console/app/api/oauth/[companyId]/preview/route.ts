import type { NextRequest } from "next/server";

import { normalizeCompanyIdParam } from "@/app/lib/customer-agent-oauth";
import {
  customerAgentUpstream,
  NO_STORE,
  readParams,
  relayJson,
  sameOrigin,
  upstreamUnavailable,
} from "@/app/lib/customer-agent-upstream";
import { isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/** Consent page: confirm the client and its exact redirect URI before showing anything. */
export async function POST(req: NextRequest, context: { params: Promise<{ companyId: string }> }) {
  const companyId = normalizeCompanyIdParam((await context.params).companyId);
  if (!companyId) return Response.json({ error: "not_found" }, { status: 404, headers: NO_STORE });
  if (!sameOrigin(req)) return Response.json({ error: "cross_origin" }, { status: 403, headers: NO_STORE });
  const params = await readParams(req);
  if (!params || params instanceof URLSearchParams) {
    return Response.json({ error: "invalid_request" }, { status: 400, headers: NO_STORE });
  }
  const { clientId, redirectUri, scope } = params;
  if (!isStringValue(clientId) || !isStringValue(redirectUri)) {
    return Response.json({ error: "invalid_request" }, { status: 400, headers: NO_STORE });
  }
  try {
    return await relayJson(
      await customerAgentUpstream(companyId, "oauth/client-preview", {
        method: "POST",
        body: { clientId, redirectUri, scope: isStringValue(scope) ? scope : undefined },
      }),
    );
  } catch {
    return upstreamUnavailable();
  }
}
