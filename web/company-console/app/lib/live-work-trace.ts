import { readKnownValue } from "@/app/lib/known-value";
import { isNumberValue, isRecordValue, isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";

export type WorkTraceState = "active" | "complete" | "waiting" | "failed";

export type WorkTraceItem = {
  id: string;
  label: string;
  detail?: string;
  state: WorkTraceState;
  timestamp?: number;
  verified?: boolean;
};

type StreamEvent = JsonObject;

function record(value: JsonValue | undefined): StreamEvent | null {
  return isRecordValue(value) ? value : null;
}

function text(value: JsonValue | undefined): string {
  return isStringValue(value) ? value.trim() : "";
}

function humanize(value: string): string {
  return value
    .replace(/^mcp__/, "")
    .replace(/__/g, " · ")
    .replace(/[_-]+/g, " ")
    .replace(/\b\w/g, (letter) => letter.toUpperCase());
}

function toolLabel(toolName: string, eventType: string): string {
  const normalized = toolName.toLowerCase();
  const progressive = eventType === "tool_start" || eventType === "tool_start_delta";
  if (/search|research|exa|jina|web/.test(normalized)) {
    return progressive ? "Searching supporting sources" : "Checked supporting sources";
  }
  if (/read|fetch|source|document|memory|notebook/.test(normalized)) {
    return progressive ? "Reading source material" : "Read source material";
  }
  if (/write|edit|patch|artifact|document/.test(normalized)) {
    return progressive ? "Preparing the launch memo" : "Updated the launch memo";
  }
  if (/verify|test|check|status|sidecar/.test(normalized)) {
    return progressive ? "Verifying runtime and evidence" : "Verified runtime and evidence";
  }
  if (/task|bead|issue|dispatch/.test(normalized)) {
    return progressive ? "Coordinating governed work" : "Coordinated governed work";
  }
  return progressive ? `Using ${humanize(toolName)}` : `Finished ${humanize(toolName)}`;
}

function phaseLabel(phase: string): string | null {
  const labels = {
    stream_open: "Opening a governed work session",
    skill_dispatch: "Selecting the approved research workflow",
    execution_lane: "Selecting the approved execution lane",
    gathering_context: "Gathering company context",
    context_compaction: "Preparing relevant company context",
    sentinel_reputation: "Checking source reputation",
    task_action: "Preparing the governed task",
    temporal_two_pass: "Cross-checking time-sensitive evidence",
    openrouter_llm: "Waiting for the approved model",
    company_os_runtime_llm: "Waiting for the approved model",
    thin_harness: "Using the lightweight governed runtime",
  } satisfies Record<string, string>;
  return readKnownValue(labels, phase) ?? null;
}

function upsert(items: WorkTraceItem[], next: WorkTraceItem): void {
  const index = items.findIndex((item) => item.id === next.id);
  if (index < 0) {
    items.push(next);
    return;
  }
  items[index] = { ...items[index], ...next };
}

function runtimeItem(payload: StreamEvent, sequence: number): WorkTraceItem | null {
  const eventType = text(payload.event_type).toLowerCase();
  const toolName = text(payload.tool_name);
  const callId = text(payload.call_id);
  const timestamp = isNumberValue(payload.ts_ms) ? payload.ts_ms : undefined;
  if (eventType === "waiting_approval" || eventType === "waiting_elicitation") {
    return {
      id: callId ? `approval:${callId}` : `approval:${sequence}`,
      label: "Waiting for your authorization",
      state: "waiting",
      timestamp,
    };
  }
  if (eventType === "resuming") {
    return { id: `resume:${callId || sequence}`, label: "Resuming approved work", state: "active", timestamp };
  }
  if (eventType === "failed" || eventType === "tool_error" || payload.success === false) {
    return {
      id: callId ? `tool:${callId}` : `failure:${toolName || sequence}`,
      label: toolName ? `${humanize(toolName)} needs attention` : "Work stopped safely",
      state: "failed",
      timestamp,
    };
  }
  if (!toolName) return null;
  const terminal = ["tool_complete", "tool_completion", "tool_end"].includes(eventType);
  if (!terminal && eventType !== "tool_start" && eventType !== "tool_start_delta") return null;
  return {
    id: callId ? `tool:${callId}` : `tool:${toolName}`,
    label: toolLabel(toolName, terminal ? "tool_complete" : "tool_start"),
    detail: humanize(toolName),
    state: terminal ? "complete" : "active",
    timestamp,
  };
}

/**
 * Convert internal NDJSON/runtime telemetry into a small, safe operator trace.
 * Raw prompts, tool arguments, secrets, model reasoning, and provider payloads
 * are deliberately excluded from this projection.
 */
export function projectWorkTrace(
  events: StreamEvent[],
  options: { running: boolean; error?: string },
): WorkTraceItem[] {
  const items: WorkTraceItem[] = [];
  events.forEach((event, index) => {
    const type = text(event.type).toLowerCase();
    if (type === "phase") {
      const phase = text(event.phase).toLowerCase();
      if (!phase || phase === "stream_heartbeat") return;
      const label = phaseLabel(phase);
      if (label) upsert(items, { id: `phase:${phase}`, label, state: "complete" });
      return;
    }
    if (type === "turn_plan") {
      upsert(items, { id: "turn-plan", label: "Planned the governed work", state: "complete" });
      return;
    }
    if (type === "notebook_sources") {
      const count = Array.isArray(event.sources) ? event.sources.length : 0;
      upsert(items, {
        id: "company-sources",
        label: count > 0 ? `Checked ${count} company source${count === 1 ? "" : "s"}` : "Checked company sources",
        state: "complete",
      });
      return;
    }
    if (type === "runtime") {
      const payload = record(event.payload) ?? event;
      const item = runtimeItem(payload, index);
      if (item) upsert(items, item);
      return;
    }
    if (type === "operator_event") {
      const item = runtimeItem(event, index);
      if (item) upsert(items, item);
      return;
    }
    if (type === "done") {
      const verified = event.execution_verified === true || event.worker_evidence === true;
      upsert(items, {
        id: "complete",
        label: verified ? "Completed with verified evidence" : "Completed the requested work",
        state: event.ok === false ? "failed" : "complete",
        verified,
      });
    }
  });

  if (options.error) {
    upsert(items, { id: "client-error", label: "Work stopped safely", state: "failed" });
  } else if (options.running) {
    if (items.length === 0) {
      items.push({ id: "preparing", label: "Preparing governed work", state: "active" });
    } else if (!items.some((item) => item.state === "active" || item.state === "waiting")) {
      items.push({ id: "continuing", label: "Continuing the requested work", state: "active" });
    }
  }
  return items.slice(-10);
}
