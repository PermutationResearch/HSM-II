/**
 * Server-side NDJSON stream for operator chat: proxies Company OS runtime SSE (tool events)
 * while worker dispatch runs, and emits Claude Code–compatible `stream_event` lines
 * (Anthropic Messages API shapes: message_start, content_block_delta, message_stop) on the
 * OpenRouter streaming path. Legacy `{ type: "delta" }` is omitted there to avoid double text;
 * the client consumes `stream_event` first and still accepts `delta` if present.
 *
 * When dispatch still goes to the worker (skills / execution / no key), an optional **companion**
 * OpenRouter stream runs in parallel (serialized with runtime SSE) so the rail shows live
 * `stream_event` text while tools run. Disable with `HSM_DISABLE_WORKER_COMPANION_STREAM=1`.
 */

import {
  AGENT_TOOL_DEFINITIONS,
  buildCompactedContextBundle,
  buildStrictToolFlowTrace,
  buildSystemPrompt,
  CHAT_MODEL,
  compactNotesForLlm,
  deriveToolExecutionPolicy,
  detectSkillDispatch,
  dispatchSkillToWorker,
  executeAgentTool,
  finalizeAgentRun,
  createAgentRun,
  fetchWorkspaceFile,
  looksLikeExecutionIntent,
  OR_BASE,
  parseOptimizeCommand,
  readOpenRouterApiKey,
  resolveAgentForPersona,
  saveCompactionToMemory,
  type AgentToolResult,
  type WorkerDispatchResult,
  UPSTREAM,
  upsertThreadSessionState,
} from "@/app/lib/agent-chat-server";
import {
  anthropicContentBlockStartText,
  anthropicContentBlockStartToolUse,
  anthropicContentBlockStop,
  anthropicContentBlockStopAt,
  anthropicMessageDelta,
  anthropicMessageStart,
  anthropicMessageStop,
  anthropicTextDelta,
  anthropicToolInputDelta,
  wrapSdkStreamEvent,
} from "@/app/lib/claude-stream-shape";
import { asObject } from "@/app/lib/runtime-contract";
import { runCommanderOrchestration, deriveMissionOrder } from "@/app/lib/agent-orchestrator";

export type AgentChatRequestBody = {
  taskId: string;
  persona: string;
  companyId?: string;
  title?: string;
  role?: string;
  notes: Array<{ at: string; actor: string; text: string }>;
};

export type NdjsonLineWriter = (obj: Record<string, unknown>) => Promise<void>;
type RuntimePayloadHandler = (payload: Record<string, unknown>) => void | Promise<void>;

type MutableRunArtifact = {
  path: string;
  callCount: number;
  tools: Set<string>;
  lastTool: string;
  beforeSnapshot: string | null;
  afterSnapshot: string | null;
  updatedAt: string;
};

type RunArtifactsPayload = {
  version: number;
  generated_at: string;
  touched_files: Array<{
    path: string;
    call_count: number;
    tools: string[];
    last_tool: string;
    before_snapshot: string | null;
    after_snapshot: string | null;
    updated_at: string;
  }>;
};

const ARTIFACT_SNAPSHOT_MAX_CHARS = 800;

function truncateSnapshot(input: unknown): string | null {
  if (typeof input !== "string") return null;
  const trimmed = input.trim();
  if (!trimmed) return null;
  return trimmed.length > ARTIFACT_SNAPSHOT_MAX_CHARS
    ? `${trimmed.slice(0, ARTIFACT_SNAPSHOT_MAX_CHARS)}…`
    : trimmed;
}

function extractPathFromInput(input: Record<string, unknown> | null): string | null {
  if (!input) return null;
  const raw = typeof input.path === "string" ? input.path : typeof input.file_path === "string" ? input.file_path : "";
  const p = raw.trim().replace(/^\.\/+/, "");
  return p.length > 0 ? p : null;
}

function captureRunArtifactFromRuntime(payload: Record<string, unknown>, bag: Map<string, MutableRunArtifact>) {
  const eventType = typeof payload.event_type === "string" ? payload.event_type : "";
  if (eventType !== "tool_start") return;
  const toolName = typeof payload.tool_name === "string" ? payload.tool_name.trim() : "";
  if (!toolName) return;
  const input = asObject(payload.input);
  const path = extractPathFromInput(input);
  if (!path) return;
  const now = new Date().toISOString();
  const existing = bag.get(path);
  const rec: MutableRunArtifact =
    existing ??
    ({
      path,
      callCount: 0,
      tools: new Set<string>(),
      lastTool: toolName,
      beforeSnapshot: null,
      afterSnapshot: null,
      updatedAt: now,
    } satisfies MutableRunArtifact);

  rec.callCount += 1;
  rec.tools.add(toolName);
  rec.lastTool = toolName;
  rec.updatedAt = now;

  if (toolName === "edit") {
    rec.beforeSnapshot =
      truncateSnapshot(input?.oldText) ?? truncateSnapshot(input?.old_string) ?? rec.beforeSnapshot;
    rec.afterSnapshot =
      truncateSnapshot(input?.newText) ?? truncateSnapshot(input?.new_string) ?? rec.afterSnapshot;
  } else if (toolName === "write") {
    rec.afterSnapshot = truncateSnapshot(input?.content) ?? rec.afterSnapshot;
  } else if (toolName === "delete") {
    rec.afterSnapshot = "";
  }

  bag.set(path, rec);
}

function serializeRunArtifacts(bag: Map<string, MutableRunArtifact>): RunArtifactsPayload | null {
  if (bag.size === 0) return null;
  const touched = [...bag.values()]
    .sort((a, b) => a.path.localeCompare(b.path))
    .map((x) => ({
      path: x.path,
      call_count: x.callCount,
      tools: [...x.tools].sort(),
      last_tool: x.lastTool,
      before_snapshot: x.beforeSnapshot,
      after_snapshot: x.afterSnapshot,
      updated_at: x.updatedAt,
    }));
  return {
    version: 1,
    generated_at: new Date().toISOString(),
    touched_files: touched,
  };
}

