/**
 * Shared stream-shaping policy for operator chat.
 * Kept as plain JS so Node regression tests can import it without TS tooling.
 *
 * NDJSON `{ type: "runtime", payload }` lines should mirror **CompletionEvent** from:
 *   - `src/runtime_control.rs` (Rust console SSE), and
 *   - `services/claude-harness/src/types.ts` (same JSON shape; harness translates Claude stream-json).
 *
 * That parity lets Company Console streams behave like the TypeScript Claude harness: tool lifecycle,
 * harness_state transitions, and stream_event passthrough (handled separately in agent-chat-stream-server).
 */

import { isRecordValue, isStringValue } from "./runtime-value-predicates.mjs";

/** Lifecycle / control events (non-tool) emitted by claude-harness `translateLine` + Rust runtime. */
const HARNESS_COMPLETION_EVENT_TYPES = new Set([
  "state_transition",
  "background_completion",
  "failed",
  "waiting_tool",
  "waiting_elicitation",
  "waiting_approval",
  "resuming",
  "checkpointed",
  "paused",
  "loop_iteration",
]);

function normalizeToolName(name) {
  return isStringValue(name) ? name.trim().toLowerCase() : "";
}

export function isInternalToolName(name) {
  const t = normalizeToolName(name);
  if (!t) return false;
  return t === "worker_dispatch" || t === "claude_harness";
}

/** Routing / dispatch lines in context_notes — not a roster persona's substantive chat reply. */
export function isWorkerDispatchRoutingStubText(text) {
  const t = isStringValue(text) ? text.trim() : "";
  if (!t) return false;
  return (
    t.startsWith("Routed this turn through the worker agent loop") ||
    t.startsWith("Routed to worker — no conversational") ||
    t.startsWith("Routed to worker (quick read/edit") ||
    /^Dispatched skill `/m.test(t) ||
    (t.startsWith("Running `") && t.includes("worker agent loop runtime"))
  );
}

function isBoilerplateToolMessage(message) {
  const t = isStringValue(message) ? message.trim() : "";
  if (!t) return true;
  if (/^model emitted tool call$/i.test(t)) return true;
  if (/^model streaming tool input$/i.test(t)) return true;
  if (/^tool started args=/i.test(t)) return true;
  if (/^tool started$/i.test(t)) return true;
  if (/^worker dispatch started$/i.test(t)) return true;
  if (/^tool input preview complete$/i.test(t)) return true;
  return false;
}

export function shouldSuppressAgentChatToolEvent(event) {
  if (!isRecordValue(event)) return true;
  if (event.success === false) return false;
  const toolName = normalizeToolName(event.tool_name);
  if (toolName === "worker_dispatch") return true;
  const eventType = isStringValue(event.event_type) ? event.event_type.trim().toLowerCase() : "";
  if (eventType === "tool_start_delta") return true;
  if (eventType === "tool_start" && toolName === "bash") return true;
  const message = isStringValue(event.message) ? event.message.trim() : "";
  if (/^tool \(stream_event tool_use\)$/i.test(message)) return true;
  if (isBoilerplateToolMessage(message)) return true;
  return false;
}

/**
 * Remove known provider/tool documentation leaks from operator-visible errors.
 * This is a presentation fallback; routing must still use the managed connector.
 */
