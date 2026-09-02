import type { NextRequest } from "next/server";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { membershipProjection, requireDeviceIdentity } from "@/app/lib/company-access-broker";
import { HUMAN_DEVICE_COOKIE } from "@/app/lib/human-session";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function GET(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  try {
    const identity = await requireDeviceIdentity(req.cookies.get(HUMAN_DEVICE_COOKIE)?.value ?? null);
    const projection = await membershipProjection(identity);
    return Response.json(projection, { headers: { "Cache-Control": "no-store" } });
  } catch (error) {
    return Response.json(
      { error: error instanceof Error ? error.message : "Company memberships are unavailable" },
      { status: 401 },
    );
  }
}