async function patchRunArtifactsMeta(
  companyId: string,
  runId: string | null | undefined,
  artifacts: RunArtifactsPayload | null,
): Promise<void> {
  if (!runId || !artifacts) return;
  try {
    const runRes = await fetch(`${UPSTREAM}/api/company/companies/${companyId}/agent-runs/${runId}`);
    if (!runRes.ok) return;
    const runJson = (await runRes.json().catch(() => ({}))) as { run?: { meta?: Record<string, unknown> } };
    const currentMeta = asObject(runJson.run?.meta) ?? {};
    const mergedMeta: Record<string, unknown> = {
      ...currentMeta,
      run_artifacts: artifacts,
    };
    await fetch(`${UPSTREAM}/api/company/companies/${companyId}/agent-runs/${runId}`, {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ meta: mergedMeta }),
    });
  } catch {
    // Best-effort only.
  }
}

/** Serialize writes so parallel `streamOpenRouterChat` + SSE mirror cannot interleave NDJSON lines. */
function createSerializedNdjsonWriter(write: NdjsonLineWriter): NdjsonLineWriter {
  let chain: Promise<void> = Promise.resolve();
  return async (obj) => {
    chain = chain.then(() => write(obj));
    await chain;
  };
}

function workerCompanionSystemPrompt(
  persona: string,
  kind: "skill" | "operator_execution",
  skillSlug: string | null,
): string {
  if (kind === "skill" && skillSlug) {
    return `You are ${persona} in the Company OS operator chat. The operator invoked skill \`${skillSlug}\`; a separate worker runtime is executing it (tools, checkout, telemetry). Stream a concise reply in character: acknowledge the skill, describe what this class of work usually involves at a high level, and say that concrete tool traces appear as separate live events in the UI. Do not invent tool outputs, file contents, or command results you have not been shown.`;
  }
  return `You are ${persona} in the Company OS operator chat. The operator message is being handled by a leased worker (tools, task checkout). Stream a concise reply: acknowledge the request, outline your reasoning and next checks at a high level, and state that tool/runtime events stream separately—never fabricate shell output, paths, or file contents.`;
}

/** Read Company OS runtime SSE and emit each `data:` JSON payload as `{ type: "runtime", payload }`. */
export async function forwardRuntimeSseAsNdjson(
  upstreamBase: string,
  signal: AbortSignal,
  write: NdjsonLineWriter,
  onRuntimePayload?: RuntimePayloadHandler,
): Promise<void> {
  const url = `${upstreamBase.replace(/\/+$/, "")}/api/company/runtime/events/stream`;
  let res: Response;
  try {
    res = await fetch(url, {
      headers: { Accept: "text/event-stream" },
      signal,
    });
  } catch {
    return;
  }
  if (!res.ok || !res.body) return;

  const reader = res.body.getReader();
  const dec = new TextDecoder();
  let buf = "";
  for (;;) {
    let chunk: ReadableStreamReadResult<Uint8Array>;
    try {
      chunk = await reader.read();
    } catch {
      break;
    }
    if (chunk.done) break;
    buf += dec.decode(chunk.value, { stream: true });
    for (;;) {
      const sep = buf.indexOf("\n\n");
      if (sep < 0) break;
      const block = buf.slice(0, sep);
      buf = buf.slice(sep + 2);
      for (const line of block.split("\n")) {
        const t = line.trim();
        if (!t.startsWith("data:")) continue;
        const data = t.slice(5).trim();
        if (!data || data === "[DONE]") continue;
        try {
          const payload = JSON.parse(data) as Record<string, unknown>;
          if (onRuntimePayload) {
            try {
              await onRuntimePayload(payload);
            } catch {
              // Best-effort observer callback.
            }
          }
          const et = typeof payload.event_type === "string" ? payload.event_type : "";
          const inner = payload.stream_event;
          if (et === "stream_event" && inner != null && typeof inner === "object") {
            await write(wrapSdkStreamEvent(inner as Record<string, unknown>) as Record<string, unknown>);
          } else {
            if ((et === "tool_start" || et === "tool_start_delta") && typeof payload.tool_name === "string") {
              await write({
                type: et,
                tool_name: payload.tool_name,
                call_id: typeof payload.call_id === "string" ? payload.call_id : null,
                input: payload.input ?? null,
              });
            }
            await write({ type: "runtime", payload });
          }
        } catch {
          await write({ type: "runtime_raw", text: data });
        }
      }
    }
  }
}

// ─── Agentic loop: OpenRouter function-calling with dedicated tool execution ──

type ToolCallAccumulator = { id: string; name: string; argJson: string };
type AssembledToolCall = { id: string; name: string; arguments: Record<string, unknown> };

export type TurnResult = {
  text: string;
  toolCalls: AssembledToolCall[];
  finishReason: string;
};

export type { AssembledToolCall };

/**
 * Single LLM turn with optional function-calling support.
 * Emits Anthropic-shaped stream events (text + tool_use content blocks).
 * Returns assembled tool calls when finish_reason is "tool_calls".
 */
