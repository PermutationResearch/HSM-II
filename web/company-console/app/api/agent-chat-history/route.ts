import { NextRequest, NextResponse } from "next/server";

import { unauthorizedResponse, verifyOperatorToken } from "@/app/lib/auth";
import {
  companyOsServerFetch,
  resolveCorrelationId,
  withCompanyOsCorrelation,
  withCompanyOsPrincipal,
} from "@/app/lib/company-os-server-auth";
import {
  CHAT_RATE_LIMITED_CODE,
  bindChatPrincipal,
  chatRateLimitFromRequest,
  chatRateLimitedMessage,
} from "@/app/lib/strict-security";
import { resolveCompanyPrincipalSession } from "@/app/lib/human-session";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? process.env.HSM_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");

/** GET /api/agent-chat-history?companyId=...&companionAgentId=... */
export async function GET(request: NextRequest): Promise<Response> {
  if (!verifyOperatorToken(request)) return unauthorizedResponse("json");

  const principalSession = await resolveCompanyPrincipalSession(request);
  const limit = await chatRateLimitFromRequest(request, "agent-chat-history", principalSession);
  if (!limit.ok) {
    const retryAfterMs = limit.retryAfterMs ?? 0;
    return NextResponse.json(
      {
        error: chatRateLimitedMessage(retryAfterMs),
        code: CHAT_RATE_LIMITED_CODE,
        retry_after_ms: retryAfterMs,
      },
      { status: 429, headers: { "Retry-After": String(Math.ceil(retryAfterMs / 1000)) } },
    );
  }

  const companyId = (request.nextUrl.searchParams.get("companyId") ?? "").trim();
  const companionAgentId = (request.nextUrl.searchParams.get("companionAgentId") ?? "").trim();
  if (!companyId || !companionAgentId) {
    return NextResponse.json({ error: "companyId and companionAgentId are required" }, { status: 400 });
  }

  // Optional drill-down: expand one summary node back toward its source turns
  // (Rust `chat_history::zoom_summary_tx`, operation "expand"). A load is the
  // default; expand is only honored when all three fields are present and valid.
  const threadId = (request.nextUrl.searchParams.get("threadId") ?? "").trim();
  const startTurnSeqRaw = (request.nextUrl.searchParams.get("startTurnSeq") ?? "").trim();
  const endTurnSeqRaw = (request.nextUrl.searchParams.get("endTurnSeq") ?? "").trim();
  const wantsExpand = threadId !== "" || startTurnSeqRaw !== "" || endTurnSeqRaw !== "";
  const startTurnSeq = startTurnSeqRaw === "" ? Number.NaN : Number(startTurnSeqRaw);
  const endTurnSeq = endTurnSeqRaw === "" ? Number.NaN : Number(endTurnSeqRaw);
  if (
    wantsExpand &&
    (!threadId ||
      !Number.isSafeInteger(startTurnSeq) ||
      !Number.isSafeInteger(endTurnSeq) ||
      startTurnSeq < 1 ||
      endTurnSeq < startTurnSeq)
  ) {
    return NextResponse.json(
      { error: "expand requires threadId plus integer startTurnSeq and endTurnSeq (1 <= start <= end)" },
      { status: 400 },
    );
  }
  const operation = wantsExpand
    ? {
        operation: "expand",
        companion_agent_id: companionAgentId,
        thread_id: threadId,
        start_turn_seq: startTurnSeq,
        end_turn_seq: endTurnSeq,
      }
    : { operation: "load", companion_agent_id: companionAgentId };
  const binding = bindChatPrincipal(principalSession, companyId);
  if (!binding.ok) {
    return NextResponse.json(
      { error: binding.message, code: binding.code },
      { status: binding.status },
    );
  }

  const correlationId = resolveCorrelationId(request.headers.get("x-correlation-id"));
  return withCompanyOsCorrelation(correlationId, () =>
    withCompanyOsPrincipal(binding.session.token, async () => {
      const upstream = await companyOsServerFetch(
        `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/companion-history`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(operation),
        },
      );
      const payload = await upstream.json().catch(() => ({ error: "Company OS returned an invalid history response" }));
      return NextResponse.json(payload, {
        status: upstream.status,
        headers: { "Cache-Control": "no-store", "X-Correlation-Id": correlationId },
      });
    }, binding.session.companyId),
  );
}
