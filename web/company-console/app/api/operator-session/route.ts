import type { NextRequest } from "next/server";
import { NextResponse } from "next/server";
import { unauthorizedResponse, verifyOperatorCandidate, verifyOperatorToken } from "@/app/lib/auth";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import { localDeviceLoginAvailable } from "@/app/lib/operator-session-policy";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const COOKIE_NAME = "op_token";
const MAX_AGE_SECONDS = 12 * 60 * 60;

function cookieSecure(req: NextRequest): boolean {
  return req.nextUrl.protocol === "https:" || process.env.HSM_OPERATOR_COOKIE_SECURE === "1";
}

function sameOrigin(req: NextRequest): boolean {
  const origin = req.headers.get("origin");
  if (!origin) return true;
  const requestHost = (req.headers.get("x-forwarded-host") ?? req.headers.get("host") ?? "")
    .split(",", 1)[0]
    .trim();
  const forwardedProtocol = (req.headers.get("x-forwarded-proto") ?? "").split(",", 1)[0].trim();
  const requestProtocol = forwardedProtocol ? `${forwardedProtocol}:` : req.nextUrl.protocol;
  try {
    const parsedOrigin = new URL(origin);
    return parsedOrigin.host === requestHost && parsedOrigin.protocol === requestProtocol;
  } catch {
    return false;
  }
}

export async function GET(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  return NextResponse.json({ ok: true, authenticated: true });
}

export async function POST(req: NextRequest) {
  if (!sameOrigin(req)) {
    return NextResponse.json({ error: "Cross-origin operator sign-in refused" }, { status: 403 });
  }
  const raw = await req.json().catch(() => null);
  const body = isRecordValue(raw) ? raw : {};
  if (body.mode === "local_device") {
    if (!localDeviceLoginAvailable(process.env)) return unauthorizedResponse("json");
    return NextResponse.json({ ok: true, authenticated: true });
  }
  const candidate = isStringValue(body.token) ? body.token : "";
  if (!verifyOperatorCandidate(candidate)) return unauthorizedResponse("json");

  const response = NextResponse.json({ ok: true, authenticated: true });
  response.cookies.set({
    name: COOKIE_NAME,
    value: candidate.trim(),
    httpOnly: true,
    sameSite: "strict",
    secure: cookieSecure(req),
    path: "/",
    maxAge: MAX_AGE_SECONDS,
  });
  return response;
}

export async function DELETE(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  const response = NextResponse.json({ ok: true, authenticated: false });
  response.cookies.set({
    name: COOKIE_NAME,
    value: "",
    httpOnly: true,
    sameSite: "strict",
    secure: cookieSecure(req),
    path: "/",
    maxAge: 0,
  });
  return response;
}
