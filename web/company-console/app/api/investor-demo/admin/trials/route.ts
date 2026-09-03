import { NextRequest, NextResponse } from "next/server";
import { unauthorizedResponse, verifyOperatorToken } from "@/app/lib/auth";
import {
  investorDemoFetch,
  readInvestorDemoJson,
} from "@/app/lib/investor-demo-server";
import { isRecordValue, isNumberValue, isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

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

export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  if (!sameOrigin(req)) {
    return NextResponse.json(
      { error: "Cross-origin investor demo administration refused" },
      { status: 403 },
    );
  }
  const raw: unknown = await req.json().catch(() => null);
  const body = isRecordValue(raw) ? raw : {};
  const outbound: Record<string, string | number> = {};
  if (isStringValue(body.label) && body.label.trim()) {
    outbound.label = body.label.trim();
  }
  if (isNumberValue(body.expiresHours) && Number.isInteger(body.expiresHours)) {
    outbound.expiresHours = body.expiresHours;
  }
  if (isNumberValue(body.maxActions) && Number.isInteger(body.maxActions)) {
    outbound.maxActions = body.maxActions;
  }
  try {
    const upstream = await investorDemoFetch(
      "/api/investor-demo/trials",
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(outbound),
      },
      {
        adminToken: (
          process.env.HSM_COMPANY_OS_DEMO_ADMIN_TOKEN ?? ""
        ).trim(),
      },
    );
    const payload = await readInvestorDemoJson(upstream);
    return NextResponse.json(payload, { status: upstream.status });
  } catch (error) {
    return NextResponse.json(
      {
        error:
          error instanceof Error
            ? error.message
            : "Investor demo administration is temporarily unavailable",
      },
      { status: 503 },
    );
  }
}
