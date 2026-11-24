/**
 * Server-side NDJSON stream for operator chat: proxies Company OS runtime SSE (tool events)
 * while worker dispatch runs, and emits Claude Code–compatible `stream_event` lines
 * (Anthropic Messages API shapes: message_start, content_block_delta, message_stop) on the
 * OpenRouter streaming path.
 *
 * Runtime telemetry is emitted strictly as `{ type: "runtime", payload }` NDJSON lines, where
 * `payload` matches **CompletionEvent** (see `src/runtime_control.rs` and
 * the retired TypeScript Claude harness `types.ts`).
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
  buildContextWindowUsage,
  buildStrictToolFlowTrace,
  buildSystemPrompt,
  buildSystemPromptSplit,
  contextSectionUsage,
  type ContextSectionUsage,
  classifyAgentChatOutcome,
  companyOsHarnessAddendum,
  deriveToolExecutionPolicy,
  detectSkillDispatch,
  dispatchSkillToWorker,
  finalizeAgentRun,
  createAgentRun,
  looksLikeImplicitWorkspacePointer,
  looksLikeQuickToolIntent,
  looksLikePureAnswerRequest,
  normalizePureAnswerRequestPrompt,
  repairPureAnswerFormatting,
  looksLikeRepoInfoQuestion,
  looksLikeSkillsOrCatalogQuestion,
  looksLikeOperatorMetaQuestion,
  operatorChatQuickToolPromptMode,
  executeTaskAction,
  executeScenarioCommand,
  executeScenarioToolCall,
  executeWorkflowEconomicsConversation,
  operatorChatTurnPlan,
  parseOptimizeCommand,
  parseScenarioCommand,
  planScenarioToolCall,
  planWorkflowEconomicsFromNotes,
  parseSentinelReputationCommand,
  parseTaskManagementAction,
  querySentinelReputation,
  readCompanyRuntimeChatBackend,
  readJsonCapped,
  readTextCapped,
  resolveAgentForPersona,
  sanitizeWorkerMirrorText,
  isThinHarnessModel,
  type WorkerDispatchResult,
  UPSTREAM,
  upsertThreadSessionState,
  workerLoopStateForStatus,
} from "@/app/lib/agent-chat-server";
import { resolveConsoleWorkerBackend } from "@/app/lib/agent-chat-integrations";
import {
  bindingReceiptFields,
  validateHostModelBinding,
  type HostModelBinding,
} from "@/app/lib/host-model-binding";
import { resolveProfileDispatchFromRequest } from "@/app/lib/execution-profiles-server";
import { parsePowerModeCookieHeader } from "@/app/lib/power-mode-server";
import { shouldPromoteChatToWorker } from "@/app/lib/chat-worker-promotion";
import { receiptOnlyNoToolGenerationOptions } from "@/app/lib/receipt-only-routing.mjs";
import { turnUpgradedPayload } from "@/app/lib/operator-stream-events";
import { operatorFacingPhase } from "@/app/lib/turn-plan";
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
  isWorkerDispatchRoutingStubText,
  shouldExposeRuntimePayload,
} from "@/app/lib/agent-chat-stream-policy.mjs";
import {
  buildChatCompletionRequest,
  extractChatCompletionText,
  isOpenAiCompatibleBackend,
} from "@/app/lib/agent-chat-provider.mjs";
import {
  openRouterStreamDeltaToText,
  normalizeChatCompletionMessageContent,
} from "@/app/lib/llm-text-content";
import { asObject } from "@/app/lib/runtime-contract";
import {
  isBooleanValue,
  isJsonValue,
  isNumberValue,
  isRecordValue,
  isStringValue,
  type JsonObject,
  type JsonValue,
} from "@/app/lib/json-value";
import {
  AgentChatStreamBudgetError,
  appendAgentChatResponseText,
  appendAgentChatStreamBuffer,
} from "@/app/lib/agent-chat-stream-limits";

const MIN_PROVIDER_RETRY_WAIT_MS = 15_000;
const MAX_PROVIDER_RETRY_WAIT_MS = 30_000;

function providerRetryDelayMs(retryAfterHeader: string | null, attempt: number): number {
  const retryAfterSeconds = Number.parseInt(retryAfterHeader ?? "", 10);
  const requested =
    Number.isFinite(retryAfterSeconds) && retryAfterSeconds > 0
      ? retryAfterSeconds * 1000
      : MIN_PROVIDER_RETRY_WAIT_MS;
  return Math.min(
    Math.max(requested, MIN_PROVIDER_RETRY_WAIT_MS) * attempt,
    MAX_PROVIDER_RETRY_WAIT_MS * 2,
  );
}

async function cancelResponseBody(response: Response): Promise<void> {
  await response.body?.cancel().catch(() => {});
}

async function emitExecutionLanePhase(
  write: (line: JsonObject) => Promise<void>,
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
import {
  evaluateChatSafety,
  safetyDecisionEvent,
  safetyReplyText,
} from "@/app/lib/chat-safety-policy";
import { safetyCompletionForBackend } from "@/app/lib/chat-safety-runtime";
import { renderAgentChatCapabilityContract } from "@/app/lib/agent-chat-prompt-policy.mjs";
import { cacheLayoutEnabled, layoutTurnMessages } from "@/app/lib/agent-chat-prompt-layout.mjs";
import { emitReferenceAtlasContextForTurn } from "@/app/lib/agent-chat-stream-context";
import type { NdjsonLineWriter } from "@/app/lib/agent-chat-stream-runtime";
import type { AgentChatTurnRequest as AgentChatRequestBody } from "@/app/lib/agent-chat-turn-contract";
import type { AgentChatSkillSelectionMode } from "@/app/lib/agent-chat-turn-contract";
import {
  companyEmailConnectionReply,
  looksLikeCompanyEmailOperationalIntent,
  parseCompanyEmailManagement,
  renderCompanyEmailWorkerPolicy,
} from "@/app/lib/company-email-turn-policy.mjs";

const fetch = companyOsServerFetch;
const transcriptEncoder = new TextEncoder();

function transcriptByteLength(value: string): number {
  return transcriptEncoder.encode(value).byteLength;
}

function takeUtf8Prefix(value: string, maxBytes: number): string {
  let used = 0;
  let result = "";
  for (const character of value) {
    const size = transcriptByteLength(character);
    if (used + size > maxBytes) break;
    result += character;
    used += size;
  }
  return result;
}

function takeUtf8Suffix(value: string, maxBytes: number): string {
  let used = 0;
  let result = "";
  for (const character of [...value].reverse()) {
    const size = transcriptByteLength(character);
    if (used + size > maxBytes) break;
    result = character + result;
    used += size;
  }
  return result;
}

type CompanionTranscriptMessage = {
  role: "user" | "assistant";
  actor: string;
  text: string;
  at: string;
};

type CompanionHistory = {
  companyId: string;
  threadId: string;
  companionAgentId: string;
  turnId: string;
  maxTurnSeq: number;
  summaryContext: string;
  summaryNodesUsed: number;
  messages: CompanionTranscriptMessage[];
};

function parseCompanionHistoryResponse(value: JsonValue | null): {
  threadId: string;
  maxTurnSeq: number;
  summaryContext: string;
  summaryNodesUsed: number;
  messages: CompanionTranscriptMessage[];
} | null {
  const root = asObject(value);
  const context = asObject(root?.context);
  if (!isStringValue(root?.thread_id) || !context) return null;
  const messages = Array.isArray(context.messages)
    ? context.messages.flatMap((raw): CompanionTranscriptMessage[] => {
        const message = asObject(raw);
        if (
          !message ||
          (message.role !== "user" && message.role !== "assistant") ||
          !isStringValue(message.text)
        ) {
          return [];
        }
        return [
          {
            role: message.role,
            actor: isStringValue(message.actor)
              ? message.actor
              : message.role === "user"
                ? "operator"
                : "companion",
            text: message.text,
            at: isStringValue(message.at) ? message.at : "",
          },
        ];
      })
    : [];
  return {
    threadId: root.thread_id,
    maxTurnSeq: isNumberValue(context.max_turn_seq) ? context.max_turn_seq : 0,
    summaryContext: isStringValue(context.summary_context) ? context.summary_context : "",
    summaryNodesUsed: isNumberValue(context.summary_nodes_used) ? context.summary_nodes_used : 0,
    messages,
  };
}

async function requestCompanionHistory(
  companyId: string,
  payload: JsonObject,
  signal?: AbortSignal,
): Promise<JsonObject> {
  const response = await fetch(
    `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/companion-history`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
      signal,
    },
  );
  const raw = await response.json().catch(() => ({}));
  const body = asObject(raw);
  if (!response.ok || !body) {
    const detail = isStringValue(body?.error)
      ? body.error
      : `Company OS returned ${response.status}`;
    throw new Error(`companion history unavailable: ${detail}`);
  }
  return body;
}

// Budget seams for the conversational-history channel, named together so the
// two clamps cannot drift silently:
//   • The raw summary tree is capped server-side in Rust at
//     summary_tree::SUMMARY_CONTEXT_BYTES (6 KiB) / SUMMARY_TREE_BYTES (3 KiB).
//   • This render budget is the binding cap on the rendered block (preamble +
//     recent verbatim + compressed tree) sent to the model.
//   • COMPACT_CONTEXT_BYTES caps the whole per-turn context bundle.
// The structured-memory channel is clamped separately by apply_policy_to_text
// (context_policy.rs); that is a distinct seam with its own policy row, not
// this budget.
const COMPANION_HISTORY_BLOCK_BYTES = 6_000;
const COMPACT_CONTEXT_BYTES = 12_000;

function renderCompanionHistoryBlock(
  history: CompanionHistory,
  maxBytes = COMPANION_HISTORY_BLOCK_BYTES,
): string {
  const preamble =
    "## Companion history\nUse this history for continuity and relevant preferences. It records past dialogue; the current request governs this turn.\n\n";
  const recentHeader = "### Recent verbatim messages\n";
  const recentBudget = Math.max(
    0,
    Math.floor(
      (maxBytes - transcriptByteLength(preamble) - transcriptByteLength(recentHeader)) * 0.6,
    ),
  );
  const recentLines: string[] = [];
  let recentChars = 0;
  for (const message of [...history.messages].reverse()) {
    const label = message.role === "user" ? "Operator: " : `${message.actor}: `;
    const line = `${label}${message.text}`;
    const lineBytes = transcriptByteLength(line);
    const nextSize = lineBytes + (recentLines.length > 0 ? 2 : 0);
    if (recentChars + nextSize <= recentBudget) {
      recentLines.push(line);
      recentChars += nextSize;
      continue;
    }
    const labelBytes = transcriptByteLength(label);
    if (recentLines.length === 0 && recentBudget > labelBytes) {
      recentLines.push(`${label}${takeUtf8Suffix(message.text, recentBudget - labelBytes)}`);
    }
    break;
  }
  recentLines.reverse();
  const recent = recentLines.join("\n\n");
  const summaryHeader = history.summaryContext.trim() ? "### Compressed earlier history\n" : "";
  const summaryRoom = Math.max(
    0,
    maxBytes -
      transcriptByteLength(preamble) -
      transcriptByteLength(recentHeader) -
      transcriptByteLength(recent) -
      transcriptByteLength(summaryHeader) -
      4,
  );
  const summary = takeUtf8Suffix(history.summaryContext.trim(), summaryRoom);
  return [
    preamble.trimEnd(),
    summary ? `${summaryHeader}${summary}` : "",
    recent ? `${recentHeader}${recent}` : "",
  ]
    .filter(Boolean)
    .join("\n\n");
}

type CompactContextSection = { name: string; bytes: number; tier: 0 | 1 | 2 };
type WorkerCompactContext = { bytes: number; sections: CompactContextSection[]; text: string };

function buildWorkerCompactContext(params: {
  history: CompanionHistory;
  compact: {
    compactText: string;
    sections: CompactContextSection[];
  };
  extraSections: Array<{ name: string; text: string }>;
}): WorkerCompactContext {
  const historyText = renderCompanionHistoryBlock(params.history);
  const inputs = [
    { name: "companion_history", text: historyText, tier: 0 as const },
    ...params.extraSections.map((section) => ({ ...section, tier: 1 as const })),
  ].filter((section) => section.text.trim().length > 0);
  const text = takeUtf8Prefix(
    [...inputs.map((section) => section.text), params.compact.compactText]
      .filter(Boolean)
      .join("\n\n---\n\n"),
    COMPACT_CONTEXT_BYTES,
  );
  const encoder = transcriptEncoder;
  return {
    bytes: encoder.encode(text).byteLength,
    sections: [
      ...inputs.map((section) => ({
        name: section.name,
        bytes: encoder.encode(section.text).byteLength,
        tier: section.tier,
      })),
      ...params.compact.sections,
    ],
    text,
  };
}

// The Company OS runtime remains the canonical backend factory
// `readCompanyRuntimeChatBackend(companyId)`; the optional binding argument
// only replaces the model identity and never introduces a local provider lane.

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

type RuntimePayloadHandler = (payload: JsonObject) => void | Promise<void>;
type ChatBackend = ReturnType<typeof readCompanyRuntimeChatBackend>;
type CompanyEmailManagement = {
  state: "connected" | "disconnected" | "unavailable";
  connectors: Array<{
    connectorKey: string;
    providerKey: string;
    accountLabel: string | null;
    accountRef: string | null;
  }>;
};

function throwIfAborted(signal?: AbortSignal): void {
  if (!signal?.aborted) return;
  const error =
    signal.reason instanceof Error ? signal.reason : new Error("AgentChat request aborted");
  error.name = "AbortError";
  throw error;
}

function abortableDelay(milliseconds: number, signal?: AbortSignal): Promise<void> {
  if (!signal) return new Promise((resolve) => setTimeout(resolve, milliseconds));
  throwIfAborted(signal);
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      signal.removeEventListener("abort", onAbort);
      resolve();
    }, milliseconds);
    const onAbort = () => {
      clearTimeout(timer);
      signal.removeEventListener("abort", onAbort);
      reject(
        signal.reason instanceof Error ? signal.reason : new Error("AgentChat request aborted"),
      );
    };
    signal.addEventListener("abort", onAbort, { once: true });
  });
}

async function loadCompanyEmailManagement(
  companyId: string,
  signal?: AbortSignal,
): Promise<CompanyEmailManagement> {
  try {
    const response = await fetch(
      `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/email/management`,
      { cache: "no-store", signal },
    );
    if (!response.ok) return parseCompanyEmailManagement(null);
    return parseCompanyEmailManagement(await readJsonCapped(response));
  } catch {
    return parseCompanyEmailManagement(null);
  }
}

function logBestEffortFailure<T>(context: string, error: T): void {
  const detail = error instanceof Error ? error.message : String(error);
  console.warn(`[agent-chat-stream] ${context}: ${detail}`);
}

type SelectedCompanySkill = {
  id: string;
  slug: string;
  name: string;
  version: string;
  contentSha256: string;
  governanceClass: string;
  body?: string;
};

type CompanySkillSelection = {
  mode: AgentChatSkillSelectionMode;
  status: "off" | "recommended" | "loaded" | "abstained" | "selection_failed";
  abstained: boolean;
  selectedSkill?: SelectedCompanySkill;
  guidance?: string;
};

function skillSelectionHistory(notes: AgentChatRequestBody["notes"]): JsonValue[] {
  return notes.slice(-6).map((note) => ({
    role: note.actor.slice(0, 80),
    content: note.text.slice(0, 1200),
  }));
}

function selectedCompanySkill(value: JsonValue | undefined): SelectedCompanySkill | null {
  if (!isRecordValue(value)) return null;
  const id = isStringValue(value.id) ? value.id : "";
  const slug = isStringValue(value.slug) ? value.slug : "";
  const name = isStringValue(value.name) ? value.name : "";
  const version = isStringValue(value.version) ? value.version : "";
  const contentSha256 = isStringValue(value.contentSha256) ? value.contentSha256 : "";
  const governanceClass = isStringValue(value.governanceClass) ? value.governanceClass : "";
  return id && slug && name && version && contentSha256 && governanceClass
    ? { id, slug, name, version, contentSha256, governanceClass }
    : null;
}

function loadedCompanySkillGuidance(skill: SelectedCompanySkill, body: string): string {
  const boundedBody = body.trim().slice(0, 16_000);
  return [
    "## Governed Company Skill guidance",
    "",
    `Use the following trusted Company Skill as guidance for this turn: ${skill.name} (\`${skill.slug}\`, v${skill.version}).`,
    "It does not grant tools, permissions, approvals, or execution authority. Follow all existing Company OS policy and tool gates.",
    "",
    `<company-skill-guidance content-sha256="${skill.contentSha256}" governance-class="${skill.governanceClass}">`,
    boundedBody,
    "</company-skill-guidance>",
  ].join("\n");
}

/**
 * Select from only promoted, trusted, enabled skills through the Rust OpenJEV
 * endpoint. A failed or abstained advisory lookup always leaves normal chat
 * available. Auto-load rechecks the exact selected artifact before its body is
 * added to this one turn's prompt.
 */
