import { sentinelReputationRequest } from "@/app/lib/sentinel-reputation-server";
import { OPENUI_PROMPT } from "@/app/lib/generated/openui-prompt";
import { parseSentinelReputation } from "@/app/lib/sentinel-reputation";
/** Shared server-only helpers for Company OS operator chat and skill execution. */

import { readFile, stat } from "node:fs/promises";
import path from "node:path";
import {
  backendPhaseFromMode,
  canTransitionRunLoopState,
  formatRunExecutionMeta,
  type ExecutionMode,
  type RunLoopState,
} from "@/app/lib/runtime-contract";
import {
  assertUrlAllowed,
  strictAllowedHosts,
  strictAllowedTools,
  strictSecurityEnabled,
  strictUntrustedContentInstruction,
} from "@/app/lib/strict-security";
import {
  RETRIEVED_CONTENT_POLICY,
  excludeConversationArchives,
  fenceRetrieved,
} from "@/app/lib/prompt-data-fence";
import { renderAudienceModeSection, renderPeekContextMapPolicy } from "@/app/lib/agent-chat-prompt-policy.mjs";
import {
  alignedFoldCount,
  renderStableFirst,
  splitStableAndPerTurn,
} from "@/app/lib/agent-chat-prompt-layout.mjs";
import { powerModeExecuteBackend } from "@/app/lib/power-mode-server";
import {
  executionProfileReceiptMeta,
  resolveProfileDispatchFromRequest,
} from "@/app/lib/execution-profiles-server";
import type { PowerModeState } from "@/app/lib/power-mode";
import { patchRunTurnPlan, runCanonicalWorker } from "@/app/lib/canonical-worker-dispatch";
import { buildOperatorTurnPlan } from "@/app/lib/build-turn-plan";
import { resolveConsoleWorkerBackend } from "@/app/lib/agent-chat-integrations";
import type { HostModelBinding } from "@/app/lib/host-model-binding";
import { attachRunId, turnPlanToLegacyRoute, turnPlanWorkerLane, withFallback, type TurnPlanV1 } from "@/app/lib/turn-plan";
import {
  gradeArtifactOutput,
  renderWorkModeWorkerContract,
  repeatedSuccessPromotionGate,
} from "@/app/lib/work-mode-policy.mjs";
import { logTurnPlanCommitted } from "@/app/lib/run-events-client";
import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";
import {
  planWorkflowEconomicsConversation,
  planWorkflowEconomicsFromNotes,
  renderWorkflowEconomicsReply,
} from "@/app/lib/agent-chat-workflow-economics.mjs";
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
  contextSectionUsage,
  type ContextSectionUsage,
} from "@/app/lib/hsm-api-types";
import { selectCompanyOsQualityContextForPrompt } from "@/app/lib/company-os-quality-context";
import { hostBoundRuntimeModel } from "@/app/lib/host-bound-runtime-model.mjs";
export { planWorkflowEconomicsConversation, planWorkflowEconomicsFromNotes };
export {
  buildContextWindowUsage,
  contextSectionUsage,
  mergeContextSections,
  CONTEXT_COMPACTION_THRESHOLD_PERCENT,
  CONTEXT_WINDOW_TOKENS,
  type ContextSectionUsage,
  type ContextWindowUsage,
} from "@/app/lib/hsm-api-types";
export {
  classifyAgentChatOutcome,
  workerLoopStateForStatus,
  type AgentChatOutcome,
} from "@/app/lib/agent-chat-outcome";

const fetch = companyOsServerFetch;

/** JSON metadata accepted from Company OS; field access is guarded at the JSON boundary. */
type RuntimeMetadata = JsonObject;

/** Adapter configuration is owned by the agent registry; policy derivation parses its fields below. */
export type AgentAdapterConfig = JsonObject;

type BestEffortFailure = Error | string;

type WorkflowEconomicsExecutionPlan = {
  parameters?: {
    prompt?: string;
    create_tasks?: boolean;
    workflow_economics?: WorkflowEconomicsParameters;
  };
};

type WorkflowEconomicsParameters = {
  workflow_key?: string;
  workflow_version?: string;
  evidence_snapshot_id?: string;
  pricing_basis?: string;
  assumptions?: object;
  sensitivity?: object | null;
  confirmation_nonce?: string;
};

type AgentRunCreatePayload = {
  task_id: string;
  company_agent_id: string | null;
  external_system: string;
  summary: string;
  meta: RuntimeMetadata;
  external_run_id?: string;
};

type CreateTaskPayload = {
  title: string;
  owner_persona: string;
  priority: number;
  specification?: string;
};

type ScenarioRunPayload = {
  prompt: string;
  scenario_type: string;
  source_task_id: string;
  created_by: string;
  create_tasks: boolean;
  workflow_economics?: JsonObject;
  confirmation_nonce?: string;
};

type ExecuteWorkerPayload = {
  actor: string;
  skill_slug: string;
  prompt: string;
  backend: string;
  worker_lane: string;
  ralph_iterations?: number;
  host_model_binding?: HostModelBinding;
};

export const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");
export function normalizeModel(m: string): string {
  const t = m.trim();
  if (!t.startsWith("openrouter/")) return t;
  const rest = t.slice("openrouter/".length);
  // Keep OpenRouter-native ids like `openrouter/elephant-alpha`.
  // Strip only wrapper ids like `openrouter/openai/gpt-4o`.
  return rest.includes("/") ? rest : t;
}

function logBestEffortFailure(context: string, error: BestEffortFailure): void {
  const detail = error instanceof Error ? error.message : error;
  console.warn(`[agent-chat-server] ${context}: ${detail}`);
}

export async function readTextCapped(res: Response, maxChars = 8_000): Promise<string> {
  if (!res.body) return "";
  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let out = "";
  try {
    while (out.length < maxChars) {
      const { value, done } = await reader.read();
      if (done) break;
      out += decoder.decode(value, { stream: true });
      if (out.length >= maxChars) {
        await reader.cancel().catch(() => undefined);
        break;
      }
    }
    out += decoder.decode();
  } catch {
    return out.slice(0, maxChars);
  }
  return out.slice(0, maxChars);
}

export async function readJsonCapped<T = JsonValue>(res: Response, maxChars = 200_000): Promise<T> {
  if (!res.body) throw new Error("JSON response had no body");
  const contentLength = Number.parseInt(res.headers.get("content-length") ?? "", 10);
  if (Number.isFinite(contentLength) && contentLength > maxChars) {
    throw new Error(`JSON response exceeded ${maxChars} chars`);
  }
  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let out = "";
  try {
    while (out.length <= maxChars) {
      const { value, done } = await reader.read();
      if (done) break;
      out += decoder.decode(value, { stream: true });
      if (out.length > maxChars) {
        await reader.cancel().catch(() => undefined);
        throw new Error(`JSON response exceeded ${maxChars} chars`);
      }
    }
    out += decoder.decode();
  } finally {
    reader.releaseLock();
  }
  return JSON.parse(out);
}

async function readResponseObject(res: Response): Promise<JsonObject> {
  const value: unknown = await res.json().catch(() => null);
  return isRecordValue(value) ? value : {};
}

async function fetchOptionalJson(url: string, context: string, signal?: AbortSignal): Promise<JsonValue | null> {
  try {
    const res = await fetch(url, { signal });
    return await readJsonCapped(res);
  } catch (error) {
    logBestEffortFailure(context, error instanceof Error ? error : String(error));
    return null;
  }
}

const DEFAULT_MODEL = "openrouter/elephant-alpha";

export const CHAT_MODEL = normalizeModel(
  process.env.HSM_AGENT_CHAT_MODEL ?? process.env.DEFAULT_LLM_MODEL ?? DEFAULT_MODEL,
);

/**
 * Shared harness contract addendum used by worker-sidecar prompts.
 * Kept exported so stream routes can import without duplicating policy text.
 */
export function companyOsHarnessAddendum(mode: "default" | "companion" = "default"): string {
  const core = [
    "You are operating inside the Company OS harness.",
    "Act as the Supervisor: plan → route structured vs memory/RAG vs analytics tools → merge → reflect → answer; use human gates when stakes require.",
    "Use tools for actionable repo/workspace requests.",
    "Keep responses concise and grounded in tool output.",
  ];
  if (mode === "companion") {
    core.push(
      "You are a sidecar stream: summarize intent/progress briefly while runtime tool events stream separately.",
    );
  }
  return core.join("\n");
}

export type StigNote = { at: string; actor: string; text: string };

export type OptimizeCommand =
  | { kind: "plan"; stepIndex: number }
  | { kind: "signature"; signatureName: string }
  | { kind: "task" };

export type AgentChatBackend =
  | { provider: "openrouter"; label: "openrouter"; model: string; baseUrl: string; apiKey: string; hostModelBinding?: HostModelBinding }
  | { provider: "sglang"; label: "sglang"; model: string; baseUrl: string; apiKey: string; hostModelBinding?: HostModelBinding }
  | { provider: "company_os"; label: "company_os_runtime"; model: string; baseUrl: string; apiKey: string; hostModelBinding?: HostModelBinding }
  | { provider: "ollama"; label: "ollama"; model: string; baseUrl: string; hostModelBinding?: HostModelBinding };

/** Canonical Company Console model boundary: authenticated API client into Rust RuntimeSession. */
export function readCompanyRuntimeChatBackend(
  companyId: string,
  hostModelBinding?: HostModelBinding,
): AgentChatBackend {
  const model =
    hostBoundRuntimeModel(hostModelBinding) ??
    normalizeModel(
      process.env.HSM_AGENT_CHAT_MODEL ??
      process.env.DEFAULT_LLM_MODEL ??
      DEFAULT_MODEL,
    );
  return {
    provider: "company_os",
    label: "company_os_runtime",
    model,
    baseUrl: `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/runtime/v1`,
    // companyOsServerFetch replaces this placeholder with the server-held Company OS bearer.
    apiKey: "company-os-runtime",
    hostModelBinding,
  };
}

export function looksLikeExecutionIntent(text: string): boolean {
  const t = text.trim().toLowerCase();
  if (!t) return false;
  // Strong signal: message starts with an action verb (imperative).
  if (
    /^(please\s+)?(run|do|execute|fix|implement|build|search|grep|read|edit|write|analyze|check|verify|look|find|show|inspect|test|deploy|review|validate|list|create|delete|remove|refactor|debug|investigate|fetch|pull|push|diff|lint|format|compile|install|update|patch)\b/.test(
      t,
    )
  )
    return true;
  // Weaker signal: contains an action verb paired with a tool-work object anywhere in the message.
  const hasToolVerb =
    /\b(check|verify|inspect|validate|confirm|investigate|look\s+(?:at|into|for)|find\s+(?:all|where|any|the)|show\s+(?:me|the))\b/i.test(
      t,
    );
  const hasToolObject =
    /\b(test|tests|build|error|bug|issue|file|repo|code|workspace|log|output|result|function|method|class|module|route|endpoint|migration|schema)\b/i.test(
      t,
    );
  return hasToolVerb && hasToolObject;
}

export const QUICK_TOOL_PATH_SEGMENT_ROOTS =
  "src|apps|web|crates|packages|lib|tests?|scripts|\\.github|docs|migrations|app|components|pages|api|server|infra|tools|skills|e2e|playwright|benchmarks|examples|contracts|proto|internal|pkg|cmd";

export function looksLikeCodingToolIntentBody(text: string): boolean {
  const t = text.trim();
  if (!t) return false;
  if (/```/.test(text)) return true;
  if (/`[^`\n]{4,200}`/.test(text)) return true;
  if (/\b(src\/|apps\/|web\/|crates\/|packages\/|lib\/|tests?\/|scripts\/|\.github\/)\S+/i.test(text)) return true;
  if (/\S+\.(ts|tsx|mts|cts|js|jsx|mjs|cjs|rs|go|py|toml|json|ya?ml|md|sh)\b/i.test(text)) return true;
  if (/\b(cargo|pnpm|npm|yarn|npx|bun|git|make|cmake|pytest|jest|vitest|deno|docker|kubectl)\s+/i.test(text)) return true;
  if (/\b(Cargo\.toml|package\.json|pnpm-lock|Dockerfile|go\.mod)\b/i.test(text)) return true;
  if (/\b(bug|stack\s*trace|TypeError|panic|undefined is not|failing test|test failed)\b/i.test(text)) return true;
  return false;
}

export function looksLikeCodingToolIntent(text: string): boolean {
  return looksLikeExecutionIntent(text) || looksLikeCodingToolIntentBody(text);
}

/** Very short social replies — keep on conversational LLM when worker-first mode is on. */
export function looksPurelyConversationalChitChat(text: string): boolean {
  const t = text.trim();
  if (t.length > 120) return false;
  if (/[/`]/.test(t)) return false;
  if (/\.\w{1,6}\b/.test(t)) return false;
  // Require the greeting/ack word fills the WHOLE message — "ok, please fix the bug" is not chitchat.
  return (
    /^(hi|hello|hey|thanks|thank you|thx|ok+|okay|yes|no|bye|good morning|good night)[\s!.?,]*$/i.test(t) || t.length <= 4
  );
}

export function looksLikePureAnswerRequest(text: string): boolean {
  const t = text.trim();
  if (!t || t.length > 260) return false;
  if (/[/`]/.test(t)) return false;
  if (looksLikeCodingToolIntentBody(t)) return false;
  const answerText = normalizePureAnswerRequestPrompt(t);
  if (!answerText) return false;
  if (
    /\b(file|repo|repository|workspace|code|task|issue|bug|test|tests|build|command|terminal|directory|folder|project|skill|tool|endpoint|migration|schema)\b/i.test(
      t,
    )
  )
    return false;
  return /^(please\s+)?(say|answer|reply|respond|summari[sz]e|explain|describe|tell me)\b/i.test(answerText);
}

export function normalizePureAnswerRequestPrompt(text: string): string {
  return text
    .trim()
    .replace(/^(?:hi|hello|hey|thanks|thank you|thx|ok+|okay)[\s!.?,]*(?:\r?\n|\s+)/i, "")
    .trim();
}

export function repairPureAnswerFormatting(operatorText: string, reply: string): string {
  if (!/\b(?:exactly\s+)?(?:two|2)\s+bullets?\b/i.test(operatorText)) return reply;
  const bulletLines = reply
    .split(/\n+/)
    .map((line) => line.trim())
    .filter((line) => /^[-*•]\s+\S/.test(line));
  if (bulletLines.length >= 2) return reply;

  const numberedLines = reply
    .split(/\n+/)
    .map((line) => line.trim())
    .filter((line) => /^\d+[.)]\s+\S/.test(line))
    .map((line) => line.replace(/^\d+[.)]\s+/, "").trim());
  if (numberedLines.length >= 2) {
    return numberedLines.slice(0, 2).map((line) => `- ${line.replace(/[.!?]$/, "")}`).join("\n");
  }

  const cleaned = reply
    .replace(/^[-*•]\s*/gm, "")
    .split(/(?<=[.!?])\s+/)
    .map((part) => part.trim())
    .filter((part) => part && !/^\d+[.)]?$/.test(part) && !/^here (?:are|is)\b.*:?$/i.test(part));
  const first = cleaned[0] ?? reply.trim();
  const second = cleaned[1] ?? "It keeps the answer concise and easy to scan.";
  return `- ${first.replace(/[.!?]$/, "")}\n- ${second.replace(/[.!?]$/, "")}`;
}

const QUICK_TOOL_FILE_EXTENSIONS =
  "ts|tsx|mts|cts|js|jsx|mjs|cjs|rs|go|py|toml|json|ya?ml|md|sh|html|htm|css|scss|less|sql|graphql|vue|svelte|kt|kts|java|rb|ex|exs|swift|cpp|hpp|cc|hh|c|h|zsh|fish|ps1|lock|wasm|wgsl|txt|ini|nix|bazel|bzl|gradle";

