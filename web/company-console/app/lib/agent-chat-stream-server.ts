/**
 * Server-side NDJSON stream for operator chat: proxies Company OS runtime SSE (tool events)
 * while worker dispatch runs, and emits Claude Code–compatible `stream_event` lines
 * (Anthropic Messages API shapes: message_start, content_block_delta, message_stop) on the
 * OpenRouter streaming path.
 *
 * Runtime telemetry is emitted strictly as `{ type: "runtime", payload }` NDJSON lines, where
 * `payload` matches **CompletionEvent** (see `src/runtime_control.rs` and
 * `services/claude-harness/src/types.ts` — same contract as the TypeScript Claude harness).
 * Only genuine model stream events are sent as Claude SDK-compatible `{ type: "stream_event", event }`.
 *
 * **Primary execution path** for “do work in the repo / company” turns: **`execute-worker`** on
 * `hsm_console` (same multi-turn tool telemetry as Claude Code–style loops). Conversational turns
 * keep their prompt policy here but call the authenticated Company OS runtime endpoint; Next does
 * not own provider credentials or a parallel model lifecycle.
 *
 * When dispatch still goes to the worker (skills / execution / no key), an optional **companion**
 * runtime-backed companion stream can run in parallel (serialized with runtime SSE) so the rail shows live
 * `stream_event` text while tools run. Companion is OFF by default; set
 * `HSM_WORKER_COMPANION_STREAM=1` to enable. You can force-disable with
 * `HSM_DISABLE_WORKER_COMPANION_STREAM=1`.
 * If enabled, set `HSM_WORKER_COMPANION_WITH_CODING=0` to skip sidecar narration on coding /
 * execution turns.
 */

import {
  fetchNotebookSourcesForQuery,
  formatNotebookSourcesPromptBlock,
  type NotebookSource,
} from "@/app/lib/notebook-sources";
import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";
import {
  buildCompactedContextBundle,
  buildStrictToolFlowTrace,
  buildSystemPrompt,
  classifyAgentChatOutcome,
  companyOsHarnessAddendum,
  compactNotesForLlm,
  recallRelevantArchivedNotes,
  deriveToolExecutionPolicy,
  detectSkillDispatch,
  dispatchSkillToWorker,
  finalizeAgentRun,
  createAgentRun,
  looksLikeExecutionIntent,
  looksLikeImplicitWorkspacePointer,
  looksLikeQuickToolIntent,
  looksLikePureAnswerRequest,
  normalizePureAnswerRequestPrompt,
  repairPureAnswerFormatting,
  looksLikeRepoInfoQuestion,
  looksLikeSkillsOrCatalogQuestion,
  looksLikeOperatorMetaQuestion,
  looksPurelyConversationalChitChat,
  operatorChatQuickToolPromptMode,
  executeTaskAction,
  operatorChatShouldRouteWorker,
  operatorChatTurnPlan,
  parseOptimizeCommand,
  parseSentinelReputationCommand,
  parseTaskManagementAction,
  querySentinelReputation,
  readCompanyRuntimeChatBackend,
  readAgentChatBackend,
  readJsonCapped,
  readTextCapped,
  resolveAgentForPersona,
  sanitizeWorkerMirrorText,
  saveCompactionToMemory,
  isThinHarnessModel,
  type WorkerDispatchResult,
  UPSTREAM,
  upsertThreadSessionState,
  workerLoopStateForStatus,
} from "@/app/lib/agent-chat-server";
import { resolveConsoleWorkerBackend } from "@/app/lib/agent-chat-integrations";
import { resolveProfileDispatchFromRequest } from "@/app/lib/execution-profiles-server";
import { parsePowerModeCookieHeader } from "@/app/lib/power-mode-server";
import { shouldPromoteChatToWorker } from "@/app/lib/chat-worker-promotion";
import { turnUpgradedPayload } from "@/app/lib/operator-stream-events";
import { operatorFacingPhase } from "@/app/lib/turn-plan";
import { finalizeAgentChatContinualStack } from "@/app/lib/agent-chat-continual-stack";
import {
  anthropicContentBlockStartText,
  anthropicContentBlockStop,
  anthropicMessageDelta,
  anthropicMessageStart,
  anthropicMessageStop,
  anthropicTextDelta,
  wrapSdkStreamEvent,
} from "@/app/lib/claude-stream-shape";

import {
  buildExecutionEvidenceReply,
  shouldExposeRuntimePayload,
} from "@/app/lib/agent-chat-stream-policy.mjs";
import {
  buildChatCompletionRequest,
  extractChatCompletionText,
  isOpenAiCompatibleBackend,
} from "@/app/lib/agent-chat-provider.mjs";
import { openRouterStreamDeltaToText, normalizeChatCompletionMessageContent } from "@/app/lib/llm-text-content";
import { asObject } from "@/app/lib/runtime-contract";

async function emitExecutionLanePhase(
  write: (line: Record<string, unknown>) => Promise<void>,
  params: {
    cookieHeader: string | null | undefined;
    powerMode: ReturnType<typeof parsePowerModeCookieHeader>;
    skillSlug: string;
    prompt: string;
  },
) {
  const dispatch = await resolveProfileDispatchFromRequest({
    cookieHeader: params.cookieHeader,
    fallbackBackend: resolveConsoleWorkerBackend(params.skillSlug, params.prompt),
    powerMode: params.powerMode,
  });
  await write({
    type: "phase",
    phase: "execution_lane",
    lane: dispatch.resolvedLane,
    profile_id: dispatch.profileId,
    profile_label: dispatch.profileLabel,
    blocked: dispatch.blocked ?? null,
    prefer_harness_canonical: dispatch.preferHarnessCanonical,
  });
  return dispatch;
}


import { evaluateStrictActionPolicy } from "@/app/lib/strict-security";
import {
  buildTemporalPassTwoUserMessage,
  buildTimelineCorpus,
  extractTimelineFromCorpus,
  looksLikeTemporalQuestion,
  temporalCorpusBigEnough,
  temporalTwoPassEnabled,
  temporalVerifyEnabled,
  TEMPORAL_PASS2_SYSTEM_SUFFIX,
  verifyTemporalGrounding,
} from "@/app/lib/agent-chat-temporal";
import { renderAgentChatCapabilityContract } from "@/app/lib/agent-chat-prompt-policy.mjs";
import { emitReferenceAtlasContextForTurn } from "@/app/lib/agent-chat-stream-context";

const fetch = companyOsServerFetch;

export type AgentChatRequestBody = {
  taskId: string;
  persona: string;
  companyId?: string;
  title?: string;
  role?: string;
  notes: Array<{ at: string; actor: string; text: string }>;
  /** When true, skip conversational fallback and dispatch operator-chat to the worker (tool telemetry). */
  forceWorkerDispatch?: boolean;
  cookieHeader?: string | null;
  powerMode?: import("@/app/lib/power-mode").PowerModeState | null;
};

export type NdjsonLineWriter = (obj: Record<string, unknown>) => Promise<void>;

function quickPwdRequest(text: string): boolean {
  const t = text.trim().toLowerCase();
  if (!/\b(run|execute|show|print)\b/.test(t)) return false;
  return /\bpwd\b/.test(t) || /\bcurrent\s+(working\s+)?directory\b/.test(t);
}

async function emitQuickPwdResult(write: NdjsonLineWriter, companyId: string, taskId: string) {
  const cwd = process.cwd();
  await write({
    type: "runtime",
    payload: {
      type: "tool_result",
      tool_name: "pwd",
      status: "success",
      stdout: cwd,
      task_id: taskId,
      company_id: companyId,
    },
  });
  await write({
    type: "done",
    ok: true,
    outcome: "final_answer",
    reply: `Current working directory: \`${cwd}\`. This is the Company Console server workspace handling the AgentChat request.`,
    at: new Date().toISOString(),
    execution_mode: "server_tool",
    tool_evidence: true,
    tool_name: "pwd",
    execution_verified: true,
    finalized: true,
    task_id: taskId,
    company_id: companyId,
  });
}

async function emitNotebookContextForTurn(
  write: NdjsonLineWriter,
  companyId: string | undefined,
  query: string,
): Promise<{ sources: NotebookSource[]; block: string }> {
  if (!companyId || !query.trim()) return { sources: [], block: "" };
  try {
    const retrieval = await fetchNotebookSourcesForQuery(UPSTREAM, companyId, query, 8);
    const sources = retrieval.sources;
    if (sources.length === 0) return { sources: [], block: "" };
    const block = formatNotebookSourcesPromptBlock(sources);
    await write({
      type: "notebook_sources",
      query: query.slice(0, 500),
      sources,
    });
    return { sources, block };
  } catch (error) {
    logBestEffortFailure("notebook source retrieval", error);
    return { sources: [], block: "" };
  }
}