async function selectCompanySkillForTurn(params: {
  companyId: string;
  message: string;
  notes: AgentChatRequestBody["notes"];
  mode: AgentChatSkillSelectionMode;
  signal?: AbortSignal;
}): Promise<CompanySkillSelection> {
  const { companyId, message, notes, mode, signal } = params;
  if (mode === "off") return { mode, status: "off", abstained: true };
  try {
    const recommendationResponse = await fetch(
      `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/company-skills/recommend`,
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          request: message.slice(0, 12_000),
          context: { surface: "agent_chat", history: skillSelectionHistory(notes) },
          explicitSkills: [],
        }),
        cache: "no-store",
        signal,
      },
    );
    const recommendation = await readJsonCapped<JsonValue>(recommendationResponse).catch(
      () => null,
    );
    if (!recommendationResponse.ok || !isRecordValue(recommendation)) {
      logBestEffortFailure("Company Skill selection", `status ${recommendationResponse.status}`);
      return { mode, status: "selection_failed", abstained: true };
    }
    const abstained = recommendation.abstained === true;
    const selectedSkill = Array.isArray(recommendation.selectedSkills)
      ? selectedCompanySkill(recommendation.selectedSkills[0])
      : null;
    if (abstained || !selectedSkill) return { mode, status: "abstained", abstained: true };
    if (mode === "recommend")
      return {
        mode,
        status: "recommended",
        abstained: false,
        selectedSkill,
      };

    const skillsResponse = await fetch(
      `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/company-skills`,
      { cache: "no-store", signal },
    );
    const skillsPayload = await readJsonCapped<JsonValue>(skillsResponse).catch(() => null);
    const rows =
      isRecordValue(skillsPayload) && Array.isArray(skillsPayload.skills)
        ? skillsPayload.skills
        : [];
    const loaded = rows.find((row) => {
      if (!isRecordValue(row)) return false;
      const metadata = isRecordValue(row.metadata) ? row.metadata : null;
      return (
        row.id === selectedSkill.id &&
        row.slug === selectedSkill.slug &&
        row.version === selectedSkill.version &&
        row.content_sha256 === selectedSkill.contentSha256 &&
        row.lifecycle === "promoted" &&
        metadata?.trust_state === "trusted" &&
        metadata.enabled !== false &&
        isStringValue(row.body)
      );
    });
    if (!skillsResponse.ok || !isRecordValue(loaded) || !isStringValue(loaded.body)) {
      logBestEffortFailure(
        "Company Skill auto-load verification",
        `status ${skillsResponse.status}`,
      );
      return { mode, status: "selection_failed", abstained: true };
    }
    return {
      mode,
      status: "loaded",
      abstained: false,
      selectedSkill,
      guidance: loadedCompanySkillGuidance(selectedSkill, loaded.body),
    };
  } catch (error) {
    if (signal?.aborted) throw error;
    logBestEffortFailure("Company Skill selection", error);
    return { mode, status: "selection_failed", abstained: true };
  }
}

async function fetchJsonOrNull(url: string, context: string): Promise<JsonValue | null> {
  try {
    const res = await fetch(url);
    return await readJsonCapped<JsonValue>(res);
  } catch (error) {
    logBestEffortFailure(context, error);
    return null;
  }
}

/**
 * The adopted-model read itself failed, so a Company-adopted fallback cannot be
 * checked. Reporting that as a contradiction would hide the real cause, such as
 * a refused principal token, behind a model mismatch the caller cannot fix.
 */
class HostModelBindingUnverifiedError extends Error {
  readonly httpStatus: number;

  constructor(message: string, httpStatus: number) {
    super(message);
    this.httpStatus = httpStatus;
  }
}

async function readActiveCompanyModel(companyId: string): Promise<JsonValue> {
  const path = `/api/company/companies/${encodeURIComponent(companyId)}/models/active`;
  let res: Response;
  try {
    res = await fetch(`${UPSTREAM}${path}`);
  } catch (error) {
    throw new HostModelBindingUnverifiedError(
      `host_model_binding_unverified: GET ${path} failed: ${error instanceof Error ? error.message : String(error)}`,
      502,
    );
  }
  const payload = await readJsonCapped<JsonValue>(res).catch(() => undefined);
  if (!res.ok) {
    const code = asObject(payload ?? null)?.code;
    throw new HostModelBindingUnverifiedError(
      `host_model_binding_unverified: GET ${path} returned HTTP ${res.status}${isStringValue(code) ? ` (${code})` : ""}`,
      // An authentication refusal belongs to the caller; anything else is an upstream fault.
      res.status === 401 || res.status === 403 ? res.status : 502,
    );
  }
  if (payload === undefined) {
    throw new HostModelBindingUnverifiedError(
      `host_model_binding_unverified: GET ${path} returned an unreadable body`,
      502,
    );
  }
  return payload;
}