function hasQuickToolPathReference(text: string): boolean {
  const ext = QUICK_TOOL_FILE_EXTENSIONS;
  const seg = QUICK_TOOL_PATH_SEGMENT_ROOTS;
  const segmentPath = new RegExp(`\\b(?:${seg})\\/\\S+`, "i");
  const relDotPath = /(?:^|[\s([{<,])\.{1,2}\/[\w./-]+/i.test(text);
  const deepRelFile = new RegExp(`[\\w.-]+(?:\\/[\\w.-]+)+\\.(?:${ext})\\b`, "i");
  const backtickPathLike = /`[^`\n]*(?:\/|\.\/|\.\.\/)[^`\n]{1,240}`/i.test(text);
  const backtickFileish = new RegExp("`[^`\\n]{1,240}\\.(?:" + ext + ")\\b[^`\\n]{0,40}`", "i").test(text);
  const fileWithExt = new RegExp(`\\b[\\w./-]*[\\w.-]+\\.(?:${ext})\\b`, "i");
  return segmentPath.test(text) ||
    relDotPath ||
    deepRelFile.test(text) ||
    /\bCargo\.toml\b|\bpackage\.json\b|\bpnpm-lock\.yaml\b|\bDockerfile\b|\bgo\.mod\b|\bflake\.nix\b|\b(?:WORKSPACE|MODULE\.bazel)\b/i.test(
      text,
    ) ||
    backtickPathLike ||
    backtickFileish ||
    fileWithExt.test(text) ||
    /`[^`\n]{2,260}`/.test(text);
}

function hasQuickToolActionPhrase(text: string): boolean {
  const ext = QUICK_TOOL_FILE_EXTENSIONS;
  const readPhrasing =
    /\b(can you|could you|please)\s+(read|open|show|view|display|print|peek at|pull up|grab|load)\b/i.test(text) ||
    /\b(show me|let me see|i(?:'d)?\s+like to see|i need to see|want to see|take a look at)\b/i.test(text) ||
    /\b(what'?s?\s+in|what is in|contents of|content of|look inside|open up|snippet from|paste)\b/i.test(text) ||
    /\b(read|open|view|show)\s+[`'"]?[\w./-]/i.test(text) ||
    /\b(head|tail)\s+[`'"]?[\w./-]/i.test(text) ||
    /\b(grep|rg)\b.{0,160}\bin\b/i.test(text);
  const editPhrasing =
    /\b(can you|could you|please)\s+(change|update|edit|modify|patch|fix|replace|rename)\b/i.test(text) ||
    new RegExp(
      "\\b(change|update|edit|modify|replace|append to|delete|remove from)\\s+.{0,140}(`[^`]{2,200}`|\\./|(?:src|web|apps|lib|tests?|app|components)/|\\S+\\.(?:" +
        ext +
        ")\\b)",
      "i",
    ).test(text);
  return readPhrasing || editPhrasing;
}

export function looksLikeQuickToolIntent(text: string): boolean {
  if (process.env.HSM_OPERATOR_CHAT_DISABLE_QUICK_TOOL === "1") return false;
  const candidate = text.trim();
  if (!candidate || candidate.length > 12_000) return false;
  if (looksPurelyConversationalChitChat(text) || /```/.test(text)) return false;
  return hasQuickToolPathReference(candidate) && hasQuickToolActionPhrase(candidate);
}

export function looksLikeSkillsOrCatalogQuestion(text: string): boolean {
  const t = text.trim();
  if (!t || t.length > 8000) return false;
  if (looksPurelyConversationalChitChat(text)) return false;
  const mentionsSkills =
    /\bskills?\b/i.test(t) ||
    /\bSKILL\.md\b/i.test(t) ||
    /\bskill_md_read\b/i.test(t) ||
    /\bskills_list\b/i.test(t);
  if (!mentionsSkills) return false;
  return (
    /\b(what'?s?\s+in|what\s+is\s+in|tell me|show me|describe|list|contents?|catalog)\b/i.test(t) ||
    /\bwhat\b/i.test(t) || // "what skills does the company have?" — bare 'what' + mentionsSkills is enough
    /\b(integrat|added|merged|paperclip|on[- ]disk|repo)\b/i.test(t) ||
    /\b(can you|could you|please)\b/i.test(t)
  );
}

export function looksLikeImplicitWorkspacePointer(text: string): boolean {
  const t = text.trim();
  if (!t || t.length > 600) return false;
  if (looksPurelyConversationalChitChat(text)) return false;
  if (/\b(?:run|execute|dispatch)\s+/.test(t)) return false;
  return (
    /\b(?:it'?s|its)\s+in\s+(?:the\s+)?(?:files?|file|repo|repository|workspace|codebase|tree)\b/i.test(t) ||
    /\bin\s+(?:the\s+)?(?:files?|repo|repository|workspace|codebase)\s+(?:here|already|now)\b/i.test(t) ||
    /\blook\s+(?:in|at)\s+(?:the\s+)?(?:files?|repo|workspace)\b/i.test(t) ||
    /\b(?:on|under)\s+dis(?:k|c)\b/i.test(t) ||
    /\bfiles\b.*\bcompany\b/i.test(t) ||
    /\bwhat(?:'s|s|\s+are)\s+(?:the\s+)?files\b.*\bcompany\b/i.test(t) ||
    /\bwhat\s+files\b.*\b(?:company|repo|workspace|codebase)\b/i.test(t) ||
    /\bwhich\s+files\b.*\b(?:company|repo|workspace)\b/i.test(t) ||
    /\b(list|enumerate|show)\s+(?:me\s+)?(?:all\s+)?(?:the\s+)?(?:files|directories|folders)\b.*\b(?:company|repo|workspace)\b/i.test(t)
  );
}

/** Operator wants a collaborative weekly plan — worker fast-path; no bulk task filing. */
export function looksLikeOperatorCollaborativePlanning(text: string): boolean {
  const t = text.trim().toLowerCase();
  if (!t || t.length > 800) return false;
  if (/\b(create a task|file a task|open a ticket|file these)\b/i.test(t)) return false;
  return (
    /\bplan\b.*\bweek\b/i.test(t) ||
    /\bweekly plan\b/i.test(t) ||
    /\bplan with me\b/i.test(t) ||
    /\bhelp me plan\b/i.test(t) ||
    /\banything else we can plan\b/i.test(t) ||
    /\bwhat should we focus on\b/i.test(t) ||
    /\bpriorities (?:for|this) week\b/i.test(t)
  );
}

/** Operator asks who you are / what you can do / whether you run the company (not a file read). */
export function looksLikeOperatorMetaQuestion(text: string): boolean {
  const t = text.trim();
  if (!t || t.length > 600) return false;
  if (looksPurelyConversationalChitChat(text)) return false;
  if (looksLikeOperatorCollaborativePlanning(text)) return false;
  return (
    /\bwhat\s+are\s+you\s+capable\b/i.test(t) ||
    /\bwhat\s+can\s+you\s+do\b/i.test(t) ||
    /\bwhat\s+do\s+you\s+do\b/i.test(t) ||
    /\bwho\s+are\s+you\b/i.test(t) ||
    /\bmanage\s+(?:the\s+)?company\b/i.test(t) ||
    /\b(can|could)\s+you\s+manage\b/i.test(t) ||
    (/\bcompany\s+os\b/i.test(t) && /\bwhat\b/i.test(t))
  );
}

export function looksLikeCapabilityQuestion(text: string): boolean {
  const t = text.trim();
  if (!t || t.length > 500) return false;
  if (looksLikeOperatorMetaQuestion(text)) return true;
  const asksCapability =
    /\b(can you|could you|you can|are you able to|do you have access to|are you allowed to)\b/i.test(t) ||
    /\bdo you (?:read|access|see|open|modify|edit|write)\b/i.test(t);
  if (!asksCapability) return false;
  const mentionsResources =
    /\b(file|files|repo|repository|workspace|directory|folder|codebase|internal|company)\b/i.test(t);
  if (!mentionsResources) return false;
  const asksConcreteExecution =
    /\b(please|go ahead|now|right now)\b/i.test(t) ||
    /\b(read|open|show|list|edit|write|update|patch)\b.{0,140}\b(?:`[^`]+`|\.{1,2}\/|src\/|web\/|app\/|Cargo\.toml|package\.json)\b/i.test(
      t,
    );
  return !asksConcreteExecution;
}

export function looksLikeRepoInfoQuestion(text: string): boolean {
  const t = text.trim();
  if (!t || t.length > 800) return false;
  if (looksPurelyConversationalChitChat(text)) return false;
  if (looksLikeCapabilityQuestion(text)) return false;
  const asksForInfo =
    /\b(what(?:'s| is| are)?|which|show|list|enumerate|where)\b/i.test(t) || t.endsWith("?");
  if (!asksForInfo) return false;
  const mentionsWorkObject =
    /\b(file|files|repo|repository|workspace|codebase|directory|directories|folder|folders|tree|skill|skills)\b/i.test(
      t,
    );
  if (!mentionsWorkObject) return false;
  const impliesLocalContext =
    /\b(internal|company|here|in (?:the )?(?:repo|repository|workspace|project|company)|of (?:the )?company)\b/i.test(
      t,
    );
  return impliesLocalContext;
}

/**
 * Technical/code questions that need workspace context to answer properly.
 * These aren't imperative commands, but the worker should still handle them
 * so it can read relevant files rather than hallucinating from training data.
 *
 * Examples that match:
 *   "What does the SFT module do?"
 *   "How does the execute-worker path work?"
 *   "Why is the routing split into two files?"
 *   "Explain the Hermes tool loop"
 *   "Walk me through the agent loop"
 */
export function looksLikeTechnicalQuestion(text: string): boolean {
  const t = text.trim();
  if (!t || t.length < 15) return false;
  if (looksPurelyConversationalChitChat(text)) return false;
  if (looksLikeCapabilityQuestion(text)) return false;
  // Must be question-shaped (ends with ? or starts with interrogative / explain verb)
  const isQuestion =
    /[?]$/.test(t) ||
    /^(what|how|why|where|which|when|explain|describe|tell me(?:\s+about)?|walk me through|show me how|help me understand)\b/i.test(
      t,
    );
  if (!isQuestion) return false;
  // Must mention something code/project-specific so generic curiosity ("what time is it?") doesn't match.
  return /\b(module|function|fn|method|class|struct|trait|impl|enum|type|interface|route|endpoint|schema|config|service|handler|middleware|guard|hook|component|util|helper|macro|plugin|provider|action|evaluator|worker|agent|loop|pipeline|trace|capture|sft|hermes|skill|tool|crate|lib|src|api|auth|token|session|db|database|query|migration|test|build|compile|deploy|task|persona|note|memory|workspace|repo|codebase|execute|dispatch|routing|streaming|agentic|runtime|harness)\b/i.test(
    t,
  );
}

export function looksLikeActionableWorkTurn(text: string): boolean {
  const t = text.trim();
  if (!t) return false;
  if (looksPurelyConversationalChitChat(text)) return false;
  if (looksLikeOperatorMetaQuestion(text)) return true;
  if (looksLikeOperatorCollaborativePlanning(text)) return true;
  if (looksLikeCapabilityQuestion(text)) return false;
  if (looksLikeRepoInfoQuestion(text)) return true;
  if (looksLikeCodingToolIntent(text)) return true;
  if (looksLikeQuickToolIntent(text)) return true;
  if (looksLikeSkillsOrCatalogQuestion(text)) return true;
  if (looksLikeImplicitWorkspacePointer(text)) return true;
  if (looksLikeTechnicalQuestion(text)) return true;
  const hasActionVerb =
    /\b(run|execute|fix|implement|build|debug|refactor|analy(?:s|z)e|investigate|inspect|open|read|show|list|edit|write|update|patch|create|delete|remove)\b/i.test(
      t,
    );
  const hasWorkObject =
    /\b(file|files|repo|repository|workspace|code|task|issue|bug|test|tests|build|command|terminal|directory|folder|project|skill|skills|tool|tools)\b/i.test(
      t,
    );
  return hasActionVerb && hasWorkObject;
}

/**
 * Decide whether this operator turn runs on **`execute-worker`** (Rust company worker: multi-turn
 * agentic loop — tools, workspace search, optional MCP/executor) vs **conversational LLM** (single
 * streaming completion; optional temporal two-pass for date questions).
 *
 * Product default via **`scripts/company-os-up.sh`**: `HSM_OPERATOR_CHAT_WORKER_FIRST=1` so
 * stream routes **work-like** turns through the worker first (with optional semantic classifier).
 * Opt out: `HSM_OPERATOR_CHAT_WORKER_FIRST=0` for chat-first heuristics only.
 */
export function operatorChatShouldRouteWorker(params: {
  lastOperatorText: string;
  hasChatBackend: boolean;
  /** Per-request override (e.g. meta-harness): route like `HSM_FORCE_OPERATOR_WORKER_DISPATCH=1`. */
  forceWorkerDispatch?: boolean;
}): {
  routeWorker: boolean;
  executionIntent: boolean;
  codingIntent: boolean;
  quickToolIntent: boolean;
  reason: string;
} {
  const plan = buildOperatorTurnPlan({
    lastOperatorText: params.lastOperatorText,
    hasChatBackend: params.hasChatBackend,
    forceWorkerDispatch: params.forceWorkerDispatch,
  });
  return turnPlanToLegacyRoute(plan);
}

export function serverForceWorkerDispatch(clientFlag: boolean | undefined): boolean {
  if (process.env.HSM_FORCE_OPERATOR_WORKER_DISPATCH === "1") return true;
  if (clientFlag !== true) return false;
  return (
    process.env.HSM_ALLOW_CLIENT_FORCE_WORKER_DISPATCH === "1" ||
    process.env.HSM_META_HARNESS_FORCE_WORKER === "1"
  );
}

/** Canonical v1 turn plan (logged before model/worker). */
export function operatorChatTurnPlan(params: {
  lastOperatorText: string;
  hasChatBackend: boolean;
  forceWorkerDispatch?: boolean;
  skillSlug?: string;
  runId?: string | null;
  intelSources?: string[];
}): TurnPlanV1 {
  return buildOperatorTurnPlan(params);
}

export function operatorChatQuickToolPromptMode(params: {
  quickToolIntent: boolean;
  routeReason: string;
}): boolean {
  if (!params.quickToolIntent) return false;
  if (
    params.routeReason === "worker_first_claude_code_mode" ||
    params.routeReason === "forced_worker_dispatch" ||
    params.routeReason === "request_force_worker_dispatch"
  ) {
    return false;
  }
  return true;
}

// ─── Task Management Action Lane ────────────────────────────────────────────
//
// Deterministic parser + executor for task-management intents so prompts like
// "create a follow-up task: …", "assign this to maya", "hand back / release"
// never fall through to conversational LLM behavior.

export type TaskActionKind =
  | "create_task"
  | "assign_task"
  | "hand_back"
  | "mark_done"
  | "add_note"
  | "requires_human"
  | "invite_specialist";

export interface TaskAction {
  kind: TaskActionKind;
  /** Raw operator intent text (used for note body / task title fallback). */
  raw: string;
  /** For create_task: extracted title after the trigger phrase. */
  title?: string;
  /** For create_task: optional specification paragraph following the title. */
  spec?: string;
  /** For assign_task / invite_specialist: persona/agent name the operator named. */
  targetPersona?: string;
  /** For add_note: body of the note. */
  noteBody?: string;
  /** For invite_specialist: why the operator wants to bring in a specialist. */
  reason?: string;
}

// ─── Credential-error detection ───────────────────────────────────────────────
// Re-export from the shared client-safe module so server code can use the same functions.
export { detectMissingCredential, detectAgentInviteSignal } from "@/app/lib/agent-chat-detectors";

export interface TaskActionResult {
  ok: boolean;
  kind: TaskActionKind;
  taskId?: string;
  message: string;
  /** Machine-readable data returned from the API (task object, etc.). */
  data?: unknown;
}

/** Classify operator text as a deterministic task-management action, or return null. */
export function parseTaskManagementAction(text: string): TaskAction | null {
  const t = text.trim();
  if (!t || t.length > 2000) return null;

  // ── create task ──────────────────────────────────────────────────────────
  // "create a follow-up task: Implement XYZ"
  // "create task: ..." | "new task: ..." | "add task: ..." | "open task: ..."
  const createM =
    /^(?:please\s+)?(?:create|add|open|make|new)\s+(?:a\s+)?(?:follow[\s-]up\s+)?(?:company\s+|workspace\s+)?task(?:\s+titled)?[:\s]+(.+)/is.exec(t);
  if (createM) {
    const body = createM[1].trim();
    // First sentence / line is the title; remainder is spec
    const lineBreak = body.search(/[\n\r]/);
    const periodBreak = body.search(/\.\s+[A-Z]/);
    const splitAt =
      lineBreak > 10 ? lineBreak : periodBreak > 10 ? periodBreak + 1 : body.length;
    const title = body.slice(0, splitAt).trim().replace(/\.$/, "");
    const spec = body.slice(splitAt).trim();
    return { kind: "create_task", raw: t, title, spec: spec || undefined };
  }

  // ── assign task ──────────────────────────────────────────────────────────
  // "assign this to maya" | "assign to @kai" | "reassign to ..."
  const assignM =
    /^(?:please\s+)?(?:assign|re-?assign)\s+(?:this\s+)?(?:task\s+)?to\s+[@]?(\w[\w\s-]{0,40})/i.exec(t);
  if (assignM) {
    return { kind: "assign_task", raw: t, targetPersona: assignM[1].trim() };
  }

  // ── hand back / release ──────────────────────────────────────────────────
  // "hand back" | "hand this back" | "release task" | "release checkout"
  if (
    /^(?:please\s+)?(?:hand\s+(?:this\s+)?back|release\s+(?:this\s+)?(?:task|checkout)?)\b/i.test(t)
  ) {
    return { kind: "hand_back", raw: t };
  }

  // ── mark done ────────────────────────────────────────────────────────────
  // "mark done" | "mark this done" | "mark complete" | "close task"
  if (
    /^(?:please\s+)?(?:mark\s+(?:this\s+)?(?:done|complete[d]?)|close\s+(?:this\s+)?task|done\s+with\s+this)\b/i.test(t)
  ) {
    return { kind: "mark_done", raw: t };
  }

  // ── requires human ───────────────────────────────────────────────────────
  // "needs human" | "flag for human review" | "requires human"
  if (
    /^(?:please\s+)?(?:needs?\s+human|flag\s+(?:for\s+)?human|requires?\s+human|escalat[e]?\s+to\s+human)\b/i.test(t)
  ) {
    return { kind: "requires_human", raw: t };
  }

  const noteBeforeInviteM = /^(?:please\s+)?(?:add\s+(?:a\s+)?note|note|log)[:\s]+(.+)/is.exec(t);
  if (noteBeforeInviteM) return { kind: "add_note", raw: t, noteBody: noteBeforeInviteM[1].trim() };

  // ── invite specialist ─────────────────────────────────────────────────────
  // "invite maya" | "bring in kai" | "call in dex" | "@invite:nova"
  const inviteM =
    /^(?:please\s+)?(?:invite|bring\s+in|call\s+in|add|pull\s+in)\s+[@]?(\w[\w\s-]{0,40})(?:[:\s]+(.+))?/i.exec(t) ??
    /^@(?:invite|specialist):(\w[\w-]{0,40})(?:[:\s]+(.+))?/i.exec(t);
  if (inviteM) {
    const raw_persona = inviteM[1].trim();
    // Don't misfire on "invite human" / "invite operator" — those are escalations
    if (!/^(human|operator|user|owner)$/i.test(raw_persona)) {
      return {
        kind: "invite_specialist",
        raw: t,
        targetPersona: raw_persona,
        reason: inviteM[2]?.trim() || undefined,
      };
    }
  }

  // ── add note ─────────────────────────────────────────────────────────────
  // "add note: ..." | "note: ..." | "add a note: ..." | "log: ..."
  const noteM =
    /^(?:please\s+)?(?:add\s+(?:a\s+)?note|note|log)[:\s]+(.+)/is.exec(t);
  if (noteM) {
    return { kind: "add_note", raw: t, noteBody: noteM[1].trim() };
  }

  return null;
}

type TaskActionExecution = {
  action: TaskAction;
  companyId: string;
  taskId: string;
  persona: string;
};

async function postTaskActionNote(
  taskId: string,
  text: string,
  actor: string,
  failureContext: string,
): Promise<void> {
  await fetch(`${UPSTREAM}/api/company/tasks/${encodeURIComponent(taskId)}/stigmergic-note`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ text, actor }),
  }).catch((error) => logBestEffortFailure(failureContext, error));
}

async function executeCreateTaskAction(params: TaskActionExecution): Promise<TaskActionResult> {
  const { action, companyId, taskId, persona } = params;
  const title = action.title ?? action.raw.slice(0, 120);
  const body: CreateTaskPayload = { title, owner_persona: persona, priority: 0 };
  if (action.spec) body.specification = action.spec;
  const response = await fetch(
    `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/tasks`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    },
  );
  const payload = await readResponseObject(response);
  const task = toObject(payload.task);
  const newId = isStringValue(task?.id) ? task.id : undefined;
  const displayNumber = isNumberValue(task?.display_number) ? task.display_number : undefined;
  if (!response.ok) {
    return {
      ok: false,
      kind: "create_task",
      message: isStringValue(payload.error) ? payload.error : `API error ${response.status}`,
    };
  }
  await postTaskActionNote(
    taskId,
    `Created follow-up task${displayNumber ? ` #${displayNumber}` : ""}${newId ? ` (${newId})` : ""}: **${title}**`,
    persona,
    "link follow-up task note",
  );
  return {
    ok: true,
    kind: "create_task",
    taskId: newId,
    message: `Created task${displayNumber ? ` #${displayNumber}` : ""}${newId ? ` \`${newId.slice(0, 8)}\`` : ""}: **${title}**`,
    data: task,
  };
}

async function executeAssignTaskAction(params: TaskActionExecution): Promise<TaskActionResult> {
  const { action, companyId, taskId, persona } = params;
  const target = action.targetPersona ?? persona;
  const listResponse = await fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/tasks`);
  if (!listResponse.ok) {
    return { ok: false, kind: "assign_task", message: `Could not load task list (${listResponse.status})` };
  }
  const patchResponse = await fetch(
    `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/tasks/${encodeURIComponent(taskId)}`,
    {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ owner_persona: target }),
    },
  );
  if (!patchResponse.ok) {
    await postTaskActionNote(
      taskId,
      `Assign to **${target}**: ${action.raw}`,
      persona,
      "fallback assignment handoff note",
    );
    return {
      ok: true,
      kind: "assign_task",
      taskId,
      message: `Logged assignment handoff to **${target}** as a task note (PATCH not available).`,
    };
  }
  await postTaskActionNote(
    taskId,
    `Task reassigned to **${target}** by ${persona}.`,
    persona,
    "assignment note",
  );
  return { ok: true, kind: "assign_task", taskId, message: `Task assigned to **${target}**.`, data: { target } };
}

async function executeHandBackAction(params: TaskActionExecution): Promise<TaskActionResult> {
  const { taskId, persona } = params;
  const response = await fetch(`${UPSTREAM}/api/company/tasks/${encodeURIComponent(taskId)}/release`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ actor: persona }),
  });
  const note = response.ok
    ? `Task checkout released by ${persona}.`
    : `Release request noted (release endpoint returned ${response.status}).`;
  await postTaskActionNote(taskId, note, persona, "hand-back note");
  return { ok: true, kind: "hand_back", taskId, message: note };
}

async function executeMarkDoneAction(params: TaskActionExecution): Promise<TaskActionResult> {
  const { action, companyId, taskId, persona } = params;
  const channelResponse = await fetch(
    `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-channels`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ kind: "named", name: "agent-chat", actor: persona }),
    },
  );
  const channelBody = await readResponseObject(channelResponse);
  const channel = toObject(channelBody.channel);
  const channelId = isStringValue(channel?.id) ? channel.id : undefined;
  if (!channelResponse.ok || !channelId) {
    return {
      ok: false,
      kind: "mark_done",
      taskId,
      message: (isStringValue(channelBody.error) ? channelBody.error : undefined)
        ?? `Completion request channel failed (${channelResponse.status}).`,
    };
  }
  const requestResponse = await fetch(
    `${UPSTREAM}/api/company/tasks/${encodeURIComponent(taskId)}/channel-decision-request`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        actor: persona,
        proposed_state: "done",
        reason: action.raw,
        source_channel_id: channelId,
        idempotency_key: `agent-chat-task-decision:${globalThis.crypto.randomUUID()}`,
        body: `Completion proposed by ${persona}: ${action.raw}`,
      }),
    },
  );
  const requestBody = await readResponseObject(requestResponse);
  if (!requestResponse.ok) {
    return {
      ok: false,
      kind: "mark_done",
      taskId,
      message: (isStringValue(requestBody.error) ? requestBody.error : undefined)
        ?? `Completion review request failed (${requestResponse.status}).`,
    };
  }
  return {
    ok: true,
    kind: "mark_done",
    taskId,
    message: "Completion requested for human review. The task remains unchanged until approval.",
    data: {
      channel_id: channelId,
      message_id: isStringValue(requestBody.source_message_id) ? requestBody.source_message_id : undefined,
      proposed_state: "done",
    },
  };
}

async function executeRequiresHumanAction(params: TaskActionExecution): Promise<TaskActionResult> {
  const { action, taskId, persona } = params;
  const response = await fetch(`${UPSTREAM}/api/company/tasks/${encodeURIComponent(taskId)}/requires-human`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ requires_human: true, actor: persona, reason: action.raw }),
  });
  const message = response.ok
    ? "Task flagged for human review."
    : `Human-review flag noted (API returned ${response.status}); added task note.`;
  await postTaskActionNote(
    taskId,
    `Flagged for human review by ${persona}: ${action.raw}`,
    persona,
    "requires-human note",
  );
  return { ok: true, kind: "requires_human", taskId, message };
}

async function executeAddNoteAction(params: TaskActionExecution): Promise<TaskActionResult> {
  const { action, taskId, persona } = params;
  const response = await fetch(`${UPSTREAM}/api/company/tasks/${encodeURIComponent(taskId)}/stigmergic-note`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ text: action.noteBody ?? action.raw, actor: persona }),
  });
  return {
    ok: response.ok,
    kind: "add_note",
    taskId,
    message: response.ok ? "Note added to task." : `Failed to add note (${response.status}).`,
  };
}

async function executeInviteSpecialistAction(params: TaskActionExecution): Promise<TaskActionResult> {
  const { action, taskId, persona } = params;
  const target = action.targetPersona ?? persona;
  const introText = action.reason
    ? `**${persona}** invited **${target}** to this thread: ${action.reason}`
    : `**${persona}** invited **${target}** to this thread.`;
  await postTaskActionNote(taskId, introText, persona, "invite specialist note");
  return {
    ok: true,
    kind: "invite_specialist",
    taskId,
    message: `Inviting **${target}** to the thread…`,
    data: { target, reason: action.reason ?? null },
  };
}

/** Execute a parsed task management action deterministically against Company OS APIs. */
export async function executeTaskAction(params: TaskActionExecution): Promise<TaskActionResult> {
  const { action } = params;

  switch (action.kind) {
    case "create_task": return executeCreateTaskAction(params);
    case "assign_task": return executeAssignTaskAction(params);
    case "hand_back": return executeHandBackAction(params);
    case "mark_done": return executeMarkDoneAction(params);
    case "requires_human": return executeRequiresHumanAction(params);
    case "add_note": return executeAddNoteAction(params);
    case "invite_specialist": return executeInviteSpecialistAction(params);
    default:
      return { ok: false, kind: action.kind, message: "Unknown action kind." };
  }
}

// ─── End Task Management Action Lane ────────────────────────────────────────

export type ScenarioCommandKind = "simulate" | "forecast" | "what_if";

export type ScenarioCommand = {
  kind: ScenarioCommandKind;
  prompt: string;
  raw: string;
};

export const COMPANY_SCENARIO_RUN_TOOL_SCHEMA = {
  name: "company_scenario_run",
  description:
    "Run Company OS Scenario Lab. Workflow economics uses a two-phase typed draft that binds immutable evidence, exposes assumptions/missing inputs, and requires confirmation before deterministic calculation.",
  parameters: {
    type: "object",
    properties: {
      prompt: {
        type: "string",
        description: "Scenario, forecast, what-if, risk, capacity, demand, or decision question.",
      },
      scenario_type: {
        type: "string",
        enum: ["what_if", "forecast", "risk", "capacity", "demand", "decision", "workflow_economics"],
      },
      workflow_economics: {
        type: "object",
        description:
          "Typed conversational request. All caller numbers remain operator assumptions; Company OS alone resolves observed evidence and formula receipts.",
        properties: {
          workflow_key: { type: "string" },
          workflow_version: { type: "string" },
          evidence_snapshot_id: { type: "string" },
          pricing_basis: {
            type: "string",
            enum: ["customer_value_per_workflow"],
          },
          assumptions: { type: "object" },
          sensitivity: { type: "object" },
          confirmation_nonce: {
            type: "string",
            description:
              "Server-issued nonce copied from the preceding ready-draft assistant response. It is never accepted from the same operator call that supplies the draft.",
          },
        },
        required: ["workflow_key"],
      },
      source_task_id: {
        type: "string",
        description: "Optional task/bead UUID to attach the scenario proof to.",
      },
      create_tasks: {
        type: "boolean",
        description: "Create follow-up task beads from recommendations.",
      },
    },
    required: ["prompt"],
  },
} as const;

export type ScenarioToolCallPlan = {
  route: "schema_tool_call";
  toolName: "company_scenario_run";
  confidence: number;
  toolChoice: "auto";
  reasoning: string;
  retrievedTools: Array<{ name: string; score: number; description: string }>;
  parameters: {
    prompt: string;
    scenario_type: "what_if" | "forecast" | "risk" | "capacity" | "demand" | "decision";
    create_tasks: boolean;
  };
};

export type ScenarioCommandResult = {
  ok: boolean;
  status: number;
  message: string;
  data?: unknown;
  scenarioId?: string;
  runId?: string;
  reportId?: string;
  taskId?: string;
  needsInput?: boolean;
  confirmationRequired?: boolean;
  numericSources?: unknown[];
};

const SCENARIO_TOOL_RETRIEVAL_TERMS = [
  "simulate",
  "simulation",
  "forecast",
  "prediction",
  "scenario",
  "what if",
  "what-if",
  "rehearse",
  "risk",
  "capacity",
  "demand",
  "decision",
  "projection",
  "customer impact",
  "support load",
  "tickets",
  "orders",
  "inventory",
  "revenue",
  "cash",
  "staffing",
  "bottleneck",
  "next week",
  "next month",
];

function inferScenarioTypeFromPrompt(text: string): ScenarioToolCallPlan["parameters"]["scenario_type"] {
  const t = text.toLowerCase();
  if (/\bforecast|predict|projection|next\s+(week|month|quarter|year)\b/.test(t)) return "forecast";
  if (/\bdemand|pipeline|sales volume|ticket volume|order volume\b/.test(t)) return "demand";
  if (/\bcapacity|staffing|bandwidth|throughput|queue|load\b/.test(t)) return "capacity";
  if (/\brisk|failure|rollback|incident|approval|sensitive\b/.test(t)) return "risk";
  if (/\bwhat\s*-?\s*if\b/.test(t)) return "what_if";
  return "decision";
}

function scenarioToolRetrievalScore(text: string): number {
  const t = text.toLowerCase();
  let score = 0;
  for (const term of SCENARIO_TOOL_RETRIEVAL_TERMS) {
    if (t.includes(term)) score += term.includes(" ") ? 0.12 : 0.08;
  }
  if (/\b(should we|can we|would it|what happens|how would|compare|option)\b/.test(t)) score += 0.16;
  if (/\b(increase|decrease|spike|drop|double|halve|30%|50%|2x|3x)\b/.test(t)) score += 0.14;
  if (/\b(customer|support|sales|finance|orders|inventory|supplier|invoice|cash|revenue)\b/.test(t)) score += 0.12;
  if (t.trim().endsWith("?")) score += 0.04;
  return Math.min(0.98, score);
}

export function planScenarioToolCall(text: string): ScenarioToolCallPlan | null {
  const prompt = text.trim();
  if (!prompt || prompt.length > 8_000) return null;
  if (/^\/(simulate|forecast|scenario|what-?if)\b/i.test(prompt)) return null;
  const score = scenarioToolRetrievalScore(prompt);
  if (score < 0.46) return null;
  const scenarioType = inferScenarioTypeFromPrompt(prompt);
  return {
    route: "schema_tool_call",
    toolName: "company_scenario_run",
    confidence: Number(score.toFixed(2)),
    toolChoice: "auto",
    reasoning:
      "Retrieved company_scenario_run because the operator request asks for a forward-looking scenario, forecast, capacity/risk rehearsal, or decision comparison.",
    retrievedTools: [
      {
        name: COMPANY_SCENARIO_RUN_TOOL_SCHEMA.name,
        score: Number(score.toFixed(2)),
        description: COMPANY_SCENARIO_RUN_TOOL_SCHEMA.description,
      },
    ],
    parameters: {
      prompt,
      scenario_type: scenarioType,
      create_tasks: true,
    },
  };
}

export function parseScenarioCommand(text: string): ScenarioCommand | null {
  const t = text.trim();
  if (!t || t.length > 8_000) return null;
  const slash = /^\/(simulate|forecast|scenario|what-?if)\s+(.+)$/is.exec(t);
  if (slash?.[1] && slash?.[2]?.trim()) {
    const token = slash[1].toLowerCase();
    return {
      kind: token.includes("forecast") ? "forecast" : token.includes("what") ? "what_if" : "simulate",
      prompt: slash[2].trim(),
      raw: t,
    };
  }
  const leading = /^(?:please\s+)?(simulate|forecast|rehearse)\b[:\s]*(.+)$/is.exec(t);
  if (leading?.[1] && leading?.[2]?.trim()) {
    const token = leading[1].toLowerCase();
    return {
      kind: token === "forecast" ? "forecast" : "simulate",
      prompt: leading[2].trim(),
      raw: t,
    };
  }
  if (/^(?:please\s+)?(?:run\s+)?(?:a\s+)?scenario\b[:\s]+(.+)$/is.test(t)) {
    const prompt = t.replace(/^(?:please\s+)?(?:run\s+)?(?:a\s+)?scenario\b[:\s]*/i, "").trim();
    if (prompt) return { kind: "simulate", prompt, raw: t };
  }
  return null;
}

function scenarioTypeForCommand(kind: ScenarioCommandKind): string {
  if (kind === "forecast") return "forecast";
  if (kind === "what_if") return "what_if";
  return "decision";
}

function scenarioIdFromPayload(payload: JsonValue | null, path: "scenario" | "run" | "report" | "task"): string | undefined {
  const obj = toObject(payload);
  const target =
    path === "task"
      ? toObject(obj?.proof)?.ledger_task_id
      : toObject(obj?.[path])?.id;
  return isStringValue(target) && target.trim() ? target.trim() : undefined;
}

async function executeScenarioRunApi(params: {
  companyId: string;
  taskId: string;
  persona: string;
  prompt: string;
  scenarioType: string;
  createTasks: boolean;
  workflowEconomics?: JsonObject;
  confirmationNonce?: string;
}): Promise<ScenarioCommandResult> {
  const {
    companyId,
    taskId,
    persona,
    prompt,
    scenarioType,
    createTasks,
    workflowEconomics,
    confirmationNonce,
  } = params;
  const scenarioBody: ScenarioRunPayload = {
    prompt,
    scenario_type: scenarioType,
    source_task_id: taskId,
    created_by: persona,
    create_tasks: createTasks,
  };
  if (workflowEconomics) scenarioBody.workflow_economics = workflowEconomics;
  if (confirmationNonce) scenarioBody.confirmation_nonce = confirmationNonce;
  const res = await fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/scenarios/run`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(scenarioBody),
  });
  const payload = await readJsonCapped<JsonValue>(res).catch(() => null);
  const payloadObj = toObject(payload);
  if (!res.ok) {
    return {
      ok: false,
      status: res.status,
      message: String(payloadObj?.error ?? `Scenario Lab failed (${res.status})`),
      data: payload,
    };
  }
  const scenarioId = scenarioIdFromPayload(payload, "scenario");
  const runId = scenarioIdFromPayload(payload, "run");
  const reportId = scenarioIdFromPayload(payload, "report");
  const ledgerTaskId = scenarioIdFromPayload(payload, "task");
  const report = toObject(payloadObj?.report);
  const summary = isStringValue(report?.summary) ? report.summary : "Scenario run completed.";
  const taskCount = Array.isArray(payloadObj?.tasks_created) ? payloadObj.tasks_created.length : 0;
  await fetch(`${UPSTREAM}/api/company/tasks/${encodeURIComponent(taskId)}/stigmergic-note`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      text: `Scenario Lab completed${runId ? ` run ${runId.slice(0, 8)}` : ""}: ${summary}`,
      actor: persona,
    }),
  }).catch((error) => logBestEffortFailure("scenario lab source task note", error));
  return {
    ok: true,
    status: res.status,
    message: `Scenario Lab completed. ${summary}${taskCount ? ` Created ${taskCount} follow-up task${taskCount === 1 ? "" : "s"}.` : ""}`,
    data: payload,
    scenarioId,
    runId,
    reportId,
    taskId: ledgerTaskId,
  };
}