export async function streamOpenRouterChatTurn(params: {
  apiKey: string;
  messages: Record<string, unknown>[];
  maxTokens: number;
  temperature: number;
  tools?: readonly unknown[];
  write: NdjsonLineWriter;
  /** Starting content-block index; text block is 0, tool_use blocks start at 1. */
  blockOffset?: number;
}): Promise<TurnResult> {
  const { apiKey, messages, maxTokens, temperature, tools, write, blockOffset = 0 } = params;

  const res = await fetch(`${OR_BASE}/chat/completions`, {
    method: "POST",
    headers: {
      Authorization: `Bearer ${apiKey}`,
      "Content-Type": "application/json",
      "HTTP-Referer": "https://hsm.ai",
      "X-Title": "HSM Company Console",
    },
    body: JSON.stringify({
      model: CHAT_MODEL,
      messages,
      max_tokens: maxTokens,
      temperature,
      stream: true,
      // One tool call per turn: the model observes each result before choosing
      // the next action, mirroring the classic Reason→Tool→Observe→Reason loop.
      ...(tools && tools.length > 0
        ? { tools, parallel_tool_calls: false }
        : {}),
    }),
  });

  if (!res.ok || !res.body) {
    const errText = await res.text().catch(() => res.statusText);
    throw new Error(`LLM ${res.status}: ${errText}`);
  }

  await write(wrapSdkStreamEvent(anthropicMessageStart(CHAT_MODEL)) as Record<string, unknown>);
  await write(wrapSdkStreamEvent(anthropicContentBlockStartText()) as Record<string, unknown>);

  const reader = res.body.getReader();
  const dec = new TextDecoder();
  let buf = "";
  let fullText = "";
  let finishReason = "";
  let textBlockOpen = true;

  // Accumulate tool call JSON across streaming chunks (keyed by tool index).
  const accumulators = new Map<number, ToolCallAccumulator>();

  const processData = async (data: string) => {
    if (!data || data === "[DONE]") return;
    let j: Record<string, unknown>;
    try { j = JSON.parse(data) as Record<string, unknown>; } catch { return; }
    const choices = Array.isArray(j.choices) ? j.choices : [];
    const ch0 = asObject(choices[0]);
    if (!ch0) return;
    const fr = typeof ch0.finish_reason === "string" ? ch0.finish_reason : "";
    if (fr) finishReason = fr;
    const delta = asObject(ch0.delta);
    if (!delta) return;

    // Text content
    const piece = typeof delta.content === "string" ? delta.content : "";
    if (piece) {
      if (!textBlockOpen) {
        // Reopen text block if it was closed for a tool_use
        await write(wrapSdkStreamEvent(anthropicContentBlockStartText()) as Record<string, unknown>);
        textBlockOpen = true;
      }
      fullText += piece;
      await write(wrapSdkStreamEvent(anthropicTextDelta(piece)) as Record<string, unknown>);
    }

    // Tool call deltas (OpenRouter / OpenAI format)
    const tcDeltas = Array.isArray(delta.tool_calls) ? delta.tool_calls : [];
    for (const tc of tcDeltas) {
      const tcObj = asObject(tc);
      if (!tcObj) continue;
      const idx = typeof tcObj.index === "number" ? tcObj.index : 0;
      const toolBlockIndex = blockOffset + 1 + idx;

      if (!accumulators.has(idx)) {
        const id = typeof tcObj.id === "string" ? tcObj.id : `call_${idx}_${Date.now()}`;
        const fnObj = asObject(tcObj.function);
        const name = typeof fnObj?.name === "string" ? fnObj.name : "";
        accumulators.set(idx, { id, name, argJson: "" });
        // Close text block before starting tool_use block
        if (textBlockOpen) {
          await write(wrapSdkStreamEvent(anthropicContentBlockStop()) as Record<string, unknown>);
          textBlockOpen = false;
        }
        await write(wrapSdkStreamEvent(anthropicContentBlockStartToolUse(toolBlockIndex, id, name)) as Record<string, unknown>);
      }

      const acc = accumulators.get(idx)!;
      const fnObj = asObject(tcObj.function);
      if (typeof fnObj?.name === "string" && fnObj.name && !acc.name) acc.name = fnObj.name;
      const argPiece = typeof fnObj?.arguments === "string" ? fnObj.arguments : "";
      if (argPiece) {
        acc.argJson += argPiece;
        await write(wrapSdkStreamEvent(anthropicToolInputDelta(toolBlockIndex, argPiece)) as Record<string, unknown>);
      }
    }
  };

  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    buf += dec.decode(value, { stream: true });
    const lines = buf.split("\n");
    buf = lines.pop() ?? "";
    for (const line of lines) {
      const t = line.trim();
      if (t.startsWith("data:")) await processData(t.slice(5).trim());
    }
  }
  const tail = buf.trim();
  if (tail.startsWith("data:")) await processData(tail.slice(5).trim());

  // Close open blocks
  if (textBlockOpen) await write(wrapSdkStreamEvent(anthropicContentBlockStop()) as Record<string, unknown>);
  for (const [idx] of accumulators) {
    await write(wrapSdkStreamEvent(anthropicContentBlockStopAt(blockOffset + 1 + idx)) as Record<string, unknown>);
  }
  await write(wrapSdkStreamEvent(anthropicMessageDelta()) as Record<string, unknown>);
  await write(wrapSdkStreamEvent(anthropicMessageStop()) as Record<string, unknown>);

  // Assemble complete tool calls
  const toolCalls: AssembledToolCall[] = [];
  for (const [, acc] of accumulators) {
    let args: Record<string, unknown> = {};
    try { args = JSON.parse(acc.argJson) as Record<string, unknown>; } catch { args = { _raw: acc.argJson }; }
    toolCalls.push({ id: acc.id, name: acc.name, arguments: args });
  }
  return { text: fullText, toolCalls, finishReason };
}

/**
 * Full agentic loop: LLM ↔ tool execution ↔ LLM, up to maxIterations.
 *
 * Each iteration:
 *   1. Streams assistant turn (text + tool_use blocks via Anthropic events).
 *   2. If finish_reason is "tool_calls": executes each tool via Company OS APIs,
 *      emits tool_start / tool_result NDJSON events, tracks artifacts, loops.
 *   3. Stops when finish_reason is "stop"/"end_turn" or no tool calls remain.
 */