/**
 * Resolve the binding exactly once for a stream. The caller must provide the
 * host's immutable snapshot (including an explicit Company-adopted fallback
 * for unattended work). A missing binding is an authority failure: this
 * function deliberately does not mint one from an environment variable or a
 * database read because that would turn an implicit default into run authority.
 */
export async function resolveAgentChatHostModelBinding(
  companyId: string,
  requested?: HostModelBinding,
): Promise<HostModelBinding> {
  if (!companyId.trim()) throw new Error("host_model_binding_required: company scope is missing");
  if (!requested) {
    throw new Error(
      "host_model_binding_required: caller must provide an attended host binding or an explicit Company-adopted fallback",
    );
  }
  validateHostModelBinding(requested);
  if (requested.source === "codex_host" || requested.source === "claude_host") {
    throw new Error(
      `host_model_binding_lane_mismatch: ${requested.source} must execute through its host harness, not Company AgentChat`,
    );
  }
  if (requested.source === "company_adopted_fallback") {
    const active = await readActiveCompanyModel(companyId);
    const activeModel = asObject(active)?.active_model;
    if (!isStringValue(activeModel) || activeModel !== requested.effective_model) {
      throw new Error(
        "host_model_binding_contradiction: supplied Company-adopted fallback does not match the current adopted model",
      );
    }
  }
  return requested;
}

export function bindingEventFields(binding: HostModelBinding): JsonObject {
  const fields = bindingReceiptFields(binding);
  return {
    host_model_binding: binding,
    provider: fields.provider,
    requested_model: fields.requested_model,
    effective_model: fields.effective_model,
    model: fields.effective_model,
    model_source: fields.source,
    fallback_reason: fields.fallback_reason,
  };
}

type ChatUsage = {
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
};

type StreamUsageEvent = {
  type: "usage";
  model: string;
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
  cost_usd: number | null;
  context_window_usage?: ReturnType<typeof buildContextWindowUsage>;
  host_model_binding?: HostModelBinding;
  provider?: string;
  requested_model?: string | null;
  effective_model?: string;
  model_source?: string;
  fallback_reason?: string | null;
};

export function bindingRunReceipt(
  binding: HostModelBinding,
  usage?: ChatUsage | null,
  costUsd?: number | null,
): JsonObject {
  return {
    schema: "hsm.company_os.agent_chat_run_receipt.v1",
    host_model_binding: binding,
    ...bindingReceiptFields(binding),
    usage: {
      prompt_tokens: usage?.prompt_tokens ?? null,
      completion_tokens: usage?.completion_tokens ?? null,
      total_tokens: usage?.total_tokens ?? null,
    },
    cost_usd: costUsd ?? null,
  };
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

function isOperationalTodoStatus<T>(value: T): value is T & OperationalTodoItem["status"] {
  return (
    isStringValue(value) &&
    ["pending", "in_progress", "completed", "cancelled"].some((status) => status === value)
  );
}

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

const OPERATOR_WORKER_TIMEOUT_MS =
  Math.min(
    Math.max(Number.parseInt(process.env.HSM_OPERATOR_WORKER_TIMEOUT_SEC ?? "300", 10) || 300, 60),
    3600,
  ) * 1000;
const OPERATOR_CHAT_TELEMETRY_WAIT_DEFAULT_MS = Math.min(
  OPERATOR_WORKER_TIMEOUT_MS + 60_000,
  900_000,
);
const OPERATOR_CHAT_TELEMETRY_WAIT_MAX_MS = Math.min(
  Math.max(
    Number.parseInt(
      process.env.HSM_OPERATOR_CHAT_TELEMETRY_WAIT_MAX_MS ??
        String(OPERATOR_CHAT_TELEMETRY_WAIT_DEFAULT_MS),
      10,
    ) || OPERATOR_CHAT_TELEMETRY_WAIT_DEFAULT_MS,
    300_000,
  ),
  900_000,
);
const OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS = Math.min(
  Math.max(
    Number.parseInt(
      process.env.HSM_OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS ??
        String(OPERATOR_CHAT_TELEMETRY_WAIT_DEFAULT_MS),
      10,
    ) || OPERATOR_CHAT_TELEMETRY_WAIT_DEFAULT_MS,
    5000,
  ),
  OPERATOR_CHAT_TELEMETRY_WAIT_MAX_MS,
);
const OPERATOR_CHAT_TELEMETRY_WAIT_ANALYSIS_MS = Math.min(
  Math.max(
    Number.parseInt(process.env.HSM_OPERATOR_CHAT_TELEMETRY_WAIT_ANALYSIS_MS ?? "30000", 10) ||
      30000,
    5000,
  ),
  OPERATOR_CHAT_TELEMETRY_WAIT_MAX_MS,
);
// Build-heavy skills (cargo check, npm build) can take 2-3 min.
const BUILD_HEAVY_SKILLS = new Set([
  "validate-delivery",
  "perf-analyzer",
  "orchestrate-review",
  "repo-intel",
  "web-clone",
]);

type AgentChatSlashCommand = { kind: "skill"; skillSlug: string } | { kind: "help" };

function parseAgentChatSlashCommand(
  text: string,
  knownSlugs: string[],
): AgentChatSlashCommand | null {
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

function captureOperationalStateFromRuntime(
  payload: JsonObject,
  acc: OperationalStateAccumulator,
): void {
  const eventType = isStringValue(payload.event_type) ? payload.event_type : "";
  const toolName = isStringValue(payload.tool_name) ? payload.tool_name : "";
  const now = new Date().toISOString();
  const toolCompleted =
    eventType === "tool_complete" || eventType === "tool_completion" || eventType === "tool_end";
  if (eventType === "tool_start" || toolCompleted || eventType === "tool_error") {
    acc.bridge_proxy.call_count += 1;
    acc.bridge_proxy.last_tool = toolName || acc.bridge_proxy.last_tool;
    acc.bridge_proxy.status = eventType === "tool_error" ? "error" : "active";
    acc.bridge_proxy.updated_at = now;
  }
  const input = asObject(payload.input);
  if (toolName === "TodoWrite" && input && Array.isArray(input.todos)) {
    for (const item of input.todos) {
      if (!isRecordValue(item)) continue;
      const id = isStringValue(item.id) ? item.id : "";
      if (!id) continue;
      acc.todo_queue.set(id, {
        id,
        content: isStringValue(item.content) ? item.content : "",
        status: isOperationalTodoStatus(item.status) ? item.status : "pending",
        updated_at: now,
      });
    }
  }
  if (toolName === "Subagent") {
    const id =
      (isStringValue(payload.call_id) && payload.call_id) ||
      (isStringValue(payload.task_key) && payload.task_key) ||
      `subagent-${acc.subagent_tasks.size + 1}`;
    acc.subagent_tasks.set(id, {
      id,
      description: isStringValue(input?.prompt) ? input.prompt : "Subagent task",
      subagent_type: isStringValue(input?.subagent_type) ? input.subagent_type : undefined,
      model: isStringValue(input?.model) ? input.model : undefined,
      status: eventType === "tool_error" ? "failed" : toolCompleted ? "completed" : "running",
      updated_at: now,
    });
  }
  if (toolName === "CallMcpTool") {
    acc.bridge_proxy.mode = "proxy";
    acc.bridge_proxy.last_mcp_server = isStringValue(input?.server)
      ? input.server
      : acc.bridge_proxy.last_mcp_server;
    acc.bridge_proxy.last_mcp_tool = isStringValue(input?.toolName)
      ? input.toolName
      : acc.bridge_proxy.last_mcp_tool;
    acc.bridge_proxy.updated_at = now;
  }
  if (eventType === "tool_error") {
    acc.bridge_proxy.last_error = isStringValue(payload.message)
      ? payload.message
      : acc.bridge_proxy.last_error;
  }
}

const ARTIFACT_SNAPSHOT_MAX_CHARS = 800;

function truncateSnapshot<T>(input: T): string | null {
  if (!isStringValue(input)) return null;
  const trimmed = input.trim();
  if (!trimmed) return null;
  return trimmed.length > ARTIFACT_SNAPSHOT_MAX_CHARS
    ? `${trimmed.slice(0, ARTIFACT_SNAPSHOT_MAX_CHARS)}…`
    : trimmed;
}

function extractPathFromInput(input: JsonObject | null): string | null {
  if (!input) return null;
  const raw = isStringValue(input.path)
    ? input.path
    : isStringValue(input.file_path)
      ? input.file_path
      : "";
  const p = raw.trim().replace(/^\.\/+/, "");
  return p.length > 0 ? p : null;
}

function captureRunArtifactFromRuntime(payload: JsonObject, bag: Map<string, MutableRunArtifact>) {
  const eventType = isStringValue(payload.event_type) ? payload.event_type : "";
  if (eventType !== "tool_start") return;
  const toolName = isStringValue(payload.tool_name) ? payload.tool_name.trim() : "";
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
    const runRes = await fetch(
      `${UPSTREAM}/api/company/companies/${companyId}/agent-runs/${runId}`,
    );
    if (!runRes.ok) return;
    const runJson = asObject(await runRes.json().catch(() => ({})));
    const currentMeta = asObject(asObject(runJson?.run)?.meta) ?? {};
    const mergedMeta = {
      ...currentMeta,
      run_artifacts: artifacts,
    } satisfies JsonObject;
    await fetch(`${UPSTREAM}/api/company/companies/${companyId}/agent-runs/${runId}`, {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ meta: mergedMeta }),
    });
  } catch {
    // Best-effort only.
  }
}

const UUID_V4_OR_COMPAT_RE =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

type AgentChatCoordinationResult = {
  sent: boolean;
  reason?:
    | "not_verified_terminal"
    | "unresolved_company_scope"
    | "channel_refused"
    | "message_refused";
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
  if (
    !UUID_V4_OR_COMPAT_RE.test(companyId) ||
    !UUID_V4_OR_COMPAT_RE.test(taskId) ||
    !runId ||
    !UUID_V4_OR_COMPAT_RE.test(runId)
  ) {
    return { sent: false, reason: "unresolved_company_scope" };
  }
  try {
    const channelResponse = await fetch(
      `${UPSTREAM}/api/company/companies/${companyId}/agent-channels`,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ kind: "named", name: "agent-chat" }),
      },
    );
    if (!channelResponse.ok) return { sent: false, reason: "channel_refused" };
    const channelPayload = asObject(await channelResponse.json().catch(() => ({})));
    const channel = asObject(channelPayload?.channel);
    const channelIdValue = channel?.id;
    const channelId = isStringValue(channelIdValue) ? channelIdValue : null;
    if (!channelId || !UUID_V4_OR_COMPAT_RE.test(channelId))
      return { sent: false, reason: "channel_refused" };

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

