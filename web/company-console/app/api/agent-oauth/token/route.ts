import type { NextRequest } from "next/server";

import { agentAppTokenBody } from "@/app/lib/agent-app-oauth";
import { agentAppUpstream } from "@/app/lib/agent-app-upstream";
import { NO_STORE, readParams, relayJson, upstreamUnavailable } from "@/app/lib/customer-agent-upstream";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/** OAuth token endpoint for outside agents (public PKCE clients, no client secret). */
export async function POST(req: NextRequest) {
  const params = await readParams(req);
  const parsed = params ? agentAppTokenBody(params) : { ok: false as const, error: "invalid_request" };
  if (!parsed.ok) return Response.json({ error: parsed.error }, { status: 400, headers: NO_STORE });
  try {
    return await relayJson(await agentAppUpstream("token", parsed.body));
  } catch {
    return upstreamUnavailable();
  }
}
