"use client";

import Link from "next/link";
import { useCallback, useEffect, useMemo, useRef, useState, memo } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import {
  Bot,
  ChevronDown,
  ChevronRight,
  FilePlus,
  FileText,
  FolderOpen,
  FolderPlus,
  MessageSquare,
  Mic,
  RefreshCw,
  Send,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";

import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/app/components/ui/collapsible";
import { Input } from "@/app/components/ui/input";
import { Textarea } from "@/app/components/ui/textarea";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { surfaceForToolEvent } from "@/app/lib/tool-surface-links";
import type { ContextWindowUsage, HsmTaskRow } from "@/app/lib/hsm-api-types";
import {
  callResumeRun,
  createCompanyTask,
  getAgentRun,
  listCompanyTasks,
  markTaskRequiresHuman,
  patchAgentRun,
  postRunFeedback,
  postTaskStigmergicNote,
  promoteRunFeedbackToTask,
} from "@/app/lib/company-runtime-client";
import { getAgentChatReplyStreamUrl } from "@/app/lib/console-api-base";
import { useCompanyAgents, useCompanyTasks, useMemoryArtifacts } from "@/app/lib/hsm-queries";
import { companyScopedAgentHref } from "@/app/lib/company-scoped-routes";
import { ExecutionLaneChip } from "@/app/components/console/ExecutionProfileControl";
import {
  ContextWindowGaugeBadge,
  ContextWindowGaugeBreakdown,
} from "@/app/components/console/ContextWindowGauge";
import { DocumentSourcesNotebook } from "@/app/components/console/DocumentSourcesNotebook";
import { MarkdownWithSourceFootnotes } from "@/app/components/console/MarkdownWithSourceFootnotes";
import type { NotebookSource } from "@/app/lib/notebook-sources";
import { indexedArtifacts } from "@/app/lib/notebook-sources";
import {
  asArray,
  asObject,
  canTransitionRunLoopState,
  formatRunExecutionLabel,
  parseExecutionMode,
  parseRunExecution,
  parseRunLoopState,
  parseRunStatus,
  type ExecutionBackend,
  type ExecutionMode,
  type ExecutionPhase,
  type RunStatus as ContractRunStatus,
} from "@/app/lib/runtime-contract";
import { cn } from "@/app/lib/utils";
import { MemorySourceCitations } from "@/app/components/console/MemorySourceCitations";
import { parseMemorySearchCitations } from "@/app/lib/memory-source-citations";
import { isBooleanValue, isNumberValue, isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonObject, JsonValue } from "@/app/lib/json-value";
import {
  AnthropicToolUseWireAssembler,
  extractAnthropicStreamTextEffect,
} from "@/app/lib/claude-stream-shape";
import { formatLiveAgentTranscriptText } from "@/app/lib/llm-text-content";
import { OPERATOR_CHAT_CLIENT_POLL_MAX_MS } from "@/app/lib/operator-chat-timeouts";
import { AgentChatTurnHarness, type HarnessTurnItem } from "@/app/lib/agent-chat-harness";
import { AgentChatRuntimeBadge } from "@/app/components/console/AgentChatRuntimeBadge";
import {
  isTerminalAgentChatStatus,
  isWorkerDispatchRoutingStubText,
  shouldSkipAgentChatNotePoll,
  shouldSuppressAgentChatToolEvent,
} from "@/app/lib/agent-chat-stream-policy.mjs";
import { buildIssueSpecFromPlan, buildIssueTitleFromPlan, isDoneTask, isPlanTask } from "@/app/lib/workspace-issue";
import { AGENT_TEMPLATES } from "@/app/lib/agent-templates";
import { detectMissingCredential, detectAgentInviteSignal } from "@/app/lib/agent-chat-detectors";
import { useOperatorDictation } from "@/app/lib/use-operator-dictation";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { AgentChatRefinementPreview } from "@/app/components/console/AgentChatRefinementPreview";
import { parseRefinementTrigger } from "@/app/lib/agent-chat-refinement.mjs";
import { companyAdoptedFallback } from "@/app/lib/host-model-binding";

/** Markdown body for file preview and agent transcript (stream + notes) — same styling end-to-end. */
const WORKSPACE_MARKDOWN_PROSE_CN = cn(
  "min-w-0 font-serif text-[14px] leading-relaxed text-[#c8c8c8]",
  "[&_a]:text-[#7ab8ff] [&_a]:underline-offset-2 hover:[&_a]:underline",
  "[&_code]:rounded [&_code]:bg-[#1a1a1a] [&_code]:px-1 [&_code]:font-mono [&_code]:text-[12px] [&_code]:text-[#e8c96b]",
  "[&_pre]:my-2 [&_pre]:overflow-x-auto [&_pre]:rounded-md [&_pre]:bg-[#0a0a0a] [&_pre]:p-2 [&_pre]:font-mono [&_pre]:text-[11px]",
  "[&_ul]:my-2 [&_ul]:list-disc [&_ul]:pl-5",
  "[&_ol]:my-2 [&_ol]:list-decimal [&_ol]:pl-5",
  "[&_h1]:mb-2 [&_h1]:font-sans [&_h1]:text-[15px] [&_h1]:font-semibold [&_h2]:mb-1 [&_h2]:mt-3 [&_h2]:font-sans [&_h2]:text-[14px] [&_h2]:font-semibold",
  "[&_h3]:mb-1 [&_h3]:mt-2 [&_h3]:font-sans [&_h3]:text-[13px] [&_h3]:font-semibold",
  "[&_blockquote]:border-l-2 [&_blockquote]:border-[#444444] [&_blockquote]:pl-3 [&_blockquote]:text-[#999999]",
  "[&_p]:my-1 [&_p:first-child]:mt-0 [&_p:last-child]:mb-0",
);

const WorkspaceMarkdownBody = memo(function WorkspaceMarkdownBody({
  text,
  className,
}: {
  text: string;
  className?: string;
}) {
  return (
    <div className={cn(WORKSPACE_MARKDOWN_PROSE_CN, className)}>
      <ReactMarkdown remarkPlugins={[remarkGfm]}>{text}</ReactMarkdown>
    </div>
  );
});

/** Scrollable preview — avoids `line-clamp` cutting mid-word (e.g. "wo…"). */
function ScrollablePreviewText({
  text,
  className,
  maxHeightClass = "max-h-48",
}: {
  text: string;
  className?: string;
  maxHeightClass?: string;
}) {
  return (
    <p
      className={cn(
        "overflow-y-auto whitespace-pre-wrap break-words",
        maxHeightClass,
        className,
      )}
      title={text.length > 400 ? text : undefined}
    >
      {text}
    </p>
  );
}

type RecoveryEvidenceSummary = {
  kind: "recovery_evidence";
  text: string;
};

function firstJsonObjectSlice(text: string): string | null {
  const start = text.indexOf("{");
  if (start < 0) return null;
  let depth = 0;
  let inString = false;
  let escaped = false;
  for (let i = start; i < text.length; i += 1) {
    const ch = text[i];
    if (inString) {
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === "\"") {
        inString = false;
      }
      continue;
    }
    if (ch === "\"") {
      inString = true;
    } else if (ch === "{") {
      depth += 1;
    } else if (ch === "}") {
      depth -= 1;
      if (depth === 0) return text.slice(start, i + 1);
    }
  }
  return null;
}

function summarizeRecoveryEvidence(raw: string): RecoveryEvidenceSummary | null {
  const jsonSlice = firstJsonObjectSlice(raw.trim());
  if (!jsonSlice) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(jsonSlice);
  } catch {
    return null;
  }
  const obj = asObject(parsed);
  if (!obj || obj.kind !== "repo_diagnosis") return null;
  const evidence = asArray(obj.evidence);
  const tools = evidence
    .map((item) => asObject(item)?.tool)
    .filter((tool): tool is string => isStringValue(tool) && tool.trim().length > 0);
  const counts = new Map<string, number>();
  for (const tool of tools) counts.set(tool, (counts.get(tool) ?? 0) + 1);
  const toolText = [...counts.entries()]
    .map(([tool, count]) => (count > 1 ? `${tool} x${count}` : tool))
    .join(", ");
  const finding = isStringValue(obj.finding) ? obj.finding.trim() : "";
  const fixStatus = isStringValue(obj.fix_status) ? obj.fix_status.trim() : "";
  const outcome = isStringValue(obj.terminal_outcome) ? obj.terminal_outcome.trim() : "";
  const lines = [
    `Worker evidence recovered${outcome ? ` (${outcome})` : ""}.`,
    toolText ? `Tools completed: ${toolText}.` : "",
    finding ? `Finding: ${finding}` : "",
    fixStatus ? `Recovery: ${fixStatus}.` : "",
  ].filter(Boolean);
  return { kind: "recovery_evidence", text: lines.join("\n") };
}

function operatorRunText(raw: string | null | undefined): string {
  const text = isStringValue(raw) ? raw.trim() : "";
  if (!text) return "";
  return summarizeRecoveryEvidence(text)?.text ?? text;
}

/** Parse YAML frontmatter block from a markdown string. */
type FrontmatterParseResult = { fm: Record<string, string> | null; body: string };

function parseFrontmatter(text: string): FrontmatterParseResult {
  const match = text.match(/^---\r?\n([\s\S]*?)\r?\n---\r?\n?([\s\S]*)$/);
  if (!match) return { fm: null, body: text };
  const fm: Record<string, string> = {};
  for (const line of match[1].split("\n")) {
    const sep = line.indexOf(":");
    if (sep === -1) continue;
    const key = line.slice(0, sep).trim();
    const val = line.slice(sep + 1).trim();
    if (key) fm[key] = val;
  }
  return { fm, body: match[2] };
}

/** Renders parsed YAML frontmatter as a compact key-value grid. */
function FrontmatterBox({ fm }: { fm: Record<string, string> }) {
  const entries = Object.entries(fm);
  if (entries.length === 0) return null;
  return (
    <div className="mb-3 rounded border border-[#2a2a2a] bg-[#060606] px-3 py-2">
      <p className="mb-1.5 font-mono text-[9px] uppercase tracking-widest text-[#555555]">Frontmatter</p>
      <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-0.5">
        {entries.map(([k, v]) => (
          <div key={k} className="contents">
            <dt className="font-mono text-[11px] text-[#666666] self-baseline">{k}</dt>
            <dd className="font-mono text-[11px] text-[#a0a0a0] break-all self-baseline">{v || <span className="text-[#444444]">—</span>}</dd>
          </div>
        ))}
      </dl>
    </div>
  );
}

type RunStatus = ContractRunStatus;
type LiveRun = {
  runId: string;
  skill: string;
  status: RunStatus;
  summary: string | null;
  taskId?: string | null;
  executionMode?: ExecutionMode;
  executionBackend?: ExecutionBackend;
  executionPhase?: ExecutionPhase;
  executionLabel?: string;
  executionVerified?: boolean;
  pendingInteractions?: Array<{
    kind?: "approval" | "elicitation";
    resume_token?: string;
    tool_name?: string;
    call_id?: string | null;
    message?: string;
    ts_ms?: number;
  }>;
  todoQueue?: Array<{
    id?: string;
    content?: string;
    status?: string;
    updated_at?: string;
  }>;
  subagentTasks?: Array<{
    id?: string;
    description?: string;
    subagent_type?: string;
    model?: string;
    status?: string;
    updated_at?: string;
  }>;
  bridgeProxy?: {
    mode?: string;
    status?: string;
    last_tool?: string | null;
    last_mcp_server?: string | null;
    last_mcp_tool?: string | null;
    call_count?: number;
    last_error?: string | null;
  } | null;
  executionLane?: string;
  executionProfileLabel?: string;
  executionProfileBlocked?: string | null;
  /** Latest `usage` NDJSON line for this run — absent until the provider closes a turn. */
  contextWindowUsage?: ContextWindowUsage | null;
};
type RuntimeToolEvent = {
  event_type?: string;
  harness_state?: string;
  interaction_kind?: string;
  resume_token?: string;
  checkpoint_ref?: string;
  interaction?: JsonObject | null;
  task_key?: string | null;
  tool_name?: string | null;
  call_id?: string | null;
  success?: boolean;
  message?: string;
  input?: unknown;
  ts_ms?: number;
};

type LiveRunTodoItem = NonNullable<LiveRun["todoQueue"]>[number];
type LiveRunSubagentTask = NonNullable<LiveRun["subagentTasks"]>[number];
type LiveRunPendingInteraction = NonNullable<LiveRun["pendingInteractions"]>[number];

function parseTodoQueue(value: JsonValue | undefined): LiveRunTodoItem[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => {
    if (!isRecordValue(item)) return [];
    return [{
      id: isStringValue(item.id) ? item.id : undefined,
      content: isStringValue(item.content) ? item.content : undefined,
      status: isStringValue(item.status) ? item.status : undefined,
      updated_at: isStringValue(item.updated_at) ? item.updated_at : undefined,
    }];
  });
}

function parseSubagentTasks(value: JsonValue | undefined): LiveRunSubagentTask[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => {
    if (!isRecordValue(item)) return [];
    return [{
      id: isStringValue(item.id) ? item.id : undefined,
      description: isStringValue(item.description) ? item.description : undefined,
      subagent_type: isStringValue(item.subagent_type) ? item.subagent_type : undefined,
      model: isStringValue(item.model) ? item.model : undefined,
      status: isStringValue(item.status) ? item.status : undefined,
      updated_at: isStringValue(item.updated_at) ? item.updated_at : undefined,
    }];
  });
}

function parsePendingInteractions(value: JsonValue | undefined): LiveRunPendingInteraction[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => {
    if (!isRecordValue(item)) return [];
    return [{
      kind: item.kind === "approval" || item.kind === "elicitation" ? item.kind : undefined,
      resume_token: isStringValue(item.resume_token) ? item.resume_token : undefined,
      tool_name: isStringValue(item.tool_name) ? item.tool_name : undefined,
      call_id: isStringValue(item.call_id) || item.call_id === null ? item.call_id : undefined,
      message: isStringValue(item.message) ? item.message : undefined,
      ts_ms: isNumberValue(item.ts_ms) ? item.ts_ms : undefined,
    }];
  });
}

function parseBridgeProxy(value: JsonValue | undefined): NonNullable<LiveRun["bridgeProxy"]> | null {
  if (!isRecordValue(value)) return null;
  return {
    mode: isStringValue(value.mode) ? value.mode : undefined,
    status: isStringValue(value.status) ? value.status : undefined,
    last_tool: isStringValue(value.last_tool) || value.last_tool === null ? value.last_tool : undefined,
    last_mcp_server: isStringValue(value.last_mcp_server) || value.last_mcp_server === null ? value.last_mcp_server : undefined,
    last_mcp_tool: isStringValue(value.last_mcp_tool) || value.last_mcp_tool === null ? value.last_mcp_tool : undefined,
    call_count: isNumberValue(value.call_count) ? value.call_count : undefined,
    last_error: isStringValue(value.last_error) || value.last_error === null ? value.last_error : undefined,
  };
}

/**
 * NDJSON `usage` payload → gauge input. A window of 0 or a foreign schema yields null so the
 * rail renders no ring rather than an empty-context 0%.
 */
function parseContextWindowUsage(value: JsonValue | undefined): ContextWindowUsage | null {
  if (!isRecordValue(value)) return null;
  if (value.schema !== "company_os.context_window_usage.v1") return null;
  const windowTokens = value.window_tokens;
  if (!isNumberValue(windowTokens) || windowTokens <= 0) return null;
  const sections = Array.isArray(value.sections)
    ? value.sections.flatMap((raw) => {
        if (!isRecordValue(raw)) return [];
        const section = isStringValue(raw.section) ? raw.section : "";
        if (!section) return [];
        return [{
          section,
          label: isStringValue(raw.label) ? raw.label : section,
          chars: isNumberValue(raw.chars) ? raw.chars : 0,
          tokens: isNumberValue(raw.tokens) ? raw.tokens : 0,
        }];
      })
    : [];
  // A provider count of 0 means "provider reported nothing", not "prompt was empty" — stay on the estimate.
  const providerTokens =
    isNumberValue(value.provider_prompt_tokens) && value.provider_prompt_tokens > 0
      ? value.provider_prompt_tokens
      : null;
  return {
    schema: "company_os.context_window_usage.v1",
    window_tokens: windowTokens,
    estimated_prompt_tokens: isNumberValue(value.estimated_prompt_tokens) ? value.estimated_prompt_tokens : 0,
    provider_prompt_tokens: providerTokens,
    compaction_threshold_percent: isNumberValue(value.compaction_threshold_percent)
      ? value.compaction_threshold_percent
      : 0.85,
    sections,
  };
}

function parseNotebookSources(value: JsonValue | undefined): NotebookSource[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => {
    if (!isRecordValue(item)) return [];
    if (
      !isStringValue(item.id) ||
      !isNumberValue(item.index) ||
      !isStringValue(item.title) ||
      !isStringValue(item.excerpt)
    ) return [];
    const matchedVia = Array.isArray(item.matchedVia)
      ? item.matchedVia.filter(isStringValue)
      : undefined;
    return [{
      id: item.id,
      index: item.index,
      title: item.title,
      excerpt: item.excerpt,
      artifactId: isStringValue(item.artifactId) || item.artifactId === null ? item.artifactId : undefined,
      memoryId: isStringValue(item.memoryId) || item.memoryId === null ? item.memoryId : undefined,
      sourceUri: isStringValue(item.sourceUri) || item.sourceUri === null ? item.sourceUri : undefined,
      mediaType: isStringValue(item.mediaType) || item.mediaType === null ? item.mediaType : undefined,
      chunkLabel: isStringValue(item.chunkLabel) || item.chunkLabel === null ? item.chunkLabel : undefined,
      matchedVia,
    }];
  });
}
type RunTimelinePhase =
  | "run_start"
  | "tool_start"
  | "tool_complete"
  | "tool_error"
  | "checkpoint"
  | "resume"
  | "run_status";
type RunTimelineEntry = {
  seq: number;
  runId: string;
  tsMs: number;
  phase: RunTimelinePhase;
  message: string;
  toolName?: string | null;
  callId?: string | null;
};
type ChatTranscriptItem =
  | { kind: "note"; key: string; note: StigNote; typing: boolean }
  | { kind: "tool"; key: string; event: RuntimeToolEvent }
  | { kind: "status"; key: string; text: string };

type AgentChatReplyState = {
  ok: boolean;
  reply?: string;
  at?: string;
  context_notes?: JsonValue;
  error?: string;
  outcome?: string;
  run_id?: string;
  skill?: string;
  status?: string;
  execution_mode?: string;
  worker_evidence?: boolean;
  execution_verified?: boolean;
  finalized?: boolean;
};

function formatTurnOrdinal(n: number): string {
  return `#${Math.max(1, Math.trunc(n))}`;
}

function extractRunOperationalMeta(
  meta: JsonObject | null,
): Pick<
  LiveRun,
  | "todoQueue"
  | "subagentTasks"
  | "bridgeProxy"
  | "executionLane"
  | "executionProfileLabel"
  | "executionProfileBlocked"
> {
  const m = meta ?? {};
  return {
    todoQueue: parseTodoQueue(m.todo_queue),
    subagentTasks: parseSubagentTasks(m.subagent_tasks),
    bridgeProxy: parseBridgeProxy(m.bridge_proxy),
    executionLane: isStringValue(m.execution_lane) ? m.execution_lane : undefined,
    executionProfileLabel:
      isStringValue(m.execution_profile_label) ? m.execution_profile_label : undefined,
    executionProfileBlocked:
      isStringValue(m.execution_profile_blocked)
        ? m.execution_profile_blocked
        : m.execution_profile_blocked === null
          ? null
          : undefined,
  };
}

function applyOperationalEventToLiveRun(prev: LiveRun, event: RuntimeToolEvent): LiveRun {
  const next: LiveRun = { ...prev };
  const tool = (event.tool_name ?? "").toLowerCase();
  const input = asObject(event.input);
  if (tool === "todowrite" && input && Array.isArray(input.todos)) {
    next.todoQueue = parseTodoQueue(input.todos);
  }
  if (tool === "subagent") {
    const item = {
      id: event.call_id ?? `subagent-${Date.now()}`,
      description: isStringValue(input?.prompt) ? input.prompt : "Subagent task",
      subagent_type: isStringValue(input?.subagent_type) ? input.subagent_type : undefined,
      model: isStringValue(input?.model) ? input.model : undefined,
      status: event.event_type === "tool_error" ? "failed" : event.event_type === "tool_complete" ? "completed" : "running",
      updated_at: new Date().toISOString(),
    };
    const curr = Array.isArray(next.subagentTasks) ? [...next.subagentTasks] : [];
    const idx = curr.findIndex((x) => x?.id === item.id);
    if (idx >= 0) curr[idx] = item;
    else curr.unshift(item);
    next.subagentTasks = curr.slice(0, 30);
  }
  if (tool === "callmcptool" || tool === "webfetch") {
    next.bridgeProxy = {
      ...next.bridgeProxy,
      mode: tool === "callmcptool" ? "proxy" : next.bridgeProxy?.mode ?? "local",
      status: event.event_type === "tool_error" ? "error" : "active",
      last_tool: event.tool_name ?? null,
      last_mcp_server: isStringValue(input?.server) ? input.server : next.bridgeProxy?.last_mcp_server ?? null,
      last_mcp_tool: isStringValue(input?.toolName) ? input.toolName : next.bridgeProxy?.last_mcp_tool ?? null,
      call_count: (next.bridgeProxy?.call_count ?? 0) + 1,
      last_error:
        event.event_type === "tool_error"
          ? event.message ?? null
          : next.bridgeProxy?.last_error ?? null,
    };
  }
  return next;
}