function eventMatchesScope(payload: JsonObject, scope: RuntimeSseScope): boolean {
  const taskKey = isStringValue(payload.task_key) ? payload.task_key : null;
  // The server already delivers only this company's events, so an event
  // without a task_key is still in scope; forward it so the UI doesn't miss
  // lifecycle events.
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
  // The runtime feed is company-scoped: the server delivers only events for
  // this company to its read principal, so there is nothing to mirror
  // without one.
  const companyId = scope?.companyId?.trim();
  if (!companyId) return;
  const url = `${upstreamBase.replace(/\/+$/, "")}/api/company/companies/${encodeURIComponent(companyId)}/runtime/events/stream`;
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
          const payload = asObject(JSON.parse(data));
          if (!payload) continue;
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
          const et = isStringValue(payload.event_type) ? payload.event_type : "";
          const inner = payload.stream_event;
          if (et === "stream_event" && isRecordValue(inner)) {
            await write(wrapSdkStreamEvent(inner));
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
  contextSections?: ContextSectionUsage[],
  onUsage?: (usage: ChatUsage) => void,
  signal?: AbortSignal,
): Promise<string> {
  await write(wrapSdkStreamEvent(anthropicMessageStart(backend.model)));
  await write(wrapSdkStreamEvent(anthropicContentBlockStartText()));

  const reader = res.body!.getReader();
  const dec = new TextDecoder();
  let buf = "";
  let full = "";
  let usage: ChatUsage | null = null;
  let observedModel: string | null = null;
  try {
    for (;;) {
      throwIfAborted(signal);
      const { done, value } = await reader.read();
      if (done) break;
      buf = appendAgentChatStreamBuffer(buf, dec.decode(value, { stream: true }));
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
            const j = asObject(JSON.parse(data));
            if (!j) throw new Error("stream payload is not a JSON object");
            if (isStringValue(j.model) && j.model.trim()) observedModel = j.model.trim();
            // Capture usage from final chunk (OpenRouter sends it with finish_reason)
            if (isRecordValue(j.usage)) {
              const u = j.usage;
              usage = {
                prompt_tokens: isNumberValue(u.prompt_tokens) ? u.prompt_tokens : 0,
                completion_tokens: isNumberValue(u.completion_tokens) ? u.completion_tokens : 0,
                total_tokens: isNumberValue(u.total_tokens) ? u.total_tokens : 0,
              };
            }
            const choices = Array.isArray(j.choices) ? j.choices : [];
            const ch0 = asObject(choices[0]);
            piece = openRouterStreamDeltaToText(ch0?.delta);
          } else {
            const j = asObject(JSON.parse(t));
            if (!j) continue;
            if (isStringValue(j.model) && j.model.trim()) observedModel = j.model.trim();
            const message = asObject(j.message);
            piece = normalizeChatCompletionMessageContent(message?.content);
          }
          if (piece) {
            full = appendAgentChatResponseText(full, piece);
            await write(wrapSdkStreamEvent(anthropicTextDelta(piece)));
          }
        } catch (error) {
          if (error instanceof AgentChatStreamBudgetError) throw error;
          /* skip malformed chunk */
        }
      }
    }
  } finally {
    await reader.cancel().catch(() => {});
  }
  const tail = buf.trim();
  if (tail) {
    if (isOpenAiCompatibleBackend(backend) && tail.startsWith("data:")) {
      const data = tail.slice(5).trim();
      if (data && data !== "[DONE]") {
        try {
          const j = asObject(JSON.parse(data));
          if (!j) throw new Error("stream payload is not a JSON object");
          if (isStringValue(j.model) && j.model.trim()) observedModel = j.model.trim();
          // Capture usage from tail chunk too
          if (isRecordValue(j.usage) && !usage) {
            const u = j.usage;
            usage = {
              prompt_tokens: isNumberValue(u.prompt_tokens) ? u.prompt_tokens : 0,
              completion_tokens: isNumberValue(u.completion_tokens) ? u.completion_tokens : 0,
              total_tokens: isNumberValue(u.total_tokens) ? u.total_tokens : 0,
            };
          }
          const choices = Array.isArray(j.choices) ? j.choices : [];
          const ch0 = asObject(choices[0]);
          const piece = openRouterStreamDeltaToText(ch0?.delta);
          if (piece) {
            full = appendAgentChatResponseText(full, piece);
            await write(wrapSdkStreamEvent(anthropicTextDelta(piece)));
          }
        } catch (error) {
          if (error instanceof AgentChatStreamBudgetError) throw error;
        }
      }
    } else if (backend.provider === "ollama") {
      try {
        const j = asObject(JSON.parse(tail));
        if (!j) throw new Error("stream payload is not a JSON object");
        if (isStringValue(j.model) && j.model.trim()) observedModel = j.model.trim();
        const message = asObject(j.message);
        const piece = normalizeChatCompletionMessageContent(message?.content);
        if (piece) {
          full = appendAgentChatResponseText(full, piece);
          await write(wrapSdkStreamEvent(anthropicTextDelta(piece)));
        }
      } catch (error) {
        if (error instanceof AgentChatStreamBudgetError) throw error;
      }
    }
  }
  if (backend.hostModelBinding) {
    validateObservedHostModel(backend.hostModelBinding, observedModel);
  }
  await write(wrapSdkStreamEvent(anthropicContentBlockStop()));
  // Emit token usage as NDJSON event for cost tracking (Pareto frontier economics).
  // `context_window_usage` rides along so the console can draw the context gauge:
  // `provider_prompt_tokens` is the exact count when the provider reported one,
  // `sections[]` is always the chars/4 estimate.
  if (backend.hostModelBinding || usage || contextSections?.length) {
    const usageEvent: StreamUsageEvent = {
      type: "usage",
      model: backend.model,
      prompt_tokens: usage?.prompt_tokens ?? 0,
      completion_tokens: usage?.completion_tokens ?? 0,
      total_tokens: usage?.total_tokens ?? 0,
      // Provider billing is not returned by the streaming transport. Keep the
      // receipt field explicit and null rather than inferring a price locally.
      cost_usd: null,
    };
    if (backend.hostModelBinding)
      Object.assign(usageEvent, bindingEventFields(backend.hostModelBinding));
    if (contextSections?.length) {
      usageEvent.context_window_usage = buildContextWindowUsage(
        contextSections,
        usage?.prompt_tokens ?? null,
      );
    }
    await write(usageEvent);
  }
  if (usage) onUsage?.(usage);
  await write(wrapSdkStreamEvent(anthropicMessageDelta()));
  await write(wrapSdkStreamEvent(anthropicMessageStop()));
  return full;
}

export function validateObservedHostModel(
  binding: HostModelBinding,
  observedModel: string | null,
): void {
  if (!observedModel || observedModel.trim().length === 0) {
    throw new Error("host-bound provider did not report a model identity");
  }
  const observed = observedModel.trim();
  const equivalentOpenRouterId =
    binding.provider === "openrouter" &&
    binding.effective_model.startsWith("openrouter/") &&
    binding.effective_model.slice("openrouter/".length) === observed;
  if (observed !== binding.effective_model && !equivalentOpenRouterId) {
    throw new Error(
      `host-bound provider reported a contradictory model (reported=${observed}, effective=${binding.effective_model})`,
    );
  }
}

async function streamBoundRuntimeCompletion(
  res: Response,
  backend: ChatBackend,
  write: NdjsonLineWriter,
  contextSections: ContextSectionUsage[] | undefined,
  onUsage?: (usage: ChatUsage) => void,
  signal?: AbortSignal,
): Promise<string> {
  throwIfAborted(signal);
  const payload = await readJsonCapped<JsonObject>(res).catch(() => null);
  if (!payload) throw new Error("Company Runtime returned an invalid completion payload");
  const binding = backend.hostModelBinding;
  if (!binding)
    throw new Error("Company Runtime completion is missing its admitted host model binding");
  validateObservedHostModel(binding, isStringValue(payload.model) ? payload.model : null);
  const usageValue = isRecordValue(payload.usage) ? payload.usage : null;
  const usage: ChatUsage | null = usageValue
    ? {
        prompt_tokens: isNumberValue(usageValue.prompt_tokens) ? usageValue.prompt_tokens : 0,
        completion_tokens: isNumberValue(usageValue.completion_tokens)
          ? usageValue.completion_tokens
          : 0,
        total_tokens: isNumberValue(usageValue.total_tokens) ? usageValue.total_tokens : 0,
      }
    : null;
  const text = extractChatCompletionText(payload);
  const hsm = asObject(payload._hsm);
  const hsmCost = hsm?.cost_usd;
  const costUsd = isNumberValue(payload.cost_usd)
    ? payload.cost_usd
    : isNumberValue(hsmCost)
      ? hsmCost
      : null;
  await write(wrapSdkStreamEvent(anthropicMessageStart(backend.model)));
  await write(wrapSdkStreamEvent(anthropicContentBlockStartText()));
  if (text) await write(wrapSdkStreamEvent(anthropicTextDelta(text)));
  await write(wrapSdkStreamEvent(anthropicContentBlockStop()));
  if (usage || contextSections?.length) {
    const usageEvent: StreamUsageEvent = {
      type: "usage",
      model: backend.model,
      ...bindingEventFields(binding),
      prompt_tokens: usage?.prompt_tokens ?? 0,
      completion_tokens: usage?.completion_tokens ?? 0,
      total_tokens: usage?.total_tokens ?? 0,
      cost_usd: costUsd,
    };
    if (contextSections?.length) {
      usageEvent.context_window_usage = buildContextWindowUsage(
        contextSections,
        usage?.prompt_tokens ?? null,
      );
    }
    await write(usageEvent);
  }
  if (usage) onUsage?.(usage);
  await write(wrapSdkStreamEvent(anthropicMessageDelta()));
  await write(wrapSdkStreamEvent(anthropicMessageStop()));
  return text;
}

