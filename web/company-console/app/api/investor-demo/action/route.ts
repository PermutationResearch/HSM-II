import { NextRequest, NextResponse } from "next/server";
import {
  investorDemoFetch,
  readInvestorDemoJson,
} from "@/app/lib/investor-demo-server";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const COOKIE_NAME = "company_os_demo_session";
const WORKFLOW_IDS = new Set([
  "prepare_document",
  "prepare_invoice",
  "route_maintenance_request",
  "summarize_meeting",
]);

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

function clearDemoCookie(response: NextResponse): void {
  response.cookies.set({
    name: COOKIE_NAME,
    value: "",
    path: "/",
    maxAge: 0,
  });
}

export async function POST(req: NextRequest) {
  if (!sameOrigin(req)) {
    return NextResponse.json(
      { error: "Cross-origin investor demo action refused" },
      { status: 403 },
    );
  }
  const token = req.cookies.get(COOKIE_NAME)?.value?.trim() ?? "";
  if (!token) {
    return NextResponse.json(
      { error: "Demo session is not active", code: "demo_session_inactive" },
      { status: 401 },
    );
  }
  const raw: unknown = await req.json().catch(() => null);
  const body = isRecordValue(raw) ? raw : {};
  const workflowId = isStringValue(body.workflowId)
    ? body.workflowId.trim()
    : "";
  if (!WORKFLOW_IDS.has(workflowId)) {
    return NextResponse.json(
      { error: "That workflow is not available in the investor sandbox" },
      { status: 400 },
    );
  }

  try {
    const upstream = await investorDemoFetch(
      "/api/investor-demo/session/action",
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ workflowId }),
      },
      { sessionToken: token },
    );
    const payload = await readInvestorDemoJson(upstream);
    const response = NextResponse.json(payload, { status: upstream.status });
    if (upstream.status === 401) clearDemoCookie(response);
    return response;
  } catch {
    return NextResponse.json(
      { error: "Investor demo is temporarily unavailable" },
      { status: 503 },
    );
  }
}
