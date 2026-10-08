import { NextRequest, NextResponse } from "next/server";

import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { parseRefinementRequest } from "@/app/lib/agent-chat-refinement.mjs";
import { refineAgentChatPrompt } from "@/app/lib/agent-chat-refinement-server";
import { withCompanyOsPrincipal } from "@/app/lib/company-os-server-auth";
import { resolveCompanyPrincipalSession } from "@/app/lib/human-session";
import { declaredBodyTooLarge, readBoundedUtf8Body } from "@/app/lib/integration-import";
import { rateLimitFromRequest } from "@/app/lib/strict-security";

export const maxDuration = 60;

const MAX_REQUEST_BYTES = 24 * 1024;
export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse();

  if (declaredBodyTooLarge(req.headers, MAX_REQUEST_BYTES)) {
    return NextResponse.json({ error: "refinement request is too large" }, { status: 413 });
  }

  const rateLimit = await rateLimitFromRequest(req, "agent-chat-refine");
  if (!rateLimit.ok) {
    return NextResponse.json({ error: "Rate limit exceeded" }, { status: 429 });
  }

  const body = await readBoundedUtf8Body(req.body, MAX_REQUEST_BYTES);
  if (!body.ok) {
    return NextResponse.json({ error: "refinement request is too large" }, { status: 413 });
  }
  const payload = (() => {
    try { return JSON.parse(body.text); } catch { return null; }
  })();
  const parsed = parseRefinementRequest(payload);
  if (!parsed.ok || !parsed.value) {
    return NextResponse.json({ error: parsed.error }, { status: 400 });
  }
  const input = parsed.value;

  try {
    const session = await resolveCompanyPrincipalSession(req);
    const result = await withCompanyOsPrincipal(
      session?.token,
      () => refineAgentChatPrompt(input),
      session?.companyId,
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
