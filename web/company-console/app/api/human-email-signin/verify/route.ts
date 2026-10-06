import type { NextRequest } from "next/server";
import { NextResponse } from "next/server";
import { emailHostPost, errorResponse, isSecret, sameOrigin } from "@/app/lib/human-email-signin";
import { isRecordValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function POST(req: NextRequest) {
  if (!sameOrigin(req)) return NextResponse.json({ error: "cross_origin_refused" }, { status: 403, headers: { "cache-control": "no-store" } });
  const raw: unknown = await req.json().catch(() => null);
  const token = isRecordValue(raw) ? raw.token : null;
  if (!isSecret(token)) return NextResponse.json({ error: "invalid_token" }, { status: 400, headers: { "cache-control": "no-store" } });
  try {
    const result = await emailHostPost("verify", { token });
    if (result.ok !== true) return NextResponse.json({ error: "sign_in_refused" }, { status: 400, headers: { "cache-control": "no-store" } });
    return NextResponse.json({ ok: true }, { headers: { "cache-control": "no-store" } });
  } catch (error) {
    return errorResponse(error);
  }
}
