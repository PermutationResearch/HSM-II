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
  AgentChatRequestBodyTooLargeError,
  parseAgentChatTurnRequest,
  readAgentChatRequestBody,
} from "@/app/lib/agent-chat-turn-request";
import {
  CHAT_RATE_LIMITED_CODE,
  bindChatPrincipal,
  chatRateLimitFromRequest,
  chatRateLimitedMessage,
} from "@/app/lib/strict-security";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { parsePowerModeCookieHeader } from "@/app/lib/power-mode-server";
import {
  resolveCorrelationId,
  withCompanyOsCorrelation,
  withCompanyOsPrincipal,
} from "@/app/lib/company-os-server-auth";
import {
  claimTurn,
  explicitIdempotencyKey,
  hasTurnClaim,
} from "@/app/lib/agent-chat-turn-idempotency";
import { resolveCompanyTaskSession } from "@/app/lib/human-session";

/** Allow worker turns (telemetry wait up to 300s + model stream). */
export const maxDuration = 360;

const NDJSON_HEADERS = { "Content-Type": "application/x-ndjson; charset=utf-8" };

/** An admission receipt says the turn was claimed, not that the worker finished. */
export async function GET(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("ndjson");
  const companyId = new URL(req.url).searchParams.get("companyId") ?? "";
  const binding = bindChatPrincipal(await resolveCompanyTaskSession(req), companyId);
  if (!binding.ok) return Response.json({ error: binding.message }, { status: binding.status });
  const key = explicitIdempotencyKey(req.headers.get("idempotency-key"), undefined);
  if (!key) return Response.json({ error: "A turn key is required." }, { status: 400 });
  const { session } = binding;
  try {
    const claimed = await hasTurnClaim(session.principal || session.token, session.companyId, key);
    return Response.json({ claimed }, { headers: { "Cache-Control": "private, no-store" } });
  } catch {
    return Response.json({ error: "Delivery status unavailable." }, { status: 503 });
  }
}

/**
 * Transport order: operator token → rate limit → body parse → principal
 * binding → turn. The limiter is always on (per principal when a session
 * resolved) and the binding check runs before the stream opens so a missing
 * or mismatched session can never run a turn under host authority.
 */
export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) {
    return unauthorizedResponse("ndjson");
  }
  const principalSession = await resolveCompanyTaskSession(req);
  const rl = await chatRateLimitFromRequest(req, "agent-chat-reply-stream", principalSession);
  if (!rl.ok) {
    const retryAfterMs = rl.retryAfterMs ?? 0;
    return new Response(
      JSON.stringify({
        type: "error",
        message: chatRateLimitedMessage(retryAfterMs),
        code: CHAT_RATE_LIMITED_CODE,
        retry_after_ms: retryAfterMs,
      }) + "\n",
      {
        status: 429,
        headers: { ...NDJSON_HEADERS, "Retry-After": String(Math.ceil(retryAfterMs / 1000)) },
      },
    );
  }
  let bodyObject;
  try {
    bodyObject = await readAgentChatRequestBody(req);
  } catch (error) {
    if (error instanceof AgentChatRequestBodyTooLargeError) {
      return new Response(JSON.stringify({ type: "error", message: error.message }) + "\n", {
        status: 413,
        headers: { "Content-Type": "application/x-ndjson; charset=utf-8" },
      });
    }
    bodyObject = null;
  }
  const parsed = bodyObject ? parseAgentChatTurnRequest(bodyObject) : null;
  if (!parsed || !parsed.ok) {
    const message = parsed?.message ?? "companyId, taskId, and persona required";
    return new Response(JSON.stringify({ type: "error", message }) + "\n", {
      status: 400,
      headers: NDJSON_HEADERS,
    });
  }
  const body = parsed.request;
  const binding = bindChatPrincipal(principalSession, body.companyId);
  if (!binding.ok) {
    return new Response(
      JSON.stringify({ type: "error", message: binding.message, code: binding.code }) + "\n",
      { status: binding.status, headers: NDJSON_HEADERS },
    );
  }
  const boundSession = binding.session;
  const correlationId = resolveCorrelationId(req.headers.get("x-correlation-id"));

  // Replay protection: an explicit Idempotency-Key, or a key derived from the
  // bound principal and the message, refuses a second billed turn.
  const claim = await claimTurn({
    explicitKey: explicitIdempotencyKey(req.headers.get("idempotency-key"), body.idempotencyKey),
    identity: {
      principal: boundSession.principal || boundSession.token,
      companyId: boundSession.companyId,
      taskId: body.taskId,
      persona: body.persona,
      lastOperatorText:
        [...body.notes].reverse().find((note) => note.actor === "operator")?.text ?? "",
    },
  });
  if (claim.duplicate) {
    return new Response(
      JSON.stringify({
        type: "error",
        message: "This message is already being processed.",
        code: "chat_turn_duplicate",
        idempotency: claim.source,
      }) + "\n",
      { status: 409, headers: NDJSON_HEADERS },
    );
  }

  const encoder = new TextEncoder();
  const { readable, writable } = new TransformStream<Uint8Array, Uint8Array>();
  const streamWriter = writable.getWriter();
  let streamClosed = false;
  let terminalEmitted = false;

  const writeLine: AgentChatTurnEventWriter = async (obj) => {
    if (streamClosed) return;
    if (terminalEmitted && (obj.type === "done" || obj.type === "error")) return;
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
        correlation_id: correlationId,
      });
      await withCompanyOsCorrelation(correlationId, () =>
        withCompanyOsPrincipal(
          boundSession.token,
          () =>
            runAgentChatTurn(
              {
                ...body,
                cookieHeader: req.headers.get("cookie"),
                powerMode: parsePowerModeCookieHeader(req.headers.get("cookie")),
                signal: req.signal,
              },
              writeLine,
            ),
          boundSession.companyId,
          boundSession.principal,
          boundSession.refreshTask,
        ),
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
      "X-Correlation-Id": correlationId,
    },
  });
}
