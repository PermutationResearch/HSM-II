/**
 * Legacy Ax protocol client retained for standalone eval tooling. It is
 * deliberately disabled as an operator-chat execution/finalization path: Ax
 * verdicts do not own the Company runtime terminal.
 */

export type AxGateTurnResult =
  | {
      ran: true;
      ok: boolean;
      answer: string;
      ship: "approve" | "block";
      confidence: number;
      blocked: boolean;
      error?: string;
    }
  | { ran: false; reason: string };

import { isNumberValue } from "@/app/lib/json-value";

type CompletionEvent = {
  event_type?: string;
  success?: boolean;
  message?: string;
  harness_state?: string;
  interaction?: {
    answer?: string;
    ship?: string;
    confidence?: number;
  };
};

export function operatorChatAxGateEnabled(): boolean {
  return false;
}

export function resolveHarnessBaseUrl(): string | null {
  const raw =
    process.env.HSM_CLAUDE_HARNESS_URL?.trim() ||
    (process.env.HSM_CLAUDE_HARNESS === "1" ? "http://127.0.0.1:3848" : "");
  const base = raw.replace(/\/+$/, "");
  return base.length > 0 ? base : null;
}

function parseNdjsonLines(text: string): CompletionEvent[] {
  const out: CompletionEvent[] = [];
  for (const line of text.split("\n")) {
    const t = line.trim();
    if (!t) continue;
    try {
      // SAFETY: the Ax harness emits one CompletionEvent JSON object per NDJSON line.
      out.push(JSON.parse(t) as CompletionEvent);
    } catch {
      /* skip */
    }
  }
  return out;
}

async function readTextCapped(res: Response, maxChars = 128_000): Promise<string> {
  if (!res.body) return "";
  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let out = "";
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    out += decoder.decode(value, { stream: true });
    if (out.length > maxChars) {
      await reader.cancel().catch(() => undefined);
      return out.slice(0, maxChars);
    }
  }
  out += decoder.decode();
  return out.slice(0, maxChars);
}

/**
 * Run a single Ax typed turn and apply the ship gate.
 * When `ship === 'block'`, returns `ok: false` and `blocked: true`.
 */
export async function runOperatorAxGateTurn(params: {
  taskId: string;
  prompt: string;
}): Promise<AxGateTurnResult> {
  const base = resolveHarnessBaseUrl();
  if (!base) {
    return { ran: false, reason: "HSM_CLAUDE_HARNESS_URL not set" };
  }
  const controlToken = process.env.HSM_EXECUTOR_CONTROL_TOKEN?.trim();
  if (!controlToken) {
    return { ran: false, reason: "HSM_EXECUTOR_CONTROL_TOKEN not set" };
  }

  const url = `${base}/run-ax`;
  const res = await fetch(url, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Authorization: `Bearer ${controlToken}`,
    },
    body: JSON.stringify({
      task_id: params.taskId,
      task: params.prompt.slice(0, 12_000),
    }),
  });

  if (!res.ok) {
    const errText = (await readTextCapped(res, 8_000)) || res.statusText;
    return {
      ran: true,
      ok: false,
      answer: "",
      ship: "block",
      confidence: 0,
      blocked: false,
      error: `Ax harness ${res.status}: ${errText.slice(0, 500)}`,
    };
  }

  const raw = await readTextCapped(res);
  const events = parseNdjsonLines(raw);
  let answer = "";
  let ship: "approve" | "block" = "block";
  let confidence = 0;
  let harnessOk = false;

  for (const ev of events) {
    if (ev.event_type === "ax_turn_assistant" && ev.message) {
      answer = ev.message;
      if (ev.interaction?.ship === "approve" || ev.interaction?.ship === "block") {
        ship = ev.interaction.ship;
      }
      if (isNumberValue(ev.interaction?.confidence)) {
        confidence = ev.interaction.confidence;
      }
    }
    if (ev.event_type === "ax_turn_complete") {
      harnessOk = ev.success === true && ev.harness_state === "completed";
      if (ev.interaction?.answer) answer = ev.interaction.answer;
      if (ev.interaction?.ship === "approve" || ev.interaction?.ship === "block") {
        ship = ev.interaction.ship;
      }
      if (isNumberValue(ev.interaction?.confidence)) {
        confidence = ev.interaction.confidence;
      }
      if (!harnessOk && ev.message) {
        return {
          ran: true,
          ok: false,
          answer: answer || ev.message,
          ship: "block",
          confidence,
          blocked: false,
          error: ev.message,
        };
      }
    }
  }

  if (!answer.trim()) {
    return {
      ran: true,
      ok: false,
      answer: "",
      ship: "block",
      confidence,
      blocked: false,
      error: "Ax turn produced no answer",
    };
  }

  const blocked = ship === "block";
  return {
    ran: true,
    ok: !blocked && harnessOk,
    answer: answer.trim(),
    ship,
    confidence,
    blocked,
  };
}