async function runOpenRouterAgentLoop(params: {
  apiKey: string;
  initialMessages: Record<string, unknown>[];
  maxTokens: number;
  temperature: number;
  write: NdjsonLineWriter;
  companyId?: string;
  onArtifact?: (path: string, tool: string, before: string | null, after: string | null) => void;
  maxIterations?: number;
}): Promise<string> {
  const {
    apiKey,
    initialMessages,
    maxTokens,
    temperature,
    write,
    companyId,
    onArtifact,
    maxIterations = 12,
  } = params;

  const messages = [...initialMessages] as Record<string, unknown>[];
  let fullText = "";
  let blockOffset = 0;

  for (let iter = 0; iter < maxIterations; iter++) {
    if (iter > 0) {
      await write({ type: "phase", phase: "agent_iteration", iteration: iter + 1, max: maxIterations });
    }

    const turn = await streamOpenRouterChatTurn({
      apiKey,
      messages,
      maxTokens,
      temperature,
      tools: AGENT_TOOL_DEFINITIONS,
      write,
      blockOffset,
    });

    fullText += turn.text;

    if (turn.toolCalls.length === 0 || turn.finishReason !== "tool_calls") break;

    // Build assistant message with tool_calls (OpenAI format)
    messages.push({
      role: "assistant",
      content: turn.text || null,
      tool_calls: turn.toolCalls.map((tc) => ({
        id: tc.id,
        type: "function",
        function: { name: tc.name, arguments: JSON.stringify(tc.arguments) },
      })),
    });

    await write({
      type: "phase",
      phase: "tool_execution",
      iteration: iter + 1,
      tools: turn.toolCalls.map((tc) => ({ name: tc.name, id: tc.id })),
    });

    // Announce all tool calls immediately so the UI shows them in parallel.
    for (const tc of turn.toolCalls) {
      await write({ type: "tool_start", tool_name: tc.name, call_id: tc.id, input: tc.arguments });
    }

    // Capture before-snapshots for write tools (parallel read).
    const beforeSnaps = await Promise.all(
      turn.toolCalls.map(async (tc) => {
        const fp = typeof tc.arguments.file_path === "string" ? tc.arguments.file_path : null;
        if (fp && (tc.name === "Edit" || tc.name === "Write") && companyId) {
          const raw = await fetchWorkspaceFile(companyId, fp).catch(() => null);
          return raw ? raw.slice(0, ARTIFACT_SNAPSHOT_MAX_CHARS) : null;
        }
        return null;
      }),
    );

    // Execute all tools in parallel — the LLM already decided they are independent.
    const results: AgentToolResult[] = await Promise.all(
      turn.toolCalls.map((tc) =>
        companyId
          ? executeAgentTool(companyId, tc.name, tc.arguments)
          : Promise.resolve({ output: `Tool ${tc.name} requires company context`, isError: true }),
      ),
    );

    // Capture after-snapshots and record artifacts (parallel read, then sync emit).
    const afterSnaps = await Promise.all(
      turn.toolCalls.map(async (tc, i) => {
        const fp = typeof tc.arguments.file_path === "string" ? tc.arguments.file_path : null;
        if (fp && (tc.name === "Edit" || tc.name === "Write") && companyId && !results[i].isError) {
          const raw = await fetchWorkspaceFile(companyId, fp).catch(() => null);
          return raw ? raw.slice(0, ARTIFACT_SNAPSHOT_MAX_CHARS) : null;
        }
        return null;
      }),
    );

    // Emit results and register artifacts in call order (preserves determinism).
    for (let t = 0; t < turn.toolCalls.length; t++) {
      const tc = turn.toolCalls[t];
      const result = results[t];
      const fp = typeof tc.arguments.file_path === "string" ? tc.arguments.file_path : null;

      await write({
        type: "tool_result",
        tool_name: tc.name,
        call_id: tc.id,
        output: result.output.slice(0, 2000),
        is_error: result.isError,
      });

      if (fp && (tc.name === "Edit" || tc.name === "Write") && !result.isError) {
        onArtifact?.(fp, tc.name.toLowerCase(), beforeSnaps[t], afterSnaps[t]);
      } else if (fp && tc.name === "Read") {
        onArtifact?.(fp, "read", null, null);
      }

      // Add tool result message (OpenAI "tool" role) — must be in call order.
      messages.push({ role: "tool", tool_call_id: tc.id, content: result.output.slice(0, 8000) });
    }

    // Bump block offset so next iteration's content blocks have unique indices
    blockOffset += 1 + turn.toolCalls.length;
  }

  // If the loop exhausted maxIterations while still calling tools, force one
  // final no-tools turn so the model can summarise what it found.
  if (!fullText.trim()) {
    await write({ type: "phase", phase: "agent_iteration_final_summary" });
    messages.push({
      role: "user",
      content:
        "You have used the allowed tool budget. Summarise what you found so far and give your final answer now — no more tool calls.",
    });
    const summary = await streamOpenRouterChatTurn({
      apiKey,
      messages,
      maxTokens,
      temperature,
      // No tools — forces a text response
      write,
      blockOffset,
    });
    fullText = summary.text;
  }

  return fullText;
}

// ─── Legacy simple chat stream (used for companion/sidecar streams only) ─────