type RuntimePayloadHandler = (payload: Record<string, unknown>) => void | Promise<void>;
type ChatBackend = NonNullable<ReturnType<typeof readAgentChatBackend>>;

function logBestEffortFailure(context: string, error: unknown): void {
  const detail = error instanceof Error ? error.message : String(error);
  console.warn(`[agent-chat-stream] ${context}: ${detail}`);
}

async function fetchJsonOrNull(url: string, context: string): Promise<unknown | null> {
  try {
    const res = await fetch(url);
    return await readJsonCapped(res);
  } catch (error) {
    logBestEffortFailure(context, error);
    return null;
  }
}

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

type OperationalTodoItem = {
  id: string;
  content: string;
  status: "pending" | "in_progress" | "completed" | "cancelled";
  updated_at: string;
};

type OperationalSubagentTask = {
  id: string;
  description: string;
  subagent_type?: string;
  model?: string;
  status: "running" | "completed" | "failed";
  updated_at: string;
};

type BridgeProxyState = {
  mode: "local" | "proxy";
  status: "idle" | "active" | "error";
  last_tool?: string | null;
  last_mcp_server?: string | null;
  last_mcp_tool?: string | null;
  last_error?: string | null;
  call_count: number;
  updated_at: string;
};

type OperationalStateAccumulator = {
  todo_queue: Map<string, OperationalTodoItem>;
  subagent_tasks: Map<string, OperationalSubagentTask>;
  bridge_proxy: BridgeProxyState;
};

const OPERATOR_WORKER_TIMEOUT_MS = Math.min(
  Math.max(Number.parseInt(process.env.HSM_OPERATOR_WORKER_TIMEOUT_SEC ?? "300", 10) || 300, 60),
  3600,
) * 1000;
const OPERATOR_CHAT_TELEMETRY_WAIT_DEFAULT_MS = Math.min(OPERATOR_WORKER_TIMEOUT_MS + 60_000, 900_000);
const OPERATOR_CHAT_TELEMETRY_WAIT_MAX_MS = Math.min(
  Math.max(
    Number.parseInt(
      process.env.HSM_OPERATOR_CHAT_TELEMETRY_WAIT_MAX_MS ?? String(OPERATOR_CHAT_TELEMETRY_WAIT_DEFAULT_MS),
      10,
    ) || OPERATOR_CHAT_TELEMETRY_WAIT_DEFAULT_MS,
    300_000,
  ),
  900_000,
);
const OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS = Math.min(
  Math.max(
    Number.parseInt(
      process.env.HSM_OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS ?? String(OPERATOR_CHAT_TELEMETRY_WAIT_DEFAULT_MS),
      10,
    ) || OPERATOR_CHAT_TELEMETRY_WAIT_DEFAULT_MS,
    5000,
  ),
  OPERATOR_CHAT_TELEMETRY_WAIT_MAX_MS,
);
const OPERATOR_CHAT_TELEMETRY_WAIT_ANALYSIS_MS = Math.min(
  Math.max(Number.parseInt(process.env.HSM_OPERATOR_CHAT_TELEMETRY_WAIT_ANALYSIS_MS ?? "30000", 10) || 30000, 5000),
  OPERATOR_CHAT_TELEMETRY_WAIT_MAX_MS,
);
// Build-heavy skills (cargo check, npm build) can take 2-3 min.
const BUILD_HEAVY_SKILLS = new Set([
  "validate-delivery",
  "perf-analyzer",
  "orchestrate-review",
  "repo-intel",
]);

type AgentChatSlashCommand =
  | { kind: "skill"; skillSlug: string }
  | { kind: "help" };

function parseAgentChatSlashCommand(text: string, knownSlugs: string[]): AgentChatSlashCommand | null {
  const t = text.trim();
  if (!t.startsWith("/")) return null;
  const body = t.slice(1).trim();
  if (!body) return { kind: "help" };
  const [cmdRaw, ...rest] = body.split(/\s+/);
  const cmd = cmdRaw.toLowerCase();
  if (cmd === "help") return { kind: "help" };
  if (cmd === "skill" && rest.length > 0) {
    const slug = rest.join("-").toLowerCase();
    const matched = knownSlugs.find((s) => s.toLowerCase() === slug) ?? slug;
    return { kind: "skill", skillSlug: matched };
  }
  const slashAsSkill = knownSlugs.find((s) => s.toLowerCase() === cmd);
  return slashAsSkill ? { kind: "skill", skillSlug: slashAsSkill } : null;
}

function slashCommandWorkerInstruction(cmd: AgentChatSlashCommand): string {
  if (cmd.kind === "help") {
    return "List available slash commands and supported agent-chat skills.";
  }
  return `Run the \`${cmd.skillSlug}\` skill in the worker agent loop and report results.`;
}

function makeOperationalAccumulator(): OperationalStateAccumulator {
  return {
    todo_queue: new Map<string, OperationalTodoItem>(),
    subagent_tasks: new Map<string, OperationalSubagentTask>(),
    bridge_proxy: {
      mode: "local",
      status: "idle",
      call_count: 0,
      updated_at: new Date().toISOString(),
      last_tool: null,
      last_mcp_server: null,
      last_mcp_tool: null,
      last_error: null,
    },
  };
}

function captureOperationalStateFromRuntime(payload: Record<string, unknown>, acc: OperationalStateAccumulator): void {
  const eventType = typeof payload.event_type === "string" ? payload.event_type : "";
  const toolName = typeof payload.tool_name === "string" ? payload.tool_name : "";
  const now = new Date().toISOString();
  const toolCompleted = eventType === "tool_complete" || eventType === "tool_completion" || eventType === "tool_end";
  if (eventType === "tool_start" || toolCompleted || eventType === "tool_error") {
    acc.bridge_proxy.call_count += 1;
    acc.bridge_proxy.last_tool = toolName || acc.bridge_proxy.last_tool;
    acc.bridge_proxy.status = eventType === "tool_error" ? "error" : "active";
    acc.bridge_proxy.updated_at = now;
  }
  const input = asObject(payload.input);
  if (toolName === "TodoWrite" && input && Array.isArray(input.todos)) {
    for (const item of input.todos) {
      if (!item || typeof item !== "object") continue;
      const id = typeof (item as { id?: unknown }).id === "string" ? String((item as { id: unknown }).id) : "";
      if (!id) continue;
      acc.todo_queue.set(id, {
        id,
        content: typeof (item as { content?: unknown }).content === "string" ? String((item as { content: unknown }).content) : "",
        status:
          typeof (item as { status?: unknown }).status === "string"
            ? ((item as { status: unknown }).status as OperationalTodoItem["status"])
            : "pending",
        updated_at: now,
      });
    }
  }
  if (toolName === "Subagent") {
    const id =
      (typeof payload.call_id === "string" && payload.call_id) ||
      (typeof payload.task_key === "string" && payload.task_key) ||
      `subagent-${acc.subagent_tasks.size + 1}`;
    acc.subagent_tasks.set(id, {
      id,
      description: typeof input?.prompt === "string" ? input.prompt : "Subagent task",
      subagent_type: typeof input?.subagent_type === "string" ? input.subagent_type : undefined,
      model: typeof input?.model === "string" ? input.model : undefined,
      status: eventType === "tool_error" ? "failed" : toolCompleted ? "completed" : "running",
      updated_at: now,
    });
  }
  if (toolName === "CallMcpTool") {
    acc.bridge_proxy.mode = "proxy";
    acc.bridge_proxy.last_mcp_server = typeof input?.server === "string" ? input.server : acc.bridge_proxy.last_mcp_server;
    acc.bridge_proxy.last_mcp_tool =
      typeof input?.toolName === "string" ? input.toolName : acc.bridge_proxy.last_mcp_tool;
    acc.bridge_proxy.updated_at = now;
  }
  if (eventType === "tool_error") {
    acc.bridge_proxy.last_error =
      typeof payload.message === "string" ? payload.message : acc.bridge_proxy.last_error;
  }
}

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

const UUID_V4_OR_COMPAT_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

type AgentChatCoordinationResult = {
  sent: boolean;
  reason?: "not_verified_terminal" | "unresolved_company_scope" | "channel_refused" | "message_refused";
};

/**
 * Emit a deliberately small durable handoff when AgentChat dispatch has real
 * Company OS identity. Opaque harness session keys are never coerced into
 * UUID scope fields: without actual company/task/run UUIDs, this is a safe
 * no-op rather than a misleading cross-system coordination event.
 *
 * The channel body names only the outcome and points operators/agents back to
 * the authoritative agent run and dialogue session. It does not duplicate the
 * conversation transcript or tool payloads.
 */