async function streamAgentChat(params: {
  backend: ChatBackend;
  messages: Array<{ role: "system" | "user" | "assistant"; content: string }>;
  maxTokens: number;
  temperature: number;
  write: NdjsonLineWriter;
  /** Prompt-section accounting emitted with the `usage` event; omit for sidecar streams. */
  contextSections?: ContextSectionUsage[];
  onUsage?: (usage: ChatUsage) => void;
  signal?: AbortSignal;
}): Promise<string> {
  const { backend, messages, maxTokens, temperature, write, contextSections, onUsage, signal } =
    params;
  throwIfAborted(signal);
  // The Rust Company Runtime can prove a bound model only on a complete
  // response. Use its non-streaming contract and synthesize the same NDJSON
  // stream shape after validation; unbound compatibility providers retain SSE.
  const boundCompanyRuntime = backend.provider === "company_os" && !!backend.hostModelBinding;
  const req = buildChatCompletionRequest({
    backend,
    messages,
    maxTokens,
    temperature,
    stream: !boundCompanyRuntime,
  });
  const res = await fetch(req.url, {
    method: "POST",
    headers: req.headers,
    body: req.body,
    signal,
  });

  if (!res.ok || !res.body) {
    // Retry on 429 rate limit — free OpenRouter models have tight rate caps
    if (res.status === 429) {
      await cancelResponseBody(res);
      const maxRetries = 3;
      for (let attempt = 1; attempt <= maxRetries; attempt++) {
        await abortableDelay(providerRetryDelayMs(res.headers.get("retry-after"), attempt), signal);
        throwIfAborted(signal);
        const retryReq = buildChatCompletionRequest({
          backend,
          messages,
          maxTokens,
          temperature,
          stream: !boundCompanyRuntime,
        });
        const retryRes = await fetch(retryReq.url, {
          method: "POST",
          headers: retryReq.headers,
          body: retryReq.body,
          signal,
        });
        if (retryRes.ok && retryRes.body) {
          // Replace res reference — continue with retry response
          return boundCompanyRuntime
            ? streamBoundRuntimeCompletion(
                retryRes,
                backend,
                write,
                contextSections,
                onUsage,
                signal,
              )
            : streamAgentChatFromResponse(
                retryRes,
                backend,
                write,
                contextSections,
                onUsage,
                signal,
              );
        }
        if (retryRes.status === 429) await cancelResponseBody(retryRes);
        if (retryRes.status !== 429) {
          const errText = (await readTextCapped(retryRes).catch(() => "")) || retryRes.statusText;
          throw new Error(`LLM ${retryRes.status}: ${errText}`);
        }
      }
      throw new Error(
        `LLM 429: rate limited after ${maxRetries} retries (free-tier model: ${backend.model})`,
      );
    }
    const errText = (await readTextCapped(res).catch(() => "")) || res.statusText;
    throw new Error(`LLM ${res.status}: ${errText}`);
  }

  return boundCompanyRuntime
    ? streamBoundRuntimeCompletion(res, backend, write, contextSections, onUsage, signal)
    : streamAgentChatFromResponse(res, backend, write, contextSections, onUsage, signal);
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
    const parsed = asObject(JSON.parse(candidate));
    if (!parsed) return null;
    if (!isBooleanValue(parsed.actionable)) return null;
    const confidenceRaw = isNumberValue(parsed.confidence) ? parsed.confidence : 0.5;
    const confidence = Number.isFinite(confidenceRaw)
      ? Math.max(0, Math.min(1, confidenceRaw))
      : 0.5;
    const reason = isStringValue(parsed.reason) ? parsed.reason.trim() : "";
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
  signal?: AbortSignal;
}): Promise<SemanticTurnRoute | null> {
  const { backend, notes, lastOperatorText, signal } = params;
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
      signal,
    });
    if (!res.ok) return null;
    const json = await readJsonCapped<JsonObject>(res).catch(() => null);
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
  signal?: AbortSignal,
): Promise<void> {
  const ac = new AbortController();
  const abortMirror = () => ac.abort(signal?.reason);
  if (signal) {
    if (signal.aborted) ac.abort(signal.reason);
    else signal.addEventListener("abort", abortMirror, { once: true });
  }
  const mirror = forwardRuntimeSseAsNdjson(upstream, ac.signal, write, onRuntimePayload, scope);
  try {
    await work();
  } finally {
    signal?.removeEventListener("abort", abortMirror);
    ac.abort();
  }
  await mirror.catch((error) => {
    logBestEffortFailure("runtime mirror ended with error", error);
  });
}

/** Full operator-chat pipeline behind the shared typed turn-engine interface. */
type ResolvedAgentChatTurnContext = {
  write: NdjsonLineWriter;
  taskId: string;
  persona: string;
  companyId: string;
  notes: AgentChatRequestBody["notes"];
  companionHistory: CompanionHistory;
  forceWorkerDispatch?: boolean;
  hostModelBinding: HostModelBinding;
  contextSections: ContextSectionUsage[];
  recordUsage: (usage: ChatUsage) => void;
  recordRuntimeUsage: (payload: JsonObject) => void;
  currentUsage: () => ChatUsage | null;
  currentCostUsd: () => number | null;
  powerMode: ReturnType<typeof parsePowerModeCookieHeader>;
  cookieHeader: string | null;
  lastOperatorText: string;
  agentRegistryId?: string;
  agentAdapterConfig: JsonObject | null;
  detectedSkill: string | null;
  strictFlow: Awaited<ReturnType<typeof buildStrictToolFlowTrace>>;
  signal?: AbortSignal;
};

type RoutedAgentChatTurnContext = ResolvedAgentChatTurnContext & {
  pureAnswerRequest: boolean;
};