export function operatorFacingAgentChatFailure(message) {
  const raw = isStringValue(message) ? message.trim() : "";
  if (!raw) return raw;
  if (/Invalid app:\s*(?:Microsoft\s+)?Outlook/i.test(raw)) {
    return "The Outlook desktop app is not the Company OS email connector. I’ll use the managed Outlook Mail account; connect Microsoft in Company OS if no mailbox is listed.";
  }
  const documentationStart = raw.search(/(?:^|\n)#{1,3}\s*Computer Use\s*(?:\n|$)/i);
  if (documentationStart >= 0) {
    const prefix = raw.slice(0, documentationStart).trim();
    return prefix || "Internal tool documentation was hidden. Check the run timeline for the operator-safe failure summary.";
  }
  return raw;
}

export function isTerminalAgentChatStatus(status) {
  const s = isStringValue(status) ? status.trim().toLowerCase() : "";
  return s === "success" || s === "error" || s === "cancelled";
}

export function shouldSkipAgentChatNotePoll(donePayload) {
  if (!isRecordValue(donePayload)) return false;
  return donePayload.finalized === true || isTerminalAgentChatStatus(donePayload.status);
}

export function shouldExposeRuntimePayload(payload) {
  if (!isRecordValue(payload)) return false;
  const eventType = isStringValue(payload.event_type) ? payload.event_type.trim().toLowerCase() : "";
  if (!eventType) return false;
  // Wrapped Anthropic stream chunks — forward_runtime unwraps to top-level stream_event NDJSON.
  if (eventType === "stream_event") return false;

  // Harness parity: state transitions, completions, loop ticks (matches claude-harness runner.ts).
  if (HARNESS_COMPLETION_EVENT_TYPES.has(eventType)) return true;

  // Incremental tool-input previews (Rust worker); same wire shape family as tool_start.
  if (eventType === "tool_start_delta") {
    const tool = normalizeToolName(payload.tool_name);
    if (!tool) return false;
    return !isInternalToolName(tool);
  }

  // Primary tool lifecycle — hide only orchestration hooks, not IDE vs skill tool names.
  if (
    eventType === "tool_start" ||
    eventType === "tool_complete" ||
    eventType === "tool_completion" ||
    eventType === "tool_error" ||
    eventType === "tool_end"
  ) {
    const tool = normalizeToolName(payload.tool_name);
    if (!tool) return false;
    return !isInternalToolName(tool);
  }

  return false;
}

const REASONING_PREAMBLE_CUES = [
  "we need to", "we should", "we have", "we can", "we see", "let's", "let us", "let me",
  "i need to", "i should", "i'll", "i will", "first,", "okay,", "ok,", "so,", "now,",
  "the user", "it might", "it looks like", "it seems", "actually", "however,", "probably",
  "maybe ", "analysis:", "reasoning:", "thinking:", "plan:",
];

function stripLeadingReasoningLines(text) {
  const t = isStringValue(text) ? text.trim() : "";
  if (!t) return t;
  const lines = t.split("\n");
  let start = 0;
  while (start < lines.length) {
    const l = lines[start].trim().toLowerCase();
    if (!l) { start += 1; continue; }
    if (REASONING_PREAMBLE_CUES.some((c) => l.startsWith(c))) { start += 1; continue; }
    break;
  }
  const kept = lines.slice(start).join("\n").trim();
  return kept || t;
}

export function isCompanionPlanningNarration(text) {
  const t = isStringValue(text) ? text.trim().toLowerCase() : "";
  if (!t) return false;
  if (t.includes("i’ll begin by inspecting the repository layout")) return true;
  if (t.includes("i'll begin by inspecting the repository layout")) return true;
  if (t.includes("let me kick things off with a quick ls")) return true;
  if (t.includes("i’ll stream the tool events")) return true;
  if (t.includes("i'll stream the tool events")) return true;
  return false;
}

function cleanedWorkerSummary(summary) {
  if (!isStringValue(summary)) return "";
  let s = summary.replace(/\r\n/g, "\n").trim();
  if (!s) return "";
  const lower = s.toLowerCase();
  const replyIdx = lower.lastIndexOf("worker reply:");
  const successIdx = lower.lastIndexOf("worker success:");
  const startIdx = Math.max(replyIdx, successIdx);
  if (startIdx >= 0) {
    const marker = lower.startsWith("worker reply:", startIdx) ? "worker reply:" : "worker success:";
    s = s.slice(startIdx + marker.length).trim();
  }
  s = s.replace(/\n{2,}---\n\*agentic tool loop:[\s\S]*$/i, "").trim();
  s = s
    .split("\n")
    .filter((line) => !/^\s*worker (start|error|success|reply):/i.test(line))
    .join("\n")
    .trim();
  const doneIdx = s.toLowerCase().lastIndexOf("done:");
  if (doneIdx >= 0) {
    const after = s.slice(doneIdx + "done:".length).replace(/^['",\s]+/, "").trim();
    if (after) s = after;
  }
  s = stripLeadingReasoningLines(s);
  if (/^(we need to|i need to|need to|probably|unclear|hard to guess|maybe\b|might be\b)/i.test(s)) {
    const anchors = [
      /\bHere(?:'s| is)\b/i,
      /\bIt looks like\b/i,
      /\bIn\s+`?Cargo\.toml`?\b/i,
      /\bThe\s+(?:package|project|repository)\b/i,
    ];
    let best = -1;
    for (const re of anchors) {
      const m = re.exec(s);
      if (!m) continue;
      const idx = m.index ?? -1;
      if (idx <= 0) continue;
      if (best < 0 || idx < best) best = idx;
    }
    if (best > 0) s = s.slice(best).trim();
    if (best < 0) return "";
  }
  return s;
}

export function buildExecutionEvidenceReply({ summary, artifacts, executionVerified }) {
  if (executionVerified !== true) {
    return "Execution is still pending verification; no completion claim until runtime evidence is confirmed.";
  }
  const touched = Array.isArray(artifacts?.touched_files) ? artifacts.touched_files : [];
  const fileCount = touched.length;
  const tools = new Set();
  for (const row of touched) {
    if (!isRecordValue(row)) continue;
    const rowTools = Array.isArray(row.tools) ? row.tools : [];
    for (const tool of rowTools) {
      if (isStringValue(tool) && tool.trim()) tools.add(tool.trim());
    }
  }
  const toolList = [...tools].sort();
  const summaryLine = cleanedWorkerSummary(summary) || "Completed.";
  const evidence = [];
  if (fileCount > 0) evidence.push(`${fileCount} file${fileCount === 1 ? "" : "s"} touched`);
  if (toolList.length > 0) evidence.push(`tools: ${toolList.join(", ")}`);
  if (evidence.length === 0) return summaryLine;
  return `${summaryLine}\n\nEvidence: ${evidence.join(" · ")}.`;
}