export async function mirrorVerifiedAgentChatRunToCoordination(params: {
  companyId: string;
  taskId: string;
  runId: string | null;
  skillSlug: string;
  status: "running" | "waiting" | "success" | "error";
  finalized: boolean;
  executionVerified: boolean;
}): Promise<AgentChatCoordinationResult> {
  const { companyId, taskId, runId, skillSlug, status, finalized, executionVerified } = params;
  if (!finalized || !executionVerified) return { sent: false, reason: "not_verified_terminal" };
  if (!UUID_V4_OR_COMPAT_RE.test(companyId) || !UUID_V4_OR_COMPAT_RE.test(taskId) || !runId || !UUID_V4_OR_COMPAT_RE.test(runId)) {
    return { sent: false, reason: "unresolved_company_scope" };
  }
  try {
    const channelResponse = await fetch(`${UPSTREAM}/api/company/companies/${companyId}/agent-channels`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ kind: "named", name: "agent-chat" }),
    });
    if (!channelResponse.ok) return { sent: false, reason: "channel_refused" };
    const channelPayload = await channelResponse.json().catch(() => ({})) as { channel?: { id?: unknown } };
    const channelId = typeof channelPayload.channel?.id === "string" ? channelPayload.channel.id : null;
    if (!channelId || !UUID_V4_OR_COMPAT_RE.test(channelId)) return { sent: false, reason: "channel_refused" };

    const message = [
      `AgentChat worker handoff for ${skillSlug}.`,
      `status=${status}; finalized=${finalized}; execution_verified=${executionVerified}.`,
      `Authoritative detail remains in agent run ${runId} and its linked dialogue session.`,
    ].join(" ");
    const messageResponse = await fetch(
      `${UPSTREAM}/api/company/companies/${companyId}/agent-channels/${channelId}/messages`,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          idempotency_key: `agent-chat-worker-handoff:${runId}`,
          body: message,
          attachment_refs: [],
          scope: { task_id: taskId, run_id: runId },
        }),
      },
    );
    return messageResponse.ok ? { sent: true } : { sent: false, reason: "message_refused" };
  } catch (error) {
    logBestEffortFailure("durable AgentChat coordination mirror", error);
    return { sent: false, reason: "message_refused" };
  }
}

function maybeExecutionReply(params: {
  executionIntent: boolean;
  codingIntent: boolean;
  result: Extract<WorkerDispatchResult, { ok: true }>;
  artifacts: RunArtifactsPayload | null;
}): string | undefined {
  if (!params.executionIntent && !params.codingIntent) return undefined;
  if (!params.result.finalized) return undefined;
  if (params.result.status !== "success") return undefined;
  return buildExecutionEvidenceReply({
    summary: params.result.summary,
    artifacts: params.artifacts,
    executionVerified: params.result.executionVerified,
  });
}

function stripWorkerBoilerplate(summary: string): string {
  let s = summary.trim();
  if (!s) return "";
  s = s.replace(/^worker start[^\n]*\n+/i, "");
  s = s.replace(/^worker reply:\s*/i, "");
  return s.trim();
}

function looksLikeModelCapabilityDenial(text: string): boolean {
  const low = text.toLowerCase();
  return (
    /\b(don'?t|do not) have the capability\b/.test(low) ||
    /\b(i am|i'm) not capable\b/.test(low) ||
    /\bcan'?t write\b.*\bcode\b/.test(low) ||
    /\bno programming\b/.test(low) ||
    (/\b(language model|ai assistant|ai language model)\b/.test(low) &&
      /\b(cannot|can't|unable|don'?t)\b/.test(low))
  );
}

function repairOperatorMetaReply(operatorText: string, reply: string): string {
  if (!looksLikeOperatorMetaQuestion(operatorText)) return reply;
  if (!looksLikeModelCapabilityDenial(reply)) return reply;
  return [
    "Yes — in Company OS I run through the leased worker with tools (bash, company memory/tasks, skills, MCP when configured).",
    "",
    renderAgentChatCapabilityContract(),
    "",
    "Ask for a concrete task (e.g. list repo files, update a task, run tests) and I will use tools and report evidence.",
  ].join("\n");
}

function fallbackWorkerReply(result: Extract<WorkerDispatchResult, { ok: true }>): string {
  const mirrored = sanitizeWorkerMirrorText(result.summary ?? "");
  if (mirrored) return mirrored;
  const summary = stripWorkerBoilerplate(result.summary ?? "");
  const low = summary.toLowerCase();
  const looksLikeRoutingStatus =
    low.startsWith("routed this turn through the worker agent loop") ||
    low.startsWith("routed to worker — no conversational") ||
    low.startsWith("routed to worker (quick read/edit");
  if (looksLikeRoutingStatus) {
    return "Execution started. I’ll return a grounded answer once tool results are available.";
  }
  if (summary) return summary;
  if (result.status === "waiting") {
    return "Execution is waiting for operator input. Review the run handoff, then resume when ready.";
  }
  if (!result.finalized || result.status === "running") {
    return "Running now. I will report back with tool-backed results as soon as execution completes.";
  }
  if (result.status === "error") {
    return "Execution failed. Check the run timeline for the exact error and I can retry with a narrower tool chain.";
  }
  return "Execution completed.";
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
  const harness = companyOsHarnessAddendum("companion");
  const pathHint =
    "**Default cwd = leased checkout root:** narrate that the worker should `ls` / `read` / `grep` from `.` and repo-relative paths (`Cargo.toml`, `src/…`, `skills/<slug>/SKILL.md`, `company-files/…`) **without** asking the operator to paste or confirm a workspace root unless telemetry shows a path error. " +
    "Do not mention lacking “shell” or “`/Users/...`” access—the worker runs in the **bound task tree** only. " +
    "This stream has no file bodies until tool events land—**never** invent file contents or shell output.";

  if (kind === "skill" && skillSlug) {
    return [
      harness,
      "",
      `You are ${persona} in the Company OS operator chat. The operator invoked skill \`${skillSlug}\`; a separate worker runtime is executing it (tools, checkout, telemetry).`,
      "Stream a concise reply in character: acknowledge the skill, describe what this class of work usually involves at a high level, and say that concrete tool traces appear as separate live events in the UI.",
      pathHint,
    ].join("\n");
  }
  return [
    harness,
    "",
    `You are ${persona} in the Company OS operator chat. The operator message is being handled by a leased worker (tools, task checkout).`,
    "Stream a concise reply: acknowledge the request, outline reasoning and next checks at a high level, and state that tool/runtime events stream separately.",
    pathHint,
  ].join("\n");
}

/**
 * Scope filter for runtime SSE events. When supplied, an event is forwarded
 * only if its `task_key` field is absent (process-level event) or matches one
 * of the provided task/company/run identifiers. This prevents cross-task and
 * cross-company tool-telemetry leakage when the runtime broadcast is global.
 */
export type RuntimeSseScope = {
  /** The task ID for the current operator-chat request. */
  taskId?: string;
  /** The company ID for the current operator-chat request. */
  companyId?: string;
};

function eventMatchesScope(payload: Record<string, unknown>, scope: RuntimeSseScope): boolean {
  const taskKey = typeof payload.task_key === "string" ? payload.task_key : null;
  // Events without a task_key are process-level (e.g. background_completion for
  // internal bookkeeping). Always forward these so the UI doesn't miss lifecycle events.
  if (!taskKey) return true;
  // Forward if the event's task_key contains the current taskId or companyId.
  // The Rust runtime sets task_key to values like "<taskId>" or "<companyId>:<taskId>".
  if (scope.taskId && taskKey.includes(scope.taskId)) return true;
  if (scope.companyId && taskKey.includes(scope.companyId)) return true;
  return false;
}

/** Read Company OS runtime SSE and emit each `data:` JSON payload as `{ type: "runtime", payload }`. */
export async function forwardRuntimeSseAsNdjson(
  upstreamBase: string,
  signal: AbortSignal,
  write: NdjsonLineWriter,
  onRuntimePayload?: RuntimePayloadHandler,
  scope?: RuntimeSseScope,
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
          // Scope filter: drop events belonging to a different task/company when a
          // scope is provided. The observer callback still fires for all events so
          // internal accumulators remain consistent even for filtered events.
          const inScope = !scope || eventMatchesScope(payload, scope);
          if (onRuntimePayload) {
            try {
              await onRuntimePayload(payload);
            } catch {
              // Best-effort observer callback.
            }
          }
          if (!inScope) continue;
          const et = typeof payload.event_type === "string" ? payload.event_type : "";
          const inner = payload.stream_event;
          if (et === "stream_event" && inner != null && typeof inner === "object") {
            await write(wrapSdkStreamEvent(inner as Record<string, unknown>) as Record<string, unknown>);
          } else {
            if (shouldExposeRuntimePayload(payload)) {
              await write({ type: "runtime", payload });
            }
          }
        } catch {
          await write({ type: "runtime_raw", text: data });
        }
      }
    }
  }
}

