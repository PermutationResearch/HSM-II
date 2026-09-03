import { NextRequest, NextResponse } from "next/server";
import {
  investorDemoFetch,
  readInvestorDemoJson,
} from "@/app/lib/investor-demo-server";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const COOKIE_NAME = "company_os_demo_session";
const MAX_SESSION_AGE_SECONDS = 24 * 60 * 60;

function sameOrigin(req: NextRequest): boolean {
  const origin = req.headers.get("origin");
  if (!origin) return true;
  try {
    const requestHost = (
      req.headers.get("x-forwarded-host") ??
      req.headers.get("host") ??
      ""
    )
      .split(",", 1)[0]
      .trim();
    const forwardedProtocol = (req.headers.get("x-forwarded-proto") ?? "")
      .split(",", 1)[0]
      .trim();
    const requestProtocol = forwardedProtocol
      ? forwardedProtocol + ":"
      : req.nextUrl.protocol;
    const parsed = new URL(origin);
    return parsed.host === requestHost && parsed.protocol === requestProtocol;
  } catch {
    return false;
  }
}

function secureCookie(req: NextRequest): boolean {
  return req.nextUrl.protocol === "https:" || process.env.HSM_OPERATOR_COOKIE_SECURE === "1";
}

export async function POST(req: NextRequest) {
  if (!sameOrigin(req)) {
    return NextResponse.json(
      { error: "Cross-origin investor demo redemption refused" },
      { status: 403 },
    );
  }
  const raw: unknown = await req.json().catch(() => null);
  const body = isRecordValue(raw) ? raw : {};
  const code = isStringValue(body.code) ? body.code.trim() : "";
  if (!code || code.length > 128) {
    return NextResponse.json(
      { error: "Enter a valid investor demo invite" },
      { status: 400 },
    );
  }

  try {
    const upstream = await investorDemoFetch(
      "/api/investor-demo/redeem",
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ code }),
      },
    );
    const payload = await readInvestorDemoJson(upstream);
    if (!upstream.ok) {
      return NextResponse.json(payload, { status: upstream.status });
    }
    const sessionToken = isStringValue(payload.sessionToken)
      ? payload.sessionToken.trim()
      : "";
    const session = isRecordValue(payload.session) ? payload.session : null;
    const expiresAt = session && isStringValue(session.expiresAt)
      ? Date.parse(session.expiresAt)
      : Number.NaN;
    if (
      !sessionToken ||
      !session ||
      !Number.isFinite(expiresAt) ||
      expiresAt <= Date.now()
    ) {
      return NextResponse.json(
        { error: "Company OS returned an invalid demo session" },
        { status: 502 },
      );
    }
    const maxAge = Math.max(
      1,
      Math.min(
        MAX_SESSION_AGE_SECONDS,
        Math.floor((expiresAt - Date.now()) / 1000),
      ),
    );
    const response = NextResponse.json({ ok: true, session });
    response.cookies.set({
      name: COOKIE_NAME,
      value: sessionToken,
      httpOnly: true,
      sameSite: "strict",
      secure: secureCookie(req),
      path: "/",
      maxAge,
    });
    return response;
  } catch (error) {
    return NextResponse.json(
      {
        error:
          error instanceof Error
            ? error.message
            : "Investor demo is temporarily unavailable",
      },
      { status: 503 },
    );
  }
}

export async function GET() {
  return NextResponse.json(
    { error: "Use POST to redeem an investor demo invite" },
    { status: 405 },
  );
}
