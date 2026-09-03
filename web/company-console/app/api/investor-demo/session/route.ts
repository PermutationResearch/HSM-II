import { NextRequest, NextResponse } from "next/server";
import {
  investorDemoFetch,
  readInvestorDemoJson,
} from "@/app/lib/investor-demo-server";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const COOKIE_NAME = "company_os_demo_session";

function clearDemoCookie(response: NextResponse): void {
  response.cookies.set({
    name: COOKIE_NAME,
    value: "",
    path: "/",
    maxAge: 0,
  });
}

export async function GET(req: NextRequest) {
  const token = req.cookies.get(COOKIE_NAME)?.value?.trim() ?? "";
  if (!token) {
    return NextResponse.json(
      { error: "Demo session is not active", code: "demo_session_inactive" },
      { status: 401 },
    );
  }
  try {
    const upstream = await investorDemoFetch(
      "/api/investor-demo/session",
      { method: "GET" },
      { sessionToken: token },
    );
    const payload = await readInvestorDemoJson(upstream);
    const response = NextResponse.json(payload, { status: upstream.status });
    if (!upstream.ok) clearDemoCookie(response);
    return response;
  } catch {
    return NextResponse.json(
      { error: "Investor demo is temporarily unavailable" },
      { status: 503 },
    );
  }
}
