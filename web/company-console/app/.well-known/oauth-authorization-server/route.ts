import type { NextRequest } from "next/server";

import { agentAppAuthorizationServerMetadata } from "@/app/lib/agent-app-oauth";
import { requestOrigin } from "@/app/lib/customer-agent-upstream";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/** RFC 8414 metadata for the Console issuer that signs in outside agents. */
export async function GET(req: NextRequest) {
  return Response.json(agentAppAuthorizationServerMetadata(requestOrigin(req)), {
    headers: { "cache-control": "public, max-age=300", "access-control-allow-origin": "*" },
  });
}