function extractTouchedPathsFromToolEvent(event: RuntimeToolEvent): string[] {
  const tool = (event.tool_name ?? "").toLowerCase();
  const input = asObject(event.input);
  const normalize = (p: string): string => p.replace(/\\/g, "/").replace(/^\/+/, "").trim();
  const out = new Set<string>();

  if (tool === "applypatch") {
    const raw = isStringValue(event.input) ? event.input : "";
    const re = /^\*\*\* (?:Add|Update) File:\s+(.+)$/gm;
    let m: RegExpExecArray | null = null;
    while ((m = re.exec(raw)) !== null) {
      const p = normalize(m[1] ?? "");
      if (p) out.add(p);
    }
  }
  if (tool === "editnotebook") {
    const p = isStringValue(input?.target_notebook) ? normalize(input.target_notebook) : "";
    if (p) out.add(p);
  }
  if (tool === "delete") {
    const p = isStringValue(input?.path) ? normalize(input.path) : "";
    if (p) out.add(p);
  }
  return Array.from(out);
}

function runFailureHint(summary: string | null | undefined): string | null {
  const s = (summary ?? "").trim();
  if (!s) return null;
  if (/llm unavailable for agentic execution/i.test(s)) {
    return "Worker could not reach an LLM provider. Configure OpenRouter/Ollama for execution.";
  }
  if (/no llm providers configured/i.test(s)) {
    return "No worker LLM provider configured.";
  }
  if (/no space left on device|os error 28/i.test(s)) {
    return "Host disk is full during execution.";
  }
  return null;
}

/** One tool row — shared by legacy transcript merge and Claude Code–style harness card. */
function OperatorTranscriptToolRow({ event }: { event: RuntimeToolEvent }) {
  const isErr =
    event.success === false || /error|fail|blocked|denied/i.test(event.message ?? "");
  const phase = formatRuntimeEventLabel(event).toUpperCase();
  const toolName = (event.tool_name ?? "").trim().toLowerCase();
  const surfaceLink = surfaceForToolEvent(event.tool_name, event.message);
  const memoryCitations =
    toolName === "company_memory_search"
      ? parseMemorySearchCitations(event.message)
      : [];
  const showInputPayload =
    !isInternalHarnessToolName(event.tool_name) && toolName !== "bash" && toolName !== "shell";
  const inputJson =
    event.input !== undefined && showInputPayload
      ? (() => {
          try {
            return JSON.stringify(event.input, null, 0);
          } catch {
            return null;
          }
        })()
      : null;
  return (
    <div className={cn("chat-tool-row", isErr && "chat-tool-row--error")}>
      <span
        className={cn(
          "mt-1 size-1.5 shrink-0 rounded-full",
          isErr ? "bg-[#8a3030]" : "bg-[#333333]",
        )}
        aria-hidden
      />
      <div className="min-w-0 flex-1">
        <p className="font-mono text-[11px] leading-tight">
          {event.tool_name ? (
            <span className="text-[#999999]">{event.tool_name}</span>
          ) : (
            <span>{phase}</span>
          )}
          {surfaceLink ? (
            <Link
              href={surfaceLink.href}
              className="ml-2 font-sans text-[10.5px] text-[#79b8ff] underline-offset-2 hover:underline"
            >
              {surfaceLink.label} →
            </Link>
          ) : null}
        </p>
        {event.message ? (
          <ScrollablePreviewText
            text={event.message}
            maxHeightClass={
              /worker reply:/i.test(event.message) || /typed-controller:/i.test(event.message)
                ? "max-h-[min(70vh,28rem)]"
                : "max-h-32"
            }
            className={cn(
              "mt-0.5 font-sans text-[11px] leading-snug",
              isErr ? "text-[#c45a5a]" : "text-[#666666]",
            )}
          />
        ) : null}
        {memoryCitations.length > 0 ? (
          <MemorySourceCitations citations={memoryCitations} className="mt-2" />
        ) : null}
        {inputJson ? (
          <details className="mt-1 group/payload">
            <summary className="cursor-pointer list-none font-sans text-[10px] text-[#444444] hover:text-[#777777] [&::-webkit-details-marker]:hidden">
              <span className="inline-flex items-center gap-0.5">
                <ChevronRight className="size-2.5 shrink-0 transition-transform group-open/payload:rotate-90" />
                input
              </span>
            </summary>
            <pre className="mt-1 max-h-24 overflow-auto rounded-md bg-[#0a0a0c] px-2 py-1.5 font-mono text-[10px] leading-snug text-[#666666]">
              {inputJson.length > 1200 ? `${inputJson.slice(0, 1200)}…` : inputJson}
            </pre>
          </details>
        ) : null}
      </div>
    </div>
  );
}

function OperatorHarnessTurnCard({
  items,
  thinking,
  thinkingLabel,
  chatPersona,
  notebookSources,
  onSourceClick,
}: {
  items: HarnessTurnItem[];
  thinking: boolean;
  thinkingLabel?: string | null;
  chatPersona: string;
  notebookSources?: NotebookSource[];
  onSourceClick?: (s: NotebookSource) => void;
}) {
  const renderText = useCallback((raw: string) => formatLiveAgentTranscriptText(raw), []);
  return (
    <div className="flex flex-col items-start gap-2">
      {items.length === 0 && thinking ? (
        <div className="flex items-center gap-2 px-1">
          <span className="size-1.5 shrink-0 animate-pulse rounded-full bg-[#555555]" aria-hidden />
          <p className="font-sans text-[13px] text-[#666666]">{thinkingLabel || `${chatPersona} is thinking…`}</p>
        </div>
      ) : null}
      {items.map((it, idx) => {
        if (it.kind === "tool") {
          if (shouldSuppressAgentChatToolEvent(it.event)) return null;
          return <OperatorTranscriptToolRow key={`h-tool-${it.seq}`} event={it.event} />;
        }
        const isLast = idx === items.length - 1;
        const streamCaret = thinking && isLast;
        return (
          <div key={`h-txt-${it.seq}`} className="chat-bubble chat-bubble--agent">
            <div className="nd-stream-assistant__body">
              <div className="min-w-0 flex-1">
                <MarkdownWithSourceFootnotes
                  text={renderText(it.text)}
                  sources={notebookSources}
                  onSourceClick={onSourceClick}
                />
              </div>
              {streamCaret ? (
                <span className="nd-stream-assistant__caret nd-stream-assistant__caret--pulse" aria-hidden />
              ) : null}
            </div>
          </div>
        );
      })}
    </div>
  );
}

const CHANNEL_STORAGE_KEY = "pc-ws-agent-channels-v2";

/** Workforce roster agent id — used to resolve `propertiesSelection.id` → canonical persona name for channel keys. */
const AGENT_REGISTRY_UUID_RE =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

type StigNote = { at: string; actor: string; text: string };

type ChannelPersist = { taskId: string; notes: StigNote[]; toolEvents?: RuntimeToolEvent[] };
type ChannelStore = Map<string, Record<string, ChannelPersist>>;

function loadChannels(companyId: string): Record<string, ChannelPersist> {
  const browserWindow = globalThis.window;
  if (!browserWindow) return {};
  try {
    const raw = browserWindow.sessionStorage.getItem(CHANNEL_STORAGE_KEY);
    if (!raw) return {};
    const all = parseChannelMap(JSON.parse(raw));
    return all.get(companyId) ?? {};
  } catch {
    return {};
  }
}

function saveChannel(companyId: string, persona: string, data: ChannelPersist) {
  const browserWindow = globalThis.window;
  if (!browserWindow) return;
  try {
    const raw = browserWindow.sessionStorage.getItem(CHANNEL_STORAGE_KEY);
    const all = parseChannelMap(raw ? JSON.parse(raw) : {});
    const company = all.get(companyId) ?? {};
    company[persona] = data;
    all.set(companyId, company);
    browserWindow.sessionStorage.setItem(CHANNEL_STORAGE_KEY, JSON.stringify(Object.fromEntries(all)));
  } catch {
    /* ignore */
  }
}

function parseNotesFromResponse(v: JsonValue | undefined): StigNote[] {
  if (!Array.isArray(v)) return [];
  const out: StigNote[] = [];
  for (const item of v) {
    if (!isRecordValue(item)) continue;
    const o = item;
    const text = isStringValue(o.text) ? o.text : "";
    if (!text) continue;
    const actor = isStringValue(o.actor) ? o.actor : "operator";
    if (actor !== "operator" && isWorkerDispatchRoutingStubText(text)) continue;
    out.push({
      at: isStringValue(o.at) ? o.at : "",
      actor,
      text,
    });
  }
  return out;
}

function parseRuntimeToolEvent(value: JsonValue): RuntimeToolEvent | null {
  if (!isRecordValue(value)) return null;
  return {
    event_type: isStringValue(value.event_type) ? value.event_type : undefined,
    harness_state: isStringValue(value.harness_state) ? value.harness_state : undefined,
    interaction_kind: isStringValue(value.interaction_kind) ? value.interaction_kind : undefined,
    resume_token: isStringValue(value.resume_token) ? value.resume_token : undefined,
    checkpoint_ref: isStringValue(value.checkpoint_ref) ? value.checkpoint_ref : undefined,
    interaction: asObject(value.interaction),
    task_key: isStringValue(value.task_key) || value.task_key === null ? value.task_key : undefined,
    tool_name: isStringValue(value.tool_name) || value.tool_name === null ? value.tool_name : undefined,
    call_id: isStringValue(value.call_id) || value.call_id === null ? value.call_id : undefined,
    success: isBooleanValue(value.success) ? value.success : undefined,
    message: isStringValue(value.message) ? value.message : undefined,
    input: Object.prototype.hasOwnProperty.call(value, "input") ? value.input : undefined,
    ts_ms: isNumberValue(value.ts_ms) ? value.ts_ms : undefined,
  };
}

function parseChannelMap(value: JsonValue): ChannelStore {
  const root = asObject(value);
  if (!root) return new Map();
  const out: ChannelStore = new Map();
  for (const [companyId, companyValue] of Object.entries(root)) {
    const company = asObject(companyValue);
    if (!company) continue;
    const channels: Record<string, ChannelPersist> = {};
    for (const [persona, entry] of Object.entries(company)) {
      const row = asObject(entry);
      const taskId = isStringValue(row?.taskId) ? row.taskId : null;
      if (!taskId) continue;
      const notes = parseNotesFromResponse(row?.notes);
      const toolEvents = Array.isArray(row?.toolEvents)
        ? row.toolEvents.flatMap((item) => {
            const event = parseRuntimeToolEvent(item);
            return event ? [event] : [];
          })
        : undefined;
      const channel: ChannelPersist = { taskId, notes };
      if (toolEvents && toolEvents.length > 0) channel.toolEvents = toolEvents;
      channels[persona] = channel;
    }
    if (Object.keys(channels).length > 0) out.set(companyId, channels);
  }
  return out;
}

function parseWorkspaceEntries(value: JsonValue | undefined): WorkspaceListEntry[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => {
    if (!isRecordValue(item) || !isStringValue(item.name) || !isStringValue(item.path)) return [];
    if (item.kind !== "dir" && item.kind !== "file") return [];
    return [{
      name: item.name,
      path: item.path,
      kind: item.kind,
      size_bytes: isNumberValue(item.size_bytes) || item.size_bytes === null ? item.size_bytes : undefined,
    }];
  });
}

function taskActivityTs(t: HsmTaskRow): number {
  const u = t.run?.updated_at;
  if (u) {
    const n = Date.parse(u);
    if (Number.isFinite(n)) return n;
  }
  return 0;
}

function findBestTaskForPersona(tasks: HsmTaskRow[], persona: string): string | null {
  const p = persona.trim();
  if (!p) return null;
  const matches = tasks.filter((t) => {
    const op = (t.owner_persona ?? "").trim();
    const cb = (t.checked_out_by ?? "").trim();
    return op === p || cb === p;
  });
  matches.sort((a, b) => {
    const d = taskActivityTs(b) - taskActivityTs(a);
    if (d !== 0) return d;
    return b.id.localeCompare(a.id);
  });
  return matches[0]?.id ?? null;
}

type AgentRow = {
  persona: string;
  registryId: string | null;
  liveCount: number;
  title: string | null;
  role: string | null;
};

function liveRunExecutionFromMeta(
  meta: JsonObject | null | undefined,
  status?: RunStatus,
): Pick<LiveRun, "executionMode" | "executionBackend" | "executionPhase" | "executionLabel"> {
  const exec = parseRunExecution(meta, status);
  return {
    executionMode: exec.mode,
    executionBackend: exec.backend,
    executionPhase: exec.phase,
    executionLabel: formatRunExecutionLabel(exec),
  };
}


function rowSubtitle(row: AgentRow): string {
  const t = row.title?.trim();
  const r = row.role?.trim();
  if (t && r && t.toLowerCase() !== r.toLowerCase()) return `${t} · ${r}`;
  if (t) return t;
  if (r) return r;
  return "";
}

function isoToMs(value: string): number {
  const ms = Date.parse(value);
  return Number.isFinite(ms) ? ms : 0;
}

function formatRuntimeEventLabel(event: RuntimeToolEvent): string {
  const isErr = event.success === false || /error|fail|blocked|denied/i.test(event.message ?? "");
  if (event.event_type === "tool_start_delta") return "tool input delta";
  if (event.event_type === "tool_start") return "tool start";
  return isErr ? "tool error" : "tool result";
}

function toolEventDedupeKey(e: RuntimeToolEvent): string {
  return `${e.ts_ms ?? 0}:${e.call_id ?? ""}:${e.event_type ?? ""}:${(e.message ?? "").slice(0, 120)}`;
}

/** Persisted tail + live stream: live wins on key collision (same turn updates). */
function mergeToolEventLists(persisted: RuntimeToolEvent[], live: RuntimeToolEvent[]): RuntimeToolEvent[] {
  const map = new Map<string, RuntimeToolEvent>();
  for (const e of persisted) map.set(toolEventDedupeKey(e), e);
  for (const e of live) map.set(toolEventDedupeKey(e), e);
  return [...map.values()];
}

function isBoilerplateToolMessage(m: string): boolean {
  const t = m.trim();
  if (!t) return true;
  if (/^model emitted tool call$/i.test(t)) return true;
  if (/^model streaming tool input$/i.test(t)) return true;
  if (/^tool started args=/i.test(t)) return true;
  if (/^tool started$/i.test(t)) return true;
  if (/^worker dispatch started$/i.test(t)) return true;
  if (/^tool input preview complete$/i.test(t)) return true;
  return false;
}

function isInternalHarnessToolName(name: string | null | undefined): boolean {
  const t = (name ?? "").trim().toLowerCase();
  if (!t) return false;
  return t === "worker_dispatch";
}

function isLikelyCompanionNarration(text: string): boolean {
  const t = text.trim().toLowerCase();
  if (!t) return false;
  if (t.includes("i’ll begin by inspecting the repository layout")) return true;
  if (t.includes("i'll begin by inspecting the repository layout")) return true;
  if (t.includes("let me kick things off with a quick ls")) return true;
  if (t.includes("i’ll stream the tool events")) return true;
  if (t.includes("i'll stream the tool events")) return true;
  return false;
}

/** One transcript row per tool invocation — collapses noisy start/result spam for the same `call_id`. */
function toolEventPhaseOrder(e: RuntimeToolEvent): number {
  if (e.event_type === "tool_start") return 0;
  if (e.event_type === "tool_start_delta") return 1;
  return 2;
}

function mergeRuntimeToolGroup(group: RuntimeToolEvent[]): RuntimeToolEvent {
  const ordered = [...group].sort((a, b) => {
    const d = (a.ts_ms ?? 0) - (b.ts_ms ?? 0);
    if (d !== 0) return d;
    return toolEventPhaseOrder(a) - toolEventPhaseOrder(b);
  });
  const first = ordered[0]!;
  const last = ordered[ordered.length - 1]!;
  const tool_name =
    ordered.map((x) => x.tool_name).find((n) => isStringValue(n) && n.trim().length > 0) ?? first.tool_name;
  const call_id = first.call_id;
  const anyErr = ordered.some(
    (x) => x.success === false || /error|fail|blocked|denied/i.test(x.message ?? ""),
  );
  const msgs = [...new Set(ordered.map((x) => x.message?.trim()).filter((m): m is string => !!m))];
  const substantive = msgs.filter((m) => !isBoilerplateToolMessage(m));
  const message = substantive.length > 0 ? substantive.join(" · ") : undefined;
  const firstInput = ordered.find(
    (x) =>
      (x.event_type === "tool_start" || x.event_type === "tool_start_delta") &&
      x.input !== undefined,
  )?.input;
  return {
    event_type: anyErr ? last.event_type : "tool_result",
    tool_name,
    call_id,
    success: !anyErr,
    message,
    input: firstInput,
    ts_ms: first.ts_ms,
    task_key: first.task_key,
  };
}

function mergeRuntimeToolEventsByCallId(events: RuntimeToolEvent[]): RuntimeToolEvent[] {
  const sorted = [...events].sort((a, b) => {
    const d = (a.ts_ms ?? 0) - (b.ts_ms ?? 0);
    if (d !== 0) return d;
    const po = toolEventPhaseOrder(a) - toolEventPhaseOrder(b);
    if (po !== 0) return po;
    return toolEventDedupeKey(a).localeCompare(toolEventDedupeKey(b));
  });

  const bare: RuntimeToolEvent[] = [];
  const byCall = new Map<string, RuntimeToolEvent[]>();
  for (const e of sorted) {
    const cid = (e.call_id ?? "").trim();
    if (!cid) {
      bare.push(e);
      continue;
    }
    const g = byCall.get(cid) ?? [];
    g.push(e);
    byCall.set(cid, g);
  }

  const folded: RuntimeToolEvent[] = [...bare];
  for (const group of byCall.values()) {
    folded.push(group.length === 1 ? group[0]! : mergeRuntimeToolGroup(group));
  }
  folded.sort((a, b) => {
    const d = (a.ts_ms ?? 0) - (b.ts_ms ?? 0);
    if (d !== 0) return d;
    return toolEventDedupeKey(a).localeCompare(toolEventDedupeKey(b));
  });
  return folded;
}

type WorkspaceListEntry = {
  name: string;
  path: string;
  kind: "dir" | "file";
  size_bytes?: number | null;
};

/** Open file in workspace rail: editable text, image preview, or opaque binary. */
type WorkspaceBrowserSelection =
  | { kind: "text"; path: string; name: string; content: string }
  | { kind: "image"; path: string; name: string; dataUrl: string; mimeType: string; byteLen: number }
  | { kind: "binary"; path: string; name: string; mimeType: string; byteLen: number };

function joinWorkspaceRel(cwd: string, name: string): string {
  const n = name.trim().replace(/\\/g, "/").replace(/^\/+/, "");
  if (!n) return cwd;
  return cwd ? `${cwd}/${n}` : n;
}

function isUnderRecycle(relPath: string): boolean {
  const p = relPath.replace(/\\/g, "/");
  return p === ".recycle" || p.startsWith(".recycle/");
}

function baseName(path: string): string {
  const p = path.replace(/\\/g, "/").replace(/\/+$/, "");
  if (!p) return path;
  const i = p.lastIndexOf("/");
  return i >= 0 ? p.slice(i + 1) : p;
}

function dirName(path: string): string {
  const p = path.replace(/\\/g, "/").replace(/\/+$/, "");
  if (!p) return "";
  const i = p.lastIndexOf("/");
  return i >= 0 ? p.slice(0, i) : "";
}