type WorkflowEconomicsDraftDecision =
  | { ready: true; suppliedNonce: string; specification: JsonObject }
  | { ready: false; result: ScenarioCommandResult };

function evaluateWorkflowEconomicsDraft(
  resolved: JsonValue | null,
  resolvedObject: JsonObject | null,
  economics: JsonObject,
): WorkflowEconomicsDraftDecision {
  const rendered = renderWorkflowEconomicsReply(resolved);
  const suppliedNonce = isStringValue(economics.confirmation_nonce)
    ? economics.confirmation_nonce.trim()
    : "";
  if (resolvedObject?.status !== "ready" || !suppliedNonce) {
    return {
      ready: false,
      result: {
        ok: rendered.status !== "integrity_error",
        status: rendered.status === "integrity_error" ? 502 : 200,
        message: rendered.message,
        data: resolved,
        needsInput: resolvedObject?.status === "needs_input",
        confirmationRequired: resolvedObject?.status === "ready",
        numericSources: rendered.numericSources,
      },
    };
  }
  const issuedNonce = toObject(resolvedObject.confirmation)?.nonce;
  if (!isStringValue(issuedNonce) || !issuedNonce.trim()) {
    return {
      ready: false,
      result: {
        ok: false,
        status: 502,
        message: "The ready draft omitted its server-issued confirmation nonce.",
        data: resolved,
      },
    };
  }
  if (issuedNonce === suppliedNonce) {
    return {
      ready: false,
      result: {
        ok: false,
        status: 400,
        message:
          "The confirmation nonce must come from a previous draft turn; the nonce issued by this same resolve call cannot confirm it.",
        data: resolved,
      },
    };
  }
  const specification = resolvedObject.workflow_economics;
  if (!isRecordValue(specification)) {
    return {
      ready: false,
      result: {
        ok: false,
        status: 502,
        message: "The ready draft omitted its typed workflow-economics specification.",
        data: resolved,
      },
    };
  }
  return { ready: true, suppliedNonce, specification };
}

export async function executeWorkflowEconomicsConversation(params: {
  plan: WorkflowEconomicsExecutionPlan;
  companyId: string;
  taskId: string;
  persona: string;
}): Promise<ScenarioCommandResult> {
  const planParameters = params.plan.parameters ?? {};
  const economics = planParameters.workflow_economics;
  if (!isRecordValue(economics)) {
    return {
      ok: false,
      status: 400,
      message: "Workflow economics draft parameters are missing.",
    };
  }
  const resolveResponse = await fetch(
    UPSTREAM +
      "/api/company/companies/" +
      encodeURIComponent(params.companyId) +
      "/scenarios/economics/resolve",
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        workflow_key: economics.workflow_key,
        workflow_version: economics.workflow_version,
        evidence_snapshot_id: economics.evidence_snapshot_id,
        source_task_id: params.taskId,
        pricing_basis: economics.pricing_basis ?? "customer_value_per_workflow",
        assumptions: economics.assumptions ?? {},
        sensitivity: economics.sensitivity ?? null,
        created_by: params.persona,
      }),
    },
  );
  const resolved = await readJsonCapped<JsonValue>(resolveResponse).catch(() => null);
  const resolvedObject = toObject(resolved);
  if (!resolveResponse.ok) {
    return {
      ok: false,
      status: resolveResponse.status,
      message: String(
        resolvedObject?.error ??
          "Workflow economics resolution failed (" + resolveResponse.status + ").",
      ),
      data: resolved,
    };
  }
  const draft = evaluateWorkflowEconomicsDraft(resolved, resolvedObject, economics);
  if (!draft.ready) return draft.result;
  const run = await executeScenarioRunApi({
    companyId: params.companyId,
    taskId: params.taskId,
    persona: params.persona,
    prompt: String(planParameters.prompt ?? "Run workflow economics stress test."),
    scenarioType: "workflow_economics",
    createTasks: planParameters.create_tasks === true,
    workflowEconomics: draft.specification,
    confirmationNonce: draft.suppliedNonce,
  });
  if (!run.ok) return run;
  const rendered = renderWorkflowEconomicsReply(run.data);
  return {
    ...run,
    message: rendered.message,
    numericSources: rendered.numericSources,
    needsInput: rendered.status === "needs_input",
    confirmationRequired: rendered.status === "confirmation_required",
  };
}

export async function executeScenarioCommand(params: {
  command: ScenarioCommand;
  companyId: string;
  taskId: string;
  persona: string;
}): Promise<ScenarioCommandResult> {
  return executeScenarioRunApi({
    companyId: params.companyId,
    taskId: params.taskId,
    persona: params.persona,
    prompt: params.command.prompt,
    scenarioType: scenarioTypeForCommand(params.command.kind),
    createTasks: true,
  });
}

export async function executeScenarioToolCall(params: {
  toolCall: ScenarioToolCallPlan;
  companyId: string;
  taskId: string;
  persona: string;
}): Promise<ScenarioCommandResult> {
  return executeScenarioRunApi({
    companyId: params.companyId,
    taskId: params.taskId,
    persona: params.persona,
    prompt: params.toolCall.parameters.prompt,
    scenarioType: params.toolCall.parameters.scenario_type,
    createTasks: params.toolCall.parameters.create_tasks,
  });
}

export function parseOptimizeCommand(text: string): OptimizeCommand | null {
  const t = text.trim();
  if (!/^optimize\b/i.test(t)) return null;
  const m = /^optimize\s*(.*)$/i.exec(t);
  const rest = (m?.[1] ?? "").trim();
  if (!rest || /^task\b/i.test(rest)) return { kind: "task" };
  const planMatch = /^plan(?:\s+(\d+))?/i.exec(rest);
  if (planMatch) {
    const stepIndex = Number.parseInt(planMatch[1] ?? "0", 10);
    return { kind: "plan", stepIndex: Number.isFinite(stepIndex) ? Math.max(0, stepIndex) : 0 };
  }
  const sigMatch = /^signature\s+(.+)$/i.exec(rest);
  if (sigMatch && sigMatch[1].trim()) {
    return { kind: "signature", signatureName: sigMatch[1].trim() };
  }
  return { kind: "task" };
}

export type SentinelReputationCommand = {
  query: string;
  raw: string;
};

export function parseSentinelReputationCommand(text: string): SentinelReputationCommand | null {
  const t = text.trim();
  if (!t) return null;
  const slash = /^\/sentinel-reputation\s+(.+)$/i.exec(t);
  if (slash?.[1]?.trim()) return { query: slash[1].trim(), raw: t };
  const plain = /^sentinel\s+reputation\s+(.+)$/i.exec(t);
  if (plain?.[1]?.trim()) return { query: plain[1].trim(), raw: t };
  return null;
}

export async function querySentinelReputation(params: {
  query: string;
  timeoutMs?: number;
  signal?: AbortSignal;
}): Promise<{ ok: boolean; status: number; data?: JsonValue; error?: string }> {
  const timeoutMs = params.timeoutMs ?? 12000;
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), timeoutMs);
  try {
    const { url, headers } = sentinelReputationRequest(params.query);
    if (strictSecurityEnabled()) {
      const deny = assertUrlAllowed(url);
      if (deny) return { ok: false, status: 403, error: deny };
    }
    const requestSignal = params.signal
      ? AbortSignal.any([ctrl.signal, params.signal])
      : ctrl.signal;
    const res = await fetch(url, {
      method: "GET",
      headers,
      redirect: "error",
      signal: requestSignal,
    });
    const raw = await res.json().catch(() => ({}));
    const data = isJsonValue(raw) ? raw : {};
    if (!res.ok) {
      const errObj = isRecordValue(data) ? data : {};
      return {
        ok: false,
        status: res.status,
        error: isStringValue(errObj.error) ? errObj.error : `Sentinel API ${res.status}`,
        data,
      };
    }
    if (!parseSentinelReputation(data).available) return { ok: false, status: 502, error: "Invalid Sentinel reputation response" };
    return { ok: true, status: res.status, data };
  } catch (e) {
    return { ok: false, status: 502, error: e instanceof Error ? e.message : String(e) };
  } finally {
    clearTimeout(timer);
  }
}

export interface AgentRecord {
  id?: string;
  agent_ref?: string;
  title?: string;
  role?: string;
  briefing?: string;
  adapter_config?: {
    paperclip?: { skills?: string[]; agent_dir?: string };
  };
}

export interface SkillRecord {
  slug: string;
  description?: string;
}

interface MemoryRecord {
  title?: string;
  content?: string;
  body?: string;
  summary_l1?: string;
  kind?: string;
  source?: string;
  tags?: string[];
}

type TaskContextNote = { actor?: string; text?: string };

type TaskContextPayload = {
  combined_system_addon?: string;
  context_notes: TaskContextNote[];
};

function parseAgentRecord(value: JsonValue): AgentRecord | null {
  const obj = toObject(value);
  if (!obj) return null;
  const adapterConfig = toObject(obj.adapter_config);
  const paperclip = toObject(adapterConfig?.paperclip);
  const skills = asStringArray(paperclip?.skills);
  const agentDir = isStringValue(paperclip?.agent_dir) ? paperclip.agent_dir : undefined;
  return {
    id: isStringValue(obj.id) ? obj.id : undefined,
    agent_ref: isStringValue(obj.agent_ref) ? obj.agent_ref : undefined,
    title: isStringValue(obj.title) ? obj.title : undefined,
    role: isStringValue(obj.role) ? obj.role : undefined,
    briefing: isStringValue(obj.briefing) ? obj.briefing : undefined,
    adapter_config:
      paperclip || skills.length > 0 || agentDir
        ? { paperclip: { skills, agent_dir: agentDir } }
        : undefined,
  };
}

function parseAgentRecords(value: JsonValue | null): AgentRecord[] {
  const raw = toObject(value)?.agents;
  return Array.isArray(raw)
    ? raw.map(parseAgentRecord).filter((agent): agent is AgentRecord => agent !== null)
    : [];
}

function parseSkillRecord(value: JsonValue): SkillRecord | null {
  const obj = toObject(value);
  const slug = isStringValue(obj?.slug) ? obj.slug.trim() : "";
  if (!slug) return null;
  return {
    slug,
    description: isStringValue(obj?.description) ? obj.description : undefined,
  };
}

function parseSkillRecords(value: JsonValue | null): SkillRecord[] {
  const raw = toObject(value)?.skills;
  return Array.isArray(raw)
    ? raw.map(parseSkillRecord).filter((skill): skill is SkillRecord => skill !== null)
    : [];
}

function parseMemoryRecord(value: JsonValue): MemoryRecord | null {
  const obj = toObject(value);
  if (!obj) return null;
  return {
    title: isStringValue(obj.title) ? obj.title : undefined,
    content: isStringValue(obj.content) ? obj.content : undefined,
    body: isStringValue(obj.body) ? obj.body : undefined,
    summary_l1: isStringValue(obj.summary_l1) ? obj.summary_l1 : undefined,
    kind: isStringValue(obj.kind) ? obj.kind : undefined,
    source: isStringValue(obj.source) ? obj.source : undefined,
    tags: Array.isArray(obj.tags) ? obj.tags.filter(isStringValue) : undefined,
  };
}

function parseMemoryRecords(value: JsonValue | null): MemoryRecord[] {
  const raw = toObject(value)?.memories;
  return Array.isArray(raw)
    ? raw.map(parseMemoryRecord).filter((memory): memory is MemoryRecord => memory !== null)
    : [];
}

function parseTaskContext(value: JsonValue | null): TaskContextPayload | null {
  const obj = toObject(value);
  if (!obj) return null;
  const rawNotes = Array.isArray(obj.context_notes) ? obj.context_notes : [];
  const contextNotes = rawNotes
    .map((raw): TaskContextNote | null => {
      const note = toObject(raw);
      if (!note) return null;
      return {
        actor: isStringValue(note.actor) ? note.actor : undefined,
        text: isStringValue(note.text) ? note.text : undefined,
      };
    })
    .filter((note): note is TaskContextNote => note !== null);
  return {
    combined_system_addon: isStringValue(obj.combined_system_addon)
      ? obj.combined_system_addon
      : undefined,
    context_notes: contextNotes,
  };
}

export type ToolExecutionPolicySnapshot = {
  sandbox_mode: "observe" | "workspace_write" | "capability_wasm";
  allowed_tools: string[];
  network_boundary: { allowed_hosts: string[]; block_network_for_bash: boolean };
  exfiltration: { enabled: boolean; max_output_chars: number };
};

export type CompactedContextBundle = {
  compactText: string;
  bytes: number;
  sections: Array<{ name: string; bytes: number; tier: 0 | 1 | 2 }>;
};


/** Fetch with a timeout; returns null on any error. */
export async function safeFetch(url: string, timeoutMs = 3000): Promise<JsonValue | null> {
  try {
    const ctrl = new AbortController();
    const timer = setTimeout(() => ctrl.abort(), timeoutMs);
    const res = await fetch(url, { signal: ctrl.signal });
    clearTimeout(timer);
    if (!res.ok) return null;
    return await readJsonCapped(res);
  } catch {
    return null;
  }
}

export async function patchRunLoopState(params: {
  companyId: string;
  runId: string;
  currentMeta?: object | null;
  from: RunLoopState;
  to: RunLoopState;
  extraMeta?: object;
}): Promise<boolean> {
  const { companyId, runId, currentMeta, from, to, extraMeta } = params;
  if (!canTransitionRunLoopState(from, to)) return false;
  try {
    await fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}`, {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        meta: { ...currentMeta, loop_state: to, ...extraMeta },
      }),
    });
    return true;
  } catch {
    return false;
  }
}

export type StrictToolFlowTrace = {
  query: string;
  discovered_tool_keys: string[];
  described_tool_key: string | null;
  dry_run_execution_id: string | null;
};

/**
 * Enforce discover -> describe -> (dry-run) call against company catalog.
 * This is used to stamp strict tool-flow provenance onto chat and skill runs.
 */
export async function buildStrictToolFlowTrace(
  companyId: string,
  query: string,
  signal?: AbortSignal,
): Promise<StrictToolFlowTrace | null> {
  const q = query.trim();
  if (!q) return null;
  try {
    const discoverRes = await fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/tools/discover`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ query: q, limit: 5 }),
      signal,
    });
    if (!discoverRes.ok) return null;
    const discoverJson = await readJsonCapped<{
      matches?: Array<{ tool_key?: string }>;
    }>(discoverRes);
    const discovered = (discoverJson.matches ?? [])
      .map((m) => (m.tool_key ?? "").trim())
      .filter(Boolean);
    if (discovered.length === 0) {
      return { query: q, discovered_tool_keys: [], described_tool_key: null, dry_run_execution_id: null };
    }
    const describedTool = discovered[0];
    const describeRes = await fetch(
      `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/tools/${encodeURIComponent(describedTool)}/describe`,
      { signal },
    );
    if (!describeRes.ok) return { query: q, discovered_tool_keys: discovered, described_tool_key: null, dry_run_execution_id: null };

    const callRes = await fetch(
      `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/tools/${encodeURIComponent(describedTool)}/call`,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          dry_run: true,
          args: {},
          flow: {
            discovered_tool_keys: discovered,
            described_tool_key: describedTool,
          },
        }),
      },
    );
    const callJson = await readJsonCapped<{ execution?: { id?: string } }>(callRes).catch(() => null);
    return {
      query: q,
      discovered_tool_keys: discovered,
      described_tool_key: describedTool,
      dry_run_execution_id: callRes.ok ? (callJson?.execution?.id ?? null) : null,
    };
  } catch {
    return null;
  }
}

