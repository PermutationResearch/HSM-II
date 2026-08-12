import { NextRequest, NextResponse } from "next/server";

import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { parseRefinementRequest } from "@/app/lib/agent-chat-refinement.mjs";
import { refineAgentChatPrompt } from "@/app/lib/agent-chat-refinement-server";
import { withCompanyOsPrincipal } from "@/app/lib/company-os-server-auth";
import { rateLimitFromRequest } from "@/app/lib/strict-security";

export const maxDuration = 60;

const MAX_REQUEST_BYTES = 24 * 1024;
const PRINCIPAL_COOKIE = "hsm_principal_token";
const PRINCIPAL_COMPANY_COOKIE = "hsm_principal_company_id";

export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse();

  const contentLength = Number.parseInt(req.headers.get("content-length") ?? "0", 10);
  if (Number.isFinite(contentLength) && contentLength > MAX_REQUEST_BYTES) {
    return NextResponse.json({ error: "refinement request is too large" }, { status: 413 });
  }

  const rateLimit = await rateLimitFromRequest(req, "agent-chat-refine");
  if (!rateLimit.ok) {
    return NextResponse.json({ error: "Rate limit exceeded" }, { status: 429 });
  }

  const parsed = parseRefinementRequest(await req.json().catch(() => null));
  if (!parsed.ok || !parsed.value) {
    return NextResponse.json({ error: parsed.error }, { status: 400 });
  }
  const input = parsed.value;

  try {
    const result = await withCompanyOsPrincipal(
      req.cookies.get(PRINCIPAL_COOKIE)?.value,
      () => refineAgentChatPrompt(input),
      req.cookies.get(PRINCIPAL_COMPANY_COOKIE)?.value,
    );
    return NextResponse.json({
      original: input.message,
      refined: result.refined,
      model: result.model,
      sent: false,
    });
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    console.warn("[agent-chat-refine]", message);
    return NextResponse.json({ error: message }, { status: 502 });
  }
}
