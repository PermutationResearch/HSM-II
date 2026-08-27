/**
 * POST /api/agent-chat-reply
 *
 * JSON adapter for the shared AgentChat turn engine. Authentication, request
 * limits, and tenant-principal binding are transport concerns; all turn
 * routing, authority, execution, and terminal semantics live in the engine.
 */
import { NextRequest, NextResponse } from "next/server";

import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { withCompanyOsPrincipal } from "@/app/lib/company-os-server-auth";
import { parsePowerModeCookieHeader } from "@/app/lib/power-mode-server";
import { asObject } from "@/app/lib/runtime-contract";
import { rateLimitFromRequest, strictSecurityEnabled } from "@/app/lib/strict-security";
import { agentChatTurnJsonResult, runAgentChatTurn } from "@/app/lib/agent-chat-turn-engine";
import {
  AGENT_CHAT_MAX_REQUEST_BYTES,
  parseAgentChatTurnRequest,
} from "@/app/lib/agent-chat-turn-request";

const PRINCIPAL_COOKIE = "hsm_principal_token";
const PRINCIPAL_COMPANY_COOKIE = "hsm_principal_company_id";

/** Allow long worker turns (skill dispatch + execute-worker telemetry). */
export const maxDuration = 360;

function requestBodyTooLarge(req: NextRequest): boolean {
  const raw = req.headers.get("content-length");
  if (!raw) return false;
  const bytes = Number.parseInt(raw, 10);
  return Number.isFinite(bytes) && bytes > AGENT_CHAT_MAX_REQUEST_BYTES;
}

async function handlePost(req: NextRequest): Promise<NextResponse> {
  if (strictSecurityEnabled()) {
    const limit = await rateLimitFromRequest(req, "agent-chat-reply");
    if (!limit.ok) {
      return NextResponse.json(
        {
          error: "Rate limit exceeded in strict security mode",
          retry_after_ms: limit.retryAfterMs ?? 0,
        },
        { status: 429 },
      );
    }
  }

  if (requestBodyTooLarge(req)) {
    return NextResponse.json(
      { error: `request body exceeds maximum size (${AGENT_CHAT_MAX_REQUEST_BYTES} bytes)` },
      { status: 413 },
    );
  }

  const body = asObject(await req.json().catch(() => null));
  if (!body) {
    return NextResponse.json(
      { error: "companyId, taskId, and persona required" },
      { status: 400 },
    );
  }

  const parsed = parseAgentChatTurnRequest(body);
  if (!parsed.ok) {
    return NextResponse.json(
      { error: parsed.message, code: parsed.code },
      { status: parsed.status },
    );
  }

  const result = await runAgentChatTurn(
    {
      ...parsed.request,
      cookieHeader: req.headers.get("cookie"),
      powerMode: parsePowerModeCookieHeader(req.headers.get("cookie")),
    },
    async () => {},
  );
  const response = agentChatTurnJsonResult(result);
  return NextResponse.json(response.body, { status: response.status });
}

export async function POST(req: NextRequest): Promise<Response> {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  return withCompanyOsPrincipal(
    req.cookies.get(PRINCIPAL_COOKIE)?.value,
    () => handlePost(req),
    req.cookies.get(PRINCIPAL_COMPANY_COOKIE)?.value,
  );
}
