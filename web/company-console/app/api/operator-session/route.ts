import type { NextRequest } from "next/server";
import { NextResponse } from "next/server";
import { unauthorizedResponse, verifyOperatorCandidate, verifyOperatorToken } from "@/app/lib/auth";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import { localDeviceLoginAvailable } from "@/app/lib/operator-session-policy";
import { OPERATOR_TICKET_TTL_MS, operatorSessionTickets } from "@/app/lib/operator-session-ticket";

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

function bearerCandidate(req: NextRequest): string {
  const header = req.headers.get("authorization") ?? "";
  return header.startsWith("Bearer ") ? header.slice("Bearer ".length) : "";
}

function signedInResponse(req: NextRequest, secret: string): NextResponse {
  const response = NextResponse.json({ ok: true, authenticated: true });
  response.cookies.set({
    name: COOKIE_NAME,
    value: secret,
    httpOnly: true,
    sameSite: "strict",
    secure: cookieSecure(req),
    path: "/",
    maxAge: MAX_AGE_SECONDS,
  });
  return response;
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
  if (body.mode === "ticket") {
    // The local launcher trades the secret for a one-time ticket. Only the
    // Authorization header counts: a browser session must not mint tickets.
    if (!verifyOperatorCandidate(bearerCandidate(req))) return unauthorizedResponse("json");
    return NextResponse.json(
      {
        ok: true,
        ticket: operatorSessionTickets.mint(),
        expires_in: OPERATOR_TICKET_TTL_MS / 1000,
      },
      { headers: { "Cache-Control": "no-store" } },
    );
  }
  if (isStringValue(body.ticket)) {
    const secret = (process.env.OPERATOR_SECRET ?? "").trim();
    if (!secret || !operatorSessionTickets.redeem(body.ticket)) return unauthorizedResponse("json");
    return signedInResponse(req, secret);
  }
  const candidate = isStringValue(body.token) ? body.token : "";
  if (!verifyOperatorCandidate(candidate)) return unauthorizedResponse("json");
  return signedInResponse(req, candidate.trim());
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