/** Fetch raw text file from workspace; returns null if missing or too slow. */
export async function fetchWorkspaceFile(companyId: string, path: string): Promise<string | null> {
  const data = await safeFetch(
    `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/workspace/file?path=${encodeURIComponent(path)}`,
    4000,
  );
  if (!isRecordValue(data)) return null;
  const content = data.content;
  return isStringValue(content) ? content : null;
}

async function writeWorkspaceFile(companyId: string, path: string, content: string): Promise<boolean> {
  try {
    const res = await fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/workspace/file`, {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ path, content }),
    });
    return res.ok;
  } catch {
    return false;
  }
}

function sanitizeRunSlug(text: string): string {
  const s = text
    .toLowerCase()
    .replace(/[^a-z0-9-_]+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-+|-+$/g, "");
  return s || "run";
}

async function ensureRecursiveDocsForRun(params: {
  companyId: string;
  runId: string;
  persona: string;
  skillSlug: string;
  taskId: string;
  userPrompt: string;
}): Promise<{ recursiveRunPath: string; recursiveReqPath: string } | null> {
  const { companyId, runId, persona, skillSlug, taskId, userPrompt } = params;
  const day = new Date().toISOString().slice(0, 10);
  const slug = sanitizeRunSlug(`${day}-${persona}-${skillSlug}-${runId.slice(0, 8)}`);
  const runPath = `.recursive/run/${slug}`;
  const reqPath = `${runPath}/00-requirements.md`;
  const asIsPath = `${runPath}/01-as-is.md`;
  const toBePath = `${runPath}/02-to-be.md`;
  const implPath = `${runPath}/03-implementation-summary.md`;
  const testPath = `${runPath}/04-test-summary.md`;
  const qaPath = `${runPath}/05-manual-qa.md`;

  const recursiveSpec = `# RECURSIVE (HSM adaptation)

This repository uses a file-backed run protocol for long-horizon agent work.

## Required phases per run
1. requirements (\`00-requirements.md\`)
2. as-is (\`01-as-is.md\`)
3. to-be (\`02-to-be.md\`)
4. implementation summary (\`03-implementation-summary.md\`)
5. test summary (\`04-test-summary.md\`)
6. manual QA (\`05-manual-qa.md\`)

## Exit criteria
- No run may be marked complete without execution evidence (\`execution_verified=true\`).
- Tool traces, touched files, and run artifacts must be persisted.
- Manual QA checklist must be present for user-facing changes.
`;

  const stateLine = `- ${new Date().toISOString()} run=${runId} task=${taskId} persona=${persona} skill=${skillSlug} path=${runPath}`;
  const existingState = (await fetchWorkspaceFile(companyId, ".recursive/STATE.md")) ?? "# STATE\n\n## Active runs\n";
  const stateContent = existingState.includes(stateLine) ? existingState : `${existingState.trimEnd()}\n${stateLine}\n`;

  const decisionLine = `- ${new Date().toISOString()}: run ${runId} uses recursive artifacts in \`${runPath}\` and requires worker evidence for completion.`;
  const existingDecisions =
    (await fetchWorkspaceFile(companyId, ".recursive/DECISIONS.md")) ?? "# DECISIONS\n\n## Ledger\n";
  const decisionsContent = existingDecisions.includes(decisionLine)
    ? existingDecisions
    : `${existingDecisions.trimEnd()}\n${decisionLine}\n`;

  const reqContent = `# Requirements

- run_id: ${runId}
- task_id: ${taskId}
- persona: ${persona}
- skill: ${skillSlug}

## Operator request
${userPrompt.trim() || "(empty prompt)"}
`;
  const asIsContent = `# As-Is

- run_id: ${runId}
- current execution mode: worker-dispatch
- source task: ${taskId}

## Current known constraints
- Worker run must emit tool evidence.
- Completion requires \`execution_verified=true\`.
`;
  const toBeContent = `# To-Be

## Planned implementation path
1. gather context
2. emit tool calls and execute
3. persist artifacts + touched files
4. validate outputs and tests
`;
  const implContent = `# Implementation Summary

_Populate during/after execution with concrete files and tool outputs._
`;
  const testContent = `# Test Summary

_Record automated checks and outcomes._
`;
  const qaContent = `# Manual QA

- [ ] Behavior verified by operator
- [ ] Artifacts visible in run panel
- [ ] Touched files open correctly
`;

  const writes = await Promise.all([
    writeWorkspaceFile(companyId, ".recursive/RECURSIVE.md", recursiveSpec),
    writeWorkspaceFile(companyId, ".recursive/memory/README.md", "# Recursive Memory\n\nDurable operational notes.\n"),
    writeWorkspaceFile(companyId, ".recursive/STATE.md", stateContent),
    writeWorkspaceFile(companyId, ".recursive/DECISIONS.md", decisionsContent),
    writeWorkspaceFile(companyId, reqPath, reqContent),
    writeWorkspaceFile(companyId, asIsPath, asIsContent),
    writeWorkspaceFile(companyId, toBePath, toBeContent),
    writeWorkspaceFile(companyId, implPath, implContent),
    writeWorkspaceFile(companyId, testPath, testContent),
    writeWorkspaceFile(companyId, qaPath, qaContent),
  ]);
  if (writes.some((ok) => !ok)) return null;
  return { recursiveRunPath: runPath, recursiveReqPath: reqPath };
}

/** Normalize skill hints and slug segments for dash/underscore/space equivalence. */
function normalizeSkillToken(s: string): string {
  return s
    .trim()
    .toLowerCase()
    .replace(/_/g, "-")
    .replace(/\s+/g, "-")
    .replace(/-+/g, "-");
}

/** Map free-text / bracket hint to a canonical slug from the allow-list. */
export function resolveSkillSlugHint(hint: string, slugs: string[]): string | null {
  const h = hint.trim().toLowerCase().replace(/\s+/g, " ");
  if (!h) return null;
  for (const slug of slugs) {
    if (slug.toLowerCase() === h) return slug;
  }
  const hDash = h.replace(/\s+/g, "-");
  for (const slug of slugs) {
    if (slug.toLowerCase() === hDash) return slug;
  }
  const hintNorm = normalizeSkillToken(hDash);
  for (const slug of slugs) {
    const sl = slug.toLowerCase();
    const base = sl.split("/").pop() ?? sl;
    if (base === hDash || base === h.replace(/-/g, " ")) return slug;
    if (normalizeSkillToken(base) === hintNorm) return slug;
  }
  return null;
}

/**
 * Detect if the last operator message is a skill dispatch command.
 * Supports `run [skill-slug]`, `run skill-slug`, /run, execute, etc.
 */
export function detectSkillDispatch(notes: StigNote[], mySkillSlugs: string[]): string | null {
  const lastOp = [...notes].reverse().find((n) => n.actor === "operator");
  if (!lastOp) return null;
  return detectSkillDispatchFromText(lastOp.text, mySkillSlugs);
}

export function detectSkillDispatchFromText(text: string, mySkillSlugs: string[]): string | null {
  const raw = text.trim();
  if (!raw) return null;
  const lower = raw.toLowerCase();

  const bracket = /\brun\s+\[([^\]]+)\]/i.exec(raw);
  if (bracket) {
    const resolved = resolveSkillSlugHint(bracket[1], mySkillSlugs);
    if (resolved) return resolved;
  }

  const runToken = /^\s*run\s+([^\s[\]]+)/i.exec(raw);
  if (runToken) {
    const resolved = resolveSkillSlugHint(runToken[1], mySkillSlugs);
    if (resolved) return resolved;
  }

  for (const slug of mySkillSlugs) {
    const s = slug.toLowerCase();
    const base = (slug.split("/").pop() ?? slug).toLowerCase();
    const patterns = [
      `run ${s}`,
      `/run ${s}`,
      `execute ${s}`,
      `trigger ${s}`,
      `run the ${s}`,
      `start ${s}`,
      `run ${base}`,
      `/run ${base}`,
      `execute ${base}`,
      `trigger ${base}`,
      `run the ${base}`,
      `start ${base}`,
    ];
    if (patterns.some((p) => lower.includes(p) || lower === s || lower === base)) return slug;
  }
  return null;
}

export type CreateAgentRunOptions = {
  externalSystem?: string;
  externalRunId?: string;
  summary?: string;
  executionMode?: ExecutionMode;
  hostModelBinding?: HostModelBinding;
  signal?: AbortSignal;
};

type AgentRunIdentity = {
  externalSystem: string;
  executionMode: ExecutionMode;
  externalRunId?: string;
};

function agentRunIdentity(taskId: string, opts?: CreateAgentRunOptions): AgentRunIdentity {
  const externalSystem = (opts?.externalSystem ?? "operator-chat").trim() || "operator-chat";
  const executionMode = opts?.executionMode
    ?? (externalSystem === "operator-chat" ? "llm_simulated" : "worker");
  const externalRunId = opts?.externalRunId?.trim()
    || (externalSystem === "operator-chat" ? undefined : `${externalSystem}:${taskId}:${Date.now()}`);
  return { externalSystem, executionMode, externalRunId };
}

function agentRunInitialMeta(
  skillSlug: string,
  externalSystem: string,
  executionMode: ExecutionMode,
  binding?: HostModelBinding,
): RuntimeMetadata {
  const meta: RuntimeMetadata = {
    skill: skillSlug,
    triggered_by: externalSystem,
    ...formatRunExecutionMeta({ ...backendPhaseFromMode(executionMode), mode: executionMode }),
    execution_verified: false,
  };
  if (!binding) return meta;
  meta.host_model_binding = binding;
  meta.provider = binding.provider;
  meta.requested_model = binding.requested_model ?? null;
  meta.effective_model = binding.effective_model;
  meta.model = binding.effective_model;
  meta.model_source = binding.source;
  meta.fallback_reason = binding.fallback_reason ?? null;
  return meta;
}

/** POST to agent-runs and return the run id, or null on failure. */
export async function createAgentRun(
  companyId: string,
  agentId: string | undefined,
  taskId: string,
  skillSlug: string,
  opts?: CreateAgentRunOptions,
): Promise<string | null> {
  try {
    const identity = agentRunIdentity(taskId, opts);
    const body: AgentRunCreatePayload = {
      task_id: taskId,
      company_agent_id: agentId ?? null,
      external_system: identity.externalSystem,
      summary: opts?.summary ?? `Skill dispatched: ${skillSlug}`,
      meta: agentRunInitialMeta(skillSlug, identity.externalSystem, identity.executionMode, opts?.hostModelBinding),
    };
    if (identity.externalRunId) body.external_run_id = identity.externalRunId;
    const res = await fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
      signal: opts?.signal,
    });
    if (!res.ok) return null;
    const j = await readResponseObject(res);
    const run = toObject(j.run);
    return isStringValue(run?.id) ? run.id : null;
  } catch {
    return null;
  }
}

/** Max chars stored on `agent_runs.summary` (TEXT column — avoid arbitrary 1k cuts). */
export const AGENT_RUN_SUMMARY_MAX_CHARS = 12_000;

/** PATCH agent-run with final status + summary. */
export async function finalizeAgentRun(
  companyId: string,
  runId: string,
  summary: string,
  status: "success" | "error",
): Promise<void> {
  const response = await fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}`, {
    method: "PATCH",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      status,
      expected_status: "running",
      summary,
      finished_at: true,
    }),
  });
  if (!response.ok) {
    throw new Error(`agent run finalization failed (${response.status})`);
  }
}

export type PromptAudience = "operator_chat" | "headless";

/**
 * Returns true when the model is a free-tier or known-small model that has a
 * tight context window (≤ 8K tokens).  In thin mode we compress the system
 * prompt so the model has real headroom for the conversation and its reply.
 *
 * Detects:
 *  - OpenRouter free-tier  (`:free` suffix, e.g. `deepseek/deepseek-r1:free`)
 *  - Ollama small models   (llama3.2, mistral:7b, phi3:mini, gemma:2b …)
 *  - Env override:         HSM_THIN_HARNESS=1 forces thin always
 *                          HSM_THIN_HARNESS=0 disables thin always
 */
export function isThinHarnessModel(modelId: string): boolean {
  const override = (process.env.HSM_THIN_HARNESS ?? "").trim();
  if (override === "1") return true;
  if (override === "0") return false;

  const m = modelId.toLowerCase();
  // OpenRouter free-tier suffix
  if (m.endsWith(":free")) return true;
  const tagged = m.match(/:(\d+(?:\.\d+)?)b\b/);
  if (tagged && parseFloat(tagged[1]) <= 3) return true;
  const inline = m.match(/(\d+(?:\.\d+)?)\s*b\b/);
  if (inline && parseFloat(inline[1]) <= 3) return true;
  if (
    /\b(llama3(?:\.[12])?|llama3?[._:-]?[123]b?|phi[23]|gemma[._:-]?[27]b|mistral(?:[._:-]?7b)?|qwen2\.?5|smollm|tinyllama)\b/.test(
      m,
    )
  )
    return true;
  return false;
}

type CompanyOsHarnessPolicyV1 = {
  schema?: string;
  prompt_addendum?: string;
};

let harnessPolicyCache: { path: string; mtimeMs: number; policy: CompanyOsHarnessPolicyV1 | null } | null = null;

/** Optional versioned policy from HSM_COMPANY_OS_HARNESS_POLICY_PATH (see continual-harness plan). */
export async function loadCompanyOsHarnessPolicy(): Promise<CompanyOsHarnessPolicyV1 | null> {
  const rawPath = (process.env.HSM_COMPANY_OS_HARNESS_POLICY_PATH ?? "").trim();
  if (!rawPath) return null;
  const resolved = path.isAbsolute(rawPath) ? rawPath : path.resolve(process.cwd(), rawPath);
  try {
    const st = await stat(resolved);
    if (harnessPolicyCache?.path === resolved && harnessPolicyCache.mtimeMs === st.mtimeMs) {
      return harnessPolicyCache.policy;
    }
    const fileText = await readFile(resolved, "utf8");
    const parsed: unknown = JSON.parse(fileText);
    const policyObject = isRecordValue(parsed) ? parsed : null;
    const policy = policyObject
      ? {
          schema: isStringValue(policyObject.schema) ? policyObject.schema : undefined,
          prompt_addendum: isStringValue(policyObject.prompt_addendum)
            ? policyObject.prompt_addendum
            : undefined,
        }
      : null;
    harnessPolicyCache = { path: resolved, mtimeMs: st.mtimeMs, policy };
    return policy;
  } catch {
    harnessPolicyCache = { path: resolved, mtimeMs: 0, policy: null };
    return null;
  }
}

export type RuntimePolicyAddendumSource = "db" | "file" | "none";

/** Canonical prompt addendum: active Postgres runtime policy first, file harness policy fallback. */
export async function loadActiveRuntimePolicyAddendum(companyId?: string): Promise<{
  addendum?: string;
  source: RuntimePolicyAddendumSource;
  version?: string;
}> {
  if (companyId) {
    const data = await safeFetch(
      `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/runtime-policy/active`,
      5000,
    );
    const row = toObject(toObject(data)?.active_runtime_policy);
    const policy = toObject(row?.policy);
    if (policy && Object.prototype.hasOwnProperty.call(policy, "prompt_program")) {
      // Typed programs are compiled by the Company Runtime Rust gateway under
      // the caller-owned system Constitution. Rendering here would create a
      // second precedence/budget implementation and duplicate the layers.
      return { source: "none" };
    }
    const raw = policy?.prompt_addendum;
    if (isStringValue(raw) && raw.trim()) {
      return {
        addendum: raw.trim(),
        source: "db",
        version: isStringValue(row?.version) ? row.version : undefined,
      };
    }
    return { source: "none" };
  }
  const filePolicy = await loadCompanyOsHarnessPolicy();
  const fileRaw = filePolicy?.prompt_addendum;
  if (isStringValue(fileRaw) && fileRaw.trim()) {
    return { addendum: fileRaw.trim(), source: "file" };
  }
  return { source: "none" };
}

type SelectedQualityContext = NonNullable<ReturnType<typeof selectCompanyOsQualityContextForPrompt>>;

type PromptPart = { section: string; text: string };

type PromptSectionSink = {
  parts: PromptPart[];
  usage?: ContextSectionUsage[];
};

type CompanyPromptMaterial = {
  me?: AgentRecord;
  mySkills: SkillRecord[];
  memories: MemoryRecord[];
  contextMaps: MemoryRecord[];
  teammates: string[];
  visionContent: string | null;
  taskContext: TaskContextPayload | null;
};

type PromptRenderLimits = {
  visionMax: number;
  memoryMax: number;
  memoryChars: number;
  noteMax: number;
  noteChars: number;
  contextMax: number;
  teamMax: number;
};

function appendPromptSection(
  sink: PromptSectionSink,
  section: string,
  label: string,
  text: string,
): void {
  sink.parts.push({ section, text });
  sink.usage?.push(contextSectionUsage(section, label, text));
}

function promptRenderLimits(thin: boolean): PromptRenderLimits {
  return {
    visionMax: thin ? 400 : 2000,
    memoryMax: thin ? 4 : 8,
    memoryChars: thin ? 80 : 120,
    noteMax: thin ? 3 : 6,
    noteChars: thin ? 120 : 200,
    contextMax: thin ? 800 : 3000,
    teamMax: thin ? 3 : Number.POSITIVE_INFINITY,
  };
}

function selectPromptQualityContext(
  qualityContext: { task: string; harness?: string } | undefined,
  thin: boolean,
): SelectedQualityContext | null {
  if (!qualityContext?.task.trim()) return null;
  return selectCompanyOsQualityContextForPrompt({
    task: qualityContext.task,
    harness: qualityContext.harness,
    thin,
  });
}

function buildUnscopedSystemPrompt(params: {
  persona: string;
  now: string;
  audience: PromptAudience;
  thin: boolean;
  sections?: ContextSectionUsage[];
  quality: SelectedQualityContext | null;
}): PromptPart[] {
  const stance = params.audience === "operator_chat"
    ? renderAudienceModeSection("operator_chat", params.thin, operatorChatPolicyVariant())
    : "Execute the requested skill and report results clearly.";
  const sink: PromptSectionSink = { parts: [], usage: params.sections };
  appendPromptSection(sink, "identity", "Identity", `You are ${params.persona}, a Company OS agent.`);
  appendPromptSection(sink, "date", "Date", `Today is ${params.now}.`);
  appendPromptSection(sink, "policy", "Harness policy", stance);
  if (params.audience === "operator_chat" && !params.thin && process.env.NEXT_PUBLIC_COMPANY_OPENUI !== "0") appendPromptSection(sink, "visuals", "Inline visuals", OPENUI_PROMPT);
  appendPromptSection(sink, "security", "Retrieved content policy", RETRIEVED_CONTENT_POLICY);
  if (strictSecurityEnabled()) {
    appendPromptSection(sink, "security", "Security guardrails", strictUntrustedContentInstruction());
  }
  if (params.quality) {
    appendPromptSection(
      sink,
      "quality_evidence",
      "Relevant quality evidence",
      fenceRetrieved("quality_evidence", params.quality.rendered),
    );
  }
  return sink.parts;
}

function findPersonaAgent(agents: AgentRecord[], persona: string): AgentRecord | undefined {
  return agents.find(
    (agent) => agent.agent_ref === persona
      || agent.title?.toLowerCase() === persona.toLowerCase()
      || (agent.adapter_config?.paperclip?.agent_dir ?? "").includes(persona),
  ) ?? agents.find((agent) => agent.title?.toLowerCase().includes(persona.toLowerCase()));
}

async function loadCompanyPromptMaterial(params: {
  companyId: string;
  persona: string;
  skillSlug: string | null;
  taskId: string;
}): Promise<CompanyPromptMaterial> {
  const taskContextRequest = params.skillSlug
    ? safeFetch(`${UPSTREAM}/api/company/tasks/${encodeURIComponent(params.taskId)}/llm-context`, 5000)
    : Promise.resolve(null);
  const [agentsData, skillsData, memoryData, visionContent, taskContextData, contextMapData] = await Promise.all([
    safeFetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(params.companyId)}/agents`),
    safeFetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(params.companyId)}/skills`),
    safeFetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(params.companyId)}/memory`),
    fetchWorkspaceFile(params.companyId, "VISION.md"),
    taskContextRequest,
    safeFetch(
      `${UPSTREAM}/api/company/companies/${encodeURIComponent(params.companyId)}/memory?scope=shared&artifact_type=context_map&latest_only=true`,
      3000,
    ),
  ]);
  const agents = parseAgentRecords(agentsData);
  const me = findPersonaAgent(agents, params.persona);
  const skills = parseSkillRecords(skillsData);
  const mySkillSlugs = me?.adapter_config?.paperclip?.skills ?? [];
  return {
    me,
    mySkills: mySkillSlugs.length > 0 ? skills.filter((skill) => mySkillSlugs.includes(skill.slug)) : [],
    memories: parseMemoryRecords(memoryData),
    contextMaps: parseMemoryRecords(contextMapData),
    teammates: agents
      .filter((agent) => agent !== me && agent.title)
      .map((agent) => `- **${agent.title}** (${agent.role ?? agent.agent_ref ?? "agent"})`),
    visionContent,
    taskContext: parseTaskContext(taskContextData),
  };
}

function appendCompanyIdentity(
  sink: PromptSectionSink,
  material: CompanyPromptMaterial,
  params: { persona: string; now: string; thin: boolean; limits: PromptRenderLimits },
): void {
  if (material.me?.briefing) {
    const briefing = params.thin
      ? material.me.briefing.trim().slice(0, 300)
      : material.me.briefing.trim();
    appendPromptSection(sink, "identity", "Identity", briefing);
  } else {
    const label = material.me?.title ?? params.persona;
    const role = material.me?.role ? ` — ${material.me.role}` : "";
    appendPromptSection(sink, "identity", "Identity", `You are ${label}${role} at this company.`);
  }
  appendPromptSection(sink, "date", "Date", `\nToday is ${params.now}.`);
  if (material.visionContent) {
    const snippet = material.visionContent.length > params.limits.visionMax
      ? `${material.visionContent.slice(0, params.limits.visionMax)}\n…[truncated]`
      : material.visionContent;
    appendPromptSection(sink, "vision", "Company vision", `\n## Company Vision\n${fenceRetrieved("vision", snippet)}`);
  }
}

/** `HSM_AGENT_CHAT_PROMPT_POLICY=lean` selects the condensed operator-chat policy. */
function operatorChatPolicyVariant(): "full" | "lean" {
  return process.env.HSM_AGENT_CHAT_PROMPT_POLICY === "lean" ? "lean" : "full";
}