async function streamOpenRouterChat(params: {
  apiKey: string;
  messages: Array<{ role: "system" | "user" | "assistant"; content: string }>;
  maxTokens: number;
  temperature: number;
  write: NdjsonLineWriter;
}): Promise<string> {
  const { apiKey, messages, maxTokens, temperature, write } = params;
  const res = await fetch(`${OR_BASE}/chat/completions`, {
    method: "POST",
    headers: {
      Authorization: `Bearer ${apiKey}`,
      "Content-Type": "application/json",
      "HTTP-Referer": "https://hsm.ai",
      "X-Title": "HSM Company Console",
    },
    body: JSON.stringify({
      model: CHAT_MODEL,
      messages,
      max_tokens: maxTokens,
      temperature,
      stream: true,
    }),
  });

  if (!res.ok || !res.body) {
    const errText = await res.text().catch(() => res.statusText);
    throw new Error(`LLM ${res.status}: ${errText}`);
  }

  await write(wrapSdkStreamEvent(anthropicMessageStart(CHAT_MODEL)) as Record<string, unknown>);
  await write(wrapSdkStreamEvent(anthropicContentBlockStartText()) as Record<string, unknown>);

  const reader = res.body.getReader();
  const dec = new TextDecoder();
  let buf = "";
  let full = "";
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    buf += dec.decode(value, { stream: true });
    const lines = buf.split("\n");
    buf = lines.pop() ?? "";
    for (const line of lines) {
      const t = line.trim();
      if (!t.startsWith("data:")) continue;
      const data = t.slice(5).trim();
      if (data === "[DONE]") continue;
      try {
        const j = JSON.parse(data) as Record<string, unknown>;
        const choices = Array.isArray(j.choices) ? j.choices : [];
        const ch0 = asObject(choices[0]);
        const delta = asObject(ch0?.delta);
        const piece = typeof delta?.content === "string" ? delta.content : "";
        if (piece) {
          full += piece;
          await write(wrapSdkStreamEvent(anthropicTextDelta(piece)) as Record<string, unknown>);
        }
      } catch {
        /* skip malformed chunk */
      }
    }
  }
  const tail = buf.trim();
  if (tail.startsWith("data:")) {
    const data = tail.slice(5).trim();
    if (data && data !== "[DONE]") {
      try {
        const j = JSON.parse(data) as Record<string, unknown>;
        const choices = Array.isArray(j.choices) ? j.choices : [];
        const ch0 = asObject(choices[0]);
        const delta = asObject(ch0?.delta);
        const piece = typeof delta?.content === "string" ? delta.content : "";
        if (piece) {
          full += piece;
          await write(wrapSdkStreamEvent(anthropicTextDelta(piece)) as Record<string, unknown>);
        }
      } catch {
        /* ignore */
      }
    }
  }
  await write(wrapSdkStreamEvent(anthropicContentBlockStop()) as Record<string, unknown>);
  await write(wrapSdkStreamEvent(anthropicMessageDelta()) as Record<string, unknown>);
  await write(wrapSdkStreamEvent(anthropicMessageStop()) as Record<string, unknown>);
  return full;
}

async function withRuntimeMirror(
  upstream: string,
  write: NdjsonLineWriter,
  work: () => Promise<void>,
  onRuntimePayload?: RuntimePayloadHandler,
): Promise<void> {
  const ac = new AbortController();
  const mirror = forwardRuntimeSseAsNdjson(upstream, ac.signal, write, onRuntimePayload);
  try {
    await work();
  } finally {
    ac.abort();
  }
  await mirror.catch(() => {});
}

/**
 * Full operator-chat pipeline writing NDJSON lines (same branching as POST /api/agent-chat-reply).
 */