function WorkspaceRailFileBrowser({
  apiBase,
  companyId,
  focusPath,
  onFocusHandled,
}: {
  apiBase: string;
  companyId: string;
  focusPath?: string | null;
  onFocusHandled?: () => void;
}) {
  const [cwd, setCwd] = useState("");
  const [entries, setEntries] = useState<WorkspaceListEntry[]>([]);
  const [listRev, setListRev] = useState(0);
  const [loading, setLoading] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [selected, setSelected] = useState<WorkspaceBrowserSelection | null>(null);
  const [editContent, setEditContent] = useState("");
  const [showMdPreview, setShowMdPreview] = useState(false);
  const [ioBusy, setIoBusy] = useState<string | null>(null);
  const [createMode, setCreateMode] = useState<null | "file" | "folder">(null);
  const [createName, setCreateName] = useState("");

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setErr(null);
    void fetch(
      `${apiBase}/api/company/companies/${companyId}/workspace/list?path=${encodeURIComponent(cwd)}`,
    )
      .then(async (r) => {
        const raw = await r.json().catch(() => ({}));
        const j = asObject(raw);
        const error = isStringValue(j?.error) ? j.error : undefined;
        const entries = parseWorkspaceEntries(j?.entries);
        if (!r.ok) throw new Error(error ?? r.statusText);
        if (!cancelled) setEntries(entries);
      })
      .catch((e) => {
        if (!cancelled) setErr(e instanceof Error ? e.message : String(e));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [apiBase, companyId, cwd, listRev]);

  useEffect(() => {
    if (selected?.kind === "text") {
      setEditContent(selected.content);
      setShowMdPreview(false);
    } else {
      setEditContent("");
    }
  }, [selected]);

  const sortedEntries = useMemo(() => {
    const out = [...entries];
    out.sort((a, b) => {
      const aRec = a.kind === "dir" && a.name === ".recycle" ? 1 : 0;
      const bRec = b.kind === "dir" && b.name === ".recycle" ? 1 : 0;
      if (aRec !== bRec) return bRec - aRec;
      const ad = a.kind === "dir" ? 1 : 0;
      const bd = b.kind === "dir" ? 1 : 0;
      if (ad !== bd) return bd - ad;
      return a.name.localeCompare(b.name, undefined, { sensitivity: "base" });
    });
    return out;
  }, [entries]);

  const openFile = useCallback(
    async (path: string, name: string) => {
      setErr(null);
      try {
        const r = await fetch(
          `${apiBase}/api/company/companies/${companyId}/workspace/file?path=${encodeURIComponent(path)}`,
        );
        const raw = await r.json().catch(() => ({}));
        const j = asObject(raw);
        const error = isStringValue(j?.error) ? j.error : undefined;
        if (!r.ok) throw new Error(error ?? r.statusText);
        const enc = isStringValue(j?.encoding) ? j.encoding : "utf-8";
        if (enc === "base64") {
          const b64 = isStringValue(j?.content_base64) ? j.content_base64 : "";
          const mime = isStringValue(j?.mime_type) ? j.mime_type : "application/octet-stream";
          const byteLen = isNumberValue(j?.byte_len) ? j.byte_len : 0;
          if (mime.startsWith("image/")) {
            setSelected({
              kind: "image",
              path,
              name,
              mimeType: mime,
              byteLen,
              dataUrl: `data:${mime};base64,${b64}`,
            });
          } else {
            setSelected({ kind: "binary", path, name, mimeType: mime, byteLen });
          }
        } else {
          const content = isStringValue(j?.content) ? j.content : "";
          setSelected({ kind: "text", path, name, content });
        }
      } catch (e) {
        setErr(e instanceof Error ? e.message : String(e));
      }
    },
    [apiBase, companyId],
  );

  useEffect(() => {
    if (!focusPath) return;
    const p = focusPath.trim().replace(/^\/+/, "");
    if (!p) {
      onFocusHandled?.();
      return;
    }
    const file = baseName(p);
    void openFile(p, file)
      .catch(() => {
        setCwd(dirName(p));
      })
      .finally(() => {
        onFocusHandled?.();
      });
  }, [focusPath, onFocusHandled, openFile]);

  const saveFile = useCallback(async () => {
    if (!selected || selected.kind !== "text") return;
    setIoBusy("save");
    setErr(null);
    try {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/workspace/file`, {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ path: selected.path, content: editContent }),
      });
      const raw = await r.json().catch(() => ({}));
      const j = asObject(raw);
      const error = isStringValue(j?.error) ? j.error : undefined;
      if (!r.ok) throw new Error(error ?? r.statusText);
      setSelected({ kind: "text", path: selected.path, name: selected.name, content: editContent });
      setListRev((n) => n + 1);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setIoBusy(null);
    }
  }, [apiBase, companyId, editContent, selected]);

  const trashFile = useCallback(async () => {
    if (!selected) return;
    if (!window.confirm(`Move “${selected.name}” to the recycle folder (.recycle)?`)) return;
    setIoBusy("trash");
    setErr(null);
    try {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/workspace/file/trash`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ path: selected.path }),
      });
      const raw = await r.json().catch(() => ({}));
      const j = asObject(raw);
      const error = isStringValue(j?.error) ? j.error : undefined;
      if (!r.ok) throw new Error(error ?? r.statusText);
      setSelected(null);
      setListRev((n) => n + 1);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setIoBusy(null);
    }
  }, [apiBase, companyId, selected]);

  const purgeFile = useCallback(async () => {
    if (!selected || !isUnderRecycle(selected.path)) return;
    if (!window.confirm(`Permanently delete “${selected.name}”? This cannot be undone.`)) return;
    setIoBusy("purge");
    setErr(null);
    try {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/workspace/file/delete`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ path: selected.path }),
      });
      const raw = await r.json().catch(() => ({}));
      const j = asObject(raw);
      const error = isStringValue(j?.error) ? j.error : undefined;
      if (!r.ok) throw new Error(error ?? r.statusText);
      setSelected(null);
      setListRev((n) => n + 1);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setIoBusy(null);
    }
  }, [apiBase, companyId, selected]);

  const openRecycleBin = useCallback(async () => {
    setErr(null);
    try {
      const mk = await fetch(`${apiBase}/api/company/companies/${companyId}/workspace/mkdir`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ path: ".recycle" }),
      });
      const raw = await mk.json().catch(() => ({}));
      const j = asObject(raw);
      const error = isStringValue(j?.error) ? j.error : undefined;
      if (!mk.ok) throw new Error(error ?? mk.statusText);
      setCwd(".recycle");
      setSelected(null);
      setCreateMode(null);
      setCreateName("");
      setListRev((n) => n + 1);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    }
  }, [apiBase, companyId]);

  const submitCreate = useCallback(async () => {
    const name = createName.trim();
    if (!name) {
      setErr("Name required.");
      return;
    }
    const rel = joinWorkspaceRel(cwd, name);
    setIoBusy(createMode === "file" ? "create_file" : "mkdir");
    setErr(null);
    try {
      if (createMode === "folder") {
        const r = await fetch(`${apiBase}/api/company/companies/${companyId}/workspace/mkdir`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ path: rel }),
        });
        const raw = await r.json().catch(() => ({}));
        const j = asObject(raw);
        const error = isStringValue(j?.error) ? j.error : undefined;
        if (!r.ok) throw new Error(error ?? r.statusText);
        setCreateMode(null);
        setCreateName("");
        setListRev((n) => n + 1);
      } else {
        const r = await fetch(`${apiBase}/api/company/companies/${companyId}/workspace/file`, {
          method: "PUT",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ path: rel, content: "" }),
        });
        const raw = await r.json().catch(() => ({}));
        const j = asObject(raw);
        const error = isStringValue(j?.error) ? j.error : undefined;
        if (!r.ok) throw new Error(error ?? r.statusText);
        setCreateMode(null);
        setCreateName("");
        const base = name.split("/").pop() ?? name;
        setListRev((n) => n + 1);
        await openFile(rel, base);
      }
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setIoBusy(null);
    }
  }, [apiBase, companyId, createMode, createName, cwd, openFile]);

  const crumbs = cwd ? cwd.split("/").filter(Boolean) : [];
  const inRecycle = isUnderRecycle(cwd);
  const dirty = selected?.kind === "text" && editContent !== selected.content;

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="shrink-0 border-b border-[#222222] px-3 py-2">
        <div className="flex flex-wrap items-center gap-1 font-mono text-[10px] text-[#888888]">
          <button
            type="button"
            className="rounded px-1 text-[#c8c8c8] hover:bg-white/[0.06]"
            onClick={() => {
              setCwd("");
              setSelected(null);
              setCreateMode(null);
              setCreateName("");
            }}
          >
            workspace
          </button>
          {crumbs.map((seg, i) => {
            const prefix = crumbs.slice(0, i + 1).join("/");
            return (
              <span key={prefix} className="flex items-center gap-1">
                <ChevronRight className="size-3 text-[#555555]" aria-hidden />
                <button
                  type="button"
                  className="rounded px-1 text-[#c8c8c8] hover:bg-white/[0.06]"
                  onClick={() => {
                    setCwd(prefix);
                    setSelected(null);
                    setCreateMode(null);
                    setCreateName("");
                  }}
                >
                  {seg}
                </button>
              </span>
            );
          })}
        </div>
        {!selected ? (
          <div className="mt-2.5 flex w-full gap-2">
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={!!ioBusy}
              title="Create a new file in the current folder"
              className="h-8 min-w-0 flex-1 justify-center gap-1.5 border-[#2a2a2a] bg-[#0a0a0a] px-1.5 font-mono text-[9px] font-normal uppercase leading-tight tracking-wide text-[#b8b8b8] hover:border-[#3d3d3d] hover:bg-white/[0.04] hover:text-[#e8e8e8]"
              onClick={() => {
                setCreateMode("file");
                setCreateName("");
              }}
            >
              <FilePlus className="size-3.5 shrink-0 opacity-80" strokeWidth={1.5} aria-hidden />
              <span className="text-center">New file</span>
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={!!ioBusy}
              title="Create a new folder"
              className="h-8 min-w-0 flex-1 justify-center gap-1.5 border-[#2a2a2a] bg-[#0a0a0a] px-1.5 font-mono text-[9px] font-normal uppercase leading-tight tracking-wide text-[#b8b8b8] hover:border-[#3d3d3d] hover:bg-white/[0.04] hover:text-[#e8e8e8]"
              onClick={() => {
                setCreateMode("folder");
                setCreateName("");
              }}
            >
              <FolderPlus className="size-3.5 shrink-0 opacity-80" strokeWidth={1.5} aria-hidden />
              <span className="text-center">New folder</span>
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={!!ioBusy}
              title="Open .recycle folder"
              className="h-8 min-w-0 flex-1 justify-center gap-1.5 border-[#2a2a2a] bg-[#0a0a0a] px-1.5 font-mono text-[9px] font-normal uppercase leading-tight tracking-wide text-[#b8b8b8] hover:border-[#3d3d3d] hover:bg-white/[0.04] hover:text-[#e8e8e8]"
              onClick={() => void openRecycleBin()}
            >
              <Trash2 className="size-3.5 shrink-0 opacity-70" strokeWidth={1.5} aria-hidden />
              <span className="text-center">Recycle</span>
            </Button>
          </div>
        ) : null}
        {createMode && !selected ? (
          <div className="mt-2 flex flex-wrap items-end gap-2">
            <div className="min-w-0 flex-1">
              <label className="mb-0.5 block font-mono text-[9px] uppercase tracking-wide text-[#666666]">
                {createMode === "file" ? "File name (under current folder)" : "Folder name"}
              </label>
              <Input
                value={createName}
                onChange={(e) => setCreateName(e.target.value)}
                placeholder={createMode === "file" ? "notes.md" : "my-folder"}
                className="h-8 border-[#333333] bg-black font-mono text-xs text-[#e8e8e8]"
                onKeyDown={(e) => {
                  if (e.key === "Enter") void submitCreate();
                }}
              />
            </div>
            <Button
              type="button"
              size="sm"
              disabled={!!ioBusy}
              className="h-8 border-[#333333] bg-black font-mono text-[10px] uppercase tracking-wide text-[#e8e8e8] hover:bg-white/[0.08]"
              onClick={() => void submitCreate()}
            >
              Create
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className="h-8 font-mono text-[10px] uppercase tracking-wide text-[#666666]"
              onClick={() => {
                setCreateMode(null);
                setCreateName("");
              }}
            >
              Cancel
            </Button>
          </div>
        ) : null}
        {selected ? (
          <div className="mt-2.5 space-y-2.5">
            <div className="flex flex-col gap-2 sm:flex-row sm:items-start sm:justify-between">
              <p
                className="min-w-0 font-mono text-[10px] leading-snug text-[#999999] sm:max-w-[min(100%,14rem)] sm:truncate"
                title={selected.path}
              >
                {isUnderRecycle(selected.path) ? (
                  <span className="text-[#D4A843]">.recycle · </span>
                ) : null}
                <span className="break-all text-[#c8c8c8] sm:break-normal">{selected.name}</span>
                {dirty ? (
                  <span className="ml-2 font-mono text-[9px] uppercase tracking-wide text-[#D4A843]">
                    unsaved
                  </span>
                ) : null}
              </p>
              <div className="flex shrink-0 flex-wrap items-stretch justify-end gap-2">
                {selected.kind === "text" ? (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={!!ioBusy || !dirty}
                    className="h-8 border-[#2a2a2a] bg-[#0a0a0a] px-3 font-mono text-[10px] font-normal uppercase tracking-wide text-[#d0d0d0] hover:border-[#3d3d3d] hover:bg-white/[0.04] disabled:border-[#222222] disabled:text-[#555555]"
                    onClick={() => void saveFile()}
                  >
                    Save
                  </Button>
                ) : null}
                {!isUnderRecycle(selected.path) ? (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={!!ioBusy}
                    className="h-8 border-[#2a2a2a] bg-[#0a0a0a] px-3 font-mono text-[10px] font-normal uppercase tracking-wide text-[#d0d0d0] hover:border-[#3d3d3d] hover:bg-white/[0.04]"
                    onClick={() => void trashFile()}
                  >
                    To recycle
                  </Button>
                ) : (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={!!ioBusy}
                    className="h-8 border-[#5c4a2a] bg-[#0a0a0a] px-3 font-mono text-[10px] font-normal uppercase tracking-wide text-[#D4A843] hover:border-[#7a6230] hover:bg-[#14100a]"
                    onClick={() => void purgeFile()}
                  >
                    Purge
                  </Button>
                )}
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  className="h-8 border-[#2a2a2a] bg-[#0a0a0a] px-3 font-mono text-[10px] font-normal uppercase tracking-wide text-[#888888] hover:border-[#3d3d3d] hover:bg-white/[0.04] hover:text-[#c8c8c8]"
                  onClick={() => setSelected(null)}
                >
                  Close
                </Button>
              </div>
            </div>
            {selected.kind === "text" ? (
              <>
                <Textarea
                  value={editContent}
                  onChange={(e) => setEditContent(e.target.value)}
                  rows={14}
                  spellCheck={false}
                  className="min-h-[200px] resize-y border border-[#2a2a2a] bg-[#050505] font-mono text-[12px] leading-relaxed text-[#e8e8e8] shadow-none placeholder:text-[#555555] focus-visible:border-[#4a4a4a] focus-visible:ring-0 focus-visible:ring-offset-0"
                  aria-label="File contents"
                />
                {/\.md$/i.test(selected.name) ? (
                  <div className="flex items-center gap-2 border-t border-[#1f1f1f] pt-2">
                    <button
                      type="button"
                      onClick={() => setShowMdPreview((v) => !v)}
                      className={cn(
                        "flex items-center gap-1.5 rounded px-2 py-0.5 font-mono text-[10px] uppercase tracking-wide transition-colors",
                        showMdPreview
                          ? "bg-white/[0.07] text-[#c8c8c8]"
                          : "text-[#555555] hover:text-[#888888]",
                      )}
                    >
                      <span
                        className={cn(
                          "inline-block size-2 rounded-full transition-colors",
                          showMdPreview ? "bg-[#4a9eff]" : "bg-[#333333]",
                        )}
                      />
                      Preview
                    </button>
                    <span className="font-mono text-[9px] uppercase tracking-wide text-[#3a3a3a]">.md</span>
                  </div>
                ) : null}
                {/\.md$/i.test(selected.name) && showMdPreview ? (() => {
                  const { fm, body } = parseFrontmatter(editContent);
                  return (
                    <div className="max-h-72 overflow-y-auto rounded border border-[#1e1e1e] bg-[#070707] p-3">
                      {fm ? <FrontmatterBox fm={fm} /> : null}
                      <WorkspaceMarkdownBody text={body} />
                    </div>
                  );
                })() : null}
              </>
            ) : selected.kind === "image" ? (
              <div className="space-y-2 rounded-sm border border-[#2a2a2a] bg-[#080808] p-3">
                <p className="font-mono text-[10px] uppercase tracking-wide text-[#666666]">
                  {selected.mimeType} · {(selected.byteLen / 1024).toFixed(1)} KiB · not editable here
                </p>
                <img
                  src={selected.dataUrl}
                  alt={selected.name}
                  className="max-h-[min(50vh,420px)] w-auto max-w-full rounded-sm object-contain"
                />
              </div>
            ) : (
              <div className="rounded-sm border border-[#2a2a2a] bg-[#080808] px-3 py-6 text-center">
                <p className="font-mono text-[11px] leading-relaxed text-[#999999]">
                  Binary file ({selected.mimeType})
                </p>
                <p className="mt-1 font-mono text-[10px] text-[#666666]">
                  {(selected.byteLen / 1024).toFixed(1)} KiB — open on disk or use a desktop tool. You can still move
                  to recycle or purge.
                </p>
              </div>
            )}
          </div>
        ) : null}
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto">
        {err ? (
          <p className="p-3 font-mono text-[10px] uppercase tracking-wide text-[#D4A843]">[ERROR: {err}]</p>
        ) : null}
        {loading ? (
          <p className="p-3 font-mono text-[10px] uppercase tracking-wide text-[#666666]">[LOADING…]</p>
        ) : null}
        {!selected && !loading ? (
          <ul className="divide-y divide-[#1a1a1a]">
            {inRecycle ? (
              <li className="px-3 py-2 font-mono text-[10px] uppercase tracking-wide text-[#666666]">
                Recovered names include a timestamp prefix. Delete permanently to remove.
              </li>
            ) : null}
            {sortedEntries.length === 0 ? (
              <li className="px-3 py-4 text-center text-xs text-[#666666]">Empty folder</li>
            ) : (
              sortedEntries.map((e) => (
                <li key={e.path}>
                  <button
                    type="button"
                    className="flex w-full items-center gap-2 px-3 py-2.5 text-left transition-colors hover:bg-white/[0.04]"
                    onClick={() => {
                      if (e.kind === "dir") {
                        setCwd(e.path);
                        setSelected(null);
                        setCreateMode(null);
                        setCreateName("");
                      } else {
                        void openFile(e.path, e.name);
                      }
                    }}
                  >
                    {e.kind === "dir" ? (
                      <FolderOpen
                        className={cn(
                          "size-4 shrink-0",
                          e.name === ".recycle" ? "text-[#D4A843]" : "text-[#888888]",
                        )}
                        strokeWidth={1.5}
                      />
                    ) : (
                      <FileText className="size-4 shrink-0 text-[#666666]" strokeWidth={1.5} />
                    )}
                    <span className="min-w-0 flex-1 truncate font-mono text-[12px] text-[#e8e8e8]">
                      {e.name}
                    </span>
                  </button>
                </li>
              ))
            )}
          </ul>
        ) : null}
      </div>
    </div>
  );
}

/** True when this persona has active work: run in flight, lease, or in-progress task state. */
function isPersonaWorking(tasks: HsmTaskRow[], persona: string): boolean {
  const p = persona.trim();
  if (!p) return false;
  for (const t of tasks) {
    const op = (t.owner_persona ?? "").trim();
    const cb = (t.checked_out_by ?? "").trim();
    const forPersona = op === p || cb === p;
    if (!forPersona) continue;
    const runSt = (t.run?.status ?? "").toLowerCase();
    if (runSt === "running") return true;
    if (cb === p) return true;
    const st = (t.state ?? "").toLowerCase();
    if (/progress|doing|in_progress|in progress/.test(st)) return true;
  }
  return false;
}

export function WorkspaceRightRail() {
  const { apiBase, companyId, companies, propertiesSelection, setPropertiesSelection, refreshWorkspace } = useWorkspace();
  const companySlug = companies.find((company) => company.id === companyId)?.slug;
  const qc = useQueryClient();

  const { data: agents = [], isLoading: agentsLoading } = useCompanyAgents(apiBase, companyId);
  const { data: tasks = [], isLoading: tasksLoading } = useCompanyTasks(apiBase, companyId);
  const { data: notebookArtifacts = [] } = useMemoryArtifacts(apiBase, companyId);
  const notebookSourceCount = indexedArtifacts(notebookArtifacts).length;

  const [channels, setChannels] = useState<Record<string, ChannelPersist>>({});
  const [draft, setDraft] = useState("");
  const [sendErr, setSendErr] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const [refining, setRefining] = useState(false);
  const [refinementPreview, setRefinementPreview] = useState<{
    original: string;
    refined: string;
    model?: string;
  } | null>(null);
  const [refinementUndo, setRefinementUndo] = useState<string | null>(null);
  const [thinking, setThinking] = useState(false);
  const [thinkingLabel, setThinkingLabel] = useState<string | null>(null);
  const [liveRuntime, setLiveRuntime] = useState<{ label: string; demoLine?: string; smallModelDemo?: boolean } | null>(null);
  /** Token / partial assistant text from NDJSON stream (OpenRouter deltas or future worker tokens). */
  const [streamAssistantBuf, setStreamAssistantBuf] = useState("");
  const [typeoutNote, setTypeoutNote] = useState<StigNote | null>(null);
  const [typeoutIdx, setTypeoutIdx] = useState(0);
  const [liveRun, setLiveRun] = useState<LiveRun | null>(null);
  const [liveToolEvents, setLiveToolEvents] = useState<RuntimeToolEvent[]>([]);
  const liveToolEventsRef = useRef<RuntimeToolEvent[]>([]);
  /** Last resolved roster persona for this agent session — survives transient `focusedPersona === ""` during query refetch. */
  const agentChatPersonaRef = useRef("");
  const prevAgentSessionIdRef = useRef<string>("");
  const [runTimeline, setRunTimeline] = useState<RunTimelineEntry[]>([]);
  const [runNeedsApproval, setRunNeedsApproval] = useState(false);
  const [runActionBusy, setRunActionBusy] = useState(false);
  const [runActionErr, setRunActionErr] = useState<string | null>(null);
  const [railTab, setRailTab] = useState<"agents" | "files" | "sources">("agents");
  const [turnNotebookSources, setTurnNotebookSources] = useState<NotebookSource[]>([]);
  const [highlightedSourceId, setHighlightedSourceId] = useState<string | null>(null);
  const [fileBrowserFocusPath, setFileBrowserFocusPath] = useState<string | null>(null);
  /** Set when the server compacted the note history on the last send. */
  const [compactionBanner, setCompactionBanner] = useState<{
    notesCompacted: number;
    notesKept: number;
  } | null>(null);
  /** Run summary / timeline / task actions — collapsed by default; transcript carries stream + tools. */
  const [runHarnessOpen, setRunHarnessOpen] = useState(false);
  /** Credentials detected as missing from tool-error events in the current turn. */
  const [missingCredentials, setMissingCredentials] = useState<{ provider: string; toolName: string; id: string }[]>([]);
  /** Specialist invite pending confirmation — set when agent emits @invite: or operator types "invite <persona>". */
  const [pendingInvite, setPendingInvite] = useState<{ persona: string; reason: string } | null>(null);
  /** Whether a second specialist stream is currently running. */
  const [specialistRunning, setSpecialistRunning] = useState(false);
  /** Label shown while specialist is streaming (the invited persona name). */
  const [specialistPersona, setSpecialistPersona] = useState<string | null>(null);
  const chatInputRef = useRef<HTMLTextAreaElement>(null);
  const chatScrollRef = useRef<HTMLDivElement | null>(null);
  const pollingRef = useRef<ReturnType<typeof setInterval> | null>(null);
  const runPollingRef = useRef<ReturnType<typeof setInterval> | null>(null);
  const runtimeEventSourceRef = useRef<EventSource | null>(null);
  const runtimeSeenRef = useRef<Set<string>>(new Set());
  const timelineSeqRef = useRef(0);
  const timelineRunRef = useRef<string | null>(null);
  const timelineStatusRef = useRef<RunStatus | null>(null);
  const typeoutTimerRef = useRef<ReturnType<typeof setInterval> | null>(null);
  /** Coalesce NDJSON token updates to one React commit per animation frame. */
  const streamAppendAccRef = useRef("");
  const streamAppendRafRef = useRef<number | null>(null);
  /** Claude Code–style single turn: tools + streaming text in arrival order. */
  const turnHarnessRef = useRef(new AgentChatTurnHarness());
  const [harnessUiVersion, setHarnessUiVersion] = useState(0);
  /** Reassembles Anthropic `tool_use` blocks from `stream_event` (synthetic runtime mirror). */
  const toolWireAssemblerRef = useRef(new AnthropicToolUseWireAssembler());
  /** Skip duplicate harness rows when both Anthropic wire + `runtime` carry the same tool. */
  const harnessToolDedupeRef = useRef<Set<string>>(new Set());

  useEffect(() => {
    liveToolEventsRef.current = liveToolEvents;
  }, [liveToolEvents]);

  const resetStreamAppend = useCallback(() => {
    streamAppendAccRef.current = "";
    if (streamAppendRafRef.current != null) {
      cancelAnimationFrame(streamAppendRafRef.current);
      streamAppendRafRef.current = null;
    }
    setStreamAssistantBuf("");
  }, []);

  const flushStreamAppendNow = useCallback(() => {
    if (streamAppendRafRef.current != null) {
      cancelAnimationFrame(streamAppendRafRef.current);
      streamAppendRafRef.current = null;
    }
    setStreamAssistantBuf(streamAppendAccRef.current);
    setHarnessUiVersion((v) => v + 1);
  }, []);

  const scheduleStreamAppend = useCallback((chunk: string) => {
    if (!chunk) return;
    streamAppendAccRef.current += chunk;
    turnHarnessRef.current.appendTextDelta(chunk);
    if (streamAppendRafRef.current != null) return;
    streamAppendRafRef.current = requestAnimationFrame(() => {
      streamAppendRafRef.current = null;
      setStreamAssistantBuf(streamAppendAccRef.current);
      setHarnessUiVersion((v) => v + 1);
    });
  }, []);

  useEffect(() => {
    if (!companyId) {
      setChannels({});
      return;
    }
    setChannels(loadChannels(companyId));
  }, [companyId]);

  useEffect(() => {
    if (!companyId) setRailTab("agents");
  }, [companyId]);

  // Typeout animation — live-streams agent reply character by character
  useEffect(() => {
    if (!typeoutNote) return;
    setTypeoutIdx(0);
    typeoutTimerRef.current = setInterval(() => {
      setTypeoutIdx((i) => {
        const next = i + 4;
        if (next >= typeoutNote.text.length) {
          if (typeoutTimerRef.current) clearInterval(typeoutTimerRef.current);
          return typeoutNote.text.length;
        }
        return next;
      });
    }, 18);
    return () => { if (typeoutTimerRef.current) clearInterval(typeoutTimerRef.current); };
  }, [typeoutNote]);


  const rows = useMemo((): AgentRow[] => {
    const m = new Map<string, AgentRow>();
    for (const a of agents) {
      if (a.status === "terminated") continue;
      const name = a.name.trim();
      if (!name) continue;
      m.set(name, {
        persona: name,
        registryId: a.id,
        liveCount: 0,
        title: a.title?.trim() || null,
        role: a.role?.trim() || null,
      });
    }

    // Build a slug→template lookup for ghost enrichment
    const templateBySlug = new Map(
      AGENT_TEMPLATES.map((t) => [t.name.toLowerCase(), t]),
    );
    // Also index by common slug variants: "marketing-agent" → "maya" etc.
    // We match on normalized slug (strip hyphens/underscores, lowercase)
    const templateByNorm = new Map(
      AGENT_TEMPLATES.map((t) => [t.name.toLowerCase().replace(/[-_]/g, ""), t]),
    );

    for (const t of tasks) {
      const id = (t.owner_persona ?? t.checked_out_by ?? "").trim();
      if (!id) continue;
      if (!m.has(id)) {
        // Try to match against known templates
        const slug = id.toLowerCase();
        const norm = slug.replace(/[-_]/g, "");
        const tpl = templateBySlug.get(slug) ?? templateByNorm.get(norm) ?? null;
        m.set(id, {
          persona: id,
          registryId: null,
          liveCount: 0,
          title: tpl?.title ?? null,
          role: tpl?.role ?? null,
        });
      }
      const row = m.get(id)!;
      if (t.checked_out_by || /progress|doing|active/i.test(t.state)) row.liveCount += 1;
    }

    // Only show roster agents — ghost task-assignee slugs have no chat endpoint
    return [...m.values()]
      .filter((r) => r.registryId !== null)
      .sort((a, b) => a.persona.localeCompare(b.persona));
  }, [agents, tasks]);

  /** Canonical roster name — must match `rows[].persona` / `saveChannel` keys (UUID id alone would orphan session notes). */
  const focusedPersona = useMemo(() => {
    if (propertiesSelection?.kind !== "agent") return "";
    const name = (propertiesSelection.name ?? "").trim();
    const id = (propertiesSelection.id ?? "").trim();
    if (name && rows.some((r) => r.persona === name)) return name;
    if (AGENT_REGISTRY_UUID_RE.test(id)) {
      const hit = agents.find((a) => a.id === id);
      const n = hit?.name?.trim();
      if (n) return n;
    }
    return (name || id).trim();
  }, [propertiesSelection, rows, agents]);

  /** Stable while the same agent row is selected — do not use `focusedPersona` here (it can go "" during refetch). */
  const agentSessionKey =
    propertiesSelection?.kind === "agent" ? (propertiesSelection.id ?? "").trim() : "";

  if (agentSessionKey !== prevAgentSessionIdRef.current) {
    prevAgentSessionIdRef.current = agentSessionKey;
    agentChatPersonaRef.current = "";
  }
  if (propertiesSelection?.kind !== "agent") {
    agentChatPersonaRef.current = "";
  } else if (focusedPersona) {
    agentChatPersonaRef.current = focusedPersona;
  }
  const chatPersona =
    propertiesSelection?.kind === "agent"
      ? (focusedPersona || agentChatPersonaRef.current).trim()
      : "";

  useEffect(() => {
    if (!companyId) {
      setThinkingLabel(null);
      return;
    }
    let active = true;
    const storageKey = `hsm:dsh-status-label:${companyId}`;
    const refresh = async () => {
      const response = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/dsh-adaptations`),
        { cache: "no-store", credentials: "include" },
      );
      if (!response.ok) return;
      const body = asObject(await response.json().catch(() => ({})));
      const adaptations = asArray(body?.adaptations)
        .map((item) => asObject(item))
        .filter((item): item is JsonObject => item !== null);
      const available = adaptations.some(
        (item) => item.adaptation_id === "dsh/ui-status-label" && item.lifecycle === "available",
      );
      if (active) setThinkingLabel(available ? (localStorage.getItem(storageKey)?.slice(0, 80) || "Mapping the company…") : null);
    };
    const onLabel = (event: Event) => {
      if (!(event instanceof CustomEvent)) return;
      const detail = asObject(event.detail);
      const detailValue = detail?.["value"];
      if (detail?.companyId === companyId && isStringValue(detailValue)) {
        setThinkingLabel(String(detailValue).slice(0, 80));
      }
    };
    window.addEventListener("hsm:dsh-status-label", onLabel);
    void refresh();
    return () => {
      active = false;
      window.removeEventListener("hsm:dsh-status-label", onLabel);
    };
  }, [apiBase, companyId]);

  const activeAgentTaskId = chatPersona ? (channels[chatPersona]?.taskId ?? "").trim() : "";
  const activeTaskTitle = activeAgentTaskId
    ? (tasks.find((t) => t.id === activeAgentTaskId)?.title ?? "").trim()
    : "";

  const dictation = useOperatorDictation({
    companyId: companyId ?? "",
    persona: chatPersona || undefined,
    taskTitle: activeTaskTitle || undefined,
    context: draft.trim() ? `Draft in composer:\n${draft.trim().slice(-1200)}` : undefined,
    disabled: sending || !companyId,
    onTranscript: (text) => {
      setSendErr(null);
      setDraft((prev) => {
        const sep = prev.trim() ? (prev.endsWith(" ") ? "" : " ") : "";
        return `${prev}${sep}${text}`;
      });
      chatInputRef.current?.focus();
    },
    onError: (message) => setSendErr(message),
  });

  // Stop polling and reset in-flight UI only when the *agent session* changes (id), not when roster data refetches.
  useEffect(() => {
    if (pollingRef.current) clearInterval(pollingRef.current);
    if (runPollingRef.current) clearInterval(runPollingRef.current);
    setThinking(false);
    setTypeoutNote(null);
    setLiveRun(null);
    setLiveToolEvents([]);
    setRunTimeline([]);
    setRunNeedsApproval(false);
    runtimeSeenRef.current.clear();
    setRunActionErr(null);
    resetStreamAppend();
    setTurnNotebookSources([]);
    turnHarnessRef.current.reset();
    toolWireAssemblerRef.current.reset();
    harnessToolDedupeRef.current.clear();
    setHarnessUiVersion((v) => v + 1);
    setRunHarnessOpen(false);
  }, [agentSessionKey, resetStreamAppend]);

  const pushRunTimeline = useCallback((entry: Omit<RunTimelineEntry, "seq" | "tsMs"> & { tsMs?: number }) => {
    const seq = ++timelineSeqRef.current;
    const tsMs = entry.tsMs ?? Date.now();
    setRunTimeline((prev) => [...prev, { ...entry, seq, tsMs }].slice(-140));
  }, []);

  useEffect(() => {
    const rid = liveRun?.runId ?? null;
    if (!rid) return;
    if (timelineRunRef.current !== rid) {
      timelineRunRef.current = rid;
      timelineSeqRef.current = 0;
      timelineStatusRef.current = liveRun?.status ?? "running";
      setRunTimeline([]);
      pushRunTimeline({
        runId: rid,
        phase: "run_start",
        message: `Run started (${liveRun?.skill ?? "agent-loop"}).`,
      });
      return;
    }
    if (liveRun?.status && timelineStatusRef.current && liveRun.status !== timelineStatusRef.current) {
      timelineStatusRef.current = liveRun.status;
      pushRunTimeline({
        runId: rid,
        phase: "run_status",
        message: `Run status -> ${liveRun.status}${liveRun.summary ? ` (${operatorRunText(liveRun.summary).slice(0, 120)})` : ""}`,
      });
    }
  }, [liveRun?.runId, liveRun?.status, liveRun?.summary, liveRun?.skill, pushRunTimeline]);

  /** Auto-expand run footer when the operator must act or the run failed. */
  useEffect(() => {
    if (runNeedsApproval || liveRun?.status === "error" || Boolean(runActionErr)) {
      setRunHarnessOpen(true);
    }
  }, [runNeedsApproval, liveRun?.status, runActionErr]);

  // Poll agent-run status when a skill run is in flight
  useEffect(() => {
    if (!liveRun || liveRun.status !== "running" || !companyId) return;
    if (runPollingRef.current) clearInterval(runPollingRef.current);
    let elapsed = 0;
    /** Worker-backed runs often stay `running` in DB longer than chat UX; this is UI poll patience only. */
    const MAX_MS = 900_000;
    const INTERVAL = 3_000;
    runPollingRef.current = setInterval(async () => {
      elapsed += INTERVAL;
      if (elapsed >= MAX_MS) {
        clearInterval(runPollingRef.current!);
        setLiveRun((r) =>
          r
            ? {
                ...r,
                status: "error",
                summary:
                  "UI stopped polling after 15m with run still `running`. The worker may still be active — check the task in Company OS; restart is usually not required.",
              }
            : null,
        );
        return;
      }
      try {
        const { run } = await getAgentRun(apiBase, companyId, liveRun.runId);
        const st = parseRunStatus(run?.status);
        const summary = (isStringValue(run?.summary) ? run.summary : null) ?? null;
        const runTaskId = (isStringValue(run?.task_id) ? run.task_id : null) ?? liveRun.taskId ?? null;
        const runMeta = asObject(run?.meta);
        const runMode = parseExecutionMode(runMeta?.execution_mode);

        if (runTaskId) {
          const taskJson = await listCompanyTasks(apiBase, companyId);
          const task = (taskJson.tasks ?? []).find((t) => t.id === runTaskId);
            const taskRunStatus = (task?.run?.status ?? "").toLowerCase();
            const taskToolCalls = task?.run?.tool_calls ?? 0;
            const observedWorker = taskToolCalls > 0;

            if (observedWorker && runMode !== "worker") {
              const workerMeta = runMeta ? { ...runMeta, execution_mode: "worker" } : { execution_mode: "worker" };
              await patchAgentRun(apiBase, companyId, liveRun.runId, {
                meta: workerMeta,
              });
            }

            if ((taskRunStatus === "success" || taskRunStatus === "error") && st === "running") {
              const finalMode = observedWorker ? "worker" : "llm_simulated";
              const finalSummary =
                summary ??
                (isStringValue(task?.run?.log_tail) && task.run.log_tail.trim()
                  ? task.run.log_tail.slice(-500)
                  : `Task runtime ${taskRunStatus} (${taskToolCalls} tool calls)`);
              const finalMeta = runMeta ? { ...runMeta, execution_mode: finalMode } : { execution_mode: finalMode };
              await patchAgentRun(apiBase, companyId, liveRun.runId, {
                status: taskRunStatus,
                summary: finalSummary,
                finished_at: true,
                meta: finalMeta,
              });
              clearInterval(runPollingRef.current!);
              setLiveRun((r) =>
                r
                  ? {
                      ...r,
                      status: parseRunStatus(taskRunStatus),
                      summary: finalSummary,
                      taskId: runTaskId,
                      executionMode: finalMode,
                      pendingInteractions: parsePendingInteractions(runMeta?.pending_interactions),
                      ...extractRunOperationalMeta(runMeta),
                    }
                  : null,
              );
              return;
            }
        }
        if (st && st !== "running") {
          clearInterval(runPollingRef.current!);
          setLiveRun((r) =>
            r
              ? {
                  ...r,
                  status: st,
                  summary,
                  taskId: runTaskId,
                  ...liveRunExecutionFromMeta(runMeta, st),
                  pendingInteractions: parsePendingInteractions(runMeta?.pending_interactions),
                  ...extractRunOperationalMeta(runMeta),
                }
              : null,
          );
        } else if (st) {
          setLiveRun((r) =>
            r
              ? {
                  ...r,
                  status: st,
                  summary: summary ?? r.summary,
                  taskId: runTaskId,
                  ...liveRunExecutionFromMeta(runMeta, st),
                  pendingInteractions: runMeta && Array.isArray(runMeta.pending_interactions)
                    ? parsePendingInteractions(runMeta.pending_interactions)
                    : r.pendingInteractions,
                  ...extractRunOperationalMeta(runMeta),
                }
              : null,
          );
        }
      } catch {
        /* ignore */
      }
    }, INTERVAL);
    return () => { if (runPollingRef.current) clearInterval(runPollingRef.current); };
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [liveRun?.runId, liveRun?.status, companyId, apiBase]);

  useEffect(() => {
    setRunNeedsApproval(false);
    // Do not clear `liveToolEvents` here: assigning `liveRun.runId` after the NDJSON stream would wipe
    // tool rows that only existed in React state (stream `runtime` lines). Clear at send-handoff start instead.
  }, [liveRun?.runId]);

  // Stream runtime tool events (SSE) into live run strip and persist to run feedback timeline.
  useEffect(() => {
    // During active operator NDJSON stream, runtime events already arrive via `{ type: "runtime" }`.
    // Keep a single source of truth to avoid duplicate tool churn and render cascades.
    if (sending || thinking) return;
    if (!companyId || !liveRun?.runId || liveRun.status !== "running") return;
    if (runtimeEventSourceRef.current) {
      runtimeEventSourceRef.current.close();
      runtimeEventSourceRef.current = null;
    }
    const es = new EventSource(`${apiBase}/api/company/runtime/events/stream`);
    runtimeEventSourceRef.current = es;

    es.onmessage = (ev) => {
      const raw = (() => {
        try {
          return JSON.parse(ev.data);
        } catch {
          return null;
        }
      })();
      const obj = asObject(raw);
      const parsed: RuntimeToolEvent | null = obj
        ? {
            event_type: isStringValue(obj.event_type) ? obj.event_type : undefined,
              harness_state: isStringValue(obj.harness_state) ? obj.harness_state : undefined,
              interaction_kind: isStringValue(obj.interaction_kind) ? obj.interaction_kind : undefined,
              resume_token: isStringValue(obj.resume_token) ? obj.resume_token : undefined,
              checkpoint_ref: isStringValue(obj.checkpoint_ref) ? obj.checkpoint_ref : undefined,
              interaction: asObject(obj.interaction),
            task_key: isStringValue(obj.task_key) || obj.task_key === null ? obj.task_key : undefined,
            tool_name: isStringValue(obj.tool_name) || obj.tool_name === null ? obj.tool_name : undefined,
            call_id: isStringValue(obj.call_id) || obj.call_id === null ? obj.call_id : undefined,
            success: isBooleanValue(obj.success) ? obj.success : undefined,
            message: isStringValue(obj.message) ? obj.message : undefined,
            input: Object.prototype.hasOwnProperty.call(obj, "input") ? obj.input : undefined,
            ts_ms: isNumberValue(obj.ts_ms) ? obj.ts_ms : undefined,
          }
        : null;
      if (!parsed) return;
      if (shouldSuppressAgentChatToolEvent(parsed)) return;
      const key = `${parsed.ts_ms ?? 0}:${parsed.call_id ?? ""}:${parsed.event_type ?? ""}:${parsed.message ?? ""}`;
      if (runtimeSeenRef.current.has(key)) return;
      runtimeSeenRef.current.add(key);

      setLiveToolEvents((prev) => [parsed!, ...prev].slice(0, 24));
      setLiveRun((prev) => (prev ? applyOperationalEventToLiveRun(prev, parsed) : prev));
      const eventPhase: RunTimelinePhase =
        parsed.event_type === "tool_start" || parsed.event_type === "tool_start_delta"
          ? "tool_start"
          : parsed.event_type === "waiting_approval" ||
            parsed.event_type === "waiting_elicitation" ||
            parsed.event_type === "checkpoint_write" ||
            parsed.harness_state === "checkpointed"
            ? "checkpoint"
            : parsed.event_type === "resuming" || parsed.harness_state === "resuming"
              ? "resume"
          : parsed.success === false || /error|fail|blocked|denied/i.test(parsed.message ?? "")
            ? "tool_error"
            : "tool_complete";
      pushRunTimeline({
        runId: liveRun.runId,
        phase: eventPhase,
        toolName: parsed.tool_name ?? "tool",
        callId: parsed.call_id ?? null,
        tsMs: parsed.ts_ms,
        message: `${parsed.tool_name ?? "tool"}${parsed.call_id ? ` (${parsed.call_id})` : ""}${parsed.message ? ` — ${parsed.message}` : ""}`,
      });
      const tool = parsed.tool_name ?? "tool";
      const kind =
        parsed.event_type === "tool_start_delta"
          ? "ToolInputDelta"
          : parsed.event_type === "tool_start"
          ? "ToolStart"
          : parsed.success === false || /error|fail|blocked|denied/i.test(parsed.message ?? "")
            ? "ToolError"
            : "ToolComplete";
      const body = `[${kind}] ${tool}${parsed.call_id ? ` (${parsed.call_id})` : ""}: ${parsed.message ?? ""}`.trim();

      void (async () => {
        try {
          await postRunFeedback(apiBase, companyId, liveRun.runId, {
            actor: "runtime",
            kind: "comment",
            body,
            step_external_id: parsed.call_id ?? undefined,
          });
          const explicitApprovalWait =
            parsed.event_type === "waiting_approval" || parsed.harness_state === "waiting_approval";
          const explicitElicitationWait =
            parsed.event_type === "waiting_elicitation" || parsed.harness_state === "waiting_elicitation";
          const blocked =
            explicitApprovalWait ||
            explicitElicitationWait ||
            /blocked|approval|paused_approval|paused_auth|denied by approval|auth required|unauthorized|missing key|credentials/i.test(parsed.message ?? "");
          if (blocked && liveRun.taskId) {
            setRunNeedsApproval(true);
            const approvalKeyMatch = /approval required for [`'"]([^`'"]+)[`'"]/i.exec(parsed.message ?? "");
            const approvalKey = approvalKeyMatch?.[1] ?? null;
            const executionIdMatch = /execution[_\s-]?id[:=\s]+([0-9a-f-]{36})/i.exec(parsed.message ?? "");
            const executionId = parsed.resume_token ?? executionIdMatch?.[1] ?? null;
            const pausedAuth = /paused_auth|auth required|unauthorized|missing key|credentials/i.test(parsed.message ?? "");
            const currentLoop = parseRunLoopState(liveRun?.status === "running" ? "running" : null) ?? "running";
            const nextLoop = explicitElicitationWait
              ? "waiting_elicitation"
              : explicitApprovalWait
                ? "waiting_approval"
                : pausedAuth
                  ? "paused_auth"
                  : "paused_approval";
            const pendingInteraction = {
              kind: explicitElicitationWait ? "elicitation" : "approval",
              tool_name: tool,
              call_id: parsed.call_id ?? null,
              message: parsed.message ?? "",
              resume_token: executionId,
              interaction: parsed.interaction ?? null,
              ts_ms: parsed.ts_ms ?? Date.now(),
            };
            if (canTransitionRunLoopState(currentLoop, nextLoop)) {
              await patchAgentRun(apiBase, companyId, liveRun.runId, {
                summary: explicitElicitationWait
                  ? `Waiting for elicitation response: ${tool}`
                  : `${pausedAuth ? "Paused for auth" : "Paused for approval"}: ${tool}`,
                meta: {
                  execution_mode: "pending",
                  loop_state: nextLoop,
                  needs_human: true,
                  pending_interactions: [pendingInteraction],
                  pending_approval_checkpoint: {
                    tool_name: tool,
                    call_id: parsed.call_id ?? null,
                    message: parsed.message ?? "",
                    approval_key: approvalKey,
                    execution_id: executionId,
                    kind: pausedAuth ? "auth" : "approval",
                    ts_ms: parsed.ts_ms ?? Date.now(),
                  },
                  pending_elicitation_checkpoint: explicitElicitationWait
                    ? {
                        tool_name: tool,
                        call_id: parsed.call_id ?? null,
                        message: parsed.message ?? "",
                        resume_token: executionId,
                        interaction: parsed.interaction ?? null,
                        ts_ms: parsed.ts_ms ?? Date.now(),
                      }
                    : null,
                },
              });
            }
            pushRunTimeline({
              runId: liveRun.runId,
              phase: "checkpoint",
              toolName: tool,
              callId: parsed.call_id ?? null,
              tsMs: parsed.ts_ms,
              message: explicitElicitationWait
                ? `Waiting for elicitation response on ${tool}${parsed.call_id ? ` (${parsed.call_id})` : ""}.`
                : `Paused for approval checkpoint on ${tool}${parsed.call_id ? ` (${parsed.call_id})` : ""}.`,
            });
            await markTaskRequiresHuman(apiBase, liveRun.taskId, {
              requires_human: true,
              actor: "runtime",
              reason: `Tool gate blocked: ${tool}`,
            });
            await postRunFeedback(apiBase, companyId, liveRun.runId, {
              actor: "runtime",
              kind: "blocker",
              body: `Approval required for blocked tool action: ${tool}`,
              step_external_id: parsed.call_id ?? undefined,
            });
          }
        } catch {
          /* best effort */
        }
      })();
    };
    es.onerror = () => {
      // Browser auto-reconnects EventSource by default.
    };
    return () => {
      es.close();
      if (runtimeEventSourceRef.current === es) runtimeEventSourceRef.current = null;
    };
  }, [apiBase, companyId, liveRun?.runId, liveRun?.status, liveRun?.taskId, pushRunTimeline, sending, thinking]);

  const selectedRow = useMemo(
    () => (chatPersona ? rows.find((r) => r.persona === chatPersona) : undefined),
    [rows, chatPersona],
  );
  const selectedTask =
    propertiesSelection?.kind === "task"
      ? tasks.find((task) => task.id === propertiesSelection.id) ?? null
      : null;

  const buildIssue = useMutation({
    mutationFn: async (task: HsmTaskRow) => {
      const created = await createCompanyTask(apiBase, companyId!, {
        title: buildIssueTitleFromPlan(task.title),
        specification: buildIssueSpecFromPlan(task.specification),
        parent_task_id: task.id,
      });
      return { task: { id: created.taskId } };
    },
    onSuccess: async (data, task) => {
      await qc.invalidateQueries({ queryKey: ["hsm", "tasks", apiBase, companyId] });
      await qc.invalidateQueries({ queryKey: ["hsm", "intelligence", apiBase, companyId] });
      const createdId = data.task?.id?.trim();
      setPropertiesSelection({
        kind: "task",
        id: createdId || task.id,
        title: createdId
          ? `${buildIssueTitleFromPlan(task.title)}`
          : `${buildIssueTitleFromPlan(task.title)} created from ${task.title}`,
      });
    },
  });

  const workingPersonas = useMemo(() => {
    const s = new Set<string>();
    for (const r of rows) {
      if (isPersonaWorking(tasks, r.persona)) s.add(r.persona);
    }
    return s;
  }, [rows, tasks]);

  const selectPersona = useCallback(
    (row: AgentRow) => {
      setSendErr(null);
      setPropertiesSelection({
        kind: "agent",
        id: row.registryId ?? row.persona,
        name: row.persona,
      });
    },
    [setPropertiesSelection],
  );

  const clearAgent = useCallback(() => {
    setSendErr(null);
    setDraft("");
    setRefinementPreview(null);
    setRefinementUndo(null);
    setCompactionBanner(null);
    setRunHarnessOpen(false);
    if (propertiesSelection?.kind === "agent") {
      setPropertiesSelection(null);
    }
  }, [propertiesSelection, setPropertiesSelection]);

  const resetAgentSessionCache = useCallback(() => {
    if (!companyId || !chatPersona) return;
    setCompactionBanner(null);
    setSendErr(null);
    setTypeoutNote(null);
    setThinking(false);
    setSending(false);
    setLiveToolEvents([]);
    liveToolEventsRef.current = [];
    resetStreamAppend();
    turnHarnessRef.current.reset();
    toolWireAssemblerRef.current.reset();
    harnessToolDedupeRef.current.clear();
    setHarnessUiVersion((v) => v + 1);
    setChannels((prev) => {
      const next = { ...prev };
      delete next[chatPersona];
      try {
        const raw = sessionStorage.getItem(CHANNEL_STORAGE_KEY);
        const all = parseChannelMap(raw ? JSON.parse(raw) : {});
        const company = all.get(companyId);
        if (company) {
          delete company[chatPersona];
          all.set(companyId, company);
          sessionStorage.setItem(CHANNEL_STORAGE_KEY, JSON.stringify(Object.fromEntries(all)));
        }
      } catch {
        /* ignore */
      }
      return next;
    });
  }, [chatPersona, companyId, resetStreamAppend]);

  const persistNotes = useCallback(
    (
      persona: string,
      taskId: string,
      notes: StigNote[],
      toolEventsArg?: RuntimeToolEvent[] | null,
    ) => {
      if (!companyId) return;
      const cleanedNotes = notes.filter(
        (n) => !(n.actor !== "operator" && isWorkerDispatchRoutingStubText(n.text)),
      );
      setChannels((prev) => {
        const prevEntry = prev[persona];
        let nextTools: RuntimeToolEvent[] | undefined;
        if (toolEventsArg === null) {
          nextTools = undefined;
        } else if (toolEventsArg === undefined) {
          nextTools = prevEntry?.toolEvents;
        } else {
          nextTools = toolEventsArg.length > 0 ? toolEventsArg : undefined;
        }
        const payload: ChannelPersist = {
          taskId,
          notes: cleanedNotes,
        };
        if (nextTools && nextTools.length > 0) payload.toolEvents = nextTools;
        saveChannel(companyId, persona, payload);
        return { ...prev, [persona]: payload };
      });
    },
    [companyId],
  );

  const startPollingForReply = useCallback(
    (
      taskId: string,
      registryId: string | null,
      knownKeys: Set<string>,
      persona: string,
      companionFingerprint: string | null,
    ) => {
      if (pollingRef.current) clearInterval(pollingRef.current);
      let elapsed = 0;
      const MAX_MS = OPERATOR_CHAT_CLIENT_POLL_MAX_MS;
      const INTERVAL = 2_000;

      pollingRef.current = setInterval(async () => {
        elapsed += INTERVAL;
        if (elapsed >= MAX_MS) {
          clearInterval(pollingRef.current!);
          pollingRef.current = null;
          setThinking(false);
          return;
        }
        if (!companyId) return;
        try {
          let taskNotes: StigNote[] = [];

          if (registryId) {
            const r = await fetch(
              `${apiBase}/api/company/companies/${companyId}/agents/${registryId}/operator-thread`,
            );
            if (!r.ok) return;
            const raw = await r.json().catch(() => ({}));
            const j = asObject(raw);
            const flat = asArray(j?.notes_flat).map((entry) => {
              const o = asObject(entry);
              const note = asObject(o?.note);
              return {
                task_id: isStringValue(o?.task_id) ? o.task_id : "",
                note: {
                  at: isStringValue(note?.at) ? note.at : "",
                  actor: isStringValue(note?.actor) ? note.actor : "operator",
                  text: isStringValue(note?.text) ? note.text : "",
                },
              };
            });
            taskNotes = flat
              .filter((n) => n.task_id === taskId)
              .map((n) => n.note)
              .filter((n) => n?.text);
          } else {
            // Persona-only row (no workforce registry id): operator-thread is unavailable — poll task notes.
            const r = await fetch(`${apiBase}/api/company/tasks/${taskId}/llm-context`);
            if (!r.ok) return;
            const j = asObject(await r.json().catch(() => ({})));
            const arr = asArray(j?.context_notes);
            taskNotes = arr
              .map((entry) => {
                const o = asObject(entry);
                return {
                  at: isStringValue(o?.at) ? o.at : "",
                  actor: isStringValue(o?.actor) ? o.actor : "operator",
                  text: isStringValue(o?.text) ? o.text : "",
                };
              })
              .filter((n) => n.text.length > 0);
          }

          const newAgentNotes = taskNotes.filter((n) => {
            if (n.actor !== persona) return false;
            if (companionFingerprint && n.text === companionFingerprint) return false;
            if (isWorkerDispatchRoutingStubText(n.text)) return false;
            return !knownKeys.has(`${n.at}::${n.text.slice(0, 40)}`);
          });

          if (newAgentNotes.length > 0) {
            clearInterval(pollingRef.current!);
            pollingRef.current = null;
            setThinking(false);
            // Drop the live NDJSON bubble so we do not duplicate the same text while typeout runs.
            resetStreamAppend();
            // Persist full updated notes list
            persistNotes(persona, taskId, taskNotes);
            // Kick off typeout for the last agent reply
            const last = newAgentNotes[newAgentNotes.length - 1];
            setTypeoutNote(last);
          }
        } catch {
          /* ignore transient polling errors */
        }
      }, INTERVAL);
    },
    [apiBase, companyId, persistNotes, resetStreamAppend],
  );

  const requestRefinement = useCallback(
    async (raw: string) => {
      if (!companyId) return;
      const triggered = parseRefinementTrigger(raw);
      const message = (triggered?.text ?? raw).trim();
      if (!message) {
        setSendErr("Add a draft after /refine, or write a draft and choose Refine.");
        return;
      }

      setSendErr(null);
      setRefining(true);
      setRefinementPreview(null);
      try {
        const response = await fetch("/api/agent-chat-refine", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            companyId,
            message,
            persona: chatPersona,
            taskTitle: activeTaskTitle,
          }),
        });
        const payload = asObject(await response.json().catch(() => ({})));
        const refined = isStringValue(payload?.refined) ? payload.refined : "";
        if (!response.ok || !refined) {
          throw new Error(
            isStringValue(payload?.error) ? payload.error : `Intent refinement failed (${response.status})`,
          );
        }
        setRefinementPreview({
          original: isStringValue(payload?.original) ? payload.original : message,
          refined,
          model: isStringValue(payload?.model) ? payload.model : undefined,
        });
      } catch (error) {
        setSendErr(error instanceof Error ? error.message : String(error));
      } finally {
        setRefining(false);
      }
    },
    [activeTaskTitle, chatPersona, companyId],
  );

  const sendHandoff = useCallback(async () => {
    const persona = (focusedPersona || agentChatPersonaRef.current).trim();
    if (!companyId || !persona) return;
    const text = draft.trim();
    if (!text) {
      setSendErr("Message required.");
      return;
    }
    if (parseRefinementTrigger(text)) {
      await requestRefinement(text);
      return;
    }
    setSendErr(null);
    setSending(true);
    if (pollingRef.current) clearInterval(pollingRef.current);
    setThinking(false);
    setTypeoutNote(null);
    setLiveToolEvents([]);
    liveToolEventsRef.current = [];
    runtimeSeenRef.current.clear();
    turnHarnessRef.current.reset();
    toolWireAssemblerRef.current.reset();
    harnessToolDedupeRef.current.clear();
    setHarnessUiVersion((v) => v + 1);

    try {
      // Browser-originated console work is unattended from the host-harness
      // perspective. Capture the currently adopted model explicitly and send
      // the immutable fallback snapshot with the run; the server refuses to
      // mint one from ambient environment defaults.
      const activeModelRes = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/models/active`),
        { cache: "no-store", credentials: "include" },
      );
      const activeModelBody = asObject(await activeModelRes.json().catch(() => ({})));
      const activeModel = isStringValue(activeModelBody?.active_model) ? activeModelBody.active_model.trim() : "";
      if (!activeModelRes.ok || !activeModel) {
        throw new Error("No Company-adopted model is available; console work is fail-closed");
      }
      const hostModelBinding = companyAdoptedFallback(activeModel);

      let taskId: string | null =
        channels[persona]?.taskId ?? findBestTaskForPersona(tasks, persona) ?? null;

      // Step 1: Save the operator note (or create task).
      // If the cached taskId no longer exists (e.g. was deleted, DB wiped), evict it and
      // fall through to task creation so the user never sees a hard "TASK NOT FOUND" error.
      let notesAfterSend: StigNote[] = [];
      if (taskId) {
        try {
          const j = await postTaskStigmergicNote(apiBase, taskId, { text, actor: "operator" });
          notesAfterSend = parseNotesFromResponse(j.context_notes);
          persistNotes(persona, taskId, notesAfterSend, null);
        } catch (noteErr) {
          const msg = (noteErr instanceof Error ? noteErr.message : String(noteErr)).toLowerCase();
          if (/not found|404|no rows|task/i.test(msg)) {
            // Stale task ID — evict channel cache and fall through to creating a fresh task
            taskId = null;
            if (companyId) {
              saveChannel(companyId, persona, { taskId: "", notes: [] });
              setChannels((prev) => {
                const next = { ...prev };
                delete next[persona];
                return next;
              });
            }
          } else {
            throw noteErr; // unrelated error — surface it
          }
        }
      }
      if (!taskId) {
        const j = await createCompanyTask(apiBase, companyId, {
          title: `Operator · ${persona}`,
          specification: text,
          owner_persona: persona,
        });
        const newId = j.taskId;
        if (!newId) throw new Error("Created task missing id");
        taskId = newId;
        const now = new Date().toISOString();
        notesAfterSend = [{ at: now, actor: "operator", text }];
        persistNotes(persona, newId, notesAfterSend, null);
      }

      setDraft("");
      setMissingCredentials([]);
      setPendingInvite(null);

      // Step 2: NDJSON stream — runtime/tool events + model token deltas (same-origin for Electron reliability)
      setLiveRuntime(null);
      setThinking(true);
      setSending(false);
      resetStreamAppend();
      let hadStreamedText = false;

      const streamUrl = getAgentChatReplyStreamUrl();

      const ingestRuntimeFromPayload = (raw: JsonValue) => {
        const obj = asObject(raw);
        const parsed: RuntimeToolEvent | null = obj
          ? {
              event_type: isStringValue(obj.event_type) ? obj.event_type : undefined,
              harness_state: isStringValue(obj.harness_state) ? obj.harness_state : undefined,
              interaction_kind: isStringValue(obj.interaction_kind) ? obj.interaction_kind : undefined,
              resume_token: isStringValue(obj.resume_token) ? obj.resume_token : undefined,
              checkpoint_ref: isStringValue(obj.checkpoint_ref) ? obj.checkpoint_ref : undefined,
              interaction: asObject(obj.interaction),
              task_key: isStringValue(obj.task_key) || obj.task_key === null ? obj.task_key : undefined,
              tool_name: isStringValue(obj.tool_name) || obj.tool_name === null ? obj.tool_name : undefined,
              call_id: isStringValue(obj.call_id) || obj.call_id === null ? obj.call_id : undefined,
              success: isBooleanValue(obj.success) ? obj.success : undefined,
              message: isStringValue(obj.message) ? obj.message : undefined,
              input: Object.prototype.hasOwnProperty.call(obj, "input") ? obj.input : undefined,
              ts_ms: isNumberValue(obj.ts_ms) ? obj.ts_ms : undefined,
            }
          : null;
        if (!parsed) return;
        if (shouldSuppressAgentChatToolEvent(parsed)) return;
        const key = `${parsed.ts_ms ?? 0}:${parsed.call_id ?? ""}:${parsed.event_type ?? ""}:${parsed.message ?? ""}`;
        if (runtimeSeenRef.current.has(key)) return;
        runtimeSeenRef.current.add(key);
        // Detect missing credentials from tool errors
        if (parsed.success === false || parsed.event_type === "tool_error") {
          const cred = detectMissingCredential(parsed.tool_name, parsed.message);
          if (cred) {
            const credId = `${cred.provider}:${cred.toolName}`;
            setMissingCredentials((prev) =>
              prev.some((c) => c.id === credId) ? prev : [...prev, { ...cred, id: credId }],
            );
          }
        }
        setLiveToolEvents((prev) => [parsed, ...prev].slice(0, 24));
        if (isStringValue(parsed.tool_name) && parsed.tool_name.trim().length > 0) {
          const hk = `${(parsed.call_id ?? "").trim()}::${parsed.tool_name.trim()}`;
          if (!harnessToolDedupeRef.current.has(hk)) {
            harnessToolDedupeRef.current.add(hk);
            turnHarnessRef.current.appendTool(parsed);
            setHarnessUiVersion((v) => v + 1);
          }
        }
        const rid = liveRun?.runId;
        if (rid) {
          const eventPhase: RunTimelinePhase =
            parsed.event_type === "tool_start" || parsed.event_type === "tool_start_delta"
              ? "tool_start"
              : parsed.event_type === "waiting_approval" ||
                parsed.event_type === "waiting_elicitation" ||
                parsed.event_type === "checkpoint_write" ||
                parsed.harness_state === "checkpointed"
                ? "checkpoint"
                : parsed.event_type === "resuming" || parsed.harness_state === "resuming"
                  ? "resume"
              : parsed.success === false || /error|fail|blocked|denied/i.test(parsed.message ?? "")
                ? "tool_error"
                : "tool_complete";
          pushRunTimeline({
            runId: rid,
            phase: eventPhase,
            toolName: parsed.tool_name ?? "tool",
            callId: parsed.call_id ?? null,
            tsMs: parsed.ts_ms,
            message: `${parsed.tool_name ?? "tool"}${parsed.call_id ? ` (${parsed.call_id})` : ""}${parsed.message ? ` — ${parsed.message}` : ""}`,
          });
        }
      };

      const replyRes = await fetch(streamUrl, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          taskId,
          persona,
          companyId,
          title: selectedRow?.title,
          role: selectedRow?.role,
          notes: notesAfterSend,
          host_model_binding: hostModelBinding,
        }),
      });

      let replyJ: AgentChatReplyState = { ok: false };

      if (!replyRes.ok || !replyRes.body) {
        const errText = await replyRes.text().catch(() => replyRes.statusText);
        setThinking(false);
        setSendErr(errText || `Chat stream failed (${replyRes.status})`);
        turnHarnessRef.current.reset();
        toolWireAssemblerRef.current.reset();
        harnessToolDedupeRef.current.clear();
        setLiveToolEvents([]);
        liveToolEventsRef.current = [];
        setHarnessUiVersion((v) => v + 1);
        await refreshWorkspace();
        return;
      }

      const reader = replyRes.body.getReader();
      const dec = new TextDecoder();
      let lineBuf = "";
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        lineBuf += dec.decode(value, { stream: true });
        for (;;) {
          const nl = lineBuf.indexOf("\n");
          if (nl < 0) break;
          const line = lineBuf.slice(0, nl).trim();
          lineBuf = lineBuf.slice(nl + 1);
          if (!line) continue;
          let ev: JsonObject;
          try {
            const parsed = asObject(JSON.parse(line));
            if (!parsed) continue;
            ev = parsed;
          } catch {
            continue;
          }
          const t = isStringValue(ev.type) ? ev.type : "";
          if (t === "notebook_sources") {
            const srcs = parseNotebookSources(ev.sources);
            if (srcs.length > 0) setTurnNotebookSources(srcs);
          } else if (t === "runtime") {
            if (ev.payload) {
              ingestRuntimeFromPayload(ev.payload);
            } else if (ev.kind === "agent_chat_config" || isStringValue(ev.label)) {
              const lbl = isStringValue(ev.label) ? ev.label : "";
              if (lbl) {
                setLiveRuntime({
                  label: lbl,
                  demoLine: isStringValue(ev.demo_line) ? ev.demo_line : undefined,
                  smallModelDemo: ev.small_model_demo === true,
                });
              }
            }
          } else if (t === "phase" && ev.phase === "thin_harness" && isStringValue(ev.model)) {
            setLiveRuntime((prev) => ({
              label: prev?.label ? `${prev.label} · thin harness` : `Thin harness · ${ev.model}`,
              demoLine: prev?.demoLine,
              smallModelDemo: true,
            }));
          } else if (t === "phase" && ev.phase === "execution_lane") {
            const lane = isStringValue(ev.lane) ? ev.lane : undefined;
            const profileLabel =
              isStringValue(ev.profile_label) ? ev.profile_label : undefined;
            const blocked =
              isStringValue(ev.blocked)
                ? ev.blocked
                : ev.blocked === null
                  ? null
                  : undefined;
            setLiveRun((prev) =>
              prev
                ? {
                    ...prev,
                    ...(() => {
                      const updates: Pick<LiveRun, "executionLane" | "executionProfileLabel" | "executionProfileBlocked"> = {};
                      if (lane) updates.executionLane = lane;
                      if (profileLabel) updates.executionProfileLabel = profileLabel;
                      if (blocked !== undefined) updates.executionProfileBlocked = blocked;
                      return updates;
                    })(),
                  }
                : prev,
            );
          } else if (t === "stream_event") {
            const inner = ev.event;
            const completed = toolWireAssemblerRef.current.consume(inner);
            if (completed) {
              let input: JsonValue;
              try {
                input = completed.input_json.trim().length > 0 ? JSON.parse(completed.input_json) : {};
              } catch {
                input = { _raw_json: completed.input_json };
              }
              const hk = `${completed.tool_use_id.trim()}::${completed.name.trim()}`;
              if (!harnessToolDedupeRef.current.has(hk)) {
                harnessToolDedupeRef.current.add(hk);
                const toolEv: RuntimeToolEvent = {
                  event_type: "tool_start",
                  tool_name: completed.name,
                  call_id: completed.tool_use_id,
                  success: true,
                  message: "tool (stream_event tool_use)",
                  input,
                  ts_ms: Date.now(),
                };
                if (shouldSuppressAgentChatToolEvent(toolEv)) {
                  continue;
                }
                turnHarnessRef.current.appendTool(toolEv);
                setHarnessUiVersion((v) => v + 1);
              }
            }
            const eff = extractAnthropicStreamTextEffect(inner);
            if (eff === "reset") {
              hadStreamedText = true;
              turnHarnessRef.current.beginFreshTextSegment();
              resetStreamAppend();
            } else if (eff && "append" in eff && eff.append.length > 0) {
              hadStreamedText = true;
              scheduleStreamAppend(eff.append);
            }
          } else if (t === "usage") {
            const contextWindowUsage = parseContextWindowUsage(ev.context_window_usage);
            if (contextWindowUsage) {
              setLiveRun((prev) => (prev ? { ...prev, contextWindowUsage } : prev));
            }
          } else if (t === "phase" && ev.phase === "context_compaction") {
            // Server compacted old messages into the system prompt — show banner.
            setCompactionBanner({
              notesCompacted: isNumberValue(ev.notes_compacted) ? ev.notes_compacted : 0,
              notesKept: isNumberValue(ev.notes_kept) ? ev.notes_kept : 0,
            });
          } else if (t === "phase" && ev.phase === "slash_command") {
            const command = isStringValue(ev.command) ? ev.command : "command";
            const skill = isStringValue(ev.skill) ? ` · ${ev.skill}` : "";
            ingestRuntimeFromPayload({
              event_type: "checkpoint",
              tool_name: "slash_command",
              success: true,
              message: `/${command}${skill}`,
              ts_ms: Date.now(),
            });
          } else if (t === "error") {
            replyJ = {
              ok: false,
              error: isStringValue(ev.message) ? ev.message : "Stream error",
              run_id: isStringValue(ev.run_id) ? ev.run_id : undefined,
            };
          } else if (t === "done") {
            replyJ = {
              ok: ev.ok === true,
              outcome: isStringValue(ev.outcome) ? ev.outcome : undefined,
              reply: isStringValue(ev.reply) ? ev.reply : undefined,
              at: isStringValue(ev.at) ? ev.at : undefined,
              context_notes: ev.context_notes,
              run_id: isStringValue(ev.run_id) ? ev.run_id : undefined,
              skill: isStringValue(ev.skill) ? ev.skill : undefined,
              status: isStringValue(ev.status) ? ev.status : undefined,
              execution_mode: isStringValue(ev.execution_mode) ? ev.execution_mode : undefined,
              worker_evidence: ev.worker_evidence === true,
              execution_verified: ev.execution_verified === true,
              finalized: ev.finalized === true,
            };
          }
        }
      }

      flushStreamAppendNow();

      let handoffBaselineNotes = notesAfterSend;
      let mergedCompanionIntoNotes = false;
      let companionFingerprintForPoll: string | null = null;
      const streamedFinal = streamAppendAccRef.current.trim();
      const suppressCompanionNarration = isLikelyCompanionNarration(streamedFinal);

      // Detect agent invite signal in the final streamed text
      if (streamedFinal) {
        const invite = detectAgentInviteSignal(streamedFinal);
        if (invite && invite.persona && invite.persona !== persona) {
          setPendingInvite(invite);
        }
      }
      const allowCompanionPersist =
        replyJ.worker_evidence === true || replyJ.execution_verified === true;
      if (
        streamedFinal &&
        replyJ.run_id &&
        !replyJ.reply &&
        replyJ.ok === true &&
        !replyJ.error &&
        allowCompanionPersist &&
        !suppressCompanionNarration &&
        companyId
      ) {
        const at = replyJ.at ?? new Date().toISOString();
        const agentStreamNote: StigNote = {
          at,
          actor: persona,
          text: streamedFinal,
        };
        handoffBaselineNotes = [...notesAfterSend, agentStreamNote];
        mergedCompanionIntoNotes = true;
        companionFingerprintForPoll = streamedFinal;
        const toolSnap = [...liveToolEventsRef.current].filter((event) => !shouldSuppressAgentChatToolEvent(event));
        persistNotes(persona, taskId, handoffBaselineNotes, toolSnap.length > 0 ? toolSnap : null);
        void postTaskStigmergicNote(apiBase, taskId, {
          text: streamedFinal,
          actor: persona,
        }).catch(() => {});
        setTypeoutNote(null);
        resetStreamAppend();
      }

      if (replyJ.run_id && companyId) {
        const rid = replyJ.run_id;
        const streamStatus =
          isStringValue(replyJ.status) && replyJ.status.length > 0
            ? parseRunStatus(replyJ.status)
            : parseRunStatus("running");
        /** Server finished the worker turn in-band — do not poll for a “second” persona note (often never arrives → stuck UI). */
        const streamTerminal = isTerminalAgentChatStatus(replyJ.status);
        const skipWaitForNotePoll = shouldSkipAgentChatNotePoll(replyJ);

        setLiveRun({
          runId: rid,
          skill: replyJ.skill ?? "worker-dispatch",
          status: streamTerminal ? streamStatus : "running",
          summary: null,
          executionVerified: replyJ.execution_verified === true,
          executionMode: replyJ.execution_mode ? parseExecutionMode(replyJ.execution_mode) : undefined,
        });
        void (async () => {
          try {
            const data = await getAgentRun(apiBase, companyId, rid);
            const run = data.run;
            const runMeta = asObject(run?.meta);
            setLiveRun((prev) =>
              prev?.runId === rid
                ? {
                    ...prev,
                    status: parseRunStatus(run?.status),
                    summary: isStringValue(run?.summary) ? run.summary : null,
                    taskId: isStringValue(run?.task_id) ? run.task_id : null,
                    executionMode: parseExecutionMode(run?.meta?.execution_mode),
                    executionVerified: run?.meta?.execution_verified === true,
                    pendingInteractions: parsePendingInteractions(runMeta?.pending_interactions),
                    ...extractRunOperationalMeta(runMeta),
                  }
              : prev,
            );
          } catch {
            /* ignore */
          }
        })();

        if (!skipWaitForNotePoll) {
          const knownKeys = new Set(handoffBaselineNotes.map((n) => `${n.at}::${n.text.slice(0, 40)}`));
          startPollingForReply(
            taskId,
            selectedRow?.registryId ?? null,
            knownKeys,
            persona,
            companionFingerprintForPoll,
          );
        }
      } else {
        setThinking(false);
      }

      const keepStreamBubble =
        hadStreamedText &&
        streamedFinal.length > 0 &&
        Boolean(replyJ.run_id) &&
        !mergedCompanionIntoNotes &&
        !suppressCompanionNarration;
      if (!keepStreamBubble) {
        resetStreamAppend();
      }
      const effectiveReply =
        isStringValue(replyJ.reply) && isWorkerDispatchRoutingStubText(replyJ.reply)
          ? ""
          : replyJ.reply;

      if (!replyJ.ok || replyJ.error) {
        setThinking(false);
        setSendErr(replyJ.error ?? "Agent did not reply");
      } else if (effectiveReply) {
        const agentNote: StigNote = {
          at: replyJ.at ?? new Date().toISOString(),
          actor: persona,
          text: effectiveReply,
        };
        const fullNotes = parseNotesFromResponse(replyJ.context_notes);
        const notesToPersist = fullNotes.length > 0 ? fullNotes : [...notesAfterSend, agentNote];
        const toolSnapRaw = liveToolEventsRef.current.length > 0 ? [...liveToolEventsRef.current] : undefined;
        const toolSnap = toolSnapRaw?.filter((event) => !shouldSuppressAgentChatToolEvent(event));
        persistNotes(persona, taskId, notesToPersist, toolSnap);
        if (hadStreamedText) {
          setTypeoutNote(null);
        } else {
          setTypeoutNote(agentNote);
        }
        setThinking(false);
      } else if (replyJ.ok) {
        /* Worker dispatch: `done` often has run_id but no reply text; companion stream fills the bubble. */
        setThinking(false);
      }

      await refreshWorkspace();
      turnHarnessRef.current.reset();
      toolWireAssemblerRef.current.reset();
      harnessToolDedupeRef.current.clear();
      setLiveToolEvents([]);
      liveToolEventsRef.current = [];
      setHarnessUiVersion((v) => v + 1);
      if (propertiesSelection?.kind === "agent" && companyId) {
        void qc.invalidateQueries({
          queryKey: ["hsm", "operator-thread", apiBase, companyId, propertiesSelection.id],
        });
      }
    } catch (e) {
      setThinking(false);
      turnHarnessRef.current.reset();
      toolWireAssemblerRef.current.reset();
      harnessToolDedupeRef.current.clear();
      setLiveToolEvents([]);
      liveToolEventsRef.current = [];
      setHarnessUiVersion((v) => v + 1);
      const msg = e instanceof Error ? e.message : String(e);
      const low = msg.toLowerCase();
      setSendErr(
        low.includes("failed to fetch") || low.includes("load failed")
          ? `${msg} — Network/CORS/offline: task APIs use NEXT_PUBLIC_API_BASE (Rust) when set; the chat stream is Next-only at /api/agent-chat-reply/stream on this page’s origin. Run the company-console app (e.g. next dev or the desktop UI port), or set NEXT_PUBLIC_AGENT_CHAT_STREAM_URL to the full stream URL if the UI is opened from elsewhere.`
          : msg,
      );
    } finally {
      setSending(false);
    }
  }, [
    apiBase,
    channels,
    companyId,
    draft,
    flushStreamAppendNow,
    chatPersona,
    focusedPersona,
    persistNotes,
    propertiesSelection,
    qc,
    refreshWorkspace,
    resetStreamAppend,
    scheduleStreamAppend,
    startPollingForReply,
    selectedRow,
    tasks,
    pushRunTimeline,
    requestRefinement,
  ]);

  const onRefreshList = useCallback(() => {
    if (!companyId) return;
    void qc.invalidateQueries({ queryKey: ["hsm", "agents", apiBase, companyId] });
    void qc.invalidateQueries({ queryKey: ["hsm", "tasks", apiBase, companyId] });
    void refreshWorkspace();
  }, [apiBase, companyId, qc, refreshWorkspace]);

  // ─── Specialist second-stream launcher ─────────────────────────────────────

  const launchSpecialistStream = useCallback(async (invitedPersona: string, reason: string) => {
    const activePersona = chatPersona;
    const activeTaskId =
      channels[activePersona]?.taskId ?? findBestTaskForPersona(tasks, activePersona) ?? null;
    if (!companyId || !activeTaskId || specialistRunning) return;
    setPendingInvite(null);
    setSpecialistRunning(true);
    setSpecialistPersona(invitedPersona);

    const streamUrl = getAgentChatReplyStreamUrl();
    const priming = reason
      ? `You've been brought in to help. Context: ${reason}`
      : `You've been brought in to help with this task. Please review the thread context and contribute.`;

    try {
      const res = await fetch(streamUrl, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          taskId: activeTaskId,
          persona: invitedPersona,
          companyId,
          notes: [{ at: new Date().toISOString(), actor: "operator", text: priming }],
        }),
      });
      if (!res.ok || !res.body) {
        setSpecialistRunning(false);
        return;
      }

      const reader = res.body.getReader();
      const dec = new TextDecoder();
      let buf = "";
      let specialistText = "";
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        buf += dec.decode(value, { stream: true });
        for (;;) {
          const nl = buf.indexOf("\n");
          if (nl < 0) break;
          const line = buf.slice(0, nl).trim();
          buf = buf.slice(nl + 1);
          if (!line) continue;
          let ev: JsonObject;
          try {
            const parsed = asObject(JSON.parse(line));
            if (!parsed) continue;
            ev = parsed;
          } catch { continue; }
          const t = isStringValue(ev.type) ? ev.type : "";
          if (t === "stream_event") {
            const inner = ev.event;
            const eff = extractAnthropicStreamTextEffect(inner);
            if (eff && eff !== "reset" && "append" in eff) specialistText += eff.append;
          } else if (t === "done" && isStringValue(ev.reply) && ev.reply.trim()) {
            specialistText = ev.reply.trim();
          }
        }
      }

      if (specialistText.trim()) {
        const note: StigNote = { at: new Date().toISOString(), actor: invitedPersona, text: specialistText.trim() };
        persistNotes(activePersona, activeTaskId, [
          ...(channels[activePersona]?.notes ?? []),
          note,
        ]);
        void postTaskStigmergicNote(apiBase, activeTaskId, { text: specialistText.trim(), actor: invitedPersona }).catch(() => {});
      }
    } catch { /* silent */ } finally {
      setSpecialistRunning(false);
    }
  }, [companyId, chatPersona, tasks, apiBase, specialistRunning, channels, persistNotes]);

  const escalateRunToHuman = useCallback(async () => {
    if (!companyId || !liveRun?.taskId) return;
    setRunActionBusy(true);
    setRunActionErr(null);
    try {
      await markTaskRequiresHuman(apiBase, liveRun.taskId, {
        requires_human: true,
        actor: "operator",
        reason: `Escalated from run ${liveRun.runId} (${liveRun.skill})`,
      });
      await refreshWorkspace();
      void qc.invalidateQueries({ queryKey: ["hsm", "tasks", apiBase, companyId] });
    } catch (e) {
      setRunActionErr(e instanceof Error ? e.message : String(e));
    } finally {
      setRunActionBusy(false);
    }
  }, [apiBase, companyId, liveRun?.runId, liveRun?.skill, liveRun?.taskId, qc, refreshWorkspace]);

  const promoteRunFollowupTask = useCallback(async () => {
    if (!companyId || !liveRun) return;
    setRunActionBusy(true);
    setRunActionErr(null);
    try {
      const feedback = await postRunFeedback(apiBase, companyId, liveRun.runId, {
        actor: "operator",
        kind: "blocker",
        body: `Follow-up requested by operator for skill ${liveRun.skill}.`,
      });
      const eventId = feedback.eventId;
      if (!eventId) throw new Error("Feedback event id missing");

      const promoteJ = await promoteRunFeedbackToTask(
        apiBase,
        companyId,
        liveRun.runId,
        eventId,
        {
          title: `Follow-up · ${liveRun.skill}`,
          specification: liveRun.summary ?? `Review run ${liveRun.runId} and complete any remaining work.`,
          owner_persona: chatPersona || undefined,
        },
      );
      await refreshWorkspace();
      void qc.invalidateQueries({ queryKey: ["hsm", "tasks", apiBase, companyId] });
      const tid = promoteJ.taskId;
      if (tid) {
        setPropertiesSelection({
          kind: "task",
          id: tid,
          title: promoteJ.taskTitle ?? `Follow-up · ${liveRun.skill}`,
        });
      }
    } catch (e) {
      setRunActionErr(e instanceof Error ? e.message : String(e));
    } finally {
      setRunActionBusy(false);
    }
  }, [apiBase, companyId, chatPersona, liveRun, qc, refreshWorkspace, setPropertiesSelection]);

  const resumeBlockedRun = useCallback(async () => {
    if (!companyId || !liveRun?.runId || !liveRun.taskId || !chatPersona) return;
    setRunActionBusy(true);
    setRunActionErr(null);
    try {
      const j = await callResumeRun({
        companyId,
        runId: liveRun.runId,
        taskId: liveRun.taskId,
        persona: chatPersona,
      });
      if (j.run_id) {
        pushRunTimeline({
          runId: liveRun.runId,
          phase: "resume",
          message: `Resume requested; continuing as run ${j.run_id}.`,
        });
        setLiveRun((prev) =>
          prev
            ? {
                ...prev,
                runId: j.run_id!,
                status: parseRunStatus(j.status),
                executionMode: parseExecutionMode(j.execution_mode),
                executionVerified: j.execution_verified === true,
                summary: "Resumed from approval checkpoint.",
              }
            : prev,
        );
      }
      setRunNeedsApproval(false);
      setLiveToolEvents([]);
      await refreshWorkspace();
      void qc.invalidateQueries({ queryKey: ["hsm", "tasks", apiBase, companyId] });
    } catch (e) {
      setRunActionErr(e instanceof Error ? e.message : String(e));
    } finally {
      setRunActionBusy(false);
    }
  }, [apiBase, companyId, chatPersona, liveRun?.runId, liveRun?.taskId, pushRunTimeline, qc, refreshWorkspace]);

  const threadNotes = chatPersona ? channels[chatPersona]?.notes ?? [] : [];
  const visibleNotes = threadNotes.slice(-24);
  const showChat = chatPersona.length > 0;
  const harnessSnapshot = useMemo(() => turnHarnessRef.current.getItems(), [harnessUiVersion]);
  const harnessLayoutActive = showChat && (sending || thinking || harnessSnapshot.length > 0);
  const transcriptItems = useMemo((): ChatTranscriptItem[] => {
    if (harnessLayoutActive) {
      return visibleNotes.map((note, i) => ({
        kind: "note" as const,
        key: `note:${note.at}:${i}`,
        note,
        typing: typeoutNote !== null && note.at === typeoutNote.at && note.actor === typeoutNote.actor,
      }));
    }
    const ch = chatPersona ? channels[chatPersona] : undefined;
    const persistedTools: RuntimeToolEvent[] =
      ch?.toolEvents && ch.toolEvents.length > 0 ? ch.toolEvents : [];
    const notes = visibleNotes.map((note, i) => ({
      kind: "note" as const,
      key: `note:${note.at}:${i}`,
      note,
      typing: typeoutNote !== null && note.at === typeoutNote.at && note.actor === typeoutNote.actor,
      sortTs: isoToMs(note.at),
    }));
    const mergedTools = mergeRuntimeToolEventsByCallId(mergeToolEventLists(persistedTools, liveToolEvents)).filter(
      (event) => !shouldSuppressAgentChatToolEvent(event),
    );
    const tools = [...mergedTools]
      .reverse()
      .map((event, i) => ({
        kind: "tool" as const,
        key: `tool:${event.ts_ms ?? 0}:${event.call_id ?? "na"}:${i}`,
        event,
        sortTs: event.ts_ms ?? Date.now(),
      }));
    const items: Array<ChatTranscriptItem & { sortTs: number }> = [...notes, ...tools];
    items.sort((a, b) => a.sortTs - b.sortTs || a.key.localeCompare(b.key));
    const out: ChatTranscriptItem[] = items.map(({ sortTs: _sortTs, ...item }) => item);
    if (thinking) {
      out.push({
        kind: "status",
        key: `status:${liveRun?.runId ?? "thinking"}`,
        text:
          liveRun?.status === "running"
            ? `${chatPersona} is running tools and composing a reply…`
            : thinkingLabel || `${chatPersona} is thinking…`,
      });
    }
    return out;
  }, [
    channels,
    chatPersona,
    harnessLayoutActive,
    liveRun?.runId,
    liveRun?.status,
    thinkingLabel,
    liveToolEvents,
    sending,
    streamAssistantBuf,
    thinking,
    typeoutNote,
    visibleNotes,
  ]);

  const lastAgentNoteKey = useMemo(() => {
    for (let i = transcriptItems.length - 1; i >= 0; i--) {
      const item = transcriptItems[i];
      if (item.kind !== "note") continue;
      const actor = item.note.actor;
      if (actor === "operator" || actor === "operator_resume") continue;
      return item.key;
    }
    return null;
  }, [transcriptItems]);

  const onNotebookSourceClick = useCallback((s: NotebookSource) => {
    setHighlightedSourceId(s.memoryId ?? s.id);
    setRailTab("sources");
  }, []);

  const activeSessionState = liveRun?.status ?? (thinking || sending ? "running" : "idle");
  const currentTurnNumber = Math.max(1, threadNotes.filter((n) => n.actor === "operator").length);
  const activeToolCount = mergeRuntimeToolEventsByCallId(liveToolEvents).length;
  const sessionTouchedPaths = useMemo(() => {
    const ch = chatPersona ? channels[chatPersona] : undefined;
    const persistedTools: RuntimeToolEvent[] = ch?.toolEvents && ch.toolEvents.length > 0 ? ch.toolEvents : [];
    const merged = mergeRuntimeToolEventsByCallId(mergeToolEventLists(persistedTools, liveToolEvents));
    const seen = new Set<string>();
    const out: string[] = [];
    for (const ev of merged) {
      for (const p of extractTouchedPathsFromToolEvent(ev)) {
        if (!p || seen.has(p)) continue;
        seen.add(p);
        out.push(p);
      }
    }
    return out.slice(0, 24);
  }, [channels, chatPersona, liveToolEvents]);

  useEffect(() => {
    const el = chatScrollRef.current;
    if (!el) return;
    const id = requestAnimationFrame(() => {
      el.scrollTo({ top: el.scrollHeight, behavior: "smooth" });
    });
    return () => cancelAnimationFrame(id);
  }, [transcriptItems, typeoutIdx]);

  useEffect(() => {
    if (!showChat || !chatPersona) return;
    const id = requestAnimationFrame(() => {
      chatInputRef.current?.focus();
    });
    return () => cancelAnimationFrame(id);
  }, [showChat, chatPersona]);

  const headerBar = (
    <div className="flex shrink-0 items-center justify-between gap-2 border-b border-[#1a1a1a] px-4 py-2.5">
      <div className="flex items-center gap-1">
        <div className="flex rounded-lg bg-[#111113] p-0.5">
          <button
            type="button"
            title="Agents and chat"
            onClick={() => setRailTab("agents")}
            className={cn(
              "rounded-md px-3 py-1 font-sans text-[12px] font-medium transition-colors",
              railTab === "agents" ? "bg-white/[0.1] text-[#e0e0e0]" : "text-[#555555] hover:text-[#999999]",
            )}
          >
            Agents
          </button>
          <button
            type="button"
            title="Notebook document sources"
            onClick={() => setRailTab("sources")}
            className={cn(
              "rounded-md px-3 py-1 font-sans text-[12px] font-medium transition-colors",
              railTab === "sources" ? "bg-white/[0.1] text-[#e0e0e0]" : "text-[#555555] hover:text-[#999999]",
            )}
          >
            Sources
            {notebookSourceCount > 0 ? (
              <span className="ml-1.5 rounded-full bg-[#8ab4ff]/15 px-1.5 py-0.5 font-mono text-[9px] text-[#8ab4ff]">
                {notebookSourceCount}
              </span>
            ) : null}
          </button>
          <button
            type="button"
            title="Workspace files"
            onClick={() => setRailTab("files")}
            className={cn(
              "rounded-md px-3 py-1 font-sans text-[12px] font-medium transition-colors",
              railTab === "files" ? "bg-white/[0.1] text-[#e0e0e0]" : "text-[#555555] hover:text-[#999999]",
            )}
          >
            Files
          </button>
        </div>
      </div>
      <div className="flex items-center gap-1">
        <button
          type="button"
          title="Refresh"
          onClick={() => onRefreshList()}
          className="flex size-7 items-center justify-center rounded-lg text-[#444444] transition-colors hover:bg-white/[0.06] hover:text-[#999999]"
        >
          <RefreshCw className="size-3" strokeWidth={1.5} />
        </button>
      </div>
    </div>
  );

  /** Single collapsible run harness — tools + tokens live in the transcript (NDJSON stream_event + runtime). */
  const renderRunHarnessFooter = (edge: "top" | "bottom") => {
    if (!liveRun || !companyId) return null;
    const borderClass = edge === "top" ? "border-b border-[#1a1a1a]" : "border-t border-[#1a1a1a]";
    return (
      <Collapsible open={runHarnessOpen} onOpenChange={setRunHarnessOpen} className={cn("shrink-0 bg-[#0a0a0c]", borderClass)}>
        <CollapsibleTrigger className="flex w-full items-center gap-2 px-4 py-2 text-left outline-none hover:bg-white/[0.03] [&[data-state=open]>svg:first-child]:rotate-180">
          <ChevronDown className="size-3.5 shrink-0 text-[#444444] transition-transform" aria-hidden />
          <Badge
            variant="outline"
            className={cn(
              "shrink-0 border font-mono text-[9px] uppercase",
              liveRun.status === "running" && "border-amber-500/50 text-amber-200",
              liveRun.status === "waiting" && "border-sky-500/50 text-sky-200",
              liveRun.status === "success" && "border-emerald-500/40 text-emerald-200",
              liveRun.status === "error" && "border-red-500/40 text-red-200",
              liveRun.status === "cancelled" && "border-[#444444] text-[#999999]",
            )}
          >
            {liveRun.status}
          </Badge>
          <ContextWindowGaugeBadge usage={liveRun.contextWindowUsage} />
          <span className="min-w-0 flex-1 truncate font-mono text-[10px] text-[#a8a8a8]">
            Run · {liveRun.skill}
            {liveRun.executionLabel ? <span className="text-[#555555]"> · {liveRun.executionLabel}</span> : null}
          </span>
        </CollapsibleTrigger>
        <CollapsibleContent className="space-y-2 border-t border-[#1a1a1a] px-3 pb-3 pt-2">
          <div className="flex items-start justify-between gap-2">
            <div className="min-w-0 flex-1 space-y-1">
              <p className="font-mono text-[9px] text-[#777777]">
                mode {liveRun.executionLabel ?? liveRun.executionMode ?? "pending"}
                {liveRun.executionVerified ? " · verified" : " · unverified"}
                {liveRun.taskId ? (
                  <>
                    {" "}
                    ·{" "}
                    <Link
                      href={`/workspace/issues?focus=${encodeURIComponent(liveRun.taskId)}`}
                      className="text-[#6b8cae] hover:underline"
                    >
                      task {liveRun.taskId.slice(0, 8)}…
                    </Link>
                  </>
                ) : null}
              </p>
              {liveRun.executionLane || liveRun.executionProfileLabel ? (
                <ExecutionLaneChip
                  lane={liveRun.executionLane}
                  profileLabel={liveRun.executionProfileLabel}
                  blocked={liveRun.executionProfileBlocked}
                />
              ) : null}
              {liveRun.summary ? (
                <ScrollablePreviewText
                  text={operatorRunText(liveRun.summary)}
                  maxHeightClass="max-h-40"
                  className="font-mono text-[9px] text-[#888888]"
                />
              ) : (
                <p className="font-mono text-[9px] text-[#555555]">Tool traces stream in the transcript above.</p>
              )}
            </div>
            <button
              type="button"
              title="Dismiss run panel"
              className="flex size-7 shrink-0 items-center justify-center rounded-md text-[#666666] hover:bg-white/[0.06] hover:text-[#e8e8e8]"
              onClick={() => setLiveRun(null)}
            >
              <X className="size-3.5" strokeWidth={1.5} />
            </button>
          </div>
          {(liveRun.status === "error" || liveRun.status === "cancelled" || liveRun.status === "success") &&
          liveRun.taskId ? (
            <div className="flex flex-wrap items-center gap-2">
              <Button
                variant="outline"
                size="xs"
                className="border-amber-500/40 bg-transparent font-mono text-[10px] text-amber-200 hover:bg-amber-500/10"
                disabled={runActionBusy}
                onClick={() => void escalateRunToHuman()}
              >
                {runActionBusy ? "Working…" : "Needs Human"}
              </Button>
              <Button
                variant="outline"
                size="xs"
                className="border-[#3b82f6]/40 bg-transparent font-mono text-[10px] text-[#8cc2ff] hover:bg-[#3b82f6]/10"
                disabled={runActionBusy}
                onClick={() => void promoteRunFollowupTask()}
              >
                {runActionBusy ? "Working…" : "Promote Follow-up"}
              </Button>
            </div>
          ) : null}
          {runActionErr ? (
            <p className="font-mono text-[10px] uppercase tracking-wide text-[#D4A843]">[ERROR: {runActionErr}]</p>
          ) : null}
          {runNeedsApproval ? (
            <div className="rounded border border-amber-500/30 bg-amber-500/5 px-2 py-1.5">
              <p className="font-mono text-[10px] text-amber-200">Blocked tool action queued for operator approval.</p>
              <div className="mt-1 flex flex-wrap items-center gap-2">
                <Link
                  href="/workspace/approvals"
                  className="font-mono text-[10px] text-amber-100 underline underline-offset-2"
                >
                  Open approvals inbox
                </Link>
                <Button
                  variant="outline"
                  size="xs"
                  className="border-emerald-500/40 bg-transparent font-mono text-[10px] text-emerald-200 hover:bg-emerald-500/10"
                  disabled={runActionBusy}
                  onClick={() => void resumeBlockedRun()}
                >
                  {runActionBusy ? "Working…" : "Resume Run"}
                </Button>
              </div>
            </div>
          ) : null}
          <ContextWindowGaugeBreakdown usage={liveRun.contextWindowUsage} />
          {runTimeline.length > 0 ? (
            <div className="rounded border border-[#2b2b2b] bg-black/50 p-1.5">
              <p className="mb-1 font-mono text-[9px] uppercase tracking-wide text-[#8ea3bd]">Run timeline</p>
              <div className="max-h-36 space-y-0.5 overflow-y-auto">
                {runTimeline.map((evt) => {
                  const tone =
                    evt.phase === "tool_error" || evt.phase === "checkpoint"
                      ? "text-amber-200"
                      : evt.phase === "run_status" && /error|cancelled/i.test(evt.message)
                        ? "text-red-200"
                        : "text-[#9bb4d0]";
                  return (
                    <p key={`${evt.runId}-${evt.seq}`} className={cn("font-mono text-[9px]", tone)}>
                      #{evt.seq} [{evt.phase}] {evt.message}
                    </p>
                  );
                })}
              </div>
            </div>
          ) : null}
        </CollapsibleContent>
      </Collapsible>
    );
  };

  if (!companyId) {
    return (
      <div className="flex h-full flex-col bg-[#111111]">
        {headerBar}
        <p className="p-3 text-xs leading-relaxed text-[#999999]">Select a company in the header.</p>
      </div>
    );
  }

  return (
    <div className="flex h-full max-h-full min-h-0 w-full flex-col overflow-hidden bg-[#111111]">
      {headerBar}
      {!showChat ? renderRunHarnessFooter("top") : null}

      {propertiesSelection?.kind === "task" ? (
        <div className="shrink-0 overflow-y-auto border-b border-[#2c2c2e] px-4 py-4" style={{ maxHeight: "60%" }}>
          {/* Header */}
          <div className="mb-3 flex items-start justify-between gap-2">
            <div className="min-w-0 flex-1">
              <p className="text-[11px] font-semibold uppercase tracking-wide text-[#636366]">Task</p>
              <p className="mt-1 font-sans text-[14px] font-semibold leading-snug text-[#ebebf5]">
                {propertiesSelection.title ?? propertiesSelection.id}
              </p>
            </div>
            <button
              type="button"
              onClick={() => setPropertiesSelection(null)}
              className="mt-0.5 flex size-6 shrink-0 items-center justify-center rounded-md text-[#636366] transition-colors hover:bg-white/[0.08] hover:text-[#ebebf5]"
              title="Close"
            >
              <X className="size-3.5" />
            </button>
          </div>

          {selectedTask ? (
            <>
              {/* State row */}
              <div className="mb-3 flex flex-wrap items-center gap-2">
                {(() => {
                  const s = (selectedTask.state ?? "").toLowerCase();
                  const isDone = s === "done" || s === "completed";
                  const isActive = s === "active" || s === "in_progress" || s === "running";
                  const isFailed = s === "failed" || s === "error" || s === "cancelled";
                  const dotCn = isDone
                    ? "bg-[#30d158]"
                    : isActive
                      ? "bg-[#0a84ff] nd-agent-status-dot--busy"
                      : isFailed
                        ? "bg-[#ff453a]"
                        : "bg-[#636366]";
                  return (
                    <span className="inline-flex items-center gap-1.5">
                      <span className={cn("size-2 shrink-0 rounded-full", dotCn)} />
                      <span className="font-sans text-[12px] font-medium text-[#8e8e93]">{selectedTask.state}</span>
                    </span>
                  );
                })()}
                {selectedTask.owner_persona ? (
                  <span className="inline-flex items-center gap-1 rounded-md bg-white/[0.06] px-2 py-0.5">
                    <Bot className="size-3 text-[#636366]" />
                    <span className="font-sans text-[12px] text-[#8e8e93]">{selectedTask.owner_persona}</span>
                  </span>
                ) : null}
                {isPlanTask(selectedTask) ? (
                  <span className="rounded-md border border-violet-500/40 px-1.5 py-0.5 font-sans text-[11px] text-violet-400">
                    plan
                  </span>
                ) : null}
              </div>

              {/* Run outcome */}
              {selectedTask.run ? (
                <div className="mb-3 rounded-lg border border-[#2c2c2e] bg-[#1c1c1e] p-3">
                  <p className="mb-2 text-[11px] font-semibold uppercase tracking-wide text-[#636366]">Run outcome</p>
                  <div className="space-y-1.5">
                    {/* Tool calls */}
                    <div className="flex items-center justify-between">
                      <span className="font-sans text-[12px] text-[#636366]">Tool calls</span>
                      <span className={cn(
                        "font-sans text-[13px] font-medium",
                        (selectedTask.run.tool_calls ?? 0) > 0 ? "text-[#ebebf5]" : "text-[#636366]"
                      )}>
                        {(selectedTask.run.tool_calls ?? 0) > 0
                          ? `${selectedTask.run.tool_calls} executed`
                          : "No tool calls executed"}
                      </span>
                    </div>
                    {/* Status */}
                    <div className="flex items-center justify-between">
                      <span className="font-sans text-[12px] text-[#636366]">Status</span>
                      <span className={cn(
                        "font-sans text-[12px] font-medium",
                        selectedTask.run.status === "done" || selectedTask.run.status === "completed"
                          ? "text-[#30d158]"
                          : selectedTask.run.status === "failed" || selectedTask.run.status === "error"
                            ? "text-[#ff453a]"
                            : "text-[#8e8e93]"
                      )}>
                        {selectedTask.run.status}
                      </span>
                    </div>
                    {/* Finished at */}
                    {selectedTask.run.finished_at ? (
                      <div className="flex items-center justify-between">
                        <span className="font-sans text-[12px] text-[#636366]">Finished</span>
                        <span className="font-sans text-[12px] text-[#8e8e93]">
                          {new Date(selectedTask.run.finished_at).toLocaleString(undefined, {
                            month: "short", day: "numeric", hour: "2-digit", minute: "2-digit",
                          })}
                        </span>
                      </div>
                    ) : null}
                    {/* Log tail */}
                    {selectedTask.run.log_tail?.trim() ? (
                      <div className="mt-2 border-t border-[#2c2c2e] pt-2">
                        <p className="mb-1 text-[10px] font-semibold uppercase tracking-wide text-[#636366]">Outcome</p>
                        <ScrollablePreviewText
                          text={operatorRunText(selectedTask.run.log_tail)}
                          maxHeightClass="max-h-48"
                          className="font-sans text-[12px] leading-relaxed text-[#8e8e93]"
                        />
                      </div>
                    ) : null}
                  </div>
                </div>
              ) : (
                <div className="mb-3 rounded-lg border border-[#2c2c2e] bg-[#1c1c1e] px-3 py-2.5">
                  <p className="font-sans text-[12px] text-[#636366]">No run data yet</p>
                </div>
              )}

              {/* Specification */}
              {selectedTask.specification?.trim() ? (
                <div className="mb-3">
                  <p className="mb-1.5 text-[11px] font-semibold uppercase tracking-wide text-[#636366]">Objective</p>
                  <ScrollablePreviewText
                    text={selectedTask.specification.trim()}
                    maxHeightClass="max-h-40"
                    className="font-sans text-[13px] leading-relaxed text-[#8e8e93]"
                  />
                </div>
              ) : null}

              {/* Plan → Build action */}
              {isPlanTask(selectedTask) && isDoneTask(selectedTask) ? (
                <div className="mb-3">
                  <Button
                    variant="outline"
                    size="xs"
                    className="border-violet-500/50 bg-transparent font-sans text-[12px] text-violet-300 hover:bg-violet-500/10"
                    disabled={buildIssue.isPending}
                    onClick={() => buildIssue.mutate(selectedTask)}
                  >
                    {buildIssue.isPending ? "Building…" : "Build issue from plan"}
                  </Button>
                  {buildIssue.isError ? (
                    <p className="mt-1 text-[11px] text-red-400">
                      {buildIssue.error instanceof Error ? buildIssue.error.message : String(buildIssue.error)}
                    </p>
                  ) : null}
                </div>
              ) : null}
            </>
          ) : (
            <div className="mb-3 rounded-lg border border-[#2c2c2e] bg-[#1c1c1e] px-3 py-2.5">
              <p className="font-mono text-[11px] text-[#636366]">{propertiesSelection.id}</p>
            </div>
          )}

          {/* Footer actions */}
          <div className="flex items-center gap-2">
            <Link
              href={`/workspace/issues?focus=${encodeURIComponent(propertiesSelection.id)}`}
              className="flex-1 rounded-lg border border-[#3a3a3c] bg-transparent px-3 py-1.5 text-center font-sans text-[13px] font-medium text-[#8e8e93] transition-colors duration-[130ms] hover:bg-white/[0.06] hover:text-[#ebebf5]"
            >
              View in Issues
            </Link>
          </div>
        </div>
      ) : null}

      {railTab === "sources" && companyId ? (
        <DocumentSourcesNotebook
          apiBase={apiBase}
          companyId={companyId}
          highlightedSourceId={highlightedSourceId}
          onSelectSource={(a) => setHighlightedSourceId(("memory_id" in a && a.memory_id) ? a.memory_id : a.id)}
        />
      ) : railTab === "files" ? (
        <WorkspaceRailFileBrowser
          apiBase={apiBase}
          companyId={companyId}
          focusPath={fileBrowserFocusPath}
          onFocusHandled={() => setFileBrowserFocusPath(null)}
        />
      ) : !showChat ? (
        <>
          <div className="min-h-0 flex-1 overflow-y-auto px-3 py-3">
            {agentsLoading || tasksLoading ? (
              <p className="px-2 py-4 font-sans text-[13px] text-[#555555]">Loading agents…</p>
            ) : rows.length === 0 ? (
              <p className="px-2 py-4 font-sans text-[13px] leading-relaxed text-[#555555]">
                No agents yet. Add one from the Marketplace or assign a task with an owner.
              </p>
            ) : (
              <ul className="space-y-0.5">
                {rows.map((row) => {
                  const active = chatPersona === row.persona;
                  const busy = workingPersonas.has(row.persona);
                  return (
                    <li key={row.persona}>
                      <div
                        className={cn(
                          "group flex w-full items-stretch rounded-xl transition-colors duration-150",
                          active ? "bg-white/[0.08]" : "hover:bg-white/[0.04]",
                        )}
                      >
                        <button
                          type="button"
                          title={`Chat with ${row.persona}`}
                          aria-label={
                            busy
                              ? `${row.persona}, active work in progress, open chat`
                              : `Chat with ${row.persona}`
                          }
                          onClick={() => selectPersona(row)}
                          className="flex min-w-0 flex-1 items-center gap-3 px-3 py-2.5 text-left"
                        >
                          <span
                            className={cn(
                              "size-2 shrink-0 rounded-full",
                              busy ? "bg-[#4A9E5C] nd-agent-status-dot--busy" : "bg-[#333333]",
                            )}
                            aria-hidden
                          />
                          <div className="min-w-0 flex-1">
                            <span className="block font-sans text-[14px] font-medium leading-tight text-[#e0e0e0]">
                              {row.persona}
                            </span>
                            <p className="mt-0.5 line-clamp-1 font-sans text-[12px] leading-snug text-[#666666]">
                              {rowSubtitle(row)}
                            </p>
                          </div>
                        </button>
                        <div className="flex shrink-0 items-center self-center pr-1">
                          {row.registryId && companySlug ? (
                            <Link
                              href={companyScopedAgentHref(companySlug, row.registryId, "tab=workspace")}
                              className="flex size-9 items-center justify-center rounded-lg text-[#444444] transition-colors hover:bg-white/[0.06] hover:text-[#999999]"
                              title="Open agent page"
                              aria-label={`Open full page for ${row.persona}`}
                              onClick={(e) => e.stopPropagation()}
                            >
                              <FolderOpen className="size-3.5" strokeWidth={1.5} aria-hidden />
                            </Link>
                          ) : null}
                          <button
                            type="button"
                            title={`Message ${row.persona}`}
                            aria-label={`Open message chat with ${row.persona}`}
                            onClick={() => selectPersona(row)}
                            className={cn(
                              "flex size-9 shrink-0 items-center justify-center rounded-lg transition-colors",
                              active
                                ? "text-[#e8e8e8]"
                                : "text-[#444444] hover:bg-white/[0.06] hover:text-[#999999]",
                            )}
                          >
                            <MessageSquare className="size-3.5" strokeWidth={1.5} aria-hidden />
                          </button>
                        </div>
                      </div>
                    </li>
                  );
                })}
              </ul>
            )}
          </div>
          <div className="shrink-0 border-t border-[#1a1a1a] px-4 py-3">
            <p className="text-center font-sans text-[12px] leading-relaxed text-[#444444]">
              Select an agent to start chatting
            </p>
          </div>
        </>
      ) : (
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
          {/* ── Chat header ── */}
          <div className="chat-header">
            <span
              className={cn(
                "size-2.5 shrink-0 rounded-full bg-[#4A9E5C]",
                workingPersonas.has(chatPersona) && "nd-agent-status-dot--busy",
              )}
              aria-hidden
            />
            <div className="min-w-0 flex-1">
              <p className="chat-header__name">{chatPersona}</p>
              {selectedRow?.role ? (
                <p className="chat-header__status">{selectedRow.role}</p>
              ) : null}
            </div>
            {(activeSessionState !== "idle" || activeToolCount > 0) ? (
              <span className="shrink-0 rounded-full bg-[#1a1a1e] px-2.5 py-0.5 font-sans text-[11px] text-[#888888]">
                {activeSessionState === "running" ? `Running · ${activeToolCount} tool${activeToolCount === 1 ? "" : "s"}` : `Turn ${formatTurnOrdinal(Math.max(1, currentTurnNumber))}`}
              </span>
            ) : null}
            <button
              type="button"
              title="Reset session"
              onClick={resetAgentSessionCache}
              className="flex size-8 shrink-0 items-center justify-center rounded-lg text-[#555555] transition-colors hover:bg-white/[0.06] hover:text-[#aaaaaa]"
            >
              <RefreshCw className="size-3.5" strokeWidth={1.5} />
            </button>
            <button
              type="button"
              title="Close"
              onClick={clearAgent}
              className="flex size-8 shrink-0 items-center justify-center rounded-lg text-[#555555] transition-colors hover:bg-white/[0.06] hover:text-[#aaaaaa]"
            >
              <X className="size-3.5" strokeWidth={1.5} />
            </button>
          </div>

          <AgentChatRuntimeBadge live={liveRuntime} />

          {/* Session files — collapsed into a subtle expandable strip */}
          {sessionTouchedPaths.length > 0 ? (
            <details className="shrink-0 border-b border-[#1a1a1a] group/files">
              <summary className="flex cursor-pointer list-none items-center gap-2 px-4 py-1.5 font-sans text-[11px] text-[#555555] hover:text-[#888888] [&::-webkit-details-marker]:hidden">
                <ChevronRight className="size-3 shrink-0 transition-transform group-open/files:rotate-90" aria-hidden />
                {sessionTouchedPaths.length} file{sessionTouchedPaths.length === 1 ? "" : "s"} modified
              </summary>
              <div className="flex flex-wrap gap-1 px-4 pb-2">
                {sessionTouchedPaths.slice(0, 8).map((p) => (
                  <button
                    key={p}
                    type="button"
                    onClick={() => { setRailTab("files"); setFileBrowserFocusPath(p); }}
                    title={p}
                    className="max-w-full truncate rounded-md bg-[#141416] px-2 py-0.5 font-mono text-[10px] text-[#777777] hover:bg-[#1c1c1e] hover:text-[#aaaaaa]"
                  >
                    {p}
                  </button>
                ))}
              </div>
            </details>
          ) : null}

          {compactionBanner ? (
            <div className="shrink-0 flex items-center justify-between gap-2 border-b border-[#1a1a1a] bg-[#0c0c0e] px-4 py-2">
              <p className="font-sans text-[11px] text-[#666666]">
                {compactionBanner.notesCompacted} earlier message{compactionBanner.notesCompacted === 1 ? "" : "s"} summarized · {compactionBanner.notesKept} recent kept
              </p>
              <button
                type="button"
                title="Dismiss"
                className="shrink-0 text-[11px] text-[#444444] hover:text-[#888888]"
                onClick={() => setCompactionBanner(null)}
              >
                ✕
              </button>
            </div>
          ) : null}

          <div ref={chatScrollRef} className="min-h-0 flex-1 overflow-y-auto px-4 py-5">
            {transcriptItems.length === 0 && !harnessLayoutActive ? (
              <div className="flex h-full flex-col items-center justify-center gap-3 text-center">
                <Bot className="size-8 text-[#333333]" strokeWidth={1} aria-hidden />
                <p className="max-w-[220px] font-sans text-[14px] leading-relaxed text-[#555555]">
                  Send a message to start a conversation with {chatPersona}.
                </p>
              </div>
            ) : (
              <div className="space-y-4">
                {transcriptItems.map((item) => {
                  if (item.kind === "note") {
                    const n = item.note;
                    const isUser = n.actor === "operator" || n.actor === "operator_resume";
                    const renderedNoteText = isUser ? n.text : formatLiveAgentTranscriptText(n.text);
                    const useNotebookFootnotes =
                      !isUser && item.key === lastAgentNoteKey && turnNotebookSources.length > 0;
                    return (
                      <div key={item.key} className={cn("flex flex-col", isUser ? "items-end" : "items-start")}>
                        <div className={cn("chat-bubble", isUser ? "chat-bubble--user" : "chat-bubble--agent")}>
                          {item.typing && typeoutNote ? (
                            <div className="nd-stream-assistant__body">
                              <div className="min-w-0 flex-1">
                                {useNotebookFootnotes ? (
                                  <MarkdownWithSourceFootnotes
                                    text={
                                      isUser
                                        ? typeoutNote.text.slice(0, typeoutIdx)
                                        : formatLiveAgentTranscriptText(typeoutNote.text.slice(0, typeoutIdx))
                                    }
                                    sources={turnNotebookSources}
                                    onSourceClick={onNotebookSourceClick}
                                  />
                                ) : (
                                  <WorkspaceMarkdownBody
                                    text={
                                      isUser
                                        ? typeoutNote.text.slice(0, typeoutIdx)
                                        : formatLiveAgentTranscriptText(typeoutNote.text.slice(0, typeoutIdx))
                                    }
                                  />
                                )}
                              </div>
                              {typeoutIdx < typeoutNote.text.length ? (
                                <span
                                  className="nd-stream-assistant__caret nd-stream-assistant__caret--pulse"
                                  aria-hidden
                                />
                              ) : null}
                            </div>
                          ) : useNotebookFootnotes ? (
                            <MarkdownWithSourceFootnotes
                              text={renderedNoteText}
                              sources={turnNotebookSources}
                              onSourceClick={onNotebookSourceClick}
                            />
                          ) : (
                            <WorkspaceMarkdownBody text={renderedNoteText} />
                          )}
                        </div>
                        {n.at ? (
                          <p className={cn("chat-bubble__time", isUser && "chat-bubble__time--right")}>
                            {n.at.slice(11, 16)}
                          </p>
                        ) : null}
                      </div>
                    );
                  }
                  if (item.kind === "tool") {
                    return <OperatorTranscriptToolRow key={item.key} event={item.event} />;
                  }
                  return (
                    <div key={item.key} className="flex items-center gap-2 px-1 py-1">
                      <span className="size-1 shrink-0 rounded-full bg-[#333333]" aria-hidden />
                      <p className="font-sans text-[12px] text-[#666666]">{item.text}</p>
                    </div>
                  );
                })}
                {harnessLayoutActive ? (
                  <OperatorHarnessTurnCard
                    items={harnessSnapshot}
                    thinking={thinking}
                    thinkingLabel={thinkingLabel}
                    chatPersona={chatPersona}
                    notebookSources={turnNotebookSources}
                    onSourceClick={onNotebookSourceClick}
                  />
                ) : null}
              </div>
            )}
          </div>

          {(runNeedsApproval || runActionErr || liveRun?.status === "error" || liveRun?.status === "cancelled")
            ? renderRunHarnessFooter("bottom")
            : null}
          {liveRun?.status === "error" && runFailureHint(liveRun.summary) ? (
            <div className="shrink-0 border-t border-amber-500/30 bg-amber-500/5 px-3 py-2">
              <p className="font-mono text-[10px] text-amber-200">
                {runFailureHint(liveRun.summary)}
              </p>
            </div>
          ) : null}

          {/* ── Missing credential banners ──────────────────────────────── */}
          {missingCredentials.length > 0 ? (
            <div className="shrink-0 space-y-1 border-t border-amber-500/20 bg-amber-500/5 px-4 py-3">
              {missingCredentials.map((cred) => (
                <div key={cred.id} className="flex items-center justify-between gap-3">
                  <div className="flex items-center gap-2 min-w-0">
                    <span className="size-1.5 shrink-0 rounded-full bg-amber-400" />
                    <p className="truncate font-sans text-[12px] text-amber-200">
                      <span className="font-semibold">{cred.provider}</span> key missing
                      {cred.toolName !== "tool" ? (
                        <span className="ml-1 text-amber-300/70">· {cred.toolName}</span>
                      ) : null}
                    </p>
                  </div>
                  <div className="flex shrink-0 items-center gap-2">
                    <a
                      href="/workspace/connectors"
                      className="rounded-md border border-amber-500/30 bg-amber-500/10 px-2.5 py-1 font-sans text-[11px] font-medium text-amber-300 transition-colors hover:bg-amber-500/20"
                    >
                      Add key →
                    </a>
                    <button
                      type="button"
                      className="text-[11px] text-amber-400/50 hover:text-amber-400"
                      onClick={() => setMissingCredentials((prev) => prev.filter((c) => c.id !== cred.id))}
                    >
                      ✕
                    </button>
                  </div>
                </div>
              ))}
            </div>
          ) : null}

          {/* ── Specialist invite banner ─────────────────────────────────── */}
          {pendingInvite ? (
            <div className="shrink-0 flex items-center justify-between gap-3 border-t border-[#0a84ff]/20 bg-[#0a84ff]/8 px-4 py-3">
              <div className="flex items-center gap-2 min-w-0">
                <span className="size-1.5 shrink-0 rounded-full bg-[#0a84ff]" />
                <p className="truncate font-sans text-[12px] text-[#a0c4ff]">
                  <span className="font-semibold capitalize">{pendingInvite.persona}</span> wants to join
                  {pendingInvite.reason ? (
                    <span className="ml-1 text-[#7aabee]">· {pendingInvite.reason.slice(0, 60)}</span>
                  ) : null}
                </p>
              </div>
              <div className="flex shrink-0 items-center gap-2">
                <button
                  type="button"
                  disabled={specialistRunning}
                  className="rounded-md border border-[#0a84ff]/30 bg-[#0a84ff]/15 px-2.5 py-1 font-sans text-[11px] font-medium text-[#60aaff] transition-colors hover:bg-[#0a84ff]/25 disabled:opacity-50"
                  onClick={() => void launchSpecialistStream(pendingInvite.persona, pendingInvite.reason)}
                >
                  {specialistRunning ? "Connecting…" : "Bring in →"}
                </button>
                <button
                  type="button"
                  className="text-[11px] text-[#4a6a8f] hover:text-[#7aabee]"
                  onClick={() => setPendingInvite(null)}
                >
                  ✕
                </button>
              </div>
            </div>
          ) : null}

          {/* ── Specialist active indicator ──────────────────────────────── */}
          {specialistRunning && specialistPersona ? (
            <div className="shrink-0 flex items-center gap-2 border-t border-[#2c2c2e] bg-[#161618] px-4 py-2">
              <span className="size-1.5 shrink-0 animate-pulse rounded-full bg-[#0a84ff]" />
              <p className="font-sans text-[11px] text-[#4a84c4]">
                <span className="capitalize">{specialistPersona}</span> is responding…
              </p>
            </div>
          ) : null}

          <div className="chat-composer">
            {sendErr ? (
              <p className="mb-2 font-sans text-[12px] text-[#c45a5a]">
                {sendErr}
              </p>
            ) : null}
            {refinementPreview ? (
              <AgentChatRefinementPreview
                original={refinementPreview.original}
                refined={refinementPreview.refined}
                model={refinementPreview.model}
                onCancel={() => {
                  setDraft(refinementPreview.original);
                  setRefinementPreview(null);
                  chatInputRef.current?.focus();
                }}
                onAccept={() => {
                  setRefinementUndo(refinementPreview.original);
                  setDraft(refinementPreview.refined);
                  setRefinementPreview(null);
                  chatInputRef.current?.focus();
                }}
              />
            ) : null}
            <div className="relative">
              <Textarea
                ref={chatInputRef}
                value={draft}
                onChange={(e) => {
                  setDraft(e.target.value);
                  setRefinementPreview(null);
                  setRefinementUndo(null);
                }}
                onKeyDown={(e) => {
                  if (e.key !== "Enter") return;
                  if (e.shiftKey) return;
                  if (e.nativeEvent.isComposing) return;
                  e.preventDefault();
                  void sendHandoff();
                }}
                placeholder={`Message ${chatPersona}…`}
                rows={1}
                disabled={sending || refining}
                className="chat-composer__input min-h-[44px] max-h-[160px] pr-28"
              />
              <button
                type="button"
                disabled={sending || refining || dictation.busy || !draft.trim()}
                title="Refine intent before sending"
                aria-label="Refine intent before sending"
                className={cn(
                  "absolute bottom-2.5 right-[5.25rem] flex size-8 items-center justify-center rounded-lg transition-colors",
                  refining
                    ? "text-[#6f9ac9]"
                    : draft.trim()
                      ? "text-[#7593b1] hover:bg-[#202a33] hover:text-[#b9d2ea]"
                      : "text-[#444444]",
                )}
                onClick={() => void requestRefinement(draft)}
              >
                <Sparkles className={cn("size-4", refining && "animate-pulse")} strokeWidth={1.5} />
              </button>
              <button
                type="button"
                disabled={sending || refining || dictation.busy}
                title={dictation.listening ? "Stop FluidVoice dictation" : "Dictate with FluidVoice"}
                aria-pressed={dictation.listening}
                className={cn(
                  "absolute bottom-2.5 right-11 flex size-8 items-center justify-center rounded-lg transition-colors",
                  dictation.listening
                    ? "bg-[#0a84ff] text-white"
                    : dictation.processing
                      ? "text-[#666666]"
                      : "text-[#888888] hover:bg-[#2c2c2e] hover:text-[#cccccc]",
                )}
                onClick={() => dictation.toggleListening()}
              >
                <Mic className="size-4" strokeWidth={1.5} />
              </button>
              <button
                type="button"
                disabled={sending || refining || !draft.trim()}
                title="Send"
                className={cn(
                  "absolute bottom-2.5 right-3 flex size-8 items-center justify-center rounded-lg transition-colors",
                  draft.trim()
                    ? "bg-white text-black hover:bg-[#e0e0e0]"
                    : "text-[#444444]",
                )}
                onClick={() => void sendHandoff()}
              >
                <Send className="size-4" strokeWidth={1.5} />
              </button>
            </div>
            <div className="chat-composer__hint flex items-center justify-between gap-3">
              <p>
                <kbd className="font-sans">↵</kbd> send · <kbd className="font-sans">⇧↵</kbd> new line
                {dictation.busy
                  ? " · FluidVoice listening…"
                  : " · FluidVoice voice input · /refine previews intent"}
              </p>
              {refinementUndo ? (
                <button
                  type="button"
                  className="shrink-0 text-[#7593b1] hover:text-[#b9d2ea]"
                  onClick={() => {
                    setDraft(refinementUndo);
                    setRefinementUndo(null);
                    chatInputRef.current?.focus();
                  }}
                >
                  Undo refinement
                </button>
              ) : null}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