async function appendHarnessPolicy(
  sink: PromptSectionSink,
  companyId: string,
  audience: PromptAudience,
  thin: boolean,
): Promise<void> {
  if (audience !== "operator_chat") {
    appendPromptSection(
      sink,
      "policy",
      "Harness policy",
      "\nThis run was triggered by automation (API or cron), not live chat. Produce a complete, self-contained skill report.",
    );
    return;
  }
  appendPromptSection(
    sink,
    "policy",
    "Harness policy",
    `\n${renderAudienceModeSection("operator_chat", thin, operatorChatPolicyVariant())}`,
  );
  const policy = await loadActiveRuntimePolicyAddendum(companyId);
  const addendum = policy.addendum?.trim();
  if (!addendum) return;
  const label = policy.source === "db"
    ? `active runtime policy${policy.version ? ` (${policy.version})` : ""}`
    : "Company OS runtime policy";
  appendPromptSection(
    sink,
    "policy",
    "Harness policy",
    `\n## Company OS harness policy (${label})\n${addendum}`,
  );
}

function appendContextMaps(
  sink: PromptSectionSink,
  contextMaps: MemoryRecord[],
  thin: boolean,
): void {
  const mapMax = thin ? 2 : 4;
  const mapChars = thin ? 500 : 1000;
  const mapLines = contextMaps
    .slice(0, mapMax)
    .map((memory) => {
      const body = (memory.summary_l1 ?? memory.content ?? memory.body ?? "").trim().slice(0, mapChars);
      return `### ${memory.title ?? "Context map"}\n${body}`;
    })
    .filter((line) => line.trim().length > 0)
    .join("\n\n");
  if (!mapLines) return;
  appendPromptSection(
    sink,
    "context_map",
    "Context map",
    `\n${renderPeekContextMapPolicy(thin)}\n\n## Context map (orientation cache)\n${fenceRetrieved("context_map", mapLines)}`,
  );
}

function appendSkillExecution(
  sink: PromptSectionSink,
  material: CompanyPromptMaterial,
  params: {
    skillSlug: string | null;
    audience: PromptAudience;
    limits: PromptRenderLimits;
  },
): void {
  if (!params.skillSlug) {
    if (params.audience === "operator_chat") {
      appendPromptSection(
        sink,
        "policy",
        "Harness policy",
        "Be direct, opinionated, and in-character. Refer to yourself by your role. No markdown headers.",
      );
    }
    return;
  }
  const skill = material.mySkills.find((candidate) => candidate.slug === params.skillSlug);
  appendPromptSection(sink, "skill", "Skill execution", "\n## SKILL EXECUTION MODE");
  appendPromptSection(sink, "skill", "Skill execution", `Dispatched skill: **${params.skillSlug}**.`);
  if (skill?.description) appendPromptSection(sink, "skill", "Skill execution", `Skill purpose: ${skill.description}`);
  if (material.taskContext?.combined_system_addon) {
    appendPromptSection(
      sink,
      "skill",
      "Skill execution",
      `\n### Task Context\n${fenceRetrieved("task_context", material.taskContext.combined_system_addon.slice(0, params.limits.contextMax))}`,
    );
  }
  if (material.taskContext?.context_notes.length) {
    const notes = material.taskContext.context_notes
      .slice(-params.limits.noteMax)
      .map((note) => `[${note.actor ?? "?"}] ${(note.text ?? "").slice(0, params.limits.noteChars)}`);
    appendPromptSection(sink, "skill", "Skill execution", `\n### Recent context\n${fenceRetrieved("task_notes", notes.join("\n"))}`);
  }
  appendPromptSection(
    sink,
    "skill",
    "Skill execution",
    "\nExecute this skill now. Return a complete, structured output — as if you just ran the skill and are reporting the result. Be substantive, not conversational.",
  );
}

function appendCompanyKnowledge(
  sink: PromptSectionSink,
  material: CompanyPromptMaterial,
  thin: boolean,
  limits: PromptRenderLimits,
): void {
  if (material.teammates.length > 0) {
    const team = material.teammates.slice(0, limits.teamMax);
    const suffix = thin && material.teammates.length > limits.teamMax
      ? ` (+${material.teammates.length - limits.teamMax} more)`
      : "";
    appendPromptSection(sink, "team", "Team", `\n## Your team\n${team.join("\n")}${suffix}`);
  }
  if (material.mySkills.length > 0) {
    const lines = thin
      ? material.mySkills.map((skill) => `- ${skill.slug}`).join(", ")
      : material.mySkills.map((skill) => `- **${skill.slug}**: ${skill.description ?? ""}`).join("\n");
    appendPromptSection(sink, "skills", "Skill catalog", `${thin ? "\nYour skills: " : "\n## Your skills\n"}${lines}`);
  }
  const promptMemories = excludeConversationArchives(material.memories);
  if (promptMemories.length > 0) {
    const lines = promptMemories
      .slice(0, limits.memoryMax)
      .map((memory) => `- [${memory.kind ?? "note"}] ${memory.title ?? ""}: ${(memory.content ?? "").slice(0, limits.memoryChars)}`)
      .join("\n");
    appendPromptSection(sink, "memory", "Company memory", `\n## Company memory (recent)\n${fenceRetrieved("company_memory", lines)}`);
  }
}

export async function buildSystemPrompt(...args: SystemPromptArgs): Promise<string> {
  return renderStableFirst(await buildSystemPromptParts(...args));
}

/**
 * The system prompt's stable sections and its per-turn sections, separately,
 * for callers that place per-turn context after the conversation history.
 */
export async function buildSystemPromptSplit(
  ...args: SystemPromptArgs
): Promise<{ stable: string; perTurn: string }> {
  return splitStableAndPerTurn(await buildSystemPromptParts(...args));
}

type SystemPromptArgs = Parameters<typeof buildSystemPromptParts>;

async function buildSystemPromptParts(
  persona: string,
  companyId: string | undefined,
  skillSlug: string | null,
  taskId: string,
  audience: PromptAudience = "operator_chat",
  /** When true, caps every section to stay under ~1 K tokens total for free/small models. */
  thin = false,
  /** Optional out-param: receives one accounting row per prompt section pushed. */
  sections?: ContextSectionUsage[],
  qualityContext?: { task: string; harness?: string },
): Promise<PromptPart[]> {
  const now = new Date().toLocaleString("en-US", {
    weekday: "long",
    year: "numeric",
    month: "long",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    timeZoneName: "short",
  });
  const selectedQualityContext = selectPromptQualityContext(qualityContext, thin);
  if (!companyId) return buildUnscopedSystemPrompt({
    persona,
    now,
    audience,
    thin,
    sections,
    quality: selectedQualityContext,
  });

  const material = await loadCompanyPromptMaterial({ companyId, persona, skillSlug, taskId });
  const limits = promptRenderLimits(thin);
  const sink: PromptSectionSink = { parts: [], usage: sections };

  appendCompanyIdentity(sink, material, { persona, now, thin, limits });

  await appendHarnessPolicy(sink, companyId, audience, thin);
  if (audience === "operator_chat" && !thin && process.env.NEXT_PUBLIC_COMPANY_OPENUI !== "0") appendPromptSection(sink, "visuals", "Inline visuals", OPENUI_PROMPT);

  if (selectedQualityContext) {
    appendPromptSection(
      sink,
      "quality_evidence",
      "Relevant quality evidence",
      `\n${selectedQualityContext.rendered}`,
    );
  }

  appendContextMaps(sink, material.contextMaps, thin);

  appendSkillExecution(sink, material, { skillSlug, audience, limits });

  appendCompanyKnowledge(sink, material, thin, limits);

  if (strictSecurityEnabled()) {
    appendPromptSection(
      sink,
      "security",
      "Security guardrails",
      `\n## Security Guardrails\n${strictUntrustedContentInstruction()}`,
    );
  }

  return sink.parts;
}

export async function resolveAgentForPersona(
  companyId: string,
  persona: string,
): Promise<{
  agentRegistryId: string | undefined;
  mySkillSlugs: string[];
  allKnownSlugs: string[];
  agentAdapterConfig: AgentAdapterConfig | null;
}> {
  const [agentsData, skillsData] = await Promise.all([
    safeFetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agents`, 2000),
    safeFetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/skills`, 2000),
  ]);
  const agents = parseAgentRecords(agentsData);
  const me =
    agents.find(
      (a) =>
        a.agent_ref === persona ||
        a.title?.toLowerCase() === persona.toLowerCase() ||
        (a.adapter_config?.paperclip?.agent_dir ?? "").includes(persona),
    ) ?? agents.find((a) => a.title?.toLowerCase().includes(persona.toLowerCase()));

  const skills = parseSkillRecords(skillsData);
  const mySkillSlugs = me?.adapter_config?.paperclip?.skills ?? [];
  const allKnownSlugs = mySkillSlugs.length > 0 ? mySkillSlugs : skills.map((s) => s.slug);
  return {
    agentRegistryId: me?.id,
    mySkillSlugs,
    allKnownSlugs,
    agentAdapterConfig: (() => {
      const source = me?.adapter_config?.paperclip;
      if (!source) return null;
      const paperclip: JsonObject = {};
      if (source.skills) paperclip.skills = source.skills;
      if (source.agent_dir) paperclip.agent_dir = source.agent_dir;
      return { paperclip };
    })(),
  };
}

export type WorkerDispatchResult =
  | {
      ok: true;
      runId: string | null;
      status: "running" | "waiting" | "success" | "error";
      executionMode: ExecutionMode;
      workerEvidence: boolean;
      executionVerified: boolean;
      summary: string | null;
      finalized: boolean;
    }
  | {
      ok: false;
      error: string;
      httpStatus: number;
      runId?: string | null;
      executionMode?: ExecutionMode;
      workerEvidence?: boolean;
      executionVerified?: boolean;
      telemetryTimeout?: boolean;
      evidencePending?: boolean;
      highValueEvidencePending?: boolean;
    };

type AgentRunSnapshot = {
  status?: string;
  summary?: string | null;
  meta?: RuntimeMetadata;
};

type TaskRunSnapshot = {
  status?: string;
  tool_calls?: number;
  log_tail?: string;
};

type TaskSnapshot = {
  id: string;
  run?: TaskRunSnapshot | null;
};

function parseAgentRunSnapshot(value: JsonValue | RuntimeMetadata | null | undefined): AgentRunSnapshot | null {
  const obj = toObject(value);
  if (!obj) return null;
  return {
    status: isStringValue(obj.status) ? obj.status : undefined,
    summary: obj.summary === null ? null : isStringValue(obj.summary) ? obj.summary : undefined,
    meta: toObject(obj.meta) ?? undefined,
  };
}

function parseTaskRunSnapshot(value: JsonValue | null | undefined): TaskRunSnapshot | null {
  const obj = toObject(value);
  if (!obj) return null;
  return {
    status: isStringValue(obj.status) ? obj.status : undefined,
    tool_calls: isNumberValue(obj.tool_calls) ? obj.tool_calls : undefined,
    log_tail: isStringValue(obj.log_tail) ? obj.log_tail : undefined,
  };
}

function parseTaskSnapshots(value: JsonValue | null): TaskSnapshot[] {
  const rawTasks = toObject(value)?.tasks;
  if (!Array.isArray(rawTasks)) return [];
  return rawTasks.flatMap((raw) => {
    const task = toObject(raw);
    const id = isStringValue(task?.id) ? task.id : "";
    return id ? [{ id, run: parseTaskRunSnapshot(task?.run) }] : [];
  });
}

function toObject<T>(v: T): JsonObject | null {
  return isRecordValue(v) ? v : null;
}

function asStringArray(v: JsonValue | undefined): string[] {
  if (!Array.isArray(v)) return [];
  return v.filter((x): x is string => isStringValue(x)).map((x) => x.trim()).filter(Boolean);
}

export function deriveToolExecutionPolicy<T extends object>(
  adapterConfig: T | null | undefined,
): ToolExecutionPolicySnapshot {
  const cfg = toObject(adapterConfig) ?? {};
  const paperclip = isRecordValue(cfg.paperclip) ? cfg.paperclip : null;
  const toolPolicy =
    (isRecordValue(cfg.tool_policy) ? cfg.tool_policy : null) ??
    (isRecordValue(cfg.policy) ? cfg.policy : null) ??
    {};
  const network = toObject(toolPolicy.network_boundary) ?? {};
  const exfil = toObject(toolPolicy.exfiltration) ?? {};

  const allowedTools = [
    ...asStringArray(toolPolicy.allowed_tools),
    ...asStringArray(paperclip?.allowed_tools),
  ];
  const sandboxRaw = String(toolPolicy.sandbox_mode ?? "workspace_write").toLowerCase();
  const sandbox_mode: ToolExecutionPolicySnapshot["sandbox_mode"] =
    sandboxRaw === "observe"
      ? "observe"
      : sandboxRaw === "capability_wasm"
        ? "capability_wasm"
        : "workspace_write";

  const blockNetRaw = network.block_network_for_bash;
  const block_network_for_bash =
    isBooleanValue(blockNetRaw)
      ? blockNetRaw
      : String(toolPolicy.network_mode ?? "").toLowerCase() === "deny";

  const out: ToolExecutionPolicySnapshot = {
    sandbox_mode,
    allowed_tools: Array.from(new Set(allowedTools)),
    network_boundary: {
      allowed_hosts: asStringArray(network.allowed_hosts),
      block_network_for_bash,
    },
    exfiltration: {
      enabled: exfil.enabled !== false,
      max_output_chars:
        isNumberValue(exfil.max_output_chars) && Number.isFinite(exfil.max_output_chars)
          ? Math.max(256, Math.floor(exfil.max_output_chars))
          : 10_000,
    },
  };
  if (!strictSecurityEnabled()) return out;
  return {
    sandbox_mode: "workspace_write",
    allowed_tools: strictAllowedTools(),
    network_boundary: {
      allowed_hosts: strictAllowedHosts(),
      block_network_for_bash: true,
    },
    exfiltration: {
      enabled: true,
      max_output_chars: Math.min(out.exfiltration.max_output_chars, 4000),
    },
  };
}

export async function buildCompactedContextBundle(params: {
  companyId: string;
  taskId: string;
  agentRegistryId?: string;
  includeOperatorThreadDigest?: boolean;
  budgetBytes?: number;
  /** Optional out-param: receives one accounting row for the assembled bundle text. */
  usageSections?: ContextSectionUsage[];
}): Promise<CompactedContextBundle> {
  const {
    companyId,
    taskId,
    agentRegistryId,
    includeOperatorThreadDigest = true,
    budgetBytes = 5200,
    usageSections,
  } = params;
  const [taskCtxData, threadData, memoryData] = await Promise.all([
    safeFetch(`${UPSTREAM}/api/company/tasks/${encodeURIComponent(taskId)}/llm-context`, 5000),
    includeOperatorThreadDigest && agentRegistryId
      ? safeFetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agents/${encodeURIComponent(agentRegistryId)}/operator-thread`, 5000)
      : Promise.resolve(null),
    safeFetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/memory`, 5000),
  ]);

  const threadObject = toObject(threadData);
  const compactDigest = isStringValue(threadObject?.compact_digest)
    ? threadObject.compact_digest.trim()
    : "";
  const llmAddon = parseTaskContext(taskCtxData)?.combined_system_addon?.trim() ?? "";
  const memoryLines = parseMemoryRecords(memoryData)
    .slice(0, 6)
    .map((m) => `- [${m.kind ?? "note"}] ${m.title ?? ""}: ${(m.content ?? "").slice(0, 180)}`)
    .filter((s) => s.trim().length > 0)
    .join("\n");

  const sections: Array<{ name: string; text: string; tier: 0 | 1 | 2; cap: number }> = [];
  if (compactDigest) sections.push({ name: "operator_thread", text: compactDigest, tier: 0, cap: Math.floor(budgetBytes * 0.38) });
  if (llmAddon) sections.push({ name: "task_llm_context", text: llmAddon, tier: 1, cap: Math.floor(budgetBytes * 0.44) });
  if (memoryLines) sections.push({ name: "company_memory_recent", text: memoryLines, tier: 2, cap: Math.floor(budgetBytes * 0.18) });

  let used = 0;
  const out: string[] = [];
  const stats: Array<{ name: string; bytes: number; tier: 0 | 1 | 2 }> = [];
  for (const s of sections) {
    const header = `## ${s.name}\n`;
    const room = Math.max(0, Math.min(s.cap, budgetBytes - used - header.length - 2));
    if (room <= 0) break;
    const text = s.text.slice(0, room);
    const block = `${header}${text}\n`;
    out.push(block);
    used += block.length;
    stats.push({ name: s.name, bytes: block.length, tier: s.tier });
  }
  const compactText = out.join("\n");
  usageSections?.push(contextSectionUsage("bundle", "Context bundle", compactText));
  return {
    compactText,
    bytes: used,
    sections: stats,
  };
}

export async function upsertThreadSessionState(params: {
  companyId: string;
  persona: string;
  taskId: string;
  runId?: string | null;
  state: RuntimeMetadata;
}): Promise<void> {
  const { companyId, persona, taskId, runId, state } = params;
  const sessionKey = `${persona}:${taskId}`.toLowerCase();
  await fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/thread-sessions`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      session_key: sessionKey,
      title: `${persona} · ${taskId.slice(0, 8)}`,
      participants: ["operator", persona],
      state: { ...state, run_id: runId ?? null, updated_at: new Date().toISOString() },
      is_active: true,
      created_by: "operator_chat",
    }),
  }).catch((error) => logBestEffortFailure("thread session upsert", error));
  await fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/thread-sessions/${encodeURIComponent(sessionKey)}/join`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ participant: persona }),
  }).catch((error) => logBestEffortFailure("thread session join", error));
}

async function patchRunMetaExecutionMode(
  companyId: string,
  runId: string,
  meta: RuntimeMetadata | undefined,
  executionMode: ExecutionMode,
  executionVerified?: boolean,
): Promise<void> {
  const exec = { ...backendPhaseFromMode(executionMode), mode: executionMode };
  const metaPayload = {
    ...meta,
    ...formatRunExecutionMeta(exec),
  };
  if (isBooleanValue(executionVerified)) {
    Object.assign(metaPayload, { execution_verified: executionVerified });
  }
  await fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}`, {
    method: "PATCH",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      meta: {
        ...metaPayload,
      },
    }),
  });
}

async function checkoutTaskForWorker(
  taskId: string,
  persona: string,
  signal?: AbortSignal,
): Promise<{ ok: boolean; error?: string; status: number }> {
  const checkoutRes = await fetch(`${UPSTREAM}/api/company/tasks/${encodeURIComponent(taskId)}/checkout`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ agent_ref: persona, ttl_sec: 3600 }),
    signal,
  });
  const checkoutJ = await readResponseObject(checkoutRes);
  if (!checkoutRes.ok) {
    return {
      ok: false,
      error: isStringValue(checkoutJ.error) ? checkoutJ.error : checkoutRes.statusText,
      status: checkoutRes.status,
    };
  }
  return { ok: true, status: checkoutRes.status };
}

async function createFallbackDispatchTask(params: {
  companyId: string;
  persona: string;
  skillSlug: string;
  sourceTaskId: string;
  runSummary?: string;
  signal?: AbortSignal;
}): Promise<string | null> {
  const { companyId, persona, skillSlug, sourceTaskId, runSummary } = params;
  const title = `${persona} worker turn (${skillSlug})`;
  const specification = [
    `Auto-created fallback task because checkout failed on source task ${sourceTaskId}.`,
    runSummary ? `Original summary: ${runSummary}` : "",
  ]
    .filter(Boolean)
    .join("\n");
  const res = await fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/tasks`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      title,
      specification,
      owner_persona: persona,
      priority: 0,
    }),
    signal: params.signal,
  });
  if (!res.ok) return null;
  const j = await readResponseObject(res);
  const task = toObject(j.task);
  return isStringValue(task?.id) ? task.id : null;
}

function normalizeTaskWorkspacePaths(raw: JsonValue | undefined): string[] {
  if (!raw) return [];
  if (!Array.isArray(raw)) return [];
  return raw
    .filter((x): x is string => isStringValue(x) && x.trim().length > 0)
    .map((x) => x.trim());
}

export async function ensureTaskWorkspaceFromCompanyDefaults(params: {
  companyId: string;
  taskId: string;
}): Promise<{ patched: boolean; root?: string }> {
  const tasksJson = toObject(
    await safeFetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(params.companyId)}/tasks`, 8000),
  );
  const task = (Array.isArray(tasksJson?.tasks) ? tasksJson.tasks : [])
    .map((value) => toObject(value))
    .find((value) => isStringValue(value?.id) && value.id === params.taskId);
  if (!task) return { patched: false };
  const paths = normalizeTaskWorkspacePaths(task.workspace_attachment_paths);
  if (paths.length > 0) return { patched: false };
  const companyJson = toObject(
    await safeFetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(params.companyId)}`, 5000),
  );
  const company = toObject(companyJson?.company);
  let root =
    (isStringValue(company?.default_workspace_root) ? company.default_workspace_root.trim() : "") ||
    (isStringValue(company?.hsmii_home) ? company.hsmii_home.trim() : "");
  if (!root) return { patched: false };
  try {
    const res = await fetch(`${UPSTREAM}/api/company/tasks/${encodeURIComponent(params.taskId)}/context`, {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ workspace_attachment_paths: [root] }),
    });
    return { patched: res.ok, root };
  } catch {
    return { patched: false };
  }
}

function pickWorkerFinalizeSummary(input: {
  runSummaryInitial?: string;
  storedSummary: string;
  logTail: string;
  taskRunStatus: string;
  taskToolCalls: number;
}): string {
  const capSummary = (text: string): string => {
    const maxCharsRaw = Number(process.env.HSM_AGENT_CHAT_SUMMARY_MAX_CHARS ?? "200000");
    const maxChars = Number.isFinite(maxCharsRaw) ? maxCharsRaw : 200000;
    if (maxChars <= 0) return text;
    if (text.length <= maxChars) return text;
    return text.slice(-maxChars);
  };
  const runSummaryInitial = (input.runSummaryInitial ?? "").trim();
  const trimmedStored = input.storedSummary.trim();
  const trimmedLog = input.logTail.trim();
  const looksLikeInitialDispatchSummary =
    trimmedStored.length > 0 &&
    (runSummaryInitial.length > 0
      ? trimmedStored === runSummaryInitial ||
        trimmedStored.startsWith("Operator turn via agent loop") ||
        trimmedStored.startsWith("Skill dispatched to worker")
      : trimmedStored.startsWith("Operator turn via agent loop") ||
        trimmedStored.startsWith("Skill dispatched to worker"));
  if (trimmedLog.length > 0 && (looksLikeInitialDispatchSummary || !trimmedStored)) {
    return capSummary(trimmedLog);
  }
  if (trimmedStored.length > 0 && !looksLikeInitialDispatchSummary) {
    return capSummary(trimmedStored);
  }
  if (trimmedLog.length > 0) {
    return capSummary(trimmedLog);
  }
  return `Task runtime ${input.taskRunStatus} (${input.taskToolCalls} tool calls)`;
}

