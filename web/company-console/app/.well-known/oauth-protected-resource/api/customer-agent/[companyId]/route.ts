import type { NextRequest } from "next/server";

import { normalizeCompanyIdParam, protectedResourceMetadata } from "@/app/lib/customer-agent-oauth";
import { requestOrigin } from "@/app/lib/customer-agent-upstream";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

/** RFC 9728 metadata for one company's customer-agent resource. */
export async function GET(req: NextRequest, context: { params: Promise<{ companyId: string }> }) {
  const companyId = normalizeCompanyIdParam((await context.params).companyId);
  if (!companyId) return Response.json({ error: "not_found" }, { status: 404 });
  return Response.json(protectedResourceMetadata(requestOrigin(req), companyId), {
    headers: { "cache-control": "public, max-age=300", "access-control-allow-origin": "*" },
  });
}