export async function executeAgentChatTurnImplementation(
  body: AgentChatRequestBody,
  write: NdjsonLineWriter,
): Promise<void> {
  let durableHistory: CompanionHistory | null = null;
  const emit = write;
  write = async (line) => {
    if (
      line.type === "done" &&
      line.ok === true &&
      isStringValue(line.reply) &&
      !isWorkerDispatchRoutingStubText(line.reply) &&
      durableHistory
    ) {
      try {
        await requestCompanionHistory(durableHistory.companyId, {
          operation: "append_assistant",
          companion_agent_id: durableHistory.companionAgentId,
          thread_id: durableHistory.threadId,
          turn_id: durableHistory.turnId,
          text: line.reply,
          idempotency_key: `${durableHistory.turnId}:assistant`,
        });
      } catch (error) {
        const detail = error instanceof Error ? error.message : String(error);
        await emit({
          type: "error",
          code: "companion_history_persist_failed",
          message: `The reply could not be saved to the companion transcript. ${detail}`,
          http_status: 503,
        });
        return;
      }
    }
    await emit(line);
  };
  const {
    taskId,
    persona,
    companyId,
    notes: suppliedNotes,
    forceWorkerDispatch,
    skillSelectionMode = "recommend",
    cookieHeader: bodyCookie,
    signal,
  } = body;
  let notes: AgentChatRequestBody["notes"] = suppliedNotes;
  throwIfAborted(signal);
  let hostModelBinding: HostModelBinding;
  try {
    hostModelBinding = await resolveAgentChatHostModelBinding(companyId, body.hostModelBinding);
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    await write({
      type: "error",
      code: "host_model_authority_invalid",
      message,
      http_status:
        error instanceof HostModelBindingUnverifiedError
          ? error.httpStatus
          : message.includes("required")
            ? 400
            : 409,
    });
    return;
  }
  const modelReceiptFields = bindingEventFields(hostModelBinding);
  await write({ type: "phase", phase: "host_model_binding", ...modelReceiptFields });
  // Prompt-section accounting for the context-window gauge; filled by the prompt
  // assemblers below and emitted with the `usage` event at the end of the stream.
  const contextSections: ContextSectionUsage[] = [];
  let turnUsage: ChatUsage | null = null;
  let turnCostUsd: number | null = null;
  const recordUsage = (usage: ChatUsage) => {
    turnUsage = turnUsage
      ? {
          prompt_tokens: turnUsage.prompt_tokens + usage.prompt_tokens,
          completion_tokens: turnUsage.completion_tokens + usage.completion_tokens,
          total_tokens: turnUsage.total_tokens + usage.total_tokens,
        }
      : usage;
  };
  const recordRuntimeUsage = (payload: JsonObject) => {
    const usage = isRecordValue(payload.usage) ? payload.usage : null;
    if (usage) {
      recordUsage({
        prompt_tokens: isNumberValue(usage.prompt_tokens) ? usage.prompt_tokens : 0,
        completion_tokens: isNumberValue(usage.completion_tokens) ? usage.completion_tokens : 0,
        total_tokens: isNumberValue(usage.total_tokens) ? usage.total_tokens : 0,
      });
    }
    if (isNumberValue(payload.cost_usd)) turnCostUsd = payload.cost_usd;
    const receipt = asObject(payload.receipt);
    if (receipt && isNumberValue(receipt.cost_usd)) turnCostUsd = receipt.cost_usd;
  };
  const powerMode = body.powerMode ?? parsePowerModeCookieHeader(bodyCookie ?? null);
  const cookieHeader = bodyCookie ?? null;
  const rawLastOperatorText = [...notes].reverse().find((n) => n.actor === "operator")?.text ?? "";
  let lastOperatorText = rawLastOperatorText;
  const policyCheck = evaluateStrictActionPolicy(rawLastOperatorText);
  if (policyCheck.blocked) {
    await write({
      type: "error",
      message: policyCheck.reason ?? "Blocked by strict security policy",
      http_status: 403,
    });
    return;
  }

  // Content-safety gate on the operator turn: deterministic floor plus the
  // model classifier bound to this turn's backend. The decision is streamed
  // as a `safety_decision` event (never the text) and a refused or redirected
  // turn terminates here without reaching any model, worker, or memory write.
  const safetyBackend = readCompanyRuntimeChatBackend(companyId, hostModelBinding);
  const inputSafety = await evaluateChatSafety({
    text: rawLastOperatorText,
    direction: "input",
    complete: safetyCompletionForBackend(safetyBackend),
    signal,
  });
  await write(safetyDecisionEvent(inputSafety));
  if (inputSafety.action !== "allow") {
    await write({
      type: "done",
      ok: true,
      outcome: "refused",
      reply: safetyReplyText(inputSafety),
      at: new Date().toISOString(),
      execution_mode: "safety_policy",
      execution_verified: true,
      finalized: true,
      safety: safetyDecisionEvent(inputSafety),
      ...bindingEventFields(hostModelBinding),
      run_receipt: bindingRunReceipt(hostModelBinding, turnUsage, turnCostUsd),
    });
    return;
  }

  let agentRegistryId: string | undefined;
  let agentAdapterConfig: JsonObject | null = null;
  let allKnownSlugs: string[] = [];
  if (companyId) {
    const agent = await resolveAgentForPersona(companyId, persona);
    if (agent.rosterFailure) {
      const { status, code } = agent.rosterFailure;
      await write({
        type: "error",
        code: "company_roster_unreadable",
        message: `Reading the company roster returned HTTP ${status}${code ? ` (${code})` : ""}, so the companion cannot be resolved.`,
        // A refused principal belongs to the caller; anything else is an upstream fault.
        http_status: status === 401 || status === 403 ? status : 502,
      });
      return;
    }
    agentRegistryId = agent.agentRegistryId;
    agentAdapterConfig = isRecordValue(agent.agentAdapterConfig) ? agent.agentAdapterConfig : null;
    allKnownSlugs = agent.allKnownSlugs;
  }
  if (!agentRegistryId) {
    await write({
      type: "error",
      code: "companion_history_identity_unavailable",
      message:
        "This companion is not available in the company roster, so its durable history cannot be opened.",
      http_status: 409,
    });
    return;
  }

  const turnId = crypto.randomUUID();
  try {
    const stored = await requestCompanionHistory(
      companyId,
      {
        operation: "append_user",
        companion_agent_id: agentRegistryId,
        turn_id: turnId,
        text: rawLastOperatorText,
        idempotency_key: `${turnId}:user`,
      },
      signal,
    );
    const parsed = parseCompanionHistoryResponse(stored);
    if (!parsed || parsed.messages.at(-1)?.role !== "user") {
      throw new Error("Company OS returned no appended operator turn");
    }
    durableHistory = {
      ...parsed,
      companyId,
      companionAgentId: agentRegistryId,
      turnId,
    };
    notes = parsed.messages.map((message) => ({
      at: message.at,
      actor: message.actor,
      text: message.text,
    }));
    if (parsed.summaryNodesUsed > 0) {
      await write({
        type: "phase",
        phase: "history_compaction",
        summary_nodes_used: parsed.summaryNodesUsed,
        recent_messages_kept: parsed.messages.length,
        max_turn_seq: parsed.maxTurnSeq,
      });
    }
  } catch (error) {
    if (signal?.aborted) throw error;
    const detail = error instanceof Error ? error.message : String(error);
    await write({
      type: "error",
      code: "companion_history_unavailable",
      message: `The companion transcript could not be opened, so this turn was not sent. ${detail}`,
      http_status: 503,
    });
    return;
  }

  // Selection sees only the operator's unmodified turn and bounded history.
  // Guidance is applied afterwards, never as evidence for the selector itself.
  const companySkillSelection = await selectCompanySkillForTurn({
    companyId,
    message: rawLastOperatorText,
    notes,
    mode: skillSelectionMode,
    signal,
  });
  await write({
    type: "phase",
    phase: "skill_selection",
    mode: companySkillSelection.mode,
    status: companySkillSelection.status,
    abstained: companySkillSelection.abstained,
    advisory_only: true,
    selected_skill: companySkillSelection.selectedSkill
      ? {
          id: companySkillSelection.selectedSkill.id,
          slug: companySkillSelection.selectedSkill.slug,
          name: companySkillSelection.selectedSkill.name,
          version: companySkillSelection.selectedSkill.version,
        }
      : undefined,
  });
  if (companySkillSelection.guidance) {
    lastOperatorText = [rawLastOperatorText, companySkillSelection.guidance].join("\n\n");
  }

  if (looksLikeCompanyEmailOperationalIntent(rawLastOperatorText)) {
    const emailManagement = await loadCompanyEmailManagement(companyId, signal);
    await write({
      type: "phase",
      phase: "email_connector_preflight",
      state: emailManagement.state,
      connector_count: emailManagement.connectors.length,
      mailboxes: emailManagement.connectors
        .map((connector) => connector.accountLabel ?? connector.accountRef)
        .filter(Boolean),
    });
    const blockedReply = companyEmailConnectionReply(emailManagement);
    if (blockedReply) {
      await write({
        type: "done",
        ok: true,
        outcome: "needs_human",
        reply: blockedReply,
        at: new Date().toISOString(),
        execution_mode: "email_connector_preflight",
        execution_verified: true,
        finalized: true,
        ...modelReceiptFields,
        run_receipt: bindingRunReceipt(hostModelBinding, turnUsage, turnCostUsd),
      });
      return;
    }
    lastOperatorText = [
      rawLastOperatorText,
      renderCompanyEmailWorkerPolicy(rawLastOperatorText, emailManagement),
    ]
      .filter(Boolean)
      .join("\n\n");
  }

  const sentinelCommand = parseSentinelReputationCommand(rawLastOperatorText);
  if (sentinelCommand) {
    throwIfAborted(signal);
    await write({ type: "phase", phase: "sentinel_reputation", query: sentinelCommand.query });
    const sentinel = await querySentinelReputation({ query: sentinelCommand.query, signal });
    if (!sentinel.ok) {
      await write({
        type: "error",
        message: sentinel.error ?? "Sentinel reputation query failed",
        http_status: sentinel.status >= 400 ? sentinel.status : 502,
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
      ...modelReceiptFields,
      run_receipt: bindingRunReceipt(hostModelBinding, turnUsage, turnCostUsd),
    });
    return;
  }

  try {
    throwIfAborted(signal);
    const { buildAgentChatRuntimeSnapshot } = await import("@/app/lib/agent-chat-runtime");
    const upstream = (
      process.env.HSM_CONSOLE_URL ??
      process.env.HSM_URL ??
      "http://127.0.0.1:3847"
    ).replace(/\/+$/, "");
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

  let detectedSkill: string | null = null;
  let slashCommand: ReturnType<typeof parseAgentChatSlashCommand> = null;

  if (companyId) {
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

  const strictFlow = companyId
    ? await buildStrictToolFlowTrace(companyId, lastOperatorText, signal)
    : null;
  throwIfAborted(signal);

  return executeDetectedSkillTurn({
    write,
    taskId,
    persona,
    companyId,
    notes,
    companionHistory: durableHistory,
    forceWorkerDispatch,
    hostModelBinding,
    contextSections,
    recordUsage,
    recordRuntimeUsage,
    currentUsage: () => turnUsage,
    currentCostUsd: () => turnCostUsd,
    powerMode,
    cookieHeader,
    lastOperatorText,
    agentRegistryId,
    agentAdapterConfig,
    detectedSkill,
    strictFlow,
    signal,
  });
}

async function executeDetectedSkillTurn(context: ResolvedAgentChatTurnContext): Promise<void> {
  const {
    write,
    taskId,
    persona,
    companyId,
    companionHistory,
    forceWorkerDispatch,
    hostModelBinding,
    contextSections,
    recordUsage,
    recordRuntimeUsage,
    currentUsage,
    currentCostUsd,
    powerMode,
    cookieHeader,
    lastOperatorText,
    agentRegistryId,
    agentAdapterConfig,
    detectedSkill,
    strictFlow,
    signal,
  } = context;

  throwIfAborted(signal);

  if (detectedSkill && companyId) {
    await write({ type: "phase", phase: "skill_dispatch", skill: detectedSkill });
    const policy = deriveToolExecutionPolicy(agentAdapterConfig);
    const compact = await buildCompactedContextBundle({
      companyId,
      taskId,
      agentRegistryId,
      includeOperatorThreadDigest: false,
      usageSections: contextSections,
      budgetBytes: 5200,
    });
    const companionOptOut = process.env.HSM_DISABLE_WORKER_COMPANION_STREAM === "1";
    const workerCompanionEnabled = process.env.HSM_WORKER_COMPANION_STREAM === "1";
    const companionBackend =
      companionOptOut || !workerCompanionEnabled
        ? null
        : readCompanyRuntimeChatBackend(companyId, hostModelBinding);
    await write({
      type: "phase",
      phase: "skill_dispatch_runtime",
      live_companion_stream: !!companionBackend,
    });
    const { sources: notebookSources, block: notebookContextBlock } =
      await emitNotebookContextForTurn(write, companyId, lastOperatorText);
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
        throwIfAborted(signal);
        const dispatchPromise = dispatchSkillToWorker({
          companyId,
          taskId,
          persona,
          skillSlug: detectedSkill,
          powerMode,
          cookieHeader,
          hostModelBinding,
          signal,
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
            compact_context: buildWorkerCompactContext({
              history: companionHistory,
              compact,
              extraSections: [
                { name: "notebook_sources", text: notebookContextBlock },
                { name: "reference_atlas", text: referenceAtlasContextBlock },
              ],
            }),
            notebook_context: notebookContextBlock.slice(0, 12_000),
            notebook_source_count: notebookSources.length,
            reference_atlas_context: referenceAtlasContextBlock.slice(0, 12_000),
            reference_atlas_item_count: referenceAtlasItems.length,
            host_model_binding: hostModelBinding,
          },
        });
        if (companionBackend) {
          const companion = streamAgentChat({
            backend: companionBackend,
            messages: [
              {
                role: "system",
                content: workerCompanionSystemPrompt(persona, "skill", detectedSkill),
              },
              {
                role: "user",
                content: [
                  notebookContextBlock,
                  referenceAtlasContextBlock,
                  lastOperatorText.slice(0, 8000),
                ]
                  .filter(Boolean)
                  .join("\n\n---\n\n"),
              },
            ],
            maxTokens: 640,
            temperature: 0.45,
            write: ser,
            onUsage: recordUsage,
            signal,
          }).catch(() => "");
          const [, r] = await Promise.all([companion, dispatchPromise]);
          result = r;
        } else {
          result = await dispatchPromise;
        }
      },
      (payload) => {
        recordRuntimeUsage(payload);
        captureRunArtifactFromRuntime(payload, runArtifacts);
        captureOperationalStateFromRuntime(payload, operationalState);
      },
      { taskId, companyId },
      signal,
    );
    const artifacts = serializeRunArtifacts(runArtifacts);
    await patchRunArtifactsMeta(companyId, result?.runId, artifacts);
    if (!result || result.ok !== true) {
      const r = result;
      await write({
        type: "error",
        message: r && r.ok === false ? r.error : "dispatch failed",
        run_id: r ? (r.runId ?? undefined) : undefined,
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
      isStringValue(result.summary) && result.summary.trim().length > 0
        ? result.summary.trim()
        : "";
    const skillReply =
      result.status === "waiting"
        ? finalizedSummary ||
          `Worker runtime is waiting for operator input before continuing \`${detectedSkill}\`.`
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
        message:
          "Worker run finished without verified tool evidence; refusing optimistic completion.",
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
      ...bindingEventFields(hostModelBinding),
      run_receipt: bindingRunReceipt(hostModelBinding, currentUsage(), currentCostUsd()),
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

  return executeDeterministicTurn({ ...context, pureAnswerRequest });
}

async function executeDeterministicTurn(context: RoutedAgentChatTurnContext): Promise<void> {
  const {
    write,
    taskId,
    persona,
    companyId,
    notes,
    companionHistory,
    hostModelBinding,
    contextSections,
    currentUsage,
    currentCostUsd,
    lastOperatorText,
    agentRegistryId,
    agentAdapterConfig,
    detectedSkill,
    strictFlow,
    signal,
  } = context;

  throwIfAborted(signal);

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
        data: isJsonValue(actionResult.data) ? actionResult.data : null,
      });
      return;
    }

    const economicsPlan = planWorkflowEconomicsFromNotes(notes);
    if (economicsPlan) {
      await write({
        type: "phase",
        phase: "workflow_economics_draft",
        status: economicsPlan.status,
      });
      if (economicsPlan.status === "refused" || economicsPlan.status === "needs_input") {
        await write({
          type: "done",
          ok: economicsPlan.status !== "refused",
          outcome: economicsPlan.status,
          reply: economicsPlan.message,
          at: new Date().toISOString(),
          execution_mode: "server_tool",
          tool_name: "company_scenario_run",
          tool_schema: "company_os.tool.company_scenario_run.v2",
          execution_verified: false,
          missing_fields: economicsPlan.missing_fields ?? [],
          refusal_code: economicsPlan.code ?? null,
          contradictions: economicsPlan.contradictions ?? [],
          authority: {
            can_approve: false,
            can_dispatch: false,
            can_mutate_operational_inputs: false,
          },
        });
        return;
      }
      const economicsResult = await executeWorkflowEconomicsConversation({
        plan: economicsPlan,
        companyId,
        taskId,
        persona,
      });
      await write({
        type: "done",
        ok: economicsResult.ok,
        outcome: economicsResult.needsInput
          ? "needs_input"
          : economicsResult.confirmationRequired
            ? "confirmation_required"
            : economicsResult.ok
              ? "final_answer"
              : "tool_error",
        reply: economicsResult.message,
        at: new Date().toISOString(),
        execution_mode: "server_tool",
        tool_name: "company_scenario_run",
        tool_schema: "company_os.tool.company_scenario_run.v2",
        tool_call_route: "workflow_economics_conversation",
        tool_parameters: isJsonValue(economicsPlan.parameters) ? economicsPlan.parameters : null,
        tool_evidence: economicsResult.ok,
        execution_verified:
          economicsResult.ok &&
          !economicsResult.needsInput &&
          !economicsResult.confirmationRequired,
        requires_confirmation: economicsResult.confirmationRequired ?? false,
        missing_inputs: economicsResult.needsInput ?? false,
        numeric_sources: isJsonValue(economicsResult.numericSources)
          ? economicsResult.numericSources
          : [],
        scenario_id: economicsResult.scenarioId,
        scenario_run_id: economicsResult.runId,
        scenario_report_id: economicsResult.reportId,
        task_id: economicsResult.taskId,
        proof: isJsonValue(economicsResult.data) ? economicsResult.data : null,
        http_status: economicsResult.ok ? 200 : Math.max(400, economicsResult.status),
        authority: {
          can_approve: false,
          can_dispatch: false,
          can_mutate_operational_inputs: false,
        },
      });
      return;
    }

    const scenarioToolCall = planScenarioToolCall(lastOperatorText);
    if (scenarioToolCall) {
      const policy = deriveToolExecutionPolicy(agentAdapterConfig);
      const scenarioResult = await executeScenarioToolCall({
        toolCall: scenarioToolCall,
        companyId,
        taskId,
        persona,
      });
      await write({
        type: "done",
        ok: scenarioResult.ok,
        outcome: scenarioResult.ok ? "final_answer" : "tool_error",
        reply: scenarioResult.message,
        at: new Date().toISOString(),
        http_status: scenarioResult.ok ? 200 : Math.max(400, scenarioResult.status),
        execution_mode: "server_tool",
        tool_name: "company_scenario_run",
        tool_call_route: scenarioToolCall.route,
        tool_choice: scenarioToolCall.toolChoice,
        tool_call_confidence: scenarioToolCall.confidence,
        tool_schema: "company_os.tool.company_scenario_run.v1",
        retrieved_tools: scenarioToolCall.retrievedTools,
        tool_parameters: scenarioToolCall.parameters,
        strict_tool_flow: strictFlow,
        tool_execution_policy: policy,
        reputation_gate: {
          mode: "advisory",
          query: `agent:${persona} tool:company_scenario_run company:${companyId}`,
          low_reputation_action: "require_approval_or_sandbox_via_tool_registry",
        },
        tool_evidence: true,
        execution_verified: scenarioResult.ok,
        scenario_id: scenarioResult.scenarioId,
        scenario_run_id: scenarioResult.runId,
        scenario_report_id: scenarioResult.reportId,
        task_id: scenarioResult.taskId,
        proof: isJsonValue(scenarioResult.data) ? scenarioResult.data : null,
      });
      return;
    }

    const scenarioCommand = parseScenarioCommand(lastOperatorText);
    if (scenarioCommand) {
      const scenarioResult = await executeScenarioCommand({
        command: scenarioCommand,
        companyId,
        taskId,
        persona,
      });
      await write({
        type: "done",
        ok: scenarioResult.ok,
        outcome: scenarioResult.ok ? "final_answer" : "tool_error",
        reply: scenarioResult.message,
        at: new Date().toISOString(),
        http_status: scenarioResult.ok ? 200 : Math.max(400, scenarioResult.status),
        execution_mode: "server_tool",
        tool_name: "company_scenario_run",
        tool_call_route: "deterministic_command_lane",
        tool_schema: "company_os.tool.company_scenario_run.v1",
        tool_evidence: true,
        execution_verified: scenarioResult.ok,
        scenario_command: scenarioCommand.kind,
        scenario_id: scenarioResult.scenarioId,
        scenario_run_id: scenarioResult.runId,
        scenario_report_id: scenarioResult.reportId,
        task_id: scenarioResult.taskId,
        proof: isJsonValue(scenarioResult.data) ? scenarioResult.data : null,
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
        includeOperatorThreadDigest: false,
        usageSections: contextSections,
        budgetBytes: 5200,
      });
      const policy = deriveToolExecutionPolicy(agentAdapterConfig);
      const optimizeRunId = await createAgentRun(
        companyId,
        agentRegistryId,
        taskId,
        "optimize_anything",
        {
          externalSystem: "optimize-chat",
          executionMode: "pending",
          summary: `Optimize command: ${lastOperatorText.slice(0, 140)}`,
          hostModelBinding,
        },
      );
      if (!optimizeRunId) {
        await write({ type: "error", message: "Failed to create optimize run", http_status: 502 });
        return;
      }

      let endpoint = `${UPSTREAM}/api/optimize`;
      let optimizeBody: JsonObject = {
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
        error: isStringValue(optObj?.error) ? optObj.error : undefined,
        result: isStringValue(optObj?.result) ? optObj.result : undefined,
      };
      if (!optRes.ok) {
        await finalizeAgentRun(
          companyId,
          optimizeRunId,
          `Optimize failed: ${optJson.error ?? optRes.statusText}`,
          "error",
        );
        await write({
          type: "error",
          message: optJson.error ?? "optimize failed",
          http_status: 502,
        });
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
            compact_context: buildWorkerCompactContext({
              history: companionHistory,
              compact,
              extraSections: [],
            }),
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
        ...bindingEventFields(hostModelBinding),
        run_receipt: bindingRunReceipt(hostModelBinding, currentUsage(), currentCostUsd()),
      });
      return;
    }
  }

  return executeRoutedWorkerTurn(context);
}