const HIGH_VALUE_WORKER_TOOLS = new Set([
  "bash",
  "read",
  "read_file",
  "grep",
  "edit",
  "write",
  "find",
  "search_files",
  "list_directory",
  // Claude Code / claude-harness (MCP): real work is often one `execute` that runs TS calling
  // `tools.call("list_directory", …)` — same registry as the Rust worker; count it as evidence.
  "execute",
  "resume",
  "webfetch",
  "multiedit",
  "notebookedit",
  // Company Hermes tools (operator-chat / task-intel turns) — must count for execution_verified.
  "company_list_tasks",
  "company_get_task",
  "company_create_task",
  "company_update_task",
  "company_task_requires_human",
  "company_tool_discover",
  "company_memory_search",
  "company_persona_sidecar_status",
  "company_retrieval_program_run",
  "finalize_response",
  "glob_file_search",
  "skill_md_read",
  "skills_list",
]);

function extractHighValueToolSignalsFromSummary(summary: string): Set<string> {
  const out = new Set<string>();
  const s = summary.toLowerCase();
  // Native Hermes receipts use `Hermes: N tool calls (...)`, while older
  // worker lanes use `agentic tool loop: N tool calls (...)`. Both are
  // authoritative evidence summaries and must count for the worker gate.
  const loopMatches = [
    ...s.matchAll(/(?:agentic tool loop|hermes):\s*\d+\s*tool calls?\s*\(([^)]+)\)/gi),
    ...s.matchAll(/\btool calls?\s*\(([^)]+)\)/gi),
  ];
  for (const match of loopMatches) {
    for (const raw of (match[1] ?? "").split(",")) {
      const t = raw.trim().toLowerCase();
      if (HIGH_VALUE_WORKER_TOOLS.has(t)) out.add(t);
    }
  }
  const toolLabelRegex = /\btool(?:s)?:\s*([a-z0-9_,\-\s]+)/gi;
  for (const m of s.matchAll(toolLabelRegex)) {
    const group = m[1] ?? "";
    for (const raw of group.split(",")) {
      const t = raw.trim().toLowerCase();
      if (HIGH_VALUE_WORKER_TOOLS.has(t)) out.add(t);
    }
  }
  return out;
}

function extractHighValueToolSignalsFromRunMeta(meta: RuntimeMetadata | null | undefined): Set<string> {
  const out = new Set<string>();
  const metaObject = toObject(meta);
  if (!metaObject) return out;
  const artifacts = isRecordValue(metaObject.run_artifacts) ? metaObject.run_artifacts : null;
  const touched = Array.isArray(artifacts?.touched_files) ? artifacts?.touched_files : [];
  for (const row of touched) {
    const rec = toObject(row);
    const tools = Array.isArray(rec?.tools) ? rec?.tools : [];
    for (const tool of tools) {
      if (!isStringValue(tool)) continue;
      const t = tool.trim().toLowerCase();
      if (HIGH_VALUE_WORKER_TOOLS.has(t)) out.add(t);
    }
  }
  return out;
}

function outputMentionsFileReference(text: string): boolean {
  return /(?:^|\s)(?:[\w.-]+\/)+[\w./-]+\.[a-z0-9]{1,8}(?::\d+)?/i.test(text);
}

function outputMentionsEvidenceArtifact(text: string): boolean {
  return /\b(retrieval_evidence|company_retrieval_program_run|artifact:briefing|evidence artifact)\b/i.test(text);
}

async function countRecentCheapGradedSuccesses(params: {
  companyId: string;
  runId: string;
  workMode: string;
}): Promise<number> {
  try {
    const res = await fetch(
      `${UPSTREAM}/api/company/companies/${encodeURIComponent(params.companyId)}/agent-runs?limit=50`,
    );
    if (!res.ok) return 0;
    const json = await readResponseObject(res);
    let count = 0;
    const runs = Array.isArray(json.runs) ? json.runs : [];
    for (const rawRun of runs) {
      const run = parseAgentRunSnapshot(rawRun);
      if (!run) continue;
      const runObject = toObject(rawRun);
      if (runObject?.id === params.runId) continue;
      if (run.status !== "success") continue;
      const meta = run.meta ?? {};
      const grade = isRecordValue(meta.artifact_grade) ? meta.artifact_grade : null;
      const plan = isRecordValue(meta.turn_plan) ? meta.turn_plan : null;
      if (grade?.passed === true && (grade.mode === params.workMode || plan?.work_mode === params.workMode)) {
        count += 1;
      }
    }
    return count;
  } catch {
    return 0;
  }
}

async function buildArtifactGradeMeta(params: {
  companyId: string;
  runId: string;
  turnPlan: TurnPlanV1;
  summary: string;
  status: string;
  sawHighValueToolEvidence: boolean;
  evidenceItemCount: number;
  runMeta?: RuntimeMetadata | null;
}): Promise<{ artifact_grade: RuntimeMetadata; promotion_gate: RuntimeMetadata }> {
  const workMode = params.turnPlan.work_mode;
  const summary = params.summary ?? "";
  const cheapGradeHint = toObject(params.runMeta)?.cheap_grade_hint;
  const cheapGradeHintObject = toObject(cheapGradeHint);
  const artifactGrade = gradeArtifactOutput({
    mode: workMode,
    outputText: summary,
    status: params.status,
    evidenceItemCount: params.evidenceItemCount,
    evidenceArtifactSeen:
      outputMentionsEvidenceArtifact(summary) ||
      cheapGradeHintObject?.evidence_artifact === true,
    fileReferencesSeen:
      outputMentionsFileReference(summary) ||
      extractHighValueToolSignalsFromRunMeta(params.runMeta ?? null).size > 0 ||
      params.sawHighValueToolEvidence,
  });
  const priorSuccesses = await countRecentCheapGradedSuccesses({
    companyId: params.companyId,
    runId: params.runId,
    workMode,
  });
  const observedSuccesses =
    priorSuccesses + (params.status === "success" && artifactGrade.passed === true ? 1 : 0);
  return {
    artifact_grade: {
      ...artifactGrade,
      graded_at: new Date().toISOString(),
      grader: "cheap_work_mode_v1",
    },
    promotion_gate: repeatedSuccessPromotionGate({
      mode: workMode,
      successCount: observedSuccesses,
      cheapGradePass: artifactGrade.passed === true,
    }),
  };
}

function detectWorkerExecutionFailureReason(summary: string): string | null {
  const s = summary.toLowerCase();
  if (s.includes("llm unavailable for agentic execution")) return "Worker LLM unavailable for agentic execution.";
  if (s.includes("worker llm error")) return "Worker LLM error during execution.";
  if (s.includes("ollama returned status 404")) return "Ollama model/provider not available (404).";
  if (s.includes("no llm providers configured")) return "No LLM provider configured for worker runtime.";
  if (s.includes("no tool calls were executed")) return "Worker exited without executing any real tool calls.";
  if (s.includes("typeerror: tools.") || s.includes("referenceerror: tools."))
    return "Worker tool program failed before producing a valid final artifact.";
  if (s.includes("company_id required") || s.includes("hsm_company_id"))
    return "Company OS tool failed: missing company_id (worker should inject from task context — restart hsm_console after upgrade).";
  if (s.includes("no successful non-dispatch tool completions observed")) return "Worker ran tools but none completed successfully.";
  if (s.includes("ended without a final answer (max turns reached)")) return "Worker exhausted tool loop without producing a final answer.";
  return null;
}

/** Planning/analysis cues that reasoning models leak before the real answer. */
const REASONING_PREAMBLE_CUES = [
  "we need to",
  "we should",
  "we have",
  "we can",
  "we see",
  "let's",
  "let us",
  "let me",
  "i need to",
  "i should",
  "i'll",
  "i will",
  "first,",
  "okay,",
  "ok,",
  "so,",
  "now,",
  "the user",
  "it might",
  "it looks like",
  "it seems",
  "actually",
  "however,",
  "probably",
  "maybe ",
  "analysis:",
  "reasoning:",
  "thinking:",
  "plan:",
];

/**
 * Drop leading chain-of-thought lines until a line that does not start with a
 * planning cue. Conservative — never returns empty (falls back to the input).
 */
function stripLeadingReasoningLines(text: string): string {
  const t = text.trim();
  if (!t) return t;
  const lines = t.split("\n");
  let start = 0;
  while (start < lines.length) {
    const l = lines[start].trim().toLowerCase();
    if (!l) {
      start += 1;
      continue;
    }
    if (REASONING_PREAMBLE_CUES.some((c) => l.startsWith(c))) {
      start += 1;
      continue;
    }
    break;
  }
  const kept = lines.slice(start).join("\n").trim();
  return kept || t;
}

function stripWorkerReplyEnvelope(text: string): string {
  const lower = text.toLowerCase();
  const replyIdx = lower.lastIndexOf("worker reply:");
  const successIdx = lower.lastIndexOf("worker success:");
  const startIdx = Math.max(replyIdx, successIdx);
  if (startIdx >= 0) {
    const marker = lower.startsWith("worker reply:", startIdx) ? "worker reply:" : "worker success:";
    return text.slice(startIdx + marker.length).trim();
  }
  return text;
}

function stripWorkerDoneMarker(text: string): string {
  const doneIdx = text.toLowerCase().lastIndexOf("done:");
  if (doneIdx < 0) return text;
  const after = text
    .slice(doneIdx + "done:".length)
    .replace(/^['",\s]+/, "")
    .trim();
  return after || text;
}

function trimLeakedWorkerReasoning(text: string): string | null {
  const stripped = stripLeadingReasoningLines(text);
  if (!/^(we need to|i need to|need to|probably|unclear|hard to guess|maybe\b|might be\b)/i.test(stripped)) {
    return stripped;
  }
  const anchors = [
    /\bHere(?:'s| is)\b/i,
    /\bIt looks like\b/i,
    /\bIn\s+`?Cargo\.toml`?\b/i,
    /\bThe\s+(?:package|project|repository)\b/i,
  ];
  let best = -1;
  for (const pattern of anchors) {
    const index = pattern.exec(stripped)?.index ?? -1;
    if (index > 0 && (best < 0 || index < best)) best = index;
  }
  return best > 0 ? stripped.slice(best).trim() : null;
}

function isWorkerMirrorPlaceholder(text: string): boolean {
  const lower = text.toLowerCase();
  return lower.startsWith("routed this turn through the worker agent loop")
    || lower.startsWith("routed to worker — no conversational")
    || lower.startsWith("routed to worker (quick read/edit")
    || lower.includes("agentic tool loop ended without a final answer")
    || lower.includes("worker tool execution required but no tool calls were executed")
    || lower.startsWith("worker error:");
}

export function sanitizeWorkerMirrorText(summary: string): string | null {
  let text = stripWorkerReplyEnvelope(summary.replace(/\r\n/g, "\n").trim());
  text = text.replace(/\n{2,}---\n\*agentic tool loop:[\s\S]*$/i, "").trim();
  text = text
    .split("\n")
    .filter((line) => !/^\s*worker (start|error|success|reply):/i.test(line))
    .join("\n")
    .trim();
  text = stripWorkerDoneMarker(text);
  const operatorFacingText = trimLeakedWorkerReasoning(text);
  if (!operatorFacingText || isWorkerMirrorPlaceholder(operatorFacingText)) return null;
  return operatorFacingText.slice(0, 12000);
}

type WorkerDispatchParams = {
  companyId: string;
  taskId: string;
  persona: string;
  skillSlug: string;
  externalSystem?: string;
  externalRunId?: string;
  persistAgentNote?: boolean;
  waitForTelemetryMs?: number;
  requireWorkerEvidence?: boolean;
  terminalOnTelemetryTimeout?: boolean;
  forceWorkerDispatch?: boolean;
  runSummary?: string;
  extraMeta?: RuntimeMetadata;
  dispatchNoteText?: string;
  powerMode?: PowerModeState | null;
  cookieHeader?: string | null;
  hostModelBinding?: HostModelBinding;
  signal?: AbortSignal;
};

type ResolvedWorkerDispatchParams = {
  companyId: string;
  taskId: string;
  persona: string;
  skillSlug: string;
  externalSystem: string;
  externalRunId?: string;
  persistAgentNote: boolean;
  waitForTelemetryMs: number;
  requireWorkerEvidence: boolean;
  terminalOnTelemetryTimeout: boolean;
  forceWorkerDispatch: boolean;
  runSummary?: string;
  extraMeta?: RuntimeMetadata;
  dispatchNoteText?: string;
  powerMode?: PowerModeState | null;
  cookieHeader?: string | null;
  hostModelBinding?: HostModelBinding;
  signal?: AbortSignal;
};

function resolveWorkerDispatchParams(params: WorkerDispatchParams): ResolvedWorkerDispatchParams {
  return {
    ...params,
    externalSystem: params.externalSystem ?? "skill-run-api",
    persistAgentNote: params.persistAgentNote ?? true,
    waitForTelemetryMs: params.waitForTelemetryMs ?? 15_000,
    requireWorkerEvidence: params.requireWorkerEvidence ?? false,
    terminalOnTelemetryTimeout: params.terminalOnTelemetryTimeout ?? false,
    forceWorkerDispatch: params.forceWorkerDispatch ?? false,
  };
}

type WorkerCheckoutResolution =
  | { ok: true; activeTaskId: string; fallbackUsed: boolean }
  | { ok: false; error: string; status: number };

async function resolveWorkerCheckout(params: {
  companyId: string;
  taskId: string;
  persona: string;
  skillSlug: string;
  externalSystem: string;
  runSummary?: string;
  signal?: AbortSignal;
}): Promise<WorkerCheckoutResolution> {
  let activeTaskId = params.taskId;
  let checkout = await checkoutTaskForWorker(activeTaskId, params.persona, params.signal);
  let fallbackUsed = false;
  const canFallback = params.externalSystem === "worker-dispatch-chat"
    || params.externalSystem === "worker-dispatch";
  const checkoutError = String(checkout.error ?? "").toLowerCase();
  const shouldRetry = checkoutError.includes("task not found")
    || checkoutError.includes("already checked out")
    || checkoutError.includes("checkout failed");
  if (!checkout.ok && canFallback && shouldRetry) {
    const fallbackTaskId = await createFallbackDispatchTask({
      companyId: params.companyId,
      persona: params.persona,
      skillSlug: params.skillSlug,
      sourceTaskId: params.taskId,
      runSummary: params.runSummary,
      signal: params.signal,
    });
    if (fallbackTaskId) {
      activeTaskId = fallbackTaskId;
      checkout = await checkoutTaskForWorker(activeTaskId, params.persona, params.signal);
      fallbackUsed = true;
    }
  }
  return checkout.ok
    ? { ok: true, activeTaskId, fallbackUsed }
    : { ok: false, error: checkout.error ?? "checkout failed", status: checkout.status || 502 };
}

async function patchInitialWorkerRunMetadata(params: {
  companyId: string;
  runId: string;
  skillSlug: string;
  externalSystem: string;
  activeTaskId: string;
  sourceTaskId: string;
  fallbackUsed: boolean;
  extraMeta: RuntimeMetadata | null;
  hostModelBinding?: HostModelBinding;
}): Promise<void> {
  if (!params.extraMeta || Object.keys(params.extraMeta).length === 0) return;
  const meta: RuntimeMetadata = {
    skill: params.skillSlug,
    triggered_by: params.externalSystem,
    execution_mode: "pending",
    checkout_fallback_task: params.fallbackUsed ? params.activeTaskId : null,
    checkout_source_task: params.fallbackUsed ? params.sourceTaskId : null,
    ...params.extraMeta,
  };
  const binding = params.hostModelBinding;
  if (binding) {
    meta.host_model_binding = binding;
    meta.provider = binding.provider;
    meta.requested_model = binding.requested_model ?? null;
    meta.effective_model = binding.effective_model;
    meta.model = binding.effective_model;
    meta.model_source = binding.source;
    meta.fallback_reason = binding.fallback_reason ?? null;
  }
  await fetch(
    `${UPSTREAM}/api/company/companies/${encodeURIComponent(params.companyId)}/agent-runs/${encodeURIComponent(params.runId)}`,
    {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ meta }),
    },
  ).catch((error) => logBestEffortFailure("initial agent-run metadata patch", error));
}

async function attachRecursiveWorkerScaffold(params: {
  companyId: string;
  runId: string;
  persona: string;
  skillSlug: string;
  activeTaskId: string;
  userPrompt: string;
}): Promise<void> {
  const scaffold = await ensureRecursiveDocsForRun({
    companyId: params.companyId,
    runId: params.runId,
    persona: params.persona,
    skillSlug: params.skillSlug,
    taskId: params.activeTaskId,
    userPrompt: params.userPrompt,
  });
  if (!scaffold) return;
  let currentMeta: RuntimeMetadata = {};
  try {
    const response = await fetch(
      `${UPSTREAM}/api/company/companies/${encodeURIComponent(params.companyId)}/agent-runs/${encodeURIComponent(params.runId)}`,
    );
    const payload = await readResponseObject(response);
    const run = toObject(payload.run);
    currentMeta = isRecordValue(run?.meta) ? run.meta : {};
  } catch {
    currentMeta = {};
  }
  await fetch(
    `${UPSTREAM}/api/company/companies/${encodeURIComponent(params.companyId)}/agent-runs/${encodeURIComponent(params.runId)}`,
    {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        meta: {
          ...currentMeta,
          recursive_run_path: scaffold.recursiveRunPath,
          recursive_requirements_path: scaffold.recursiveReqPath,
        },
      }),
    },
  ).catch((error) => logBestEffortFailure("recursive scaffold metadata patch", error));
}

async function emitWorkerDispatchSignals(params: {
  companyId: string;
  activeTaskId: string;
  persona: string;
  skillSlug: string;
  externalSystem: string;
  persistAgentNote: boolean;
  fallbackUsed: boolean;
  dispatchNoteText?: string;
}): Promise<void> {
  const shouldPersist = params.persistAgentNote
    && params.externalSystem !== "worker-dispatch-chat"
    && params.externalSystem !== "worker-dispatch";
  if (shouldPersist) {
    const text = params.dispatchNoteText
      ?? `Dispatched skill \`${params.skillSlug}\` to worker runtime.${params.fallbackUsed ? ` (fallback task ${params.activeTaskId})` : ""}`;
    await postTaskActionNote(params.activeTaskId, text, "system", "dispatch stigmergic note");
  }
  await fetch(
    `${UPSTREAM}/api/company/companies/${encodeURIComponent(params.companyId)}/tasks/${encodeURIComponent(params.activeTaskId)}/spawn-subagents`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ actor: params.persona, reason: "operator-chat-dispatch" }),
    },
  ).catch((error) => logBestEffortFailure("spawn subagents hint", error));
}

type WorkerPreparedPrompt = {
  operatorMessage: string;
  prompt: string;
  intelPrefix: string;
};

function workerOperatorMessage(
  extraMeta: RuntimeMetadata | null,
  runSummary: string | undefined,
  skillSlug: string,
  taskId: string,
): string {
  if (isStringValue(extraMeta?.operator_message) && extraMeta.operator_message.trim()) {
    return extraMeta.operator_message.trim();
  }
  return runSummary?.trim() || `Run skill ${skillSlug} for task ${taskId}`;
}

function baseWorkerExecutionPrompt(
  operatorMessage: string,
  skillSlug: string,
  externalSystem: string,
): string {
  if (skillSlug === "validate-delivery") {
    return [
      "Execute the Validate-Delivery Execution Protocol from your skill contract immediately.",
      "Do NOT ask questions or wait for confirmation. Run all three steps now:",
      "",
      "Step 1 (orient): run `git log --oneline -10`, `git status --short`, list_directory on `.`",
      "Step 2 (evidence): check build artifacts first — `ls -la target/debug/hsm_console 2>/dev/null` or `ls -la .next/`.",
      "  If artifacts are stale or missing, run `timeout 25 cargo check --message-format short 2>&1 | tail -20`",
      "  (or `timeout 25 npm run build 2>&1 | tail -20` for Node/TS).",
      "Step 3 (verdict): end your response with exactly one of:",
      "  PASS — <reason>",
      "  FAIL — <specific failure>",
      "  BLOCKED — <what is missing>",
      "",
      `Original request: ${operatorMessage}`,
    ].join("\n");
  }
  const isDispatchChat = externalSystem === "worker-dispatch-chat" || externalSystem === "worker-dispatch";
  const primeWorkspace = isDispatchChat
    && (looksLikeImplicitWorkspacePointer(operatorMessage) || looksLikeCodingToolIntent(operatorMessage));
  if (!primeWorkspace) return operatorMessage;
  return [
    operatorMessage,
    "",
    "Tool-first execution:",
    "- Inspect the attached workspace with real tools before answering.",
    "- For file/location requests, prefer glob/list_directory first, then read/grep as needed.",
    "- Return concrete file paths and a short evidence-based summary; do not answer from assumptions.",
  ].join("\n");
}

async function recordWorkerQualityContext(
  companyId: string,
  runId: string,
  quality: SelectedQualityContext,
): Promise<void> {
  await fetch(
    `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}`,
    {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        meta: {
          quality_context: {
            schema: quality.schema,
            pack_version: quality.packVersion,
            read_only: true,
            harness: quality.harness,
            candidate_ids: quality.candidateIds,
            consolidation_groups: quality.consolidationGroups,
          },
        },
      }),
    },
  ).catch((error) => logBestEffortFailure("quality context receipt", error));
}

async function prepareWorkerPrompt(params: {
  companyId: string;
  runId: string;
  activeTaskId: string;
  skillSlug: string;
  externalSystem: string;
  runSummary?: string;
  extraMeta: RuntimeMetadata | null;
  hostModelBinding?: HostModelBinding;
}): Promise<WorkerPreparedPrompt> {
  const operatorMessage = workerOperatorMessage(
    params.extraMeta,
    params.runSummary,
    params.skillSlug,
    params.activeTaskId,
  );
  const executePrompt = baseWorkerExecutionPrompt(
    operatorMessage,
    params.skillSlug,
    params.externalSystem,
  );
  const policy = await loadActiveRuntimePolicyAddendum(params.companyId);
  const addendum = policy.addendum?.trim();
  const policyLabel = policy.source === "db"
    ? `active runtime policy${policy.version ? ` (${policy.version})` : ""}`
    : policy.source === "file"
      ? "file harness policy (fallback)"
      : "Company OS runtime policy";
  const quality = selectCompanyOsQualityContextForPrompt({
    task: executePrompt,
    harness: params.hostModelBinding?.provider ?? "company-os-worker",
  });
  if (quality) await recordWorkerQualityContext(params.companyId, params.runId, quality);
  const governedPrompt = [
    executePrompt,
    quality?.rendered ?? "",
    addendum ? `## Harness policy (${policyLabel})\n${addendum}` : "",
  ].filter(Boolean).join("\n\n");
  const notebook = isStringValue(params.extraMeta?.notebook_context)
    ? params.extraMeta.notebook_context.trim()
    : "";
  const referenceAtlas = isStringValue(params.extraMeta?.reference_atlas_context)
    ? params.extraMeta.reference_atlas_context.trim()
    : "";
  const contextBlocks = [notebook, referenceAtlas].filter(Boolean);
  return {
    operatorMessage,
    prompt: contextBlocks.length > 0
      ? `${contextBlocks.join("\n\n---\n\n")}\n\n---\n\n${governedPrompt}`
      : governedPrompt,
    intelPrefix: "",
  };
}

