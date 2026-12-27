/**
 * POST /api/agent-chat-reply
 *
 * JSON adapter for the shared AgentChat turn engine. Authentication, request
 * limits, and tenant-principal binding are transport concerns; all turn
 * routing, authority, execution, and terminal semantics live in the engine.
 */
import { NextRequest, NextResponse } from "next/server";

import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import {
  resolveCorrelationId,
  withCompanyOsCorrelation,
  withCompanyOsPrincipal,
} from "@/app/lib/company-os-server-auth";
import { claimTurn, explicitIdempotencyKey } from "@/app/lib/agent-chat-turn-idempotency";
import { resolveCompanyTaskSession, type CompanyPrincipalSession } from "@/app/lib/human-session";
import { parsePowerModeCookieHeader } from "@/app/lib/power-mode-server";
import {
  CHAT_RATE_LIMITED_CODE,
  bindChatPrincipal,
  chatRateLimitFromRequest,
  chatRateLimitedMessage,
} from "@/app/lib/strict-security";
import { agentChatTurnJsonResult, runAgentChatTurn } from "@/app/lib/agent-chat-turn-engine";
import {
  AgentChatRequestBodyTooLargeError,
  parseAgentChatTurnRequest,
  readAgentChatRequestBody,
} from "@/app/lib/agent-chat-turn-request";

/** Allow long worker turns (skill dispatch + execute-worker telemetry). */
export const maxDuration = 360;

/**
 * Transport order: operator token → rate limit → body parse → principal
 * binding → turn. The limiter is always on (per principal when a session
 * resolved) and the binding check runs before any upstream call so a missing
 * or mismatched session can never run a turn under host authority.
 */
async function handlePost(
  req: NextRequest,
  session: CompanyPrincipalSession | null,
): Promise<NextResponse> {
  const limit = await chatRateLimitFromRequest(req, "agent-chat-reply", session);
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

  let body;
  try {
    body = await readAgentChatRequestBody(req);
  } catch (error) {
    if (error instanceof AgentChatRequestBodyTooLargeError) {
      return NextResponse.json({ error: error.message, code: error.code }, { status: 413 });
    }
    body = null;
  }
  if (!body) {
    return NextResponse.json({ error: "companyId, taskId, and persona required" }, { status: 400 });
  }

  const parsed = parseAgentChatTurnRequest(body);
  if (!parsed.ok) {
    return NextResponse.json(
      { error: parsed.message, code: parsed.code },
      { status: parsed.status },
    );
  }

  const binding = bindChatPrincipal(session, parsed.request.companyId);
  if (!binding.ok) {
    return NextResponse.json(
      { error: binding.message, code: binding.code },
      { status: binding.status },
    );
  }

  // Replay protection: an explicit Idempotency-Key, or a key derived from the
  // bound principal and the message, refuses a second billed turn.
  const claim = await claimTurn({
    explicitKey: explicitIdempotencyKey(
      req.headers.get("idempotency-key"),
      parsed.request.idempotencyKey,
    ),
    identity: {
      principal: binding.session.principal || binding.session.token,
      companyId: binding.session.companyId,
      taskId: parsed.request.taskId,
      persona: parsed.request.persona,
      lastOperatorText:
        [...parsed.request.notes].reverse().find((note) => note.actor === "operator")?.text ?? "",
    },
  });
  if (claim.duplicate) {
    return NextResponse.json(
      {
        error: "This message is already being processed.",
        code: "chat_turn_duplicate",
        idempotency: claim.source,
      },
      { status: 409 },
    );
  }

  const correlationId = resolveCorrelationId(req.headers.get("x-correlation-id"));
  const result = await withCompanyOsCorrelation(correlationId, () =>
    withCompanyOsPrincipal(
      binding.session.token,
      () =>
        runAgentChatTurn(
          {
            ...parsed.request,
            cookieHeader: req.headers.get("cookie"),
            powerMode: parsePowerModeCookieHeader(req.headers.get("cookie")),
            signal: req.signal,
          },
          async () => {},
        ),
      binding.session.companyId,
      binding.session.principal,
      binding.session.refreshTask,
    ),
  );
  const response = agentChatTurnJsonResult(result);
  return NextResponse.json(response.body, {
    status: response.status,
    headers: { "X-Correlation-Id": correlationId },
  });
}

export async function POST(req: NextRequest): Promise<Response> {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  const session = await resolveCompanyTaskSession(req);
  return handlePost(req, session);
}
