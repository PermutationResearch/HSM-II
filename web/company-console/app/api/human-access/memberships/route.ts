import type { NextRequest } from "next/server";
import { unauthorizedResponse } from "@/app/lib/auth";
import { membershipProjection } from "@/app/lib/company-access-broker";
import { hasHumanOrOperatorSession, requireHumanDeviceSession } from "@/app/lib/human-session";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function GET(req: NextRequest) {
  if (!await hasHumanOrOperatorSession(req)) return unauthorizedResponse("json");
  try {
    const identity = await requireHumanDeviceSession(req);
    const projection = await membershipProjection(identity);
    return Response.json(projection, { headers: { "Cache-Control": "no-store" } });
  } catch (error) {
    return Response.json(
      { error: error instanceof Error ? error.message : "Company memberships are unavailable" },
      { status: 401 },
    );
  }
}
