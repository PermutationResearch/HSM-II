import { extractAnthropicStreamTextEffect } from "@/app/lib/claude-stream-shape";
import type { ContextWindowUsage } from "@/app/lib/hsm-api-types";
import { isNumberValue, isRecordValue, isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";
import type { NotebookSource } from "@/app/lib/notebook-sources";
import { operatorFacingAgentChatFailure } from "@/app/lib/agent-chat-stream-policy.mjs";
import type { AgentChatSkillSelectionMode } from "@/app/lib/agent-chat-turn-contract";

export type AgentChatSkillSelectionNotice = {
  mode: AgentChatSkillSelectionMode;
  status: string;
  abstained: boolean;
  advisoryOnly: boolean;
  selectedSkill?: {
    id: string;
    slug: string;
    name: string;
    version: string;
  };
};

export type AgentChatReplyState = {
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

export type AgentChatClientStreamEffect =
  | { kind: "notebook_sources"; sources: NotebookSource[] }
  | { kind: "runtime_payload"; payload: JsonValue }
  | { kind: "runtime_badge"; label: string; demoLine?: string; smallModelDemo: boolean }
  | { kind: "thin_harness"; model: string }
  | {
      kind: "execution_lane";
      lane?: string;
      profileLabel?: string;
      blocked?: string | null;
    }
  | {
      kind: "stream_event";
      event: JsonValue | undefined;
      textEffect: ReturnType<typeof extractAnthropicStreamTextEffect>;
    }
  | { kind: "usage"; contextWindowUsage: ContextWindowUsage }
  | { kind: "compaction"; notesCompacted: number; notesKept: number }
  | { kind: "slash_command"; command: string; skill?: string }
  | { kind: "skill_selection"; selection: AgentChatSkillSelectionNotice };

export type AgentChatClientStreamState = {
  lineBuffer: string;
  reply: AgentChatReplyState;
  hadStreamedText: boolean;
};

export type AgentChatClientStreamReduction = {
  state: AgentChatClientStreamState;
  effects: AgentChatClientStreamEffect[];
};

export function createAgentChatClientStreamState(): AgentChatClientStreamState {
  return {
    lineBuffer: "",
    reply: { ok: false },
    hadStreamedText: false,
  };
}

export function reduceAgentChatStreamEvent(
  state: AgentChatClientStreamState,
  event: JsonObject,
): AgentChatClientStreamReduction {
  const type = isStringValue(event.type) ? event.type : "";
  if (type === "error") {
    return {
      state: {
        ...state,
        reply: {
          ok: false,
          error: isStringValue(event.message)
            ? operatorFacingAgentChatFailure(event.message)
            : "Stream error",
          run_id: isStringValue(event.run_id) ? event.run_id : undefined,
        },
      },
      effects: [],
    };
  }
  if (type === "done") {
    return {
      state: {
        ...state,
        reply: {
          ok: event.ok === true,
          outcome: isStringValue(event.outcome) ? event.outcome : undefined,
          reply: isStringValue(event.reply) ? event.reply : undefined,
          at: isStringValue(event.at) ? event.at : undefined,
          context_notes: event.context_notes,
          run_id: isStringValue(event.run_id) ? event.run_id : undefined,
          skill: isStringValue(event.skill) ? event.skill : undefined,
          status: isStringValue(event.status) ? event.status : undefined,
          execution_mode: isStringValue(event.execution_mode) ? event.execution_mode : undefined,
          worker_evidence: event.worker_evidence === true,
          execution_verified: event.execution_verified === true,
          finalized: event.finalized === true,
        },
      },
      effects: [],
    };
  }

  const effect = eventEffect(type, event);
  if (!effect) return { state, effects: [] };
  const hadStreamedText = effect.kind === "stream_event" && effect.textEffect
    ? true
    : state.hadStreamedText;
  return { state: { ...state, hadStreamedText }, effects: [effect] };
}

export function reduceAgentChatNdjsonChunk(
  state: AgentChatClientStreamState,
  chunk: string,
): AgentChatClientStreamReduction {
  const parts = `${state.lineBuffer}${chunk}`.split("\n");
  const lineBuffer = parts.pop() ?? "";
  let next = { ...state, lineBuffer };
  const effects: AgentChatClientStreamEffect[] = [];

  for (const rawLine of parts) {
    const event = parseEventLine(rawLine);
    if (!event) continue;
    const reduced = reduceAgentChatStreamEvent(next, event);
    next = { ...reduced.state, lineBuffer };
    effects.push(...reduced.effects);
  }
  return { state: next, effects };
}

function parseEventLine(rawLine: string): JsonObject | null {
  const line = rawLine.trim();
  if (!line) return null;
  try {
    const parsed: unknown = JSON.parse(line);
    return isRecordValue(parsed) ? parsed : null;
  } catch {
    return null;
  }
}

function eventEffect(type: string, event: JsonObject): AgentChatClientStreamEffect | null {
  if (type === "notebook_sources") {
    const sources = parseNotebookSources(event.sources);
    return sources.length > 0 ? { kind: "notebook_sources", sources } : null;
  }
  if (type === "runtime") {
    if (event.payload !== undefined) return { kind: "runtime_payload", payload: event.payload };
    const label = isStringValue(event.label) ? event.label : "";
    if (event.kind !== "agent_chat_config" && !label) return null;
    return {
      kind: "runtime_badge",
      label,
      demoLine: isStringValue(event.demo_line) ? event.demo_line : undefined,
      smallModelDemo: event.small_model_demo === true,
    };
  }
  if (type === "phase" && event.phase === "thin_harness" && isStringValue(event.model)) {
    return { kind: "thin_harness", model: event.model };
  }
  if (type === "phase" && event.phase === "execution_lane") {
    return {
      kind: "execution_lane",
      lane: isStringValue(event.lane) ? event.lane : undefined,
      profileLabel: isStringValue(event.profile_label) ? event.profile_label : undefined,
      blocked: isStringValue(event.blocked) ? event.blocked : event.blocked === null ? null : undefined,
    };
  }
  if (type === "stream_event") {
    return {
      kind: "stream_event",
      event: event.event,
      textEffect: extractAnthropicStreamTextEffect(event.event),
    };
  }
  if (type === "usage") {
    const contextWindowUsage = parseContextWindowUsage(event.context_window_usage);
    return contextWindowUsage ? { kind: "usage", contextWindowUsage } : null;
  }
  if (type === "phase" && event.phase === "context_compaction") {
    return {
      kind: "compaction",
      notesCompacted: isNumberValue(event.notes_compacted) ? event.notes_compacted : 0,
      notesKept: isNumberValue(event.notes_kept) ? event.notes_kept : 0,
    };
  }
  if (type === "phase" && event.phase === "slash_command") {
    return {
      kind: "slash_command",
      command: isStringValue(event.command) ? event.command : "command",
      skill: isStringValue(event.skill) ? event.skill : undefined,
    };
  }
  if (type === "phase" && event.phase === "skill_selection") {
    const selection = parseSkillSelectionNotice(event);
    return selection ? { kind: "skill_selection", selection } : null;
  }
  return null;
}

function parseSkillSelectionMode(value: JsonValue | undefined): AgentChatSkillSelectionMode | null {
  return value === "off" || value === "recommend" || value === "auto_load" ? value : null;
}

function parseSkillSelectionNotice(event: JsonObject): AgentChatSkillSelectionNotice | null {
  const mode = parseSkillSelectionMode(event.mode);
  if (!mode || !isStringValue(event.status)) return null;
  const selected = isRecordValue(event.selected_skill) ? event.selected_skill : null;
  const selectedSkill = selected
    && isStringValue(selected.id)
    && isStringValue(selected.slug)
    && isStringValue(selected.name)
    && isStringValue(selected.version)
    ? { id: selected.id, slug: selected.slug, name: selected.name, version: selected.version }
    : undefined;
  return {
    mode,
    status: event.status,
    abstained: event.abstained === true,
    advisoryOnly: event.advisory_only !== false,
    selectedSkill,
  };
}

function parseContextWindowUsage(value: JsonValue | undefined): ContextWindowUsage | null {
  if (!isRecordValue(value) || value.schema !== "company_os.context_window_usage.v1") return null;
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
  return {
    schema: "company_os.context_window_usage.v1",
    window_tokens: windowTokens,
    estimated_prompt_tokens: isNumberValue(value.estimated_prompt_tokens) ? value.estimated_prompt_tokens : 0,
    provider_prompt_tokens:
      isNumberValue(value.provider_prompt_tokens) && value.provider_prompt_tokens > 0
        ? value.provider_prompt_tokens
        : null,
    compaction_threshold_percent: isNumberValue(value.compaction_threshold_percent)
      ? value.compaction_threshold_percent
      : 0.85,
    sections,
  };
}

function parseNotebookSources(value: JsonValue | undefined): NotebookSource[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => {
    if (
      !isRecordValue(item)
      || !isStringValue(item.id)
      || !isNumberValue(item.index)
      || !isStringValue(item.title)
      || !isStringValue(item.excerpt)
    ) return [];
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
      matchedVia: Array.isArray(item.matchedVia) ? item.matchedVia.filter(isStringValue) : undefined,
    }];
  });
}