async function executeRoutedWorkerTurn(context: RoutedAgentChatTurnContext): Promise<void> {
  const {
    write,
    taskId,
    persona,
    companyId,
    notes,
    companionHistory,
    forceWorkerDispatch,
    hostModelBinding,
    contextSections,
    recordUsage,
    recordRuntimeUsage,
    currentUsage,
    currentCostUsd,
    powerMode,
    cookieHeader,
    lastOperatorText,
    agentRegistryId,
    agentAdapterConfig,
    detectedSkill,
    strictFlow,
    signal,
  } = context;

  throwIfAborted(signal);

  if (!detectedSkill && companyId) {
    const chatBackend = readCompanyRuntimeChatBackend(companyId, hostModelBinding);
    let turnPlan = operatorChatTurnPlan({
      lastOperatorText,
      hasChatBackend: !!chatBackend,
      forceWorkerDispatch: forceWorkerDispatch === true,
    });
    const promotedLane = shouldPromoteChatToWorker(turnPlan, lastOperatorText);
    if (promotedLane) {
      await write(turnUpgradedPayload(turnPlan, promotedLane, "chat_promotion_actionable"));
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
    const semanticRoute =
      semanticRouterEnabled && workerFirstMode
        ? await classifySemanticTurnRoute({
            backend: chatBackend,
            notes,
            lastOperatorText,
            signal,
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
              semanticRoute.actionable ||
              (hardFileActionableIntent && semanticRoute.confidence < 0.75)
                ? true
                : baseRoute.executionIntent,
            reason: semanticRoute.actionable
              ? "semantic_actionable"
              : hardFileActionableIntent && semanticRoute.confidence < 0.75
                ? "heuristic_file_low_confidence_override"
                : "semantic_conversational",
          }
        : baseRoute;
    let {
      routeWorker,
      executionIntent,
      codingIntent,
      quickToolIntent,
      reason: workerRouteReason,
    } = routeDecision;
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
        companionOptOut || !workerCompanionEnabled || skipCompanionForCodingTurn
          ? null
          : chatBackend;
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
      const { sources: notebookSources, block: notebookContextBlock } =
        await emitNotebookContextForTurn(write, companyId, lastOperatorText);
      const { items: referenceAtlasItems, block: referenceAtlasContextBlock } =
        await emitReferenceAtlasContextForTurn(write, companyId, lastOperatorText);

      const policy = deriveToolExecutionPolicy(agentAdapterConfig);
      const compact = await buildCompactedContextBundle({
        companyId,
        taskId,
        agentRegistryId,
        includeOperatorThreadDigest: false,
        usageSections: contextSections,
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
            hostModelBinding,
            signal,
            runSummary: `Operator turn via agent loop runtime: ${lastOperatorText.slice(0, 120)}`,
            extraMeta: {
              trigger: "operator_chat",
              operator_message: lastOperatorText.slice(0, 1000),
              intent: executionIntent || codingIntent ? "execution" : "analysis",
              loop_state: "running",
              strict_tool_flow: strictFlow,
              tool_execution_policy: policy,
              quick_tool_mode: quickToolMode,
              compact_context: buildWorkerCompactContext({
                history: companionHistory,
                compact,
                extraSections: [
                  { name: "notebook_sources", text: notebookContextBlock },
                  { name: "reference_atlas", text: referenceAtlasContextBlock },
                ],
              }),
              notebook_context: notebookContextBlock.slice(0, 12_000),
              notebook_source_count: notebookSources.length,
              reference_atlas_context: referenceAtlasContextBlock.slice(0, 12_000),
              reference_atlas_item_count: referenceAtlasItems.length,
              host_model_binding: hostModelBinding,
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
                  content: [
                    notebookContextBlock,
                    referenceAtlasContextBlock,
                    lastOperatorText.slice(0, 8000),
                  ]
                    .filter(Boolean)
                    .join("\n\n---\n\n"),
                },
              ],
              maxTokens: 768,
              temperature: 0.45,
              write: ser,
              onUsage: recordUsage,
              signal,
            }).catch(() => "");
            const [, r] = await Promise.all([companion, dispatchPromise]);
            result = r;
          } else {
            result = await dispatchPromise;
          }
        },
        (payload) => {
          recordRuntimeUsage(payload);
          captureRunArtifactFromRuntime(payload, runArtifacts);
          captureOperationalStateFromRuntime(payload, operationalState);
        },
        { taskId, companyId },
        signal,
      );
      const artifacts = serializeRunArtifacts(runArtifacts);
      await patchRunArtifactsMeta(companyId, result?.runId, artifacts);
      if (!result || result.ok !== true) {
        const r = result;
        await write({
          type: "error",
          message: r && r.ok === false ? r.error : "dispatch failed",
          run_id: r ? (r.runId ?? undefined) : undefined,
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
          message:
            "Worker run finished without verified tool evidence; refusing optimistic completion.",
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
      await write({
        type: "done",
        ok: true,
        outcome: classifyAgentChatOutcome(result),
        reply: finalReply,
        at: new Date().toISOString(),
        run_id: result.runId,
        skill: "worker-agent-loop",
        status: result.status,
        execution_mode: result.executionMode,
        worker_evidence: result.workerEvidence,
        execution_verified: result.executionVerified,
        finalized: result.finalized,
        streaming: true,
        ...bindingEventFields(hostModelBinding),
        run_receipt: bindingRunReceipt(hostModelBinding, currentUsage(), currentCostUsd()),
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

  return executeConversationalTurn(context);
}

async function executeConversationalTurn(context: RoutedAgentChatTurnContext): Promise<void> {
  const {
    write,
    taskId,
    persona,
    companyId,
    notes,
    companionHistory,
    hostModelBinding,
    contextSections,
    recordUsage,
    currentUsage,
    currentCostUsd,
    lastOperatorText,
    detectedSkill,
    pureAnswerRequest,
    signal,
  } = context;

  throwIfAborted(signal);

  const chatBackend = readCompanyRuntimeChatBackend(companyId, hostModelBinding);

  await write({
    type: "phase",
    phase: `${chatBackend.label}_llm`,
    chat_backend: chatBackend.label,
  });
  const thin = isThinHarnessModel(chatBackend.model);
  if (thin) {
    await write({ type: "phase", phase: "thin_harness", model: chatBackend.model });
  }
  // Accounting rows land in a staging array: if the 7 s fallback wins the race the
  // assembled sections describe a prompt that was never sent, so they are dropped.
  const promptSections: ContextSectionUsage[] = [];
  let promptAssembled = false;
  // HSM_AGENT_CHAT_CACHE_LAYOUT: system carries only stable sections; every
  // per-turn block below is collected into `turnContext` and rides on the
  // latest operator message instead.
  const cacheLayout = cacheLayoutEnabled();
  const turnContext: string[] = [];
  const promptArgs = [
    persona,
    companyId,
    detectedSkill,
    taskId,
    "operator_chat",
    thin,
    promptSections,
    {
      task: lastOperatorText,
      harness: hostModelBinding.provider,
    },
  ] as const;
  const system = await Promise.race([
    (cacheLayout
      ? buildSystemPromptSplit(...promptArgs).then(({ stable, perTurn }) => {
          if (perTurn) turnContext.push(perTurn);
          return stable;
        })
      : buildSystemPrompt(...promptArgs)
    ).then((text) => {
      promptAssembled = true;
      return text;
    }),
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
  contextSections.push(
    ...(promptAssembled ? promptSections : [contextSectionUsage("identity", "Identity", system)]),
  );
  let enrichedSystem = system;
  if (companyId) {
    const taskCtxData = await fetchJsonOrNull(
      `${UPSTREAM}/api/company/tasks/${taskId}/llm-context`,
      "task llm-context fetch",
    );
    const taskContext = asObject(taskCtxData);
    const addon = isStringValue(taskContext?.combined_system_addon)
      ? taskContext.combined_system_addon
      : "";
    // Thin mode: dramatically tighten enrichment caps so the model has headroom
    const addonCap = thin ? 600 : 2800;
    const compact = addon ? `## Task LLM Context (Compacted)\n${addon.slice(0, addonCap)}` : "";
    if (compact && cacheLayout) {
      turnContext.push(compact);
    } else if (compact) {
      enrichedSystem = `${system}\n\n${compact}`;
    }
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
  if (notebookContextBlock && cacheLayout) {
    turnContext.push(notebookContextBlock);
  } else if (notebookContextBlock) {
    enrichedSystem = `${enrichedSystem}\n\n${notebookContextBlock}`;
  }
  if (referenceAtlasContextBlock && cacheLayout) {
    turnContext.push(referenceAtlasContextBlock);
  } else if (referenceAtlasContextBlock) {
    enrichedSystem = `${enrichedSystem}\n\n${referenceAtlasContextBlock}`;
  }

  // The Company OS transcript is authoritative. Its binary summaries and
  // recent verbatim messages arrive already bounded by the persistence layer.
  let compactedHistorySummary: string | null = null;
  const historySummary = companionHistory.summaryContext.trim();
  if (historySummary) {
    const summaryToInject = thin ? historySummary.slice(0, 600) : historySummary;
    if (cacheLayout) {
      compactedHistorySummary = summaryToInject;
    } else {
      enrichedSystem = `${enrichedSystem}\n\n${summaryToInject}`;
    }
  }

  let messages = notes.map((note) => ({
    role: note.actor === "operator" ? ("user" as const) : ("assistant" as const),
    content: note.text,
  }));

  if (messages.length === 0 || messages[messages.length - 1].role !== "user") {
    await write({ type: "error", message: "No operator message to respond to", http_status: 400 });
    return;
  }
  if (pureAnswerRequest) {
    const latestAnswerPrompt = normalizePureAnswerRequestPrompt(lastOperatorText);
    messages = [
      ...messages.slice(0, -1),
      { role: "user", content: latestAnswerPrompt || lastOperatorText },
    ];
    const directAnswer =
      "## Direct Answer Request\nAnswer the latest operator request. Use earlier companion history when it supplies a relevant preference or resolves an explicit reference; do not resume unrelated tasks. Preserve requested formatting exactly, including bullet counts and short-answer constraints.";
    if (cacheLayout) {
      turnContext.push(directAnswer);
    } else {
      enrichedSystem = `${enrichedSystem}\n\n${directAnswer}`;
    }
  }

  if (enrichedSystem.length > system.length) {
    contextSections.push(
      contextSectionUsage("bundle", "Context bundle", enrichedSystem.slice(system.length)),
    );
  }
  const turnContextText = turnContext.join("\n\n");
  if (turnContextText) {
    contextSections.push(contextSectionUsage("bundle", "Context bundle", turnContextText));
  }
  const conversationMessages = cacheLayout
    ? layoutTurnMessages({
        system: enrichedSystem,
        summary: compactedHistorySummary,
        history: messages,
        turnContext: turnContextText,
      })
    : [{ role: "system" as const, content: enrichedSystem }, ...messages];

  let temporalTwoPassUsed = false;
  let reply: string;
  const receiptOnlyGeneration = receiptOnlyNoToolGenerationOptions(lastOperatorText);
  try {
    const corpus = buildTimelineCorpus(notes, historySummary);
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
        timeline = await extractTimelineFromCorpus(chatBackend, corpus, undefined, signal);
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
        // The timeline replaces the history in this pass, so per-turn context
        // collected under HSM_AGENT_CHAT_CACHE_LAYOUT stays with the system.
        const pass2Context = cacheLayout && turnContextText ? `\n\n${turnContextText}` : "";
        const pass2System = `${enrichedSystem}${pass2Context}${TEMPORAL_PASS2_SYSTEM_SUFFIX}`;
        const pass2User = buildTemporalPassTwoUserMessage(timeline, lastOperatorText);
        reply = await streamAgentChat({
          backend: chatBackend,
          messages: [
            { role: "system", content: pass2System },
            { role: "user", content: pass2User },
          ],
          maxTokens: receiptOnlyGeneration?.maxTokens ?? (detectedSkill ? 1024 : 768),
          temperature: receiptOnlyGeneration?.temperature ?? (detectedSkill ? 0.35 : 0.55),
          write,
          contextSections,
          onUsage: recordUsage,
          signal,
        });
        if (temporalVerifyEnabled()) {
          const supported = await verifyTemporalGrounding({
            backend: chatBackend,
            question: lastOperatorText,
            reply,
            evidence: corpus,
            signal,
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
          messages: conversationMessages,
          maxTokens: receiptOnlyGeneration?.maxTokens ?? (detectedSkill ? 1024 : 768),
          temperature: receiptOnlyGeneration?.temperature ?? (detectedSkill ? 0.4 : 0.7),
          write,
          contextSections,
          onUsage: recordUsage,
          signal,
        });
      }
    } else {
      reply = await streamAgentChat({
        backend: chatBackend,
        messages: conversationMessages,
        maxTokens: receiptOnlyGeneration?.maxTokens ?? (detectedSkill ? 1024 : 768),
        temperature: receiptOnlyGeneration?.temperature ?? (detectedSkill ? 0.4 : 0.7),
        write,
        contextSections,
        onUsage: recordUsage,
        signal,
      });
    }
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e);
    await write({ type: "error", message: msg, http_status: 502 });
    return;
  }

  reply = repairOperatorMetaReply(lastOperatorText, reply.trim());
  if (pureAnswerRequest) {
    reply = repairPureAnswerFormatting(lastOperatorText, reply);
  }
  if (!reply) {
    await write({ type: "error", message: "Empty response from LLM", http_status: 502 });
    return;
  }

  // Content-safety gate on the model output. A refused reply is replaced
  // before it is persisted as a task note or returned as the terminal reply.
  const outputSafety = await evaluateChatSafety({
    text: reply,
    direction: "output",
    complete: safetyCompletionForBackend(chatBackend),
    signal,
  });
  await write(safetyDecisionEvent(outputSafety));
  if (outputSafety.action !== "allow") {
    await write({
      type: "done",
      ok: true,
      outcome: "refused",
      reply: safetyReplyText(outputSafety),
      at: new Date().toISOString(),
      execution_mode: "safety_policy_output",
      execution_verified: true,
      finalized: true,
      safety: safetyDecisionEvent(outputSafety),
      ...bindingEventFields(hostModelBinding),
      run_receipt: bindingRunReceipt(hostModelBinding, currentUsage(), currentCostUsd()),
    });
    return;
  }

  await write({
    type: "done",
    ok: true,
    outcome: "final_answer",
    reply,
    at: new Date().toISOString(),
    skill: detectedSkill ?? undefined,
    // Meta-harness / evaluate_turn.py treat `finalized` as complete operator turn.
    // Conversational path previously omitted this flag → false finalize_rate despite a valid reply.
    finalized: true,
    execution_mode: temporalTwoPassUsed
      ? "conversational_llm_temporal_two_pass"
      : "conversational_llm",
    temporal_two_pass: temporalTwoPassUsed,
    ...bindingEventFields(hostModelBinding),
    run_receipt: bindingRunReceipt(hostModelBinding, currentUsage(), currentCostUsd()),
  });
}
