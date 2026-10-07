import type { NextRequest } from "next/server";

import { normalizeCompanyIdParam, tokenRequestFromParams } from "@/app/lib/customer-agent-oauth";
import {
  customerAgentUpstream,
  NO_STORE,
  readParams,
  relayJson,
  upstreamUnavailable,
} from "@/app/lib/customer-agent-upstream";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/** OAuth token endpoint for public PKCE clients (no client authentication). */
export async function POST(req: NextRequest, context: { params: Promise<{ companyId: string }> }) {
  const companyId = normalizeCompanyIdParam((await context.params).companyId);
  if (!companyId) return Response.json({ error: "invalid_request" }, { status: 404, headers: NO_STORE });
  const params = await readParams(req);
  const parsed = params ? tokenRequestFromParams(params) : { ok: false as const, error: "invalid_request" };
  if (!parsed.ok) return Response.json({ error: parsed.error }, { status: 400, headers: NO_STORE });
  try {
    return await relayJson(await customerAgentUpstream(companyId, "oauth/token", { method: "POST", body: parsed.body }));
  } catch {
    return upstreamUnavailable();
  }
}
