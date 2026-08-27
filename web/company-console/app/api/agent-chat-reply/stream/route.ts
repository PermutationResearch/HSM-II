/**
 * POST /api/agent-chat-reply/stream
 *
 * NDJSON stream (one JSON object per line) for operator chat:
 * - `runtime` / `runtime_raw`: tool/runtime events (mirrors Company OS SSE while worker runs)
 * - `stream_event`: Claude-style partial assistant stream (`event` = Anthropic stream object)
 * - `phase`, `done`, `error`
 */
import { NextRequest } from "next/server";

import { runAgentChatTurn, type AgentChatTurnEventWriter } from "@/app/lib/agent-chat-turn-engine";
import {
  AGENT_CHAT_MAX_REQUEST_BYTES,
  parseAgentChatTurnRequest,
} from "@/app/lib/agent-chat-turn-request";
import { asObject } from "@/app/lib/runtime-contract";
import { rateLimitFromRequest, strictSecurityEnabled } from "@/app/lib/strict-security";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { parsePowerModeCookieHeader } from "@/app/lib/power-mode-server";
import { withCompanyOsPrincipal } from "@/app/lib/company-os-server-auth";

/** Allow worker turns (telemetry wait up to 300s + model stream). */
export const maxDuration = 360;

const PRINCIPAL_COOKIE = "hsm_principal_token";
const PRINCIPAL_COMPANY_COOKIE = "hsm_principal_company_id";

function requestBodyTooLarge(req: NextRequest): boolean {
  const raw = req.headers.get("content-length");
  if (!raw) return false;
  const n = Number.parseInt(raw, 10);
  return Number.isFinite(n) && n > AGENT_CHAT_MAX_REQUEST_BYTES;
}

export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) {
    return unauthorizedResponse("ndjson");
  }
  if (strictSecurityEnabled()) {
    const rl = await rateLimitFromRequest(req, "agent-chat-reply-stream");
    if (!rl.ok) {
      return new Response(
        JSON.stringify({ type: "error", message: "Rate limit exceeded in strict security mode", retry_after_ms: rl.retryAfterMs ?? 0 }) + "\n",
        {
          status: 429,
          headers: { "Content-Type": "application/x-ndjson; charset=utf-8" },
        },
      );
    }
  }
  if (requestBodyTooLarge(req)) {
    return new Response(
      JSON.stringify({ type: "error", message: `request body exceeds maximum size (${AGENT_CHAT_MAX_REQUEST_BYTES} bytes)` }) + "\n",
      {
        status: 413,
        headers: { "Content-Type": "application/x-ndjson; charset=utf-8" },
      },
    );
  }
  const bodyRaw = await req.json().catch(() => null);
  const bodyObject = asObject(bodyRaw);
  const parsed = bodyObject ? parseAgentChatTurnRequest(bodyObject) : null;
  if (!parsed || !parsed.ok) {
    const message = parsed?.message ?? "companyId, taskId, and persona required";
    return new Response(JSON.stringify({ type: "error", message }) + "\n", {
      status: 400,
      headers: { "Content-Type": "application/x-ndjson; charset=utf-8" },
    });
  }
  const body = parsed.request;

  const encoder = new TextEncoder();
  const { readable, writable } = new TransformStream<Uint8Array, Uint8Array>();
  const streamWriter = writable.getWriter();
  let streamClosed = false;
  let terminalEmitted = false;

  const writeLine: AgentChatTurnEventWriter = async (obj) => {
    if (streamClosed) return;
    if (obj.type === "done" || obj.type === "error") terminalEmitted = true;
    await streamWriter.write(encoder.encode(`${JSON.stringify(obj)}\n`));
  };

  void (async () => {
    const heartbeat = setInterval(() => {
      void writeLine({
        type: "phase",
        phase: "stream_heartbeat",
        ok: true,
        at: new Date().toISOString(),
      }).catch(() => {
        streamClosed = true;
        clearInterval(heartbeat);
      });
    }, 15_000);
    try {
      await writeLine({
        type: "phase",
        phase: "stream_open",
        ok: true,
        task_id: body.taskId,
        persona: body.persona,
      });
      await withCompanyOsPrincipal(
        req.cookies.get(PRINCIPAL_COOKIE)?.value,
        () =>
          runAgentChatTurn(
            {
              ...body,
              cookieHeader: req.headers.get("cookie"),
              powerMode: parsePowerModeCookieHeader(req.headers.get("cookie")),
            },
            writeLine,
          ),
        req.cookies.get(PRINCIPAL_COMPANY_COOKIE)?.value,
      );
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      try {
        await writeLine({ type: "error", message });
      } catch {
        /* ignore */
      }
    } finally {
      clearInterval(heartbeat);
      if (!terminalEmitted && !streamClosed) {
        try {
          await writeLine({
            type: "done",
            ok: false,
            outcome: "stream_error",
            reply: "AgentChat stream ended before the worker produced a verified final response.",
            at: new Date().toISOString(),
          });
        } catch {
          /* ignore */
        }
      }
      streamClosed = true;
      try {
        await streamWriter.close();
      } catch {
        /* ignore */
      }
    }
  })();

  return new Response(readable, {
    headers: {
      "Content-Type": "application/x-ndjson; charset=utf-8",
      "Cache-Control": "no-store",
      Connection: "keep-alive",
    },
  });
}
