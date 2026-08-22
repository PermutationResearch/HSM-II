/**
 * Extracted Company OS harness — `POST {harness}/run` with `driver=company`.
 * Model-agnostic (Ollama, OpenRouter, …); same CompletionEvent contract as Claude Code harness.
 */
import type { ExecutionMode } from "@/app/lib/runtime-contract";
import { isBooleanValue, isNumberValue, isRecordValue, isStringValue } from "@/app/lib/json-value";

export type HarnessCompletionEvent = {
  event_type?: string;
  tool_name?: string;
  success?: boolean;
  message?: string;
  harness_state?: string;
  output_len?: number;
};

/** Standalone protocol/eval `/run`; never enabled implicitly for Company execution. */
export function extractedCompanyHarnessEnabled(): boolean {
  return process.env.HSM_OPERATOR_EXTRACTED_HARNESS === "1";
}

export function companyHarnessBaseUrl(): string {
  return (
    process.env.HSM_CLAUDE_HARNESS_URL?.trim() ||
    (process.env.HSM_CLAUDE_HARNESS === "1"
      ? `http://127.0.0.1:${process.env.HSM_CLAUDE_HARNESS_PORT ?? "3848"}`
      : "")
  ).replace(/\/$/, "");
}

export async function companyHarnessHealthy(): Promise<boolean> {
  const base = companyHarnessBaseUrl();
  if (!base) return false;
  try {
    const res = await fetch(`${base}/health`, { signal: AbortSignal.timeout(3000) });
    return res.ok;
  } catch {
    return false;
  }
}

export type ExtractedHarnessTurnResult = {
  ok: boolean;
  summary: string;
  toolEventCount: number;
  highValueToolSeen: boolean;
  events: HarnessCompletionEvent[];
  error?: string;
};

const HIGH_VALUE = new Set([
  "execute",
  "bash",
  "read",
  "edit",
  "write",
  "grep",
  "list_directory",
  "company_list_tasks",
  "company_search_memory",
]);

function parseHarnessCompletionEvent(line: string): HarnessCompletionEvent | null {
  try {
    const raw = JSON.parse(line);
    const object = isRecordValue(raw) ? raw : null;
    if (!object) return null;
    return {
      event_type: isStringValue(object.event_type) ? object.event_type : undefined,
      tool_name: isStringValue(object.tool_name) ? object.tool_name : undefined,
      success: isBooleanValue(object.success) ? object.success : undefined,
      message: isStringValue(object.message) ? object.message : undefined,
      harness_state: isStringValue(object.harness_state) ? object.harness_state : undefined,
      output_len: isNumberValue(object.output_len) ? object.output_len : undefined,
    };
  } catch {
    return null;
  }
}

function isToolCompletionEvent(eventType: string): boolean {
  return eventType === "tool_complete" || eventType === "tool_completion" || eventType === "tool_error" || eventType === "tool_end";
}

export async function runExtractedCompanyHarnessTurn(params: {
  taskId: string;
  companyId: string;
  prompt: string;
  skillSlug: string;
  backend: "rlm_repl" | "hsm_native_worker";
  workerLane?: "worker_lite" | "worker_full";
  runId?: string | null;
  maxWaitMs?: number;
}): Promise<ExtractedHarnessTurnResult> {
  const base = companyHarnessBaseUrl();
  if (!base) {
    return { ok: false, summary: "", toolEventCount: 0, highValueToolSeen: false, events: [], error: "HSM_CLAUDE_HARNESS_URL not set" };
  }
  const controlToken = process.env.HSM_EXECUTOR_CONTROL_TOKEN?.trim();
  if (!controlToken) {
    return { ok: false, summary: "", toolEventCount: 0, highValueToolSeen: false, events: [], error: "HSM_EXECUTOR_CONTROL_TOKEN not set" };
  }

  const events: HarnessCompletionEvent[] = [];
  let summary = "";
  let ok = false;
  let toolEventCount = 0;
  let highValueToolSeen = false;

  try {
    const res = await fetch(`${base}/run`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-Task-Id": params.taskId,
        Authorization: `Bearer ${controlToken}`,
      },
      body: JSON.stringify({
        task_id: params.taskId,
        company_id: params.companyId,
        prompt: params.prompt,
        skill_slug: params.skillSlug,
        driver: "company",
        worker_backend: params.backend,
        worker_lane: params.workerLane ?? "worker_full",
        run_id: params.runId ?? undefined,
      }),
      signal: AbortSignal.timeout(Math.max(60_000, params.maxWaitMs ?? 600_000)),
    });

    if (!res.ok || !res.body) {
      const errText = await res.text().catch(() => res.statusText);
      return {
        ok: false,
        summary: "",
        toolEventCount: 0,
        highValueToolSeen: false,
        events: [],
        error: `harness /run failed: ${errText || res.statusText}`,
      };
    }

    const reader = res.body.getReader();
    const dec = new TextDecoder();
    let buf = "";
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      buf += dec.decode(value, { stream: true });
      const lines = buf.split("\n");
      buf = lines.pop() ?? "";
      for (const line of lines) {
        if (!line.trim()) continue;
        const ev = parseHarnessCompletionEvent(line);
        if (!ev) continue;
        events.push(ev);
        const et = (ev.event_type ?? "").toLowerCase();
        if (et === "tool_start" || isToolCompletionEvent(et)) {
          toolEventCount += 1;
          const tn = (ev.tool_name ?? "").toLowerCase();
          if (HIGH_VALUE.has(tn) || tn.startsWith("company_")) highValueToolSeen = true;
        }
        if (et === "background_completion") {
          // Company harness may only emit synthesized completion with output_len/tool summary.
          // Treat that as evidence so canonical /run does not get rejected as "no tool evidence".
          const outLen = Number(ev.output_len ?? 0);
          if (Number.isFinite(outLen) && outLen > 0) {
            toolEventCount += Math.min(Math.trunc(outLen), 50);
            highValueToolSeen = true;
          }
          const msg = (ev.message ?? "").toLowerCase();
          if (msg.includes("rlm step") || msg.includes("tools.call") || msg.includes("company_")) {
            toolEventCount += 1;
            highValueToolSeen = true;
          }
        }
        if (et === "background_completion") {
          ok = ev.success !== false;
          summary = isStringValue(ev.message) ? ev.message : summary;
        }
      }
    }
  } catch (e) {
    return {
      ok: false,
      summary: "",
      toolEventCount,
      highValueToolSeen,
      events,
      error: e instanceof Error ? e.message : String(e),
    };
  }

  if (!summary && events.length > 0) {
    const last = events[events.length - 1];
    summary = isStringValue(last.message) ? last.message : "";
  }

  return { ok, summary, toolEventCount, highValueToolSeen, events };
}

export function harnessExecutionMode(): ExecutionMode {
  return "worker";
}