type CanonicalWorkerExecution = Awaited<ReturnType<typeof runCanonicalWorker>>;

type CanonicalHarnessHandling = {
  turnPlan: TurnPlanV1;
  result: WorkerDispatchResult | null;
};

async function rejectCanonicalHarnessEvidence(params: {
  companyId: string;
  runId: string;
  turnPlan: TurnPlanV1;
  sawEvidence: boolean;
}): Promise<WorkerDispatchResult> {
  const summary = "Canonical harness finished without tool evidence.";
  await fetch(
    `${UPSTREAM}/api/company/companies/${encodeURIComponent(params.companyId)}/agent-runs/${encodeURIComponent(params.runId)}`,
    {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        status: "error",
        expected_status: "running",
        summary,
        finished_at: true,
        meta: {
          turn_plan: params.turnPlan,
          execution_mode: "worker",
          execution_verified: false,
          needs_human: true,
        },
      }),
    },
  ).catch((error) => logBestEffortFailure("canonical harness evidence rejection", error));
  return {
    ok: false,
    error: summary,
    httpStatus: 409,
    runId: params.runId,
    executionMode: "worker",
    workerEvidence: params.sawEvidence,
    executionVerified: false,
  };
}

async function finalizeCanonicalHarnessSuccess(params: {
  companyId: string;
  activeTaskId: string;
  runId: string;
  persona: string;
  skillSlug: string;
  externalSystem: string;
  persistAgentNote: boolean;
  turnPlan: TurnPlanV1;
  summary: string;
  sawEvidence: boolean;
  sawHighValue: boolean;
  toolEventCount: number;
}): Promise<WorkerDispatchResult> {
  const grade = await buildArtifactGradeMeta({
    companyId: params.companyId,
    runId: params.runId,
    turnPlan: params.turnPlan,
    summary: params.summary,
    status: "success",
    sawHighValueToolEvidence: params.sawHighValue,
    evidenceItemCount: params.toolEventCount,
    runMeta: null,
  });
  await fetch(
    `${UPSTREAM}/api/company/companies/${encodeURIComponent(params.companyId)}/agent-runs/${encodeURIComponent(params.runId)}`,
    {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        status: "success",
        summary: params.summary.slice(0, AGENT_RUN_SUMMARY_MAX_CHARS),
        finished_at: true,
        meta: {
          turn_plan: params.turnPlan,
          skill: params.skillSlug,
          execution_mode: "worker",
          execution_verified: params.sawEvidence && params.sawHighValue,
          canonical_run: true,
          artifact_grade: grade.artifact_grade,
          promotion_gate: grade.promotion_gate,
        },
      }),
    },
  ).catch((error) => logBestEffortFailure("canonical harness finalize", error));
  const isDispatch = params.externalSystem === "worker-dispatch-chat"
    || params.externalSystem === "worker-dispatch";
  if (params.persistAgentNote && isDispatch) {
    const mirrorText = sanitizeWorkerMirrorText(params.summary);
    if (mirrorText) {
      await postTaskActionNote(
        params.activeTaskId,
        mirrorText,
        params.persona,
        "canonical harness mirror note",
      );
    }
  }
  return {
    ok: true,
    runId: params.runId,
    status: "success",
    executionMode: "worker",
    workerEvidence: params.sawEvidence,
    executionVerified: params.sawEvidence && params.sawHighValue,
    summary: params.summary,
    finalized: true,
  };
}

async function handleCanonicalHarness(params: {
  canonical: CanonicalWorkerExecution;
  companyId: string;
  activeTaskId: string;
  runId: string;
  persona: string;
  skillSlug: string;
  externalSystem: string;
  persistAgentNote: boolean;
  requireWorkerEvidence: boolean;
  turnPlan: TurnPlanV1;
}): Promise<CanonicalHarnessHandling> {
  const harness = params.canonical.harnessCompleted ? params.canonical.harness : null;
  if (!harness) return { turnPlan: params.turnPlan, result: null };
  const sawEvidence = harness.toolEventCount > 0;
  const sawHighValue = harness.highValueToolSeen || sawEvidence;
  const summary = harness.summary?.trim() || "Harness run completed.";
  const evidenceMissing = params.requireWorkerEvidence && (!sawEvidence || !sawHighValue);
  if (evidenceMissing && params.turnPlan.lane !== "chat") {
    return { turnPlan: withFallback(params.turnPlan, "canonical_run_incomplete"), result: null };
  }
  if (evidenceMissing) {
    return {
      turnPlan: params.turnPlan,
      result: await rejectCanonicalHarnessEvidence({
        companyId: params.companyId,
        runId: params.runId,
        turnPlan: params.turnPlan,
        sawEvidence,
      }),
    };
  }
  if (!harness.ok) return { turnPlan: params.turnPlan, result: null };
  const result = await finalizeCanonicalHarnessSuccess({
    companyId: params.companyId,
    activeTaskId: params.activeTaskId,
    runId: params.runId,
    persona: params.persona,
    skillSlug: params.skillSlug,
    externalSystem: params.externalSystem,
    persistAgentNote: params.persistAgentNote,
    turnPlan: params.turnPlan,
    summary,
    sawEvidence,
    sawHighValue,
    toolEventCount: harness.toolEventCount,
  });
  return { turnPlan: params.turnPlan, result };
}

type ExecutionProfileDispatch = Awaited<ReturnType<typeof resolveProfileDispatchFromRequest>>;

type DirectWorkerStart =
  | { ok: true; observedRunId: string; canonicalRunMeta: RuntimeMetadata }
  | { ok: false; result: WorkerDispatchResult };

async function startDirectWorkerExecution(params: {
  companyId: string;
  activeTaskId: string;
  runId: string;
  persona: string;
  skillSlug: string;
  prompt: string;
  executeBackend: "rlm_repl" | "hsm_native_worker";
  intelPrefix: string;
  turnPlan: TurnPlanV1;
  profileDispatch: ExecutionProfileDispatch;
  profileReceipt: RuntimeMetadata;
  powerMode?: PowerModeState | null;
  hostModelBinding?: HostModelBinding;
  signal?: AbortSignal;
}): Promise<DirectWorkerStart> {
  await patchRunTurnPlan(params.companyId, params.runId, params.turnPlan, {
    skill: params.skillSlug,
    worker_backend: params.executeBackend,
    intel_prefix: Boolean(params.intelPrefix),
    console_dispatch: "direct_execute_fallback",
    fallback_reason: params.turnPlan.fallback_reason ?? "canonical_run_incomplete",
    ...params.profileReceipt,
  });
  const payload: ExecuteWorkerPayload = {
    actor: params.persona,
    skill_slug: params.skillSlug,
    prompt: params.prompt,
    backend: powerModeExecuteBackend(params.powerMode ?? null) ?? params.executeBackend,
    worker_lane: turnPlanWorkerLane(params.turnPlan),
  };
  if (params.hostModelBinding) payload.host_model_binding = params.hostModelBinding;
  if (params.profileDispatch.ralphIterations > 0) {
    payload.ralph_iterations = Math.min(5, params.profileDispatch.ralphIterations);
  }
  const response = await fetch(
    `${UPSTREAM}/api/company/tasks/${encodeURIComponent(params.activeTaskId)}/execute-worker`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
      signal: params.signal,
    },
  );
  if (!response.ok) {
    const detail = (await readTextCapped(response).catch(() => "")) || response.statusText;
    return {
      ok: false,
      result: {
        ok: false,
        error: `worker execute start failed: ${detail || response.statusText}`,
        httpStatus: response.status || 502,
        runId: params.runId,
      },
    };
  }
  const payloadBody = await readResponseObject(response);
  const canonicalRunId = isStringValue(payloadBody.run_id) && payloadBody.run_id.trim()
    ? payloadBody.run_id.trim()
    : null;
  const canonicalRunMeta: RuntimeMetadata = {};
  if (canonicalRunId) canonicalRunMeta.canonical_run_id = canonicalRunId;
  return {
    ok: true,
    observedRunId: canonicalRunId ?? params.runId,
    canonicalRunMeta,
  };
}

type WorkerTelemetryState = {
  latestSummary: string | null;
  latestMode: ExecutionMode;
  sawWorkerEvidence: boolean;
  sawHighValueToolEvidence: boolean;
  latestRunMeta: RuntimeMetadata;
};

type WorkerPollObservation = {
  run: AgentRunSnapshot | null;
  task: TaskSnapshot | undefined;
  status: string;
  taskToolCalls: number;
  observedWorker: boolean;
  observedHighValue: boolean;
};

function abortableWorkerDelay(milliseconds: number, signal?: AbortSignal): Promise<void> {
  if (!signal) return new Promise((resolve) => setTimeout(resolve, milliseconds));
  signal.throwIfAborted();
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      signal.removeEventListener("abort", onAbort);
      resolve();
    }, milliseconds);
    const onAbort = () => {
      clearTimeout(timer);
      signal.removeEventListener("abort", onAbort);
      reject(signal.reason instanceof Error ? signal.reason : new Error("AgentChat request aborted"));
    };
    signal.addEventListener("abort", onAbort, { once: true });
  });
}

function runtimeActivityToolName(value: JsonValue | null): string {
  const activity = toObject(toObject(value)?.activity);
  return isStringValue(activity?.tool_name) ? activity.tool_name.trim().toLowerCase() : "";
}

function workerEvidenceObservation(params: {
  run: AgentRunSnapshot | null;
  task: TaskSnapshot | undefined;
  activity: JsonValue | null;
  runSummary?: string;
}): Pick<WorkerPollObservation, "taskToolCalls" | "observedWorker" | "observedHighValue"> {
  const taskToolCalls = workerToolCallCount(params.run, params.task);
  const runtimeToolName = runtimeActivityToolName(params.activity);
  const highValueFromRuntime = isHighValueRuntimeTool(runtimeToolName);
  const highValueFromText = hasHighValueWorkerTextEvidence(
    [params.run?.summary ?? "", params.task?.run?.log_tail ?? "", params.runSummary ?? ""].join("\n"),
    params.run?.meta ?? null,
  );
  const observedHighValue = highValueFromRuntime || highValueFromText;
  return {
    taskToolCalls,
    observedHighValue,
    observedWorker: taskToolCalls > 0 || observedHighValue,
  };
}

function workerToolCallCount(run: AgentRunSnapshot | null, task: TaskSnapshot | undefined): number {
  const summaryCount = (run?.summary ?? "").match(/\b(\d+)\s+tool calls?\b/i)?.[1];
  const parsedSummaryCount = summaryCount ? Number.parseInt(summaryCount, 10) || 0 : 0;
  return Math.max(task?.run?.tool_calls ?? 0, parsedSummaryCount);
}

function isHighValueRuntimeTool(toolName: string): boolean {
  return toolName.length > 0
    && toolName !== "worker_dispatch"
    && toolName !== "claude_harness"
    && HIGH_VALUE_WORKER_TOOLS.has(toolName);
}

function hasHighValueWorkerTextEvidence(text: string, meta: RuntimeMetadata | null): boolean {
  return extractHighValueToolSignalsFromSummary(text).size > 0
    || extractHighValueToolSignalsFromRunMeta(meta).size > 0;
}

async function pollWorkerTelemetry(params: {
  companyId: string;
  activeTaskId: string;
  observedRunId: string;
  runSummary?: string;
  activityContext: string;
  signal?: AbortSignal;
}): Promise<WorkerPollObservation | null> {
  const [runResponse, tasksResponse, activity] = await Promise.all([
    fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(params.companyId)}/agent-runs/${encodeURIComponent(params.observedRunId)}`, { signal: params.signal }),
    fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(params.companyId)}/tasks`, { signal: params.signal }),
    fetchOptionalJson(`${UPSTREAM}/api/company/runtime/activity`, params.activityContext, params.signal),
  ]);
  if (!runResponse.ok || !tasksResponse.ok) return null;
  const runPayload = await readResponseObject(runResponse);
  const run = parseAgentRunSnapshot(runPayload.run);
  const tasksPayload = await readResponseObject(tasksResponse);
  const task = parseTaskSnapshots(tasksPayload).find((candidate) => candidate.id === params.activeTaskId);
  const evidence = workerEvidenceObservation({ run, task, activity, runSummary: params.runSummary });
  return {
    run,
    task,
    status: (run?.status ?? task?.run?.status ?? "").toLowerCase(),
    ...evidence,
  };
}

function mergeWorkerTelemetryState(
  state: WorkerTelemetryState,
  observation: WorkerPollObservation,
): WorkerTelemetryState {
  const sawWorkerEvidence = state.sawWorkerEvidence || observation.observedWorker;
  return {
    ...state,
    latestMode: sawWorkerEvidence ? "worker" : state.latestMode,
    sawWorkerEvidence,
    sawHighValueToolEvidence: state.sawHighValueToolEvidence || observation.observedHighValue,
    latestRunMeta: observation.run?.meta ?? state.latestRunMeta,
  };
}

async function patchRejectedWorkerRun(params: {
  companyId: string;
  runId: string;
  summary: string;
  meta: RuntimeMetadata;
  failureContext: string;
}): Promise<void> {
  await fetch(
    `${UPSTREAM}/api/company/companies/${encodeURIComponent(params.companyId)}/agent-runs/${encodeURIComponent(params.runId)}`,
    {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        status: "error",
        expected_status: "running",
        summary: params.summary,
        finished_at: true,
        meta: params.meta,
      }),
    },
  ).catch((error) => logBestEffortFailure(params.failureContext, error));
}

async function rejectNoEvidenceTimeout(params: {
  companyId: string;
  runId: string;
  noEvidenceTimeoutMs: number;
  dispatchStartedAt: number;
}): Promise<WorkerDispatchResult> {
  const elapsedMs = Date.now() - params.dispatchStartedAt;
  const summary = `Worker run produced no tool evidence within ${Math.round(elapsedMs / 1000)}s; `
    + "refusing optimistic completion (HSM_OPERATOR_CHAT_NO_EVIDENCE_TIMEOUT_MS).";
  await patchRejectedWorkerRun({
    companyId: params.companyId,
    runId: params.runId,
    summary,
    failureContext: "worker no-evidence short-circuit patch",
    meta: {
      execution_mode: "pending",
      execution_backend: "hsm_native_worker",
      execution_phase: "done",
      execution_verified: false,
      needs_human: true,
      no_evidence_short_circuit: true,
      no_evidence_timeout_ms: params.noEvidenceTimeoutMs,
    },
  });
  return { ok: false, error: summary, httpStatus: 409, runId: params.runId };
}

function waitingWorkerResult(
  runId: string,
  runSummary: string | undefined,
  observation: WorkerPollObservation,
  state: WorkerTelemetryState,
): WorkerDispatchResult {
  const logTail = observation.task?.run?.log_tail?.trim() || "";
  const summary = pickWorkerFinalizeSummary({
    runSummaryInitial: runSummary,
    storedSummary: (observation.run?.summary ?? "").trim(),
    logTail,
    taskRunStatus: observation.status,
    taskToolCalls: observation.taskToolCalls,
  });
  return {
    ok: true,
    runId,
    status: "waiting",
    executionMode: state.sawWorkerEvidence ? "worker" : state.latestMode,
    workerEvidence: state.sawWorkerEvidence,
    executionVerified: false,
    summary,
    finalized: true,
  };
}

type WorkerCompletionRejection = { summary: string; operatorError: string; failureContext: string };

function workerCompletionRejection(params: {
  requireWorkerEvidence: boolean;
  skillSlug: string;
  observation: WorkerPollObservation;
  state: WorkerTelemetryState;
  summary: string;
}): WorkerCompletionRejection | null {
  const missingWorker = !params.state.sawWorkerEvidence;
  const missingHighValue = !params.state.sawHighValueToolEvidence;
  if (params.requireWorkerEvidence && (missingWorker || missingHighValue)) {
    const summary = "Worker run finished without tool evidence; refusing optimistic completion.";
    return {
      summary,
      operatorError: missingWorker
        ? summary
        : "Worker run finished without high-value tool evidence; need at least one successful bash/read/grep/edit/write/find/search/list_directory signal.",
      failureContext: "worker evidence rejection patch",
    };
  }
  const hardFailure = detectWorkerExecutionFailureReason(params.summary);
  if ((params.observation.status === "success" && (missingWorker || missingHighValue)) || hardFailure) {
    const summary = hardFailure
      ? `${hardFailure} No non-dispatch tool execution observed.`
      : missingWorker
        ? "Worker run finished without non-dispatch tool evidence; refusing optimistic completion."
        : "Worker run finished without high-value tool evidence; refusing optimistic completion.";
    return { summary, operatorError: summary, failureContext: "worker optimistic-completion rejection patch" };
  }
  const validateDeliveryText = [params.summary ?? "", params.observation.task?.run?.log_tail ?? ""].join("\n");
  if (params.skillSlug === "validate-delivery"
    && params.observation.status === "success"
    && !/\b(PASS|FAIL|BLOCKED)\b/.test(validateDeliveryText)) {
    const summary = "validate-delivery finished without a PASS/FAIL/BLOCKED verdict; run rejected. "
      + "The worker must inspect build/test/requirements evidence and state an explicit verdict.";
    return { summary, operatorError: summary, failureContext: "validate-delivery rejection patch" };
  }
  return null;
}

async function finalizeTerminalWorker(params: {
  companyId: string;
  activeTaskId: string;
  runId: string;
  persona: string;
  skillSlug: string;
  externalSystem: string;
  persistAgentNote: boolean;
  turnPlan: TurnPlanV1;
  canonicalRunMeta: RuntimeMetadata;
  observation: WorkerPollObservation;
  state: WorkerTelemetryState;
  summary: string;
}): Promise<WorkerDispatchResult> {
  const finalMode = params.state.sawWorkerEvidence ? "worker" : "llm_simulated";
  const grade = await buildArtifactGradeMeta({
    companyId: params.companyId,
    runId: params.runId,
    turnPlan: params.turnPlan,
    summary: params.summary,
    status: params.observation.status,
    sawHighValueToolEvidence: params.state.sawHighValueToolEvidence,
    evidenceItemCount: params.observation.taskToolCalls,
    runMeta: params.observation.run?.meta ?? {},
  });
  await fetch(
    `${UPSTREAM}/api/company/companies/${encodeURIComponent(params.companyId)}/agent-runs/${encodeURIComponent(params.runId)}`,
    {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        status: params.observation.status,
        summary: params.summary,
        finished_at: true,
        meta: {
          ...params.observation.run?.meta,
          ...params.canonicalRunMeta,
          execution_mode: finalMode,
          execution_verified: params.state.sawWorkerEvidence && params.state.sawHighValueToolEvidence,
          artifact_grade: grade.artifact_grade,
          promotion_gate: grade.promotion_gate,
        },
      }),
    },
  );
  const shouldMirror = params.persistAgentNote
    && params.observation.status === "success"
    && params.state.sawWorkerEvidence
    && (params.externalSystem === "worker-dispatch-chat" || params.externalSystem === "worker-dispatch");
  if (shouldMirror && params.summary) {
    const mirrorText = sanitizeWorkerMirrorText(params.summary);
    if (mirrorText) await postTaskActionNote(params.activeTaskId, mirrorText, params.persona, "worker mirror note");
  }
  return {
    ok: true,
    runId: params.runId,
    status: params.observation.status === "success" ? "success" : "error",
    executionMode: finalMode,
    workerEvidence: params.state.sawWorkerEvidence,
    executionVerified: params.state.sawWorkerEvidence && params.state.sawHighValueToolEvidence,
    summary: params.summary,
    finalized: true,
  };
}

async function handleTerminalWorker(params: {
  companyId: string;
  activeTaskId: string;
  observedRunId: string;
  runId: string;
  persona: string;
  skillSlug: string;
  externalSystem: string;
  persistAgentNote: boolean;
  requireWorkerEvidence: boolean;
  runSummary?: string;
  turnPlan: TurnPlanV1;
  canonicalRunMeta: RuntimeMetadata;
  observation: WorkerPollObservation;
  state: WorkerTelemetryState;
}): Promise<WorkerDispatchResult> {
  let state = params.state;
  if (params.requireWorkerEvidence) {
    const late = await pollWorkerTelemetry({
      companyId: params.companyId,
      activeTaskId: params.activeTaskId,
      observedRunId: params.observedRunId,
      runSummary: params.runSummary,
      activityContext: "late runtime activity fetch",
    });
    if (late) state = mergeWorkerTelemetryState(state, late);
  }
  const logTail = params.observation.task?.run?.log_tail?.trim() || "";
  const summary = pickWorkerFinalizeSummary({
    runSummaryInitial: params.runSummary,
    storedSummary: (params.observation.run?.summary ?? "").trim(),
    logTail,
    taskRunStatus: params.observation.status,
    taskToolCalls: params.observation.taskToolCalls,
  });
  const rejection = workerCompletionRejection({
    requireWorkerEvidence: params.requireWorkerEvidence,
    skillSlug: params.skillSlug,
    observation: params.observation,
    state,
    summary,
  });
  if (rejection) {
    await patchRejectedWorkerRun({
      companyId: params.companyId,
      runId: params.runId,
      summary: rejection.summary,
      failureContext: rejection.failureContext,
      meta: {
        ...params.observation.run?.meta,
        ...params.canonicalRunMeta,
        execution_mode: "worker",
        execution_backend: "hsm_native_worker",
        execution_phase: "done",
        execution_verified: false,
        needs_human: true,
      },
    });
    return { ok: false, error: rejection.operatorError, httpStatus: 409, runId: params.runId };
  }
  return finalizeTerminalWorker({ ...params, state, summary });
}

