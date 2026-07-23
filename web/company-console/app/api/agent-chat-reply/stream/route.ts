/**
 * POST /api/agent-chat-reply/stream
 *
 * NDJSON stream (one JSON object per line) for operator chat:
 * - `runtime` / `runtime_raw`: tool/runtime events (mirrors Company OS SSE while worker runs)
 * - `stream_event`: Claude-style partial assistant stream (`event` = Anthropic stream object)
 * - `phase`, `done`, `error`
 */
import { NextRequest } from "next/server";

import { runAgentChatNdjsonStream, type AgentChatRequestBody } from "@/app/lib/agent-chat-stream-server";
import { serverForceWorkerDispatch } from "@/app/lib/agent-chat-server";
import { asObject } from "@/app/lib/runtime-contract";
import { rateLimitFromRequest, strictSecurityEnabled } from "@/app/lib/strict-security";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { parsePowerModeCookieHeader } from "@/app/lib/power-mode-server";
import { withCompanyOsPrincipal } from "@/app/lib/company-os-server-auth";

/** Allow worker turns (telemetry wait up to 300s + model stream). */
export const maxDuration = 360;

/** Maximum notes per request — prevents memory exhaustion via oversized payloads. */
const MAX_NOTES = 500;
const MAX_REQUEST_BYTES = 2 * 1024 * 1024;
const MAX_NOTE_TEXT_CHARS = 20_000;
const PRINCIPAL_COOKIE = "hsm_principal_token";
const PRINCIPAL_COMPANY_COOKIE = "hsm_principal_company_id";

function requestBodyTooLarge(req: NextRequest): boolean {
  const raw = req.headers.get("content-length");
  if (!raw) return false;
  const n = Number.parseInt(raw, 10);
  return Number.isFinite(n) && n > MAX_REQUEST_BYTES;
}

function notesWithinBounds(notes: AgentChatRequestBody["notes"]): boolean {
  return notes.every((note) => typeof note?.text === "string" && note.text.length <= MAX_NOTE_TEXT_CHARS);
}

function parseBody(raw: unknown): AgentChatRequestBody | null {
  const bodyObj = asObject(raw);
  if (!bodyObj) return null;
  const taskId = typeof bodyObj.taskId === "string" ? bodyObj.taskId : "";
  const persona = typeof bodyObj.persona === "string" ? bodyObj.persona : "";
  const companyId = typeof bodyObj.companyId === "string" ? bodyObj.companyId.trim() : "";
  if (!taskId || !persona || !companyId) return null;
  const notes = Array.isArray(bodyObj.notes) ? (bodyObj.notes as AgentChatRequestBody["notes"]) : [];
  if (notes.length > MAX_NOTES) return null;
  if (!notesWithinBounds(notes)) return null;
  return {
    taskId,
    persona,
    companyId,
    title: typeof bodyObj.title === "string" ? bodyObj.title : undefined,
    role: typeof bodyObj.role === "string" ? bodyObj.role : undefined,
    notes,
    forceWorkerDispatch: serverForceWorkerDispatch(bodyObj.forceWorkerDispatch === true),
  };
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
      JSON.stringify({ type: "error", message: `request body exceeds maximum size (${MAX_REQUEST_BYTES} bytes)` }) + "\n",
      {
        status: 413,
        headers: { "Content-Type": "application/x-ndjson; charset=utf-8" },
      },
    );
  }
  const bodyRaw = await req.json().catch(() => null);
  const body = parseBody(bodyRaw);
  if (!body) {
    return new Response(JSON.stringify({ type: "error", message: "companyId, taskId, and persona required" }) + "\n", {
      status: 400,
      headers: { "Content-Type": "application/x-ndjson; charset=utf-8" },
    });
  }

  const encoder = new TextEncoder();
  const { readable, writable } = new TransformStream<Uint8Array, Uint8Array>();
  const streamWriter = writable.getWriter();
  let streamClosed = false;
  let terminalEmitted = false;

  const writeLine = async (obj: Record<string, unknown>) => {
    if (streamClosed) return;
    if (obj.type === "done") terminalEmitted = true;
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
          runAgentChatNdjsonStream(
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