/** Read a successful LLM streaming response and emit NDJSON events. Extracted for retry reuse. */
async function streamAgentChatFromResponse(
  res: Response,
  backend: ChatBackend,
  write: NdjsonLineWriter,
): Promise<string> {
  await write(wrapSdkStreamEvent(anthropicMessageStart(backend.model)) as Record<string, unknown>);
  await write(wrapSdkStreamEvent(anthropicContentBlockStartText()) as Record<string, unknown>);

  const reader = res.body!.getReader();
  const dec = new TextDecoder();
  let buf = "";
  let full = "";
  let usage: { prompt_tokens: number; completion_tokens: number; total_tokens: number } | null = null;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    buf += dec.decode(value, { stream: true });
    const lines = buf.split("\n");
    buf = lines.pop() ?? "";
    for (const line of lines) {
      const t = line.trim();
      try {
        let piece = "";
        if (isOpenAiCompatibleBackend(backend)) {
          if (!t.startsWith("data:")) continue;
          const data = t.slice(5).trim();
          if (data === "[DONE]") continue;
          const j = JSON.parse(data) as Record<string, unknown>;
          // Capture usage from final chunk (OpenRouter sends it with finish_reason)
          if (j.usage && typeof j.usage === "object") {
            const u = j.usage as Record<string, unknown>;
            usage = {
              prompt_tokens: (u.prompt_tokens as number) || 0,
              completion_tokens: (u.completion_tokens as number) || 0,
              total_tokens: (u.total_tokens as number) || 0,
            };
          }
          const choices = Array.isArray(j.choices) ? j.choices : [];
          const ch0 = asObject(choices[0]);
          piece = openRouterStreamDeltaToText(ch0?.delta);
        } else {
          const j = JSON.parse(t) as Record<string, unknown>;
          const message = asObject(j.message);
          piece = normalizeChatCompletionMessageContent(message?.content);
        }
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
  if (tail) {
    if (isOpenAiCompatibleBackend(backend) && tail.startsWith("data:")) {
      const data = tail.slice(5).trim();
      if (data && data !== "[DONE]") {
        try {
          const j = JSON.parse(data) as Record<string, unknown>;
          // Capture usage from tail chunk too
          if (j.usage && typeof j.usage === "object" && !usage) {
            const u = j.usage as Record<string, unknown>;
            usage = {
              prompt_tokens: (u.prompt_tokens as number) || 0,
              completion_tokens: (u.completion_tokens as number) || 0,
              total_tokens: (u.total_tokens as number) || 0,
            };
          }
          const choices = Array.isArray(j.choices) ? j.choices : [];
          const ch0 = asObject(choices[0]);
          const piece = openRouterStreamDeltaToText(ch0?.delta);
          if (piece) {
            full += piece;
            await write(wrapSdkStreamEvent(anthropicTextDelta(piece)) as Record<string, unknown>);
          }
        } catch { /* ignore */ }
      }
    } else if (backend.provider === "ollama") {
      try {
        const j = JSON.parse(tail) as Record<string, unknown>;
        const message = asObject(j.message);
        const piece = normalizeChatCompletionMessageContent(message?.content);
        if (piece) {
          full += piece;
          await write(wrapSdkStreamEvent(anthropicTextDelta(piece)) as Record<string, unknown>);
        }
      } catch { /* ignore */ }
    }
  }
  await write(wrapSdkStreamEvent(anthropicContentBlockStop()) as Record<string, unknown>);
  // Emit token usage as NDJSON event for cost tracking (Pareto frontier economics)
  if (usage) {
    await write({
      type: "usage",
      model: backend.model,
      prompt_tokens: usage.prompt_tokens,
      completion_tokens: usage.completion_tokens,
      total_tokens: usage.total_tokens,
    });
  }
  await write(wrapSdkStreamEvent(anthropicMessageDelta()) as Record<string, unknown>);
  await write(wrapSdkStreamEvent(anthropicMessageStop()) as Record<string, unknown>);
  return full;
}

async function streamAgentChat(params: {
  backend: ChatBackend;
  messages: Array<{ role: "system" | "user" | "assistant"; content: string }>;
  maxTokens: number;
  temperature: number;
  write: NdjsonLineWriter;
}): Promise<string> {
  const { backend, messages, maxTokens, temperature, write } = params;
  const req = buildChatCompletionRequest({ backend, messages, maxTokens, temperature, stream: true });
  const res = await fetch(req.url, {
    method: "POST",
    headers: req.headers,
    body: req.body,
  });

  if (!res.ok || !res.body) {
    // Retry on 429 rate limit — free OpenRouter models have tight rate caps
    if (res.status === 429) {
      const retryAfter = parseInt(res.headers.get("retry-after") || "0", 10);
      const waitMs = Math.max((retryAfter || 15) * 1000, 15_000); // min 15s backoff
      const maxRetries = 3;
      for (let attempt = 1; attempt <= maxRetries; attempt++) {
        await new Promise((r) => setTimeout(r, waitMs * attempt));
        const retryReq = buildChatCompletionRequest({ backend, messages, maxTokens, temperature, stream: true });
        const retryRes = await fetch(retryReq.url, {
          method: "POST",
          headers: retryReq.headers,
          body: retryReq.body,
        });
        if (retryRes.ok && retryRes.body) {
          // Replace res reference — continue with retry response
          return streamAgentChatFromResponse(retryRes, backend, write);
        }
        if (retryRes.status !== 429) {
          const errText = (await readTextCapped(retryRes).catch(() => "")) || retryRes.statusText;
          throw new Error(`LLM ${retryRes.status}: ${errText}`);
        }
      }
      throw new Error(`LLM 429: rate limited after ${maxRetries} retries (free-tier model: ${backend.model})`);
    }
    const errText = (await readTextCapped(res).catch(() => "")) || res.statusText;
    throw new Error(`LLM ${res.status}: ${errText}`);
  }

  return streamAgentChatFromResponse(res, backend, write);
}

type SemanticTurnRoute = {
  actionable: boolean;
  confidence: number;
  reason: string;
};

function parseSemanticRouterJson(raw: string): SemanticTurnRoute | null {
  const t = raw.trim();
  if (!t) return null;
  const candidate = t.match(/\{[\s\S]*\}/)?.[0] ?? t;
  try {
    const parsed = JSON.parse(candidate) as {
      actionable?: unknown;
      confidence?: unknown;
      reason?: unknown;
    };
    if (typeof parsed.actionable !== "boolean") return null;
    const confidenceRaw = typeof parsed.confidence === "number" ? parsed.confidence : 0.5;
    const confidence = Number.isFinite(confidenceRaw)
      ? Math.max(0, Math.min(1, confidenceRaw))
      : 0.5;
    const reason = typeof parsed.reason === "string" ? parsed.reason.trim() : "";
    return {
      actionable: parsed.actionable,
      confidence,
      reason: reason || "semantic_router",
    };
  } catch {
    return null;
  }
}

async function classifySemanticTurnRoute(params: {
  backend: ChatBackend;
  notes: AgentChatRequestBody["notes"];
  lastOperatorText: string;
}): Promise<SemanticTurnRoute | null> {
  const { backend, notes, lastOperatorText } = params;
  const recent = notes
    .slice(-8)
    .map((n) => `${n.actor}: ${n.text}`.slice(0, 380))
    .join("\n");
  const prompt = [
    "Classify if the latest operator turn should be handled by the Hermes worker agent (which has full workspace/file/shell access).",
    "Use full conversational context; do not rely on keyword-only matching.",
    "actionable=true when ANY of these apply:",
    "  • Explicitly asks to read/list/edit/search/run files or shell commands",
    "  • Asks a technical question about code, architecture, or the repo that needs reading files to answer correctly (e.g. 'how does X work?', 'what does Y do?', 'explain Z')",
    "  • Requests debugging, analysis, refactoring, testing, or building anything",
    "  • Asks about errors, bugs, logs, or system behaviour",
    "actionable=false ONLY for: greetings, pure chitchat, 'how are you', weekly strategy planning unrelated to code, 'what should we focus on (business-level)', or explicit capability questions ('can you read files?').",
    "IMPORTANT: 'what does the SFT module do?' = actionable=true (needs file read). 'list 5 strategic priorities' = actionable=false (business strategy).",
    'Return JSON only: {"actionable":true|false,"confidence":0..1,"reason":"short_reason"}',
    "",
    "Conversation context:",
    recent,
    "",
    `Latest operator turn: ${lastOperatorText}`,
  ].join("\n");

  try {
    const req = buildChatCompletionRequest({
      backend,
      messages: [
        { role: "system", content: "You are a strict JSON classifier." },
        { role: "user", content: prompt },
      ],
      maxTokens: 120,
      temperature: 0,
      stream: false,
    });
    const res = await fetch(req.url, {
      method: "POST",
      headers: req.headers,
      body: req.body,
    });
    if (!res.ok) return null;
    const json = await readJsonCapped<Record<string, unknown>>(res).catch(() => null);
    if (!json) return null;
    let out = "";
    if (isOpenAiCompatibleBackend(backend)) {
      out = extractChatCompletionText(json).trim();
    } else {
      const message = asObject(json.message);
      out = normalizeChatCompletionMessageContent(message?.content).trim();
    }
    return parseSemanticRouterJson(out);
  } catch {
    return null;
  }
}

async function withRuntimeMirror(
  upstream: string,
  write: NdjsonLineWriter,
  work: () => Promise<void>,
  onRuntimePayload?: RuntimePayloadHandler,
  scope?: RuntimeSseScope,
): Promise<void> {
  const ac = new AbortController();
  const mirror = forwardRuntimeSseAsNdjson(upstream, ac.signal, write, onRuntimePayload, scope);
  try {
    await work();
  } finally {
    ac.abort();
  }
  await mirror.catch((error) => {
    logBestEffortFailure("runtime mirror ended with error", error);
  });
}

/**
 * Full operator-chat pipeline writing NDJSON lines (same branching as POST /api/agent-chat-reply).
 */
export async function runAgentChatNdjsonStream(body: AgentChatRequestBody, write: NdjsonLineWriter): Promise<void> {
  const { taskId, persona, companyId, notes, forceWorkerDispatch, cookieHeader: bodyCookie } = body;
  const powerMode = body.powerMode ?? parsePowerModeCookieHeader(bodyCookie ?? null);
  const cookieHeader = bodyCookie ?? null;
  const rawLastOperatorText = [...notes].reverse().find((n) => n.actor === "operator")?.text ?? "";
  let lastOperatorText = rawLastOperatorText;
  const policyCheck = evaluateStrictActionPolicy(rawLastOperatorText);
  if (policyCheck.blocked) {
    await write({ type: "error", message: policyCheck.reason ?? "Blocked by strict security policy" });
    return;
  }

  const sentinelCommand = parseSentinelReputationCommand(rawLastOperatorText);
  if (sentinelCommand) {
    await write({ type: "phase", phase: "sentinel_reputation", query: sentinelCommand.query });
    const sentinel = await querySentinelReputation({ query: sentinelCommand.query });
    if (!sentinel.ok) {
      await write({
        type: "error",
        message: sentinel.error ?? "Sentinel reputation query failed",
        sentinel,
      });
      return;
    }
    await write({
      type: "done",
      ok: true,
      outcome: "final_answer",
      reply: `Sentinel reputation for "${sentinelCommand.query}" retrieved.`,
      at: new Date().toISOString(),
      sentinel,
      execution_mode: "server_tool",
      tool_evidence: true,
      tool_name: "sentinel_reputation",
      execution_verified: true,
      finalized: true,
    });
    return;
  }

  try {
    const { buildAgentChatRuntimeSnapshot } = await import("@/app/lib/agent-chat-runtime");
    const upstream = (process.env.HSM_CONSOLE_URL ?? process.env.HSM_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");
    const runtime = await buildAgentChatRuntimeSnapshot(upstream);
    await write({
      type: "runtime",
      kind: "agent_chat_config",
      label: runtime.label,
      demo_line: runtime.demoLine,
      small_model_demo: runtime.smallModelDemo,
      worker: runtime.worker,
      chat: runtime.chat,
    });
  } catch {
    /* demo strip is best-effort */
  }

  let agentRegistryId: string | undefined;
  let agentAdapterConfig: Record<string, unknown> | null = null;
  let detectedSkill: string | null = null;
  let slashCommand: ReturnType<typeof parseAgentChatSlashCommand> = null;

  if (companyId) {
    const { agentRegistryId: aid, allKnownSlugs, agentAdapterConfig: cfg } = await resolveAgentForPersona(
      companyId,
      persona,
    );
    agentRegistryId = aid;
    agentAdapterConfig = cfg;
    slashCommand = parseAgentChatSlashCommand(rawLastOperatorText, allKnownSlugs);
    if (slashCommand) {
      lastOperatorText = slashCommandWorkerInstruction(slashCommand);
      if (slashCommand.kind === "skill" && slashCommand.skillSlug) {
        detectedSkill = slashCommand.skillSlug;
      }
      await write({
        type: "phase",
        phase: "slash_command",
        command: slashCommand.kind,
        skill: slashCommand.kind === "skill" ? slashCommand.skillSlug : undefined,
      });
    } else {
      detectedSkill = detectSkillDispatch(notes, allKnownSlugs);
    }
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
    const workerCompanionEnabled = process.env.HSM_WORKER_COMPANION_STREAM === "1";
    const companionBackend =
      companionOptOut || !workerCompanionEnabled ? null : readCompanyRuntimeChatBackend(companyId);
    await write({
      type: "phase",
      phase: "skill_dispatch_runtime",
      live_companion_stream: !!companionBackend,
    });
    const { sources: notebookSources, block: notebookContextBlock } = await emitNotebookContextForTurn(
      write,
      companyId,
      lastOperatorText,
    );
    const { items: referenceAtlasItems, block: referenceAtlasContextBlock } =
      await emitReferenceAtlasContextForTurn(write, companyId, lastOperatorText);
    const ser = createSerializedNdjsonWriter(write);
    const runArtifacts = new Map<string, MutableRunArtifact>();
    const operationalState = makeOperationalAccumulator();
    let result: WorkerDispatchResult | undefined;
    await withRuntimeMirror(
      UPSTREAM,
      ser,
      async () => {
      await emitExecutionLanePhase(write, {
        cookieHeader,
        powerMode,
        skillSlug: detectedSkill,
        prompt: lastOperatorText,
      });
      const dispatchPromise = dispatchSkillToWorker({
        companyId,
        taskId,
        persona,
        skillSlug: detectedSkill,
        powerMode,
        cookieHeader,
        externalSystem: "worker-dispatch",
        persistAgentNote: true,
        waitForTelemetryMs: BUILD_HEAVY_SKILLS.has(detectedSkill)
          ? Math.max(240_000, OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS)
          : OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS,
        requireWorkerEvidence: true,
        terminalOnTelemetryTimeout: forceWorkerDispatch === true,
        runSummary: `Skill turn via agent loop runtime: ${detectedSkill}`,
        extraMeta: {
          trigger: "operator_chat",
          operator_message: lastOperatorText.slice(0, 600),
          loop_state: "running",
          strict_tool_flow: strictFlow,
          tool_execution_policy: policy,
          compact_context: {
            bytes: compact.bytes,
            sections: compact.sections,
            text: [notebookContextBlock, referenceAtlasContextBlock, compact.compactText]
              .filter(Boolean)
              .join("\n\n---\n\n")
              .slice(0, 12_000),
          },
          notebook_context: notebookContextBlock.slice(0, 12_000),
          notebook_source_count: notebookSources.length,
          reference_atlas_context: referenceAtlasContextBlock.slice(0, 12_000),
          reference_atlas_item_count: referenceAtlasItems.length,
        },
      });
      if (companionBackend) {
        const companion = streamAgentChat({
          backend: companionBackend,
          messages: [
            { role: "system", content: workerCompanionSystemPrompt(persona, "skill", detectedSkill) },
            {
              role: "user",
              content: [notebookContextBlock, referenceAtlasContextBlock, lastOperatorText.slice(0, 8000)]
                .filter(Boolean)
                .join("\n\n---\n\n"),
            },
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
      (payload) => {
        captureRunArtifactFromRuntime(payload, runArtifacts);
        captureOperationalStateFromRuntime(payload, operationalState);
      },
      { taskId, companyId },
    );
    const artifacts = serializeRunArtifacts(runArtifacts);
    await patchRunArtifactsMeta(companyId, result?.runId, artifacts);
    if (!result || result.ok !== true) {
      const r = result;
      await write({
        type: "error",
        message: r && r.ok === false ? r.error : "dispatch failed",
        run_id: r ? r.runId ?? undefined : undefined,
        http_status: r && r.ok === false ? r.httpStatus : undefined,
        execution_mode: r && r.ok === false ? r.executionMode : undefined,
        worker_evidence: r && r.ok === false ? r.workerEvidence : undefined,
        execution_verified: r && r.ok === false ? r.executionVerified : undefined,
        telemetry_timeout: r && r.ok === false ? r.telemetryTimeout : undefined,
        evidence_pending: r && r.ok === false ? r.evidencePending : undefined,
        high_value_evidence_pending: r && r.ok === false ? r.highValueEvidencePending : undefined,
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
        loop_state: workerLoopStateForStatus(result.status),
        compact_bytes: compact.bytes,
      },
    });
    const finalizedSummary =
      typeof result.summary === "string" && result.summary.trim().length > 0 ? result.summary.trim() : "";
    const skillReply = result.status === "waiting"
      ? finalizedSummary || `Worker runtime is waiting for operator input before continuing \`${detectedSkill}\`.`
      : result.finalized
        ? finalizedSummary || `Completed \`${detectedSkill}\` in worker agent runtime.`
      : `Dispatched \`${detectedSkill}\` to worker runtime. Waiting for completion evidence.`;
    if (
      result.finalized &&
      result.status !== "waiting" &&
      result.executionMode === "worker" &&
      result.executionVerified !== true
    ) {
      await write({
        type: "error",
        message: "Worker run finished without verified tool evidence; refusing optimistic completion.",
        run_id: result.runId,
        http_status: 409,
        execution_mode: result.executionMode,
        worker_evidence: result.workerEvidence,
        execution_verified: result.executionVerified,
      });
      return;
    }
    const coordination = await mirrorVerifiedAgentChatRunToCoordination({
      companyId,
      taskId,
      runId: result.runId,
      skillSlug: detectedSkill,
      status: result.status,
      finalized: result.finalized,
      executionVerified: result.executionVerified,
    });
    await write({
      type: "phase",
      phase: "durable_coordination_projection",
      sent: coordination.sent,
      reason: coordination.reason,
      // This marker confirms a coordination projection only; authority stays
      // with the agent run, task ledger, and dialogue store.
      authority: "agent_run_task_dialogue",
    });
      await write({
        type: "done",
        ok: true,
        outcome: classifyAgentChatOutcome(result),
        reply: skillReply,
      at: new Date().toISOString(),
      run_id: result.runId,
      skill: detectedSkill,
      status: result.status,
      execution_mode: result.executionMode,
      worker_evidence: result.workerEvidence,
      execution_verified: result.executionVerified,
      finalized: result.finalized,
    });
    if (result.finalized && result.status !== "waiting") {
      await write({
        type: "final_answer",
        payload: {
          message: skillReply,
        },
      });
    }
    return;
  }

  const pureAnswerRequest = looksLikePureAnswerRequest(lastOperatorText);

  if (!detectedSkill && companyId) {
    // ── Task Management Action Lane ──────────────────────────────────────────
    // Handles "create task", "assign to", "hand back", "mark done", "add note",
    // "requires human" deterministically without going through worker or LLM.
    const taskAction = parseTaskManagementAction(lastOperatorText);
    if (taskAction) {
      await write({ type: "phase", phase: "task_action", action_kind: taskAction.kind });
      const actionResult = await executeTaskAction({
        action: taskAction,
        companyId,
        taskId,
        persona,
      });
      await write({
        type: "done",
        ok: actionResult.ok,
        outcome: "final_answer",
        reply: actionResult.message,
        at: new Date().toISOString(),
        task_action: actionResult.kind,
        task_id: actionResult.taskId,
        data: actionResult.data,
      });
      return;
    }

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
      }).catch((error) => {
        const detail = error instanceof Error ? error.message : String(error);
        console.warn(`[agent-chat-stream] optimize run metadata patch failed: ${detail}`);
      });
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
        outcome: "final_answer",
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
    const chatBackend = readCompanyRuntimeChatBackend(companyId);
    let turnPlan = operatorChatTurnPlan({
      lastOperatorText,
      hasChatBackend: !!chatBackend,
      forceWorkerDispatch: forceWorkerDispatch === true,
    });
    const promotedLane = shouldPromoteChatToWorker(turnPlan, lastOperatorText);
    if (promotedLane) {
      await write(
        turnUpgradedPayload(turnPlan, promotedLane, "chat_promotion_actionable") as Record<string, unknown>,
      );
      turnPlan = {
        ...turnPlan,
        lane: promotedLane,
        reason: `chat_promoted_${promotedLane}`,
        operator_intent: promotedLane === "worker_full" ? "execute" : "inspect",
        stream_mode: "worker",
        route_debug: `${promotedLane}:chat_promotion`,
      };
    }
    const baseRoute = {
      routeWorker: turnPlan.lane !== "chat",
      executionIntent: turnPlan.lane === "worker_full" || turnPlan.operator_intent === "execute",
      codingIntent: turnPlan.lane === "worker_full",
      quickToolIntent: turnPlan.reason.includes("quick_tool"),
      reason: turnPlan.reason,
    };
    const semanticRouterEnabled = process.env.HSM_OPERATOR_CHAT_SEMANTIC_ROUTER !== "0";
    const workerFirstMode =
      process.env.HSM_OPERATOR_CHAT_WORKER_FIRST === "1" ||
      process.env.HSM_OPERATOR_CLAUDE_CODE_MODE === "1";
    // Skip semantic classifier on Ollama: chat path has no tools; classifier burns the small model twice.
    const semanticRoute =
      semanticRouterEnabled &&
      chatBackend &&
      workerFirstMode &&
      chatBackend.provider !== "ollama"
        ? await classifySemanticTurnRoute({
            backend: chatBackend,
            notes,
            lastOperatorText,
          })
        : null;
    // Hard file/workspace signals — these override a conversational semantic result because
    // the semantic router cannot see the workspace context and may under-classify file queries.
    const hardFileActionableIntent =
      looksLikeRepoInfoQuestion(lastOperatorText) ||
      looksLikeImplicitWorkspacePointer(lastOperatorText) ||
      looksLikeQuickToolIntent(lastOperatorText);
    const routeDecision =
      semanticRoute && baseRoute.reason === "worker_first_claude_code_mode"
        ? {
            ...baseRoute,
            // Semantic router is authoritative for its domain:
            //   • actionable=true  → worker (file/tool work confirmed by LLM)
            //   • actionable=false → companion LLM answers from combined_system_addon context
            //       EXCEPT when hard heuristics have high confidence it's a file query
            //       (repo info / workspace pointer / quick-tool read-edit path).
            routeWorker: semanticRoute.actionable
              ? true
              : hardFileActionableIntent && semanticRoute.confidence < 0.75,
            executionIntent:
              (semanticRoute.actionable || (hardFileActionableIntent && semanticRoute.confidence < 0.75))
                ? true
                : baseRoute.executionIntent,
            reason: semanticRoute.actionable
              ? "semantic_actionable"
              : hardFileActionableIntent && semanticRoute.confidence < 0.75
                ? "heuristic_file_low_confidence_override"
                : "semantic_conversational",
          }
        : baseRoute;
    let { routeWorker, executionIntent, codingIntent, quickToolIntent, reason: workerRouteReason } =
      routeDecision;
    if (
      chatBackend?.provider === "ollama" &&
      !routeWorker &&
      !looksPurelyConversationalChitChat(lastOperatorText) &&
      !pureAnswerRequest
    ) {
      routeWorker = true;
      executionIntent = executionIntent || looksLikeExecutionIntent(lastOperatorText);
      workerRouteReason = "ollama_worker_only_no_chat_tools";
    }
    await write({
      type: "turn_plan",
      plan: turnPlan,
      operator_intent: turnPlan.operator_intent,
      operator_phase: operatorFacingPhase(turnPlan),
    });
    await write({
      type: "phase",
      phase: "turn_router",
      route_worker: routeWorker,
      route_reason: workerRouteReason,
      router: semanticRoute ? "semantic+heuristic" : "heuristic",
      semantic_confidence: semanticRoute?.confidence,
      semantic_reason: semanticRoute?.reason,
    });
    if (routeWorker) {
      const companionOptOut = process.env.HSM_DISABLE_WORKER_COMPANION_STREAM === "1";
      const workerCompanionEnabled = process.env.HSM_WORKER_COMPANION_STREAM === "1";
      // Companion is opt-in; when enabled you can opt out of coding/execution narration with `...WITH_CODING=0`.
      const companionWithCoding = process.env.HSM_WORKER_COMPANION_WITH_CODING !== "0";
      const skillsCatalogQ = looksLikeSkillsOrCatalogQuestion(lastOperatorText);
      const skipCompanionForCodingTurn =
        !companionWithCoding && (executionIntent || codingIntent) && !skillsCatalogQ;
      const companionBackend =
        companionOptOut || !workerCompanionEnabled || skipCompanionForCodingTurn ? null : chatBackend;
      await write({
        type: "phase",
        phase: "operator_chat_worker",
        execution_intent: executionIntent,
        coding_intent: codingIntent,
        quick_tool_intent: quickToolIntent,
        chat_backend: chatBackend?.label ?? null,
        token_stream: !!companionBackend,
        companion_sidecar: !!companionBackend,
        companion_skipped_for_coding: skipCompanionForCodingTurn,
        route_reason: workerRouteReason,
      });
      if (quickPwdRequest(lastOperatorText)) {
        await emitQuickPwdResult(write, companyId, taskId);
        return;
      }
    const { sources: notebookSources, block: notebookContextBlock } = await emitNotebookContextForTurn(
      write,
      companyId,
      lastOperatorText,
    );
    const { items: referenceAtlasItems, block: referenceAtlasContextBlock } =
      await emitReferenceAtlasContextForTurn(write, companyId, lastOperatorText);

    const policy = deriveToolExecutionPolicy(agentAdapterConfig);
      const compact = await buildCompactedContextBundle({
        companyId,
        taskId,
        agentRegistryId,
        budgetBytes: 5200,
      });
      const ser = createSerializedNdjsonWriter(write);
      const runArtifacts = new Map<string, MutableRunArtifact>();
      const operationalState = makeOperationalAccumulator();
      let result: WorkerDispatchResult | undefined;
      await withRuntimeMirror(
        UPSTREAM,
        ser,
        async () => {
        const quickToolMode = operatorChatQuickToolPromptMode({
          quickToolIntent,
          routeReason: workerRouteReason,
        });
        await emitExecutionLanePhase(write, {
          cookieHeader,
          powerMode,
          skillSlug: "operator-chat",
          prompt: lastOperatorText,
        });
        const dispatchPromise = dispatchSkillToWorker({
          companyId,
          taskId,
          persona,
          skillSlug: "operator-chat",
          externalSystem: "worker-dispatch-chat",
          persistAgentNote: true,
          waitForTelemetryMs:
            executionIntent || codingIntent || quickToolIntent
              ? OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS
              : OPERATOR_CHAT_TELEMETRY_WAIT_ANALYSIS_MS,
          requireWorkerEvidence: true,
          terminalOnTelemetryTimeout: forceWorkerDispatch === true,
          forceWorkerDispatch: forceWorkerDispatch === true,
          runSummary: `Operator turn via agent loop runtime: ${lastOperatorText.slice(0, 120)}`,
          extraMeta: {
            trigger: "operator_chat",
            operator_message: lastOperatorText.slice(0, 1000),
            intent: executionIntent || codingIntent ? "execution" : "analysis",
            loop_state: "running",
            strict_tool_flow: strictFlow,
            tool_execution_policy: policy,
            quick_tool_mode: quickToolMode,
            compact_context: {
              bytes: compact.bytes,
              sections: compact.sections,
              text: [notebookContextBlock, referenceAtlasContextBlock, compact.compactText]
                .filter(Boolean)
                .join("\n\n---\n\n")
                .slice(0, 12_000),
            },
            notebook_context: notebookContextBlock.slice(0, 12_000),
            notebook_source_count: notebookSources.length,
            reference_atlas_context: referenceAtlasContextBlock.slice(0, 12_000),
            reference_atlas_item_count: referenceAtlasItems.length,
          },
        });
        if (companionBackend) {
          const companion = streamAgentChat({
            backend: companionBackend,
            messages: [
              {
                role: "system",
                content: workerCompanionSystemPrompt(persona, "operator_execution", null),
              },
              {
                role: "user",
                content: [notebookContextBlock, referenceAtlasContextBlock, lastOperatorText.slice(0, 8000)]
                  .filter(Boolean)
                  .join("\n\n---\n\n"),
              },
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
        (payload) => {
          captureRunArtifactFromRuntime(payload, runArtifacts);
          captureOperationalStateFromRuntime(payload, operationalState);
        },
        { taskId, companyId },
      );
      const artifacts = serializeRunArtifacts(runArtifacts);
      await patchRunArtifactsMeta(companyId, result?.runId, artifacts);
      if (!result || result.ok !== true) {
        const r = result;
        await write({
          type: "error",
          message: r && r.ok === false ? r.error : "dispatch failed",
          run_id: r ? r.runId ?? undefined : undefined,
          http_status: r && r.ok === false ? r.httpStatus : undefined,
          execution_mode: r && r.ok === false ? r.executionMode : undefined,
          worker_evidence: r && r.ok === false ? r.workerEvidence : undefined,
          execution_verified: r && r.ok === false ? r.executionVerified : undefined,
          telemetry_timeout: r && r.ok === false ? r.telemetryTimeout : undefined,
          evidence_pending: r && r.ok === false ? r.evidencePending : undefined,
          high_value_evidence_pending: r && r.ok === false ? r.highValueEvidencePending : undefined,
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
          loop_state: workerLoopStateForStatus(result.status),
          compact_bytes: compact.bytes,
        },
      });
      const executionReply = maybeExecutionReply({
        executionIntent,
        codingIntent,
        result,
        artifacts,
      });
      const finalReply = repairOperatorMetaReply(
        lastOperatorText,
        executionReply ?? fallbackWorkerReply(result),
      );
      if (
        result.finalized &&
        result.status !== "waiting" &&
        result.executionMode === "worker" &&
        result.executionVerified !== true
      ) {
        await write({
          type: "error",
          message: "Worker run finished without verified tool evidence; refusing optimistic completion.",
          run_id: result.runId,
          http_status: 409,
          execution_mode: result.executionMode,
          worker_evidence: result.workerEvidence,
          execution_verified: result.executionVerified,
        });
        return;
      }
      const coordination = await mirrorVerifiedAgentChatRunToCoordination({
        companyId,
        taskId,
        runId: result.runId,
        skillSlug: "worker-agent-loop",
        status: result.status,
        finalized: result.finalized,
        executionVerified: result.executionVerified,
      });
      await write({
        type: "phase",
        phase: "durable_coordination_projection",
        sent: coordination.sent,
        reason: coordination.reason,
        authority: "agent_run_task_dialogue",
      });
      const stack = await finalizeAgentChatContinualStack({
        companyId,
        taskId,
        persona,
        operatorText: lastOperatorText,
        reply: finalReply,
        runId: result.runId ?? undefined,
        modelId: chatBackend?.model ?? process.env.HSM_AGENT_CHAT_MODEL ?? "unknown",
        finalized: result.finalized && result.status !== "waiting",
        toolCalls: result.workerEvidence ? 1 : 0,
      });
	      if (stack.continualPath || stack.filOneKey || stack.axGate) {
	        await write({
	          type: "phase",
	          phase: "continual_stack",
	          continual_path: stack.continualPath,
	          fil_one_key: stack.filOneKey,
	          ax_ship: stack.axGate?.ship ?? null,
	          observability: stack.observability,
	        });
	      }
	      if (stack.observability.proposals.length > 0 || stack.observability.signals.length > 0) {
	        await write({
	          type: "agent_observability",
	          schema: stack.observability.schema,
	          observability: stack.observability,
	        });
	      }
	      await write({
        type: "done",
        ok: true,
        outcome: classifyAgentChatOutcome(result),
        reply: finalReply + stack.replySuffix,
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
    if (!chatBackend) {
      await write({
        type: "error",
        message:
          "No agent chat backend configured for Next.js. Set HSM_AGENT_CHAT_PROVIDER=ollama with OLLAMA_URL/OLLAMA_MODEL for local chat, or OPENROUTER_API_KEY for OpenRouter.",
      });
      return;
    }
    await write({
      type: "phase",
      phase: `${chatBackend.label}_llm`,
      chat_mode: "conversational_company",
      chat_backend: chatBackend.label,
    });
  }

  const chatBackend = companyId ? readCompanyRuntimeChatBackend(companyId) : readAgentChatBackend();
  if (!chatBackend) {
    await write({
      type: "error",
      message:
        "No agent chat backend configured for Next.js. Set HSM_AGENT_CHAT_PROVIDER=ollama with OLLAMA_URL/OLLAMA_MODEL for local chat, or OPENROUTER_API_KEY for OpenRouter.",
    });
    return;
  }

  await write({ type: "phase", phase: `${chatBackend.label}_llm`, chat_backend: chatBackend.label });
  const thin = isThinHarnessModel(chatBackend.model);
  if (thin) {
    await write({ type: "phase", phase: "thin_harness", model: chatBackend.model });
  }
  const system = await Promise.race([
    buildSystemPrompt(persona, companyId, detectedSkill, taskId, "operator_chat", thin),
    new Promise<string>((resolve) =>
      setTimeout(
        () =>
          resolve(
            `You are ${persona}, a Company OS agent. Be concise and in-character.\n\n${renderAgentChatCapabilityContract()}`,
          ),
        7000,
      ),
    ),
  ]);
  let enrichedSystem = system;
  if (companyId) {
    const [taskCtxData, threadData] = await Promise.all([
      fetchJsonOrNull(`${UPSTREAM}/api/company/tasks/${taskId}/llm-context`, "task llm-context fetch"),
      agentRegistryId
        ? fetchJsonOrNull(
            `${UPSTREAM}/api/company/companies/${companyId}/agents/${agentRegistryId}/operator-thread`,
            "operator thread fetch",
          )
        : Promise.resolve(null),
    ]);
    const addon = (taskCtxData as { combined_system_addon?: string } | null)?.combined_system_addon ?? "";
    const compactDigest = (threadData as { compact_digest?: string } | null)?.compact_digest ?? "";
    // Thin mode: dramatically tighten enrichment caps so the model has headroom
    const addonCap   = thin ? 600  : 2800;
    const digestCap  = thin ? 400  : 1800;
    const compact = [
      compactDigest ? `## Operator Thread Digest\n${compactDigest.slice(0, digestCap)}` : "",
      addon ? `## Task LLM Context (Compacted)\n${addon.slice(0, addonCap)}` : "",
    ]
      .filter(Boolean)
      .join("\n\n");
    if (compact) {
      enrichedSystem = `${system}\n\n${compact}`;
    }
  }
  if (chatBackend.provider === "ollama") {
    enrichedSystem = `${enrichedSystem}\n\n## Local model (Ollama)\nYou are a Company OS operator agent with tool-backed worker execution. Never claim you cannot write code, run commands, or manage the company.`;
  } else if (chatBackend.provider === "sglang") {
    const mode = process.env.HSM_NEMOTRON_DECODING_MODE ?? "linear_spec_lora";
    enrichedSystem = `${enrichedSystem}\n\n## Nemotron SGLang\nOpenAI-compatible local SGLang backend. Decoding policy: ${mode}.`;
  }

  const { block: notebookContextBlock } = await emitNotebookContextForTurn(
    write,
    companyId,
    lastOperatorText,
  );
  const { block: referenceAtlasContextBlock } = await emitReferenceAtlasContextForTurn(
    write,
    companyId,
    lastOperatorText,
  );
  if (notebookContextBlock) {
    enrichedSystem = `${enrichedSystem}\n\n${notebookContextBlock}`;
  }
  if (referenceAtlasContextBlock) {
    enrichedSystem = `${enrichedSystem}\n\n${referenceAtlasContextBlock}`;
  }

  // Compact the note history if it has grown large — keeps LLM cost/latency
  // bounded and avoids context-window overflows on long operator threads.
  const compaction = compactNotesForLlm(notes);
  if (compaction.compacted) {
    await write({
      type: "phase",
      phase: "context_compaction",
      notes_compacted: compaction.compactedCount,
      // Verbatim turns sent to the LLM (matches `compactNotesForLlm` slice, not raw `notes.length`).
      notes_kept: compaction.messageHistory.length,
    });
    // Fold the prose summary into the system prompt so the model has the full
    // thread narrative without it counting against the message-turn budget.
    // Thin mode: cap to 600 chars so a small free model isn't overwhelmed.
    const summaryToInject = thin
      ? (compaction.compactionSummary ?? "").slice(0, 600)
      : (compaction.compactionSummary ?? "");
    enrichedSystem = `${enrichedSystem}\n\n${summaryToInject}`;

    // LCM recall: inject full text of archived notes that match the operator's
    // latest message (by explicit index references or keyword overlap).
    if (!thin && compaction.archivedNotes.length > 0) {
      const recalled = recallRelevantArchivedNotes(lastOperatorText, compaction.archivedNotes);
      if (recalled) {
        enrichedSystem = `${enrichedSystem}\n\n${recalled}`;
        await write({
          type: "phase",
          phase: "lcm_recall",
          notes_recalled: (recalled.match(/^\[#\d+/gm) ?? []).length,
        });
      }
    }

    // Persist to supermemory so the history is searchable later.
    if (companyId && compaction.compactionSummary) {
      saveCompactionToMemory(companyId, taskId, persona, compaction.compactionSummary).catch((error) => {
        const detail = error instanceof Error ? error.message : String(error);
        console.warn(`[agent-chat-stream] compaction memory save failed: ${detail}`);
      });
    }
  }

  let messages = compaction.messageHistory;

  if (messages.length === 0 || messages[messages.length - 1].role !== "user") {
    await write({ type: "error", message: "No operator message to respond to" });
    return;
  }
  if (pureAnswerRequest) {
    const latestAnswerPrompt = normalizePureAnswerRequestPrompt(lastOperatorText);
    messages = [{ role: "user", content: latestAnswerPrompt || lastOperatorText }];
    enrichedSystem = `${enrichedSystem}\n\n## Direct Answer Request\nAnswer only the latest operator request. Ignore prior thread tasks unless the operator explicitly references them. Preserve requested formatting exactly, including bullet counts and short-answer constraints.`;
  }

  let temporalTwoPassUsed = false;
  let reply: string;
  try {
    const corpus = buildTimelineCorpus(notes, compaction.compactionSummary);
    const tryTemporal =
      temporalTwoPassEnabled() &&
      !thin &&
      !detectedSkill &&
      looksLikeTemporalQuestion(lastOperatorText) &&
      temporalCorpusBigEnough(corpus);

    if (tryTemporal) {
      await write({
        type: "phase",
        phase: "temporal_two_pass",
        step: "timeline_extract",
        corpus_chars: corpus.length,
      });
      let timeline = "";
      try {
        timeline = await extractTimelineFromCorpus(chatBackend, corpus);
      } catch (e) {
        const msg = e instanceof Error ? e.message : String(e);
        await write({
          type: "phase",
          phase: "temporal_two_pass",
          step: "timeline_extract_failed",
          message: msg,
        });
      }
      if (timeline.trim().length > 0) {
        await write({ type: "phase", phase: "temporal_two_pass", step: "answer_stream" });
        const pass2System = `${enrichedSystem}${TEMPORAL_PASS2_SYSTEM_SUFFIX}`;
        const pass2User = buildTemporalPassTwoUserMessage(timeline, lastOperatorText);
        reply = await streamAgentChat({
          backend: chatBackend,
          messages: [
            { role: "system", content: pass2System },
            { role: "user", content: pass2User },
          ],
          maxTokens: detectedSkill ? 1024 : 768,
          temperature: detectedSkill ? 0.35 : 0.55,
          write,
        });
        if (temporalVerifyEnabled()) {
          const supported = await verifyTemporalGrounding({
            backend: chatBackend,
            question: lastOperatorText,
            reply,
            evidence: corpus,
          }).catch((error) => {
            logBestEffortFailure("temporal grounding verification fallback", error);
            return true;
          });
          if (!supported) {
            reply =
              "The thread doesn’t contain enough clear, dated evidence to answer that confidently.";
          }
        }
        temporalTwoPassUsed = true;
      } else {
        reply = await streamAgentChat({
          backend: chatBackend,
          messages: [{ role: "system", content: enrichedSystem }, ...messages],
          maxTokens: detectedSkill ? 1024 : 768,
          temperature: detectedSkill ? 0.4 : 0.7,
          write,
        });
      }
    } else {
      reply = await streamAgentChat({
        backend: chatBackend,
        messages: [{ role: "system", content: enrichedSystem }, ...messages],
        maxTokens: detectedSkill ? 1024 : 768,
        temperature: detectedSkill ? 0.4 : 0.7,
        write,
      });
    }
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e);
    await write({ type: "error", message: msg });
    return;
  }

  reply = repairOperatorMetaReply(lastOperatorText, reply.trim());
  if (pureAnswerRequest) {
    reply = repairPureAnswerFormatting(lastOperatorText, reply);
  }
  if (!reply) {
    await write({ type: "error", message: "Empty response from LLM" });
    return;
  }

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
    outcome: "final_answer",
    reply,
    at: new Date().toISOString(),
    skill: detectedSkill ?? undefined,
    context_notes: noteObj?.context_notes,
    // Meta-harness / evaluate_turn.py treat `finalized` as complete operator turn.
    // Conversational path previously omitted this flag → false finalize_rate despite a valid reply.
    finalized: true,
    execution_mode: temporalTwoPassUsed ? "conversational_llm_temporal_two_pass" : "conversational_llm",
    temporal_two_pass: temporalTwoPassUsed,
  });
}