export async function runAgentChatNdjsonStream(body: AgentChatRequestBody, write: NdjsonLineWriter): Promise<void> {
  const { taskId, persona, companyId, notes } = body;
  const lastOperatorText = [...notes].reverse().find((n) => n.actor === "operator")?.text ?? "";

  let agentRegistryId: string | undefined;
  let agentAdapterConfig: Record<string, unknown> | null = null;
  let detectedSkill: string | null = null;

  if (companyId) {
    const { agentRegistryId: aid, allKnownSlugs, agentAdapterConfig: cfg } = await resolveAgentForPersona(
      companyId,
      persona,
    );
    agentRegistryId = aid;
    agentAdapterConfig = cfg;
    detectedSkill = detectSkillDispatch(notes, allKnownSlugs);
  }

  const strictFlow = companyId ? await buildStrictToolFlowTrace(companyId, lastOperatorText) : null;

  if (detectedSkill && companyId) {
    await write({ type: "phase", phase: "skill_dispatch", skill: detectedSkill });
    const policy = deriveToolExecutionPolicy(agentAdapterConfig);
    const compact = await buildCompactedContextBundle({
      companyId,
      taskId,
      agentRegistryId,
      budgetBytes: 5200,
    });
    const companionOptOut = process.env.HSM_DISABLE_WORKER_COMPANION_STREAM === "1";
    const workerCompanionEnabled = process.env.HSM_WORKER_COMPANION_STREAM !== "0";
    const companionKey = companionOptOut || !workerCompanionEnabled ? undefined : readOpenRouterApiKey();
    await write({
      type: "phase",
      phase: "skill_dispatch_runtime",
      live_companion_stream: !!companionKey,
    });
    const ser = createSerializedNdjsonWriter(write);
    const runArtifacts = new Map<string, MutableRunArtifact>();
    let result: WorkerDispatchResult | undefined;
    await withRuntimeMirror(
      UPSTREAM,
      ser,
      async () => {
      const dispatchPromise = dispatchSkillToWorker({
        companyId,
        taskId,
        persona,
        skillSlug: detectedSkill,
        externalSystem: "worker-dispatch",
        persistAgentNote: true,
        waitForTelemetryMs: 120_000,
        requireWorkerEvidence: true,
        runSummary: `Skill turn via agent loop runtime: ${detectedSkill}`,
        dispatchNoteText: `Running \`${detectedSkill}\` in worker agent loop runtime.`,
        extraMeta: {
          trigger: "operator_chat",
          operator_message: lastOperatorText.slice(0, 600),
          loop_state: "running",
          strict_tool_flow: strictFlow,
          tool_execution_policy: policy,
          compact_context: {
            bytes: compact.bytes,
            sections: compact.sections,
            text: compact.compactText,
          },
        },
      });
      if (companionKey) {
        const companion = streamOpenRouterChat({
          apiKey: companionKey,
          messages: [
            { role: "system", content: workerCompanionSystemPrompt(persona, "skill", detectedSkill) },
            { role: "user", content: lastOperatorText.slice(0, 8000) },
          ],
          maxTokens: 640,
          temperature: 0.45,
          write: ser,
        }).catch(() => "");
        const [, r] = await Promise.all([companion, dispatchPromise]);
        result = r;
      } else {
        result = await dispatchPromise;
      }
      },
      (payload) => captureRunArtifactFromRuntime(payload, runArtifacts),
    );
    await patchRunArtifactsMeta(companyId, result?.runId, serializeRunArtifacts(runArtifacts));
    if (!result || result.ok !== true) {
      const r = result;
      await write({
        type: "error",
        message: r && r.ok === false ? r.error : "dispatch failed",
        run_id: r ? r.runId ?? undefined : undefined,
        http_status: r && r.ok === false ? r.httpStatus : undefined,
      });
      return;
    }
    await upsertThreadSessionState({
      companyId,
      persona,
      taskId,
      runId: result.runId ?? undefined,
      state: {
        mode: "skill",
        skill: detectedSkill,
        loop_state: result.status === "running" ? "running" : "completed",
        compact_bytes: compact.bytes,
      },
    });
    await write({
      type: "done",
      ok: true,
      reply: result.finalized
        ? `Completed \`${detectedSkill}\` in worker agent runtime.`
        : `Dispatched \`${detectedSkill}\` to worker runtime. Waiting for completion evidence.`,
      at: new Date().toISOString(),
      run_id: result.runId,
      skill: detectedSkill,
      status: result.status,
      execution_mode: result.executionMode,
      worker_evidence: result.workerEvidence,
      execution_verified: result.executionVerified,
      finalized: result.finalized,
    });
    return;
  }

  if (!detectedSkill && companyId) {
    const optimize = parseOptimizeCommand(lastOperatorText);
    if (optimize) {
      await write({ type: "phase", phase: "optimize", optimize_kind: optimize.kind });
      const compact = await buildCompactedContextBundle({
        companyId,
        taskId,
        agentRegistryId,
        budgetBytes: 5200,
      });
      const policy = deriveToolExecutionPolicy(agentAdapterConfig);
      const optimizeRunId = await createAgentRun(companyId, agentRegistryId, taskId, "optimize_anything", {
        externalSystem: "optimize-chat",
        executionMode: "pending",
        summary: `Optimize command: ${lastOperatorText.slice(0, 140)}`,
      });
      if (!optimizeRunId) {
        await write({ type: "error", message: "Failed to create optimize run" });
        return;
      }

      let endpoint = `${UPSTREAM}/api/optimize`;
      let optimizeBody: Record<string, unknown> = {
        artifact: {
          kind: "company_task",
          company_id: companyId,
          task_id: taskId,
          persona,
          request: lastOperatorText,
        },
      };
      if (optimize.kind === "plan") {
        endpoint = `${UPSTREAM}/api/plan/optimize`;
        optimizeBody = { step_index: optimize.stepIndex };
      } else if (optimize.kind === "signature") {
        endpoint = `${UPSTREAM}/api/dspy/optimize`;
        optimizeBody = { signature_name: optimize.signatureName };
      }

      const optRes = await fetch(endpoint, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(optimizeBody),
      });
      const optRaw = await optRes.json().catch(() => ({}));
      const optObj = asObject(optRaw);
      const optJson = {
        error: typeof optObj?.error === "string" ? optObj.error : undefined,
        result: typeof optObj?.result === "string" ? optObj.result : undefined,
      };
      if (!optRes.ok) {
        await finalizeAgentRun(companyId, optimizeRunId, `Optimize failed: ${optJson.error ?? optRes.statusText}`, "error");
        await write({ type: "error", message: optJson.error ?? "optimize failed" });
        return;
      }

      const optimizeReply =
        optimize.kind === "plan"
          ? `Optimization started for plan step ${optimize.stepIndex}.`
          : optimize.kind === "signature"
            ? `DSPy optimization started for signature "${optimize.signatureName}".`
            : "OptimizeAnything session started for this task.";
      await fetch(`${UPSTREAM}/api/company/companies/${companyId}/agent-runs/${optimizeRunId}`, {
        method: "PATCH",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          meta: {
            skill: "optimize_anything",
            triggered_by: "optimize-chat",
            execution_mode: "worker",
            loop_state: "completed",
            strict_tool_flow: strictFlow,
            operator_message: lastOperatorText.slice(0, 1000),
            tool_execution_policy: policy,
            compact_context: {
              bytes: compact.bytes,
              sections: compact.sections,
              text: compact.compactText,
            },
          },
        }),
      }).catch(() => {});
      await finalizeAgentRun(companyId, optimizeRunId, optimizeReply, "success");
      await upsertThreadSessionState({
        companyId,
        persona,
        taskId,
        runId: optimizeRunId,
        state: {
          mode: `optimize:${optimize.kind}`,
          loop_state: "completed",
          compact_bytes: compact.bytes,
        },
      });
      const noteRes = await fetch(`${UPSTREAM}/api/company/tasks/${taskId}/stigmergic-note`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ text: optimizeReply, actor: persona }),
      });
      const noteRaw = await noteRes.json().catch(() => ({}));
      const noteObj = asObject(noteRaw);
      await write({
        type: "done",
        ok: true,
        reply: optimizeReply,
        at: new Date().toISOString(),
        run_id: optimizeRunId,
        skill: `optimize:${optimize.kind}`,
        context_notes: noteObj?.context_notes,
      });
      return;
    }
  }

  if (!detectedSkill && companyId) {
    const openRouterKey = readOpenRouterApiKey();
    const executionIntent = looksLikeExecutionIntent(lastOperatorText);
    const forceWorkerDispatch = process.env.HSM_FORCE_OPERATOR_WORKER_DISPATCH === "1";
    const routeWorker = forceWorkerDispatch || !openRouterKey;
    if (routeWorker) {
      const companionOptOut = process.env.HSM_DISABLE_WORKER_COMPANION_STREAM === "1";
      const workerCompanionEnabled = process.env.HSM_WORKER_COMPANION_STREAM !== "0";
      const sidecarKey = companionOptOut || !workerCompanionEnabled ? undefined : openRouterKey;
      await write({
        type: "phase",
        phase: "operator_chat_worker",
        execution_intent: executionIntent,
        force_worker_dispatch: forceWorkerDispatch,
        openrouter_configured: !!openRouterKey,
        token_stream: !!sidecarKey,
        companion_sidecar: !!sidecarKey,
        reason: forceWorkerDispatch
          ? "forced_worker_dispatch"
          : "missing_openrouter_key_in_next_env",
      });
      const policy = deriveToolExecutionPolicy(agentAdapterConfig);
      const compact = await buildCompactedContextBundle({
        companyId,
        taskId,
        agentRegistryId,
        budgetBytes: 5200,
      });
      const dispatchNoteText =
        !executionIntent && !openRouterKey
          ? "Routed to worker — no OpenRouter key in this Next.js process, so this panel cannot stream answer tokens. Set OPENROUTER_API_KEY (or HSM_OPENROUTER_API_KEY) for web/company-console and restart, or put it in the repo-root .env (loaded by next.config). Worker is still running in the background."
          : "Routed this turn through the worker agent loop runtime.";
      const ser = createSerializedNdjsonWriter(write);
      const runArtifacts = new Map<string, MutableRunArtifact>();
      let result: WorkerDispatchResult | undefined;
      await withRuntimeMirror(
        UPSTREAM,
        ser,
        async () => {
        const dispatchPromise = dispatchSkillToWorker({
          companyId,
          taskId,
          persona,
          skillSlug: "operator-chat",
          externalSystem: "worker-dispatch-chat",
          persistAgentNote: true,
          waitForTelemetryMs: 120_000,
          requireWorkerEvidence: true,
          runSummary: `Operator turn via agent loop runtime: ${lastOperatorText.slice(0, 120)}`,
          dispatchNoteText,
          extraMeta: {
            trigger: "operator_chat",
            operator_message: lastOperatorText.slice(0, 1000),
            intent: executionIntent ? "execution" : "analysis",
            loop_state: "running",
            strict_tool_flow: strictFlow,
            tool_execution_policy: policy,
            compact_context: {
              bytes: compact.bytes,
              sections: compact.sections,
              text: compact.compactText,
            },
          },
        });
        if (sidecarKey) {
          const companion = streamOpenRouterChat({
            apiKey: sidecarKey,
            messages: [
              {
                role: "system",
                content: workerCompanionSystemPrompt(persona, "operator_execution", null),
              },
              { role: "user", content: lastOperatorText.slice(0, 8000) },
            ],
            maxTokens: 768,
            temperature: 0.45,
            write: ser,
          }).catch(() => "");
          const [, r] = await Promise.all([companion, dispatchPromise]);
          result = r;
        } else {
          result = await dispatchPromise;
        }
        },
        (payload) => captureRunArtifactFromRuntime(payload, runArtifacts),
      );
      await patchRunArtifactsMeta(companyId, result?.runId, serializeRunArtifacts(runArtifacts));
      if (!result || result.ok !== true) {
        const r = result;
        await write({
          type: "error",
          message: r && r.ok === false ? r.error : "dispatch failed",
          run_id: r ? r.runId ?? undefined : undefined,
          http_status: r && r.ok === false ? r.httpStatus : undefined,
        });
        return;
      }
      await upsertThreadSessionState({
        companyId,
        persona,
        taskId,
        runId: result.runId ?? undefined,
        state: {
          mode: "operator_chat_turn",
          loop_state: result.status === "running" ? "running" : "completed",
          compact_bytes: compact.bytes,
        },
      });
      await write({
        type: "done",
        ok: true,
        at: new Date().toISOString(),
        run_id: result.runId,
        skill: "worker-agent-loop",
        status: result.status,
        execution_mode: result.executionMode,
        worker_evidence: result.workerEvidence,
        execution_verified: result.executionVerified,
        finalized: result.finalized,
        streaming: true,
      });
      return;
    }
    await write({ type: "phase", phase: "openrouter_llm", chat_mode: "conversational_company" });
  }

  const key = readOpenRouterApiKey();
  if (!key) {
    await write({
      type: "error",
      message:
        "OpenRouter API key not configured for Next.js (set OPENROUTER_API_KEY or HSM_OPENROUTER_API_KEY in web/company-console/.env.local or repo-root .env).",
    });
    return;
  }

  await write({ type: "phase", phase: "openrouter_llm" });
  const system = await Promise.race([
    buildSystemPrompt(persona, companyId, detectedSkill, taskId, "operator_chat"),
    new Promise<string>((resolve) =>
      setTimeout(() => resolve(`You are ${persona}, an AI agent. Be concise and in-character.`), 7000),
    ),
  ]);
  let enrichedSystem = system;
  if (companyId) {
    const [taskCtxData, threadData] = await Promise.all([
      fetch(`${UPSTREAM}/api/company/tasks/${taskId}/llm-context`).then((r) => r.json()).catch(() => null),
      agentRegistryId
        ? fetch(`${UPSTREAM}/api/company/companies/${companyId}/agents/${agentRegistryId}/operator-thread`)
            .then((r) => r.json())
            .catch(() => null)
        : Promise.resolve(null),
    ]);
    const addon = (taskCtxData as { combined_system_addon?: string } | null)?.combined_system_addon ?? "";
    const compactDigest = (threadData as { compact_digest?: string } | null)?.compact_digest ?? "";
    const compact = [
      compactDigest ? `## Operator Thread Digest\n${compactDigest.slice(0, 1800)}` : "",
      addon ? `## Task LLM Context (Compacted)\n${addon.slice(0, 2800)}` : "",
    ]
      .filter(Boolean)
      .join("\n\n");
    if (compact) {
      enrichedSystem = `${system}\n\n${compact}`;
    }
  }

  // Compact the note history if it has grown large — keeps LLM cost/latency
  // bounded and avoids context-window overflows on long operator threads.
  const compaction = compactNotesForLlm(notes);
  if (compaction.compacted) {
    await write({
      type: "phase",
      phase: "context_compaction",
      notes_compacted: compaction.compactedCount,
      notes_kept: notes.length - compaction.compactedCount,
    });
    // Fold the prose summary into the system prompt so the model has the full
    // thread narrative without it counting against the message-turn budget.
    enrichedSystem = `${enrichedSystem}\n\n${compaction.compactionSummary}`;
    // Persist to supermemory so the history is searchable later.
    if (companyId && compaction.compactionSummary) {
      saveCompactionToMemory(companyId, taskId, persona, compaction.compactionSummary).catch(() => {});
    }
  }

  const messages = compaction.messageHistory;

  if (messages.length === 0 || messages[messages.length - 1].role !== "user") {
    await write({ type: "error", message: "No operator message to respond to" });
    return;
  }

  // Full agentic loop with dedicated tool support (Read/Grep/Glob/Edit/Write).
  const runArtifacts = new Map<string, MutableRunArtifact>();
  const agentRunId = companyId
    ? await createAgentRun(companyId, agentRegistryId, taskId, "operator-chat-loop", {
        externalSystem: "agent-loop-direct",
        executionMode: "llm_simulated",
        summary: `Direct agent loop: ${lastOperatorText.slice(0, 120)}`,
      }).catch(() => null)
    : null;

  // Commander path: multi-agent orchestration for build/implement requests.
  // Detected by explicit trigger keywords; requires companyId + OpenRouter key.
  const commanderTrigger =
    companyId &&
    /\b(build|create|implement|make|develop|scaffold|generate)\b.{0,80}\b(app|application|feature|system|tool|service|project|game|site|platform)\b/i.test(
      lastOperatorText,
    );

  let reply: string;

  if (commanderTrigger) {
    await write({ type: "phase", phase: "commander_orchestration", mission_order_preview: lastOperatorText.slice(0, 120) });
    try {
      const missionOrder = deriveMissionOrder(lastOperatorText);
      const commanderReply = await runCommanderOrchestration({
        apiKey: key,
        missionOrder,
        companyId,
        write,
      });
      reply = commanderReply.trim() || "Mission orchestration complete. See Commander's Log in workspace.";
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      await write({ type: "error", message: `Commander orchestration failed: ${msg}` });
      return;
    }
  } else {
  try {
    reply = await runOpenRouterAgentLoop({
      apiKey: key,
      initialMessages: [
        { role: "system", content: enrichedSystem },
        ...messages,
      ] as Record<string, unknown>[],
      maxTokens: 2048,
      temperature: detectedSkill ? 0.4 : 0.65,
      write,
      companyId,
      maxIterations: 12,
      onArtifact: (path, tool, before, after) => {
        const now = new Date().toISOString();
        const existing = runArtifacts.get(path);
        const rec: MutableRunArtifact = existing ?? {
          path,
          callCount: 0,
          tools: new Set<string>(),
          lastTool: tool,
          beforeSnapshot: null,
          afterSnapshot: null,
          updatedAt: now,
        };
        rec.callCount += 1;
        rec.tools.add(tool);
        rec.lastTool = tool;
        rec.updatedAt = now;
        if (before !== null) rec.beforeSnapshot = truncateSnapshot(before);
        if (after !== null) rec.afterSnapshot = truncateSnapshot(after);
        runArtifacts.set(path, rec);
      },
    });
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e);
    await write({ type: "error", message: msg });
    return;
  }
  } // end else (non-commander path)

  reply = reply!.trim();
  if (!reply) {
    await write({ type: "error", message: "Empty response from LLM" });
    return;
  }

  // Persist artifacts and finalize the agent-run record.
  if (companyId && agentRunId) {
    await patchRunArtifactsMeta(companyId, agentRunId, serializeRunArtifacts(runArtifacts));
    const { finalizeAgentRun } = await import("@/app/lib/agent-chat-server");
    await finalizeAgentRun(companyId, agentRunId, reply.slice(0, 300), "success");
  }

  const artifactCount = runArtifacts.size;
  const noteRes = await fetch(`${UPSTREAM}/api/company/tasks/${taskId}/stigmergic-note`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ text: reply, actor: persona }),
  });
  const noteRaw = await noteRes.json().catch(() => ({}));
  const noteObj = asObject(noteRaw);

  await write({
    type: "done",
    ok: true,
    reply,
    at: new Date().toISOString(),
    run_id: agentRunId ?? undefined,
    skill: detectedSkill ?? undefined,
    context_notes: noteObj?.context_notes,
    artifacts: artifactCount > 0 ? serializeRunArtifacts(runArtifacts) : undefined,
  });
}
