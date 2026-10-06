import type { NextRequest } from "next/server";
import { NextResponse } from "next/server";
import {
  decodeIntent, EMAIL_INTENT_COOKIE, emailHostPost, errorResponse,
  parseStatusResponse, sameOrigin,
} from "@/app/lib/human-email-signin";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function POST(req: NextRequest) {
  if (!sameOrigin(req)) return NextResponse.json({ error: "cross_origin_refused" }, { status: 403, headers: { "cache-control": "no-store" } });
  const intent = decodeIntent(req.cookies.get(EMAIL_INTENT_COOKIE)?.value);
  if (!intent) return NextResponse.json({ state: "expired" }, { headers: { "cache-control": "no-store" } });
  try {
    const state = parseStatusResponse(await emailHostPost("status", {
      request_id: intent.requestId,
      client_secret: intent.clientSecret,
    }));
    return NextResponse.json({ state }, { headers: { "cache-control": "no-store" } });
  } catch (error) {
    return errorResponse(error);
  }
}