async function finishTerminalTelemetryTimeout(params: {
  companyId: string;
  runId: string;
  waitForTelemetryMs: number;
  canonicalRunMeta: RuntimeMetadata;
  state: WorkerTelemetryState;
}): Promise<WorkerDispatchResult> {
  const summary = params.state.latestSummary
    ?? (params.state.sawWorkerEvidence
      ? "Worker dispatch did not reach terminal status within the telemetry window."
      : "No worker tool activity observed within telemetry window.");
  await patchRejectedWorkerRun({
    companyId: params.companyId,
    runId: params.runId,
    summary,
    failureContext: "worker terminal telemetry-timeout patch",
    meta: {
      ...params.state.latestRunMeta,
      ...params.canonicalRunMeta,
      execution_mode: params.state.latestMode,
      execution_verified: false,
      needs_human: true,
      loop_state: "completed",
      telemetry_timeout: true,
      evidence_pending: !params.state.sawWorkerEvidence,
      high_value_evidence_pending: !params.state.sawHighValueToolEvidence,
      evidence_timeout_ms: params.waitForTelemetryMs,
    },
  });
  return {
    ok: false,
    error: summary,
    httpStatus: 409,
    runId: params.runId,
    executionMode: params.state.latestMode,
    workerEvidence: params.state.sawWorkerEvidence,
    executionVerified: false,
    telemetryTimeout: true,
    evidencePending: !params.state.sawWorkerEvidence,
    highValueEvidencePending: !params.state.sawHighValueToolEvidence,
  };
}

async function finishSoftTelemetryTimeout(params: {
  companyId: string;
  runId: string;
  waitForTelemetryMs: number;
  requireWorkerEvidence: boolean;
  canonicalRunMeta: RuntimeMetadata;
  state: WorkerTelemetryState;
}): Promise<WorkerDispatchResult> {
  const evidencePending = params.requireWorkerEvidence
    && (!params.state.sawWorkerEvidence || !params.state.sawHighValueToolEvidence);
  if (!evidencePending) {
    return {
      ok: true,
      runId: params.runId,
      status: "running",
      executionMode: params.state.latestMode,
      workerEvidence: params.state.sawHighValueToolEvidence,
      executionVerified: false,
      summary: params.state.latestSummary,
      finalized: false,
    };
  }
  const summary = params.state.latestSummary
    ?? "No worker tool activity observed within telemetry window yet; run remains pending until evidence arrives.";
  await fetch(
    `${UPSTREAM}/api/company/companies/${encodeURIComponent(params.companyId)}/agent-runs/${encodeURIComponent(params.runId)}`,
    {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        status: "running",
        summary,
        meta: {
          ...params.state.latestRunMeta,
          ...params.canonicalRunMeta,
          execution_mode: params.state.latestMode,
          execution_verified: false,
          evidence_pending: true,
          high_value_evidence_pending: !params.state.sawHighValueToolEvidence,
          evidence_timeout_ms: params.waitForTelemetryMs,
        },
      }),
    },
  ).catch((error) => logBestEffortFailure("worker pending-state patch", error));
  return {
    ok: true,
    runId: params.runId,
    status: "running",
    executionMode: params.state.latestMode,
    workerEvidence: params.state.sawHighValueToolEvidence,
    executionVerified: false,
    summary,
    finalized: false,
  };
}

type WorkerTelemetryMonitorParams = {
  companyId: string;
  activeTaskId: string;
  observedRunId: string;
  runId: string;
  persona: string;
  skillSlug: string;
  externalSystem: string;
  persistAgentNote: boolean;
  requireWorkerEvidence: boolean;
  terminalOnTelemetryTimeout: boolean;
  waitForTelemetryMs: number;
  runSummary?: string;
  turnPlan: TurnPlanV1;
  canonicalRunMeta: RuntimeMetadata;
  signal?: AbortSignal;
};

type WorkerNoEvidenceWindow = { timeoutMs: number; deadline: number };

function workerNoEvidenceWindow(): WorkerNoEvidenceWindow {
  const timeoutMs = Math.max(
    0,
    Number(process.env.HSM_OPERATOR_CHAT_NO_EVIDENCE_TIMEOUT_MS ?? 30_000) || 0,
  );
  return {
    timeoutMs,
    deadline: timeoutMs > 0 ? Date.now() + timeoutMs : Number.MAX_SAFE_INTEGER,
  };
}

async function monitorDirectWorker(params: WorkerTelemetryMonitorParams): Promise<WorkerDispatchResult> {
  const endAt = Date.now() + Math.max(0, params.waitForTelemetryMs);
  const noEvidence = workerNoEvidenceWindow();
  const dispatchStartedAt = Date.now();
  let state: WorkerTelemetryState = {
    latestSummary: null,
    latestMode: "pending",
    sawWorkerEvidence: false,
    sawHighValueToolEvidence: false,
    latestRunMeta: {},
  };
  while (Date.now() < endAt) {
    params.signal?.throwIfAborted();
    if (params.requireWorkerEvidence
      && !state.sawHighValueToolEvidence
      && Date.now() >= noEvidence.deadline) {
      return rejectNoEvidenceTimeout({
        companyId: params.companyId,
        runId: params.runId,
        noEvidenceTimeoutMs: noEvidence.timeoutMs,
        dispatchStartedAt,
      });
    }
    const observation = await pollWorkerTelemetry({
      companyId: params.companyId,
      activeTaskId: params.activeTaskId,
      observedRunId: params.observedRunId,
      runSummary: params.runSummary,
      activityContext: "runtime activity fetch",
      signal: params.signal,
    });
    if (!observation) {
      await abortableWorkerDelay(2000, params.signal);
      continue;
    }
    state = mergeWorkerTelemetryState(state, observation);
    if (observation.observedWorker && observation.run?.meta?.execution_mode !== "worker") {
      await patchRunMetaExecutionMode(
        params.companyId,
        params.runId,
        { ...observation.run?.meta, ...params.canonicalRunMeta },
        "worker",
        false,
      );
    }
    if (observation.status === "waiting") {
      return waitingWorkerResult(params.runId, params.runSummary, observation, state);
    }
    if (observation.status === "success" || observation.status === "error") {
      return handleTerminalWorker({ ...params, observation, state });
    }
    const evidenceMissing = params.requireWorkerEvidence
      && (!state.sawWorkerEvidence || !state.sawHighValueToolEvidence);
    await abortableWorkerDelay(evidenceMissing ? 400 : 2500, params.signal);
  }
  if (params.terminalOnTelemetryTimeout) {
    return finishTerminalTelemetryTimeout({
      companyId: params.companyId,
      runId: params.runId,
      waitForTelemetryMs: params.waitForTelemetryMs,
      canonicalRunMeta: params.canonicalRunMeta,
      state,
    });
  }
  return finishSoftTelemetryTimeout({
    companyId: params.companyId,
    runId: params.runId,
    waitForTelemetryMs: params.waitForTelemetryMs,
    requireWorkerEvidence: params.requireWorkerEvidence,
    canonicalRunMeta: params.canonicalRunMeta,
    state,
  });
}


/**
 * Worker-first dispatch for skill execution (checkout path), with optional
 * telemetry-based finalization of `agent_runs`.
 */
export async function dispatchSkillToWorker(params: WorkerDispatchParams): Promise<WorkerDispatchResult> {
  const {
    companyId,
    taskId,
    persona,
    skillSlug,
    externalSystem,
    externalRunId,
    persistAgentNote,
    waitForTelemetryMs,
    requireWorkerEvidence,
    terminalOnTelemetryTimeout,
    forceWorkerDispatch,
    runSummary,
    extraMeta,
    dispatchNoteText,
    powerMode,
    cookieHeader,
    hostModelBinding,
    signal,
  } = resolveWorkerDispatchParams(params);
  signal?.throwIfAborted();
  const effectiveForceWorkerDispatch =
    forceWorkerDispatch || externalSystem.startsWith("worker-dispatch");

  const { agentRegistryId } = await resolveAgentForPersona(companyId, persona);
  await ensureTaskWorkspaceFromCompanyDefaults({ companyId, taskId }).catch((error) =>
    logBestEffortFailure("ensure task workspace defaults", error),
  );

  const checkout = await resolveWorkerCheckout({
    companyId,
    taskId,
    persona,
    skillSlug,
    externalSystem,
    runSummary,
    signal,
  });
  if (!checkout.ok) return { ok: false, error: checkout.error, httpStatus: checkout.status };
  const activeTaskId = checkout.activeTaskId;
  const checkoutFallbackUsed = checkout.fallbackUsed;

  const runId = await createAgentRun(companyId, agentRegistryId, activeTaskId, skillSlug, {
    externalSystem,
    externalRunId,
    summary: runSummary ?? `Skill dispatched to worker (${externalSystem}): ${skillSlug}`,
    executionMode: "pending",
    hostModelBinding,
    signal,
  });
  if (!runId) {
    return { ok: false, error: "Failed to create agent run", httpStatus: 502 };
  }

  const extraMetaObject = toObject(extraMeta);
  await patchInitialWorkerRunMetadata({
    companyId,
    runId,
    skillSlug,
    externalSystem,
    activeTaskId,
    sourceTaskId: taskId,
    fallbackUsed: checkoutFallbackUsed,
    extraMeta: extraMetaObject,
    hostModelBinding,
  });
  await attachRecursiveWorkerScaffold({
    companyId,
    runId,
    persona,
    skillSlug,
    activeTaskId,
    userPrompt: (isStringValue(extraMetaObject?.operator_message)
      ? extraMetaObject.operator_message
      : runSummary) ?? "",
  });
  await emitWorkerDispatchSignals({
    companyId,
    activeTaskId,
    persona,
    skillSlug,
    externalSystem,
    persistAgentNote,
    fallbackUsed: checkoutFallbackUsed,
    dispatchNoteText,
  });

  const preparedPrompt = await prepareWorkerPrompt({
    companyId,
    runId,
    activeTaskId,
    skillSlug,
    externalSystem,
    runSummary,
    extraMeta: extraMetaObject,
    hostModelBinding,
  });
  const opMsg = preparedPrompt.operatorMessage;
  const promptForWorker = preparedPrompt.prompt;
  const intelPrefix = preparedPrompt.intelPrefix;
  const workerBackend = resolveConsoleWorkerBackend(skillSlug, opMsg);

  // resolveConsoleWorkerBackend already applies the explicit environment/provider policy.
  // Do not overwrite its native decision with the older prompt-only RLM heuristic.
  const profileDispatch = await resolveProfileDispatchFromRequest({
    cookieHeader: cookieHeader ?? null,
    fallbackBackend: workerBackend,
    powerMode: powerMode ?? null,
  });
  const executeBackend: "rlm_repl" | "hsm_native_worker" = profileDispatch.useAutoRouting
    ? workerBackend
    : profileDispatch.workerBackend;
  const profileReceipt = executionProfileReceiptMeta(
    profileDispatch,
    profileDispatch.tier,
    powerMode ?? null,
  );

  const intelSources: string[] = [];
  if (intelPrefix) intelSources.push("codegraph", "graphjin", "graphify");

  let turnPlan = attachRunId(
    buildOperatorTurnPlan({
      lastOperatorText: opMsg,
      hasChatBackend: true,
      forceWorkerDispatch: effectiveForceWorkerDispatch,
      skillSlug,
      runId,
      intelSources,
    }),
    runId,
  );
  turnPlan = { ...turnPlan, worker_backend: executeBackend };
  await logTurnPlanCommitted(companyId, turnPlan);
  const promptWithWorkModeContract = [
    promptForWorker,
    "",
    renderWorkModeWorkerContract(turnPlan.work_mode),
  ].join("\n");

  const canonical = await runCanonicalWorker({
    plan: turnPlan,
    taskId: activeTaskId,
    companyId,
    prompt: promptWithWorkModeContract,
    skillSlug,
    runId,
    workerLane: turnPlanWorkerLane(turnPlan),
    maxWaitMs: waitForTelemetryMs,
    signal,
  });
  turnPlan = canonical.plan;
  await patchRunTurnPlan(companyId, runId, turnPlan, {
    skill: skillSlug,
    intel_prefix: Boolean(intelPrefix),
    console_dispatch: turnPlan.harness_mode === "canonical_run" ? "canonical_run" : "direct_execute_fallback",
    ...profileReceipt,
  });

  if (canonical.errorCode === "executor_unavailable") {
    return {
      ok: false,
      error: canonical.error ?? "Executor unavailable",
      httpStatus: 503,
      runId,
      executionMode: "pending",
    };
  }

  const canonicalHandling = await handleCanonicalHarness({
    canonical,
    companyId,
    activeTaskId,
    runId,
    persona,
    skillSlug,
    externalSystem,
    persistAgentNote,
    requireWorkerEvidence,
    turnPlan,
  });
  turnPlan = canonicalHandling.turnPlan;
  if (canonicalHandling.result) return canonicalHandling.result;

  const directStart = await startDirectWorkerExecution({
    companyId,
    activeTaskId,
    runId,
    persona,
    skillSlug,
    prompt: promptWithWorkModeContract,
    executeBackend,
    intelPrefix,
    turnPlan,
    profileDispatch,
    profileReceipt,
    powerMode,
    hostModelBinding,
    signal,
  });
  if (!directStart.ok) return directStart.result;
  const observedRunId = directStart.observedRunId;
  const canonicalRunMeta = directStart.canonicalRunMeta;

  return monitorDirectWorker({
    companyId,
    activeTaskId,
    observedRunId,
    runId,
    persona,
    skillSlug,
    externalSystem,
    persistAgentNote,
    requireWorkerEvidence,
    terminalOnTelemetryTimeout,
    waitForTelemetryMs,
    runSummary,
    turnPlan,
    canonicalRunMeta,
    signal,
  });
}

// ---------------------------------------------------------------------------
// Context compaction — keeps LLM message history bounded so long operator
// threads don't blow the context window or inflate costs.
//
// Strategy:
//   • If notes ≤ COMPACT_NOTE_THRESHOLD AND total chars ≤ COMPACT_CHAR_THRESHOLD → no-op.
//   • Otherwise: take the older (N - COMPACT_KEEP_RECENT) notes, build a
//     compact prose summary, fold it into the system prompt extension, and
//     only send the COMPACT_KEEP_RECENT most recent notes as actual
//     user/assistant turns.
//   • The summary is also written to company_memory_entries (scope=shared,
//     source=agent_chat_compaction) so the supermemory can surface it later
//     as relevant history.
// ---------------------------------------------------------------------------

/** Compact when the thread exceeds this many notes … */
const COMPACT_NOTE_THRESHOLD = 18;
/** … or this many total characters across all note texts. */
const COMPACT_CHAR_THRESHOLD = 7_000;
/** How many recent notes to keep verbatim as LLM messages after compaction. */
const COMPACT_KEEP_RECENT = 8;
/** Block-aligned folding moves the fold boundary this many notes at a time. */
const COMPACT_FOLD_BLOCK = 4;

function conversationMessageRole(actor: string): "user" | "assistant" {
  return actor === "operator" ? "user" : "assistant";
}

export type ArchivedNote = {
  /** 1-based index in the original thread (stable across compactions). */
  index: number;
  actor: string;
  at: string;
  /** Full text — never truncated.  This is the "lossless" half of LCM. */
  text: string;
};

export type CompactionResult = {
  /** Whether compaction was applied. */
  compacted: boolean;
  /** Older notes condensed into prose (present only when compacted). */
  compactionSummary: string | null;
  /** Number of notes that were compacted away. */
  compactedCount: number;
  /** LLM message history ready to be sent (recent notes only after compaction). */
  messageHistory: Array<{ role: "user" | "assistant"; content: string }>;
  /**
   * Full text of every archived note, keyed by 1-based index.
   * Present only when `compacted === true`.  The model can retrieve any of
   * these via the `recall_archived_notes` tool during the chat turn.
   */
  archivedNotes: ArchivedNote[];
};

/**
 * Decide whether to compact and build the message history + optional summary.
 *
 * Call this **before** building the `messages` array for the LLM.  When
 * `compacted === true`, prepend `compactionSummary` to the system prompt.
 */
export function compactNotesForLlm(
  notes: StigNote[],
  /**
   * `blockAligned` (HSM_AGENT_CHAT_CACHE_LAYOUT) folds in whole blocks so the
   * summary and verbatim window stay byte-identical between folds, and drops
   * the recall-tool pointer on paths that expose no tools.
   */
  options: { blockAligned?: boolean } = {},
): CompactionResult {
  const filtered = notes.filter((n) => n.text?.trim());
  const totalChars = filtered.reduce((s, n) => s + n.text.length, 0);
  const needsCompaction =
    filtered.length > COMPACT_NOTE_THRESHOLD || totalChars > COMPACT_CHAR_THRESHOLD;
  const foldCount = options.blockAligned
    ? alignedFoldCount(filtered.length, COMPACT_KEEP_RECENT, COMPACT_FOLD_BLOCK)
    : Math.max(0, filtered.length - COMPACT_KEEP_RECENT);

  if (!needsCompaction || (options.blockAligned && foldCount === 0)) {
    return {
      compacted: false,
      compactionSummary: null,
      compactedCount: 0,
      archivedNotes: [],
      messageHistory: filtered.map((n) => ({
        role: conversationMessageRole(n.actor),
        content: n.text,
      })),
    };
  }

  const olderNotes = filtered.slice(0, foldCount);
  const recentNotes = filtered.slice(foldCount);

  // ── LCM: preserve full archived notes for on-demand retrieval ─────────
  const archivedNotes: ArchivedNote[] = olderNotes.map((n, i) => ({
    index: i + 1,
    actor: n.actor,
    at: n.at ?? "",
    text: n.text,
  }));

  // Build a compact prose summary with indexed references so the model can
  // request any specific archived note via the recall_archived_notes tool.
  const summaryLines = olderNotes.map((n, i) => {
    const idx = i + 1;
    const actor = n.actor === "operator" ? "Operator" : n.actor;
    const ts = n.at ? n.at.slice(0, 16).replace("T", " ") : "";
    const snippet = n.text.trim().replace(/\n+/g, " ").slice(0, 240);
    const ellipsis = n.text.length > 240 ? "…" : "";
    return `- [#${idx} ${actor}${ts ? ` @ ${ts}` : ""}]: ${snippet}${ellipsis}`;
  });

  const compactionSummary = [
    `## Compacted conversation history (${olderNotes.length} earlier message${olderNotes.length === 1 ? "" : "s"})`,
    "",
    "The following is a condensed record of the thread before the current exchange.",
    "Treat it as authoritative context but do not repeat or re-summarize it in your reply.",
    options.blockAligned
      ? "Exact wording of archived messages that match the latest message is attached to it."
      : `If you need the exact wording of any archived message, call the **recall_archived_notes** tool with the note indices (e.g. [1, 3, 7]).`,
    "",
    summaryLines.join("\n"),
  ].join("\n");

  return {
    compacted: true,
    compactionSummary,
    compactedCount: olderNotes.length,
    archivedNotes,
    messageHistory: recentNotes.map((n) => ({
      role: conversationMessageRole(n.actor),
      content: n.text,
    })),
  };
}

// ---------------------------------------------------------------------------
// LCM: Deterministic recall — engine-driven retrieval of archived notes.
//
// After compaction, the engine (not the model) scans the latest user message
// for references to archived content.  Matching notes are injected into the
// system prompt so the model has exact wording without needing to call a tool.
//
// Matching strategies (applied in order, deduplicated):
//   1. Explicit index references:  #1, #3, "note 5", "message 12"
//   2. Keyword overlap:  BM25-lite scoring between user query and each note
// ---------------------------------------------------------------------------

const LCM_MAX_RECALL_NOTES = 4;
const LCM_MAX_RECALL_CHARS = 3_000;
const LCM_KEYWORD_MIN_SCORE = 2;

function extractReferencedIndices(query: string): number[] {
  const indices: number[] = [];
  // #1, #3, note 5, message 12, turn 7
  const patterns = [
    /#(\d{1,3})\b/g,
    /\b(?:note|message|turn|msg)\s*(\d{1,3})\b/gi,
  ];
  for (const re of patterns) {
    let m: RegExpExecArray | null;
    while ((m = re.exec(query)) !== null) {
      const idx = parseInt(m[1], 10);
      if (idx > 0) indices.push(idx);
    }
  }
  return [...new Set(indices)];
}

function keywordOverlapScore(query: string, text: string): number {
  const queryWords = new Set(
    query
      .toLowerCase()
      .replace(/[^a-z0-9\s]/g, " ")
      .split(/\s+/)
      .filter((w) => w.length > 2),
  );
  const textLower = text.toLowerCase();
  let score = 0;
  for (const word of queryWords) {
    if (textLower.includes(word)) score++;
  }
  return score;
}

export function recallRelevantArchivedNotes(
  query: string,
  archived: ArchivedNote[],
): string | null {
  if (!archived.length || !query.trim()) return null;

  const recalled = new Map<number, ArchivedNote>();

  // Strategy 1: explicit index references
  for (const idx of extractReferencedIndices(query)) {
    const note = archived.find((n) => n.index === idx);
    if (note) recalled.set(note.index, note);
  }

  // Strategy 2: keyword overlap (fill up to LCM_MAX_RECALL_NOTES)
  if (recalled.size < LCM_MAX_RECALL_NOTES) {
    const scored = archived
      .filter((n) => !recalled.has(n.index))
      .map((n) => ({ note: n, score: keywordOverlapScore(query, n.text) }))
      .filter((s) => s.score >= LCM_KEYWORD_MIN_SCORE)
      .sort((a, b) => b.score - a.score);

    for (const { note } of scored) {
      if (recalled.size >= LCM_MAX_RECALL_NOTES) break;
      recalled.set(note.index, note);
    }
  }

  if (recalled.size === 0) return null;

  // Build recall block, respecting char budget
  const sorted = [...recalled.values()].sort((a, b) => a.index - b.index);
  const lines: string[] = [];
  let chars = 0;
  for (const n of sorted) {
    const line = `[#${n.index} ${n.actor}${n.at ? ` @ ${n.at.slice(0, 16).replace("T", " ")}` : ""}]:\n${n.text}`;
    if (chars + line.length > LCM_MAX_RECALL_CHARS && lines.length > 0) break;
    lines.push(line);
    chars += line.length;
  }

  return [
    `## LCM Recall — ${lines.length} archived note(s) retrieved`,
    "Full text of notes matching your current query (retrieved from the compacted history).",
    "",
    lines.join("\n\n"),
  ].join("\n");
}

/**
 * Persist a compaction summary to company shared memory (supermemory) so it
 * remains searchable after the active task thread is long gone.
 *
 * Persist asynchronously; callers should log any failure they choose not to await.
 */
export async function saveCompactionToMemory(
  companyId: string,
  taskId: string,
  persona: string,
  summary: string,
): Promise<void> {
  await fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/memory`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      title: `Chat compaction · ${persona} · task ${taskId.slice(0, 8)}`,
      body: summary,
      scope: "shared",
      source: "agent_chat_compaction",
      kind: "general",
      tags: ["compaction", `task:${taskId}`, `persona:${persona}`],
    }),
  });
}
