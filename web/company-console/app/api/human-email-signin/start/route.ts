import type { NextRequest } from "next/server";
import { NextResponse } from "next/server";
import {
  EMAIL_INTENT_COOKIE, emailHostPost, encodeIntent, errorResponse,
  expiresInSeconds, parseStartResponse, sameOrigin, secureCookie,
} from "@/app/lib/human-email-signin";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function POST(req: NextRequest) {
  if (!sameOrigin(req)) return NextResponse.json({ error: "cross_origin_refused" }, { status: 403, headers: { "cache-control": "no-store" } });
  const raw: unknown = await req.json().catch(() => null);
  const email = isRecordValue(raw) && isStringValue(raw.email) ? raw.email.trim().toLowerCase() : "";
  if (email.length > 254 || !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email)) {
    return NextResponse.json({ error: "invalid_email" }, { status: 400, headers: { "cache-control": "no-store" } });
  }
  try {
    const intent = parseStartResponse(await emailHostPost("start", { email }));
    const response = NextResponse.json(
      { ok: true, expires_at: intent.expiresAt },
      { headers: { "cache-control": "no-store" } },
    );
    response.cookies.set({
      name: EMAIL_INTENT_COOKIE,
      value: encodeIntent(intent),
      httpOnly: true,
      sameSite: "strict",
      secure: secureCookie(req),
      path: "/api/human-email-signin",
      maxAge: expiresInSeconds(intent.expiresAt, 10 * 60),
    });
    return response;
  } catch (error) {
    return errorResponse(error);
  }
}
