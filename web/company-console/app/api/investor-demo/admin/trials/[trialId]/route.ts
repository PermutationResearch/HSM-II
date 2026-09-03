import { NextRequest, NextResponse } from "next/server";
import { unauthorizedResponse, verifyOperatorToken } from "@/app/lib/auth";
import {
  investorDemoFetch,
  readInvestorDemoJson,
} from "@/app/lib/investor-demo-server";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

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

async function trialId(
  context: { params: Promise<{ trialId: string }> },
): Promise<string> {
  const params = await context.params;
  return params.trialId;
}

function adminToken(): string {
  return (process.env.HSM_COMPANY_OS_DEMO_ADMIN_TOKEN ?? "").trim();
}

export async function GET(
  req: NextRequest,
  context: { params: Promise<{ trialId: string }> },
) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  const id = await trialId(context);
  if (!UUID.test(id)) {
    return NextResponse.json({ error: "Invalid investor demo trial id" }, { status: 400 });
  }
  try {
    const upstream = await investorDemoFetch(
      "/api/investor-demo/trials/" + id,
      { method: "GET" },
      { adminToken: adminToken() },
    );
    const payload = await readInvestorDemoJson(upstream);
    return NextResponse.json(payload, { status: upstream.status });
  } catch {
    return NextResponse.json(
      { error: "Investor demo administration is temporarily unavailable" },
      { status: 503 },
    );
  }
}

export async function POST(
  req: NextRequest,
  context: { params: Promise<{ trialId: string }> },
) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  if (!sameOrigin(req)) {
    return NextResponse.json(
      { error: "Cross-origin investor demo administration refused" },
      { status: 403 },
    );
  }
  const id = await trialId(context);
  if (!UUID.test(id)) {
    return NextResponse.json({ error: "Invalid investor demo trial id" }, { status: 400 });
  }
  try {
    const upstream = await investorDemoFetch(
      "/api/investor-demo/trials/" + id + "/revoke",
      { method: "POST" },
      { adminToken: adminToken() },
    );
    const payload = await readInvestorDemoJson(upstream);
    return NextResponse.json(payload, { status: upstream.status });
  } catch {
    return NextResponse.json(
      { error: "Investor demo administration is temporarily unavailable" },
      { status: 503 },
    );
  }
}
