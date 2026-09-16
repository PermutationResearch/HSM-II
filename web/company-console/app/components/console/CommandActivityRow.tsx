"use client";

import { ChevronRight } from "lucide-react";

import type { WorkspaceRuntimeToolEvent } from "@/app/components/console/WorkspaceAgentTranscript";
import { operatorFacingAgentChatFailure } from "@/app/lib/agent-chat-stream-policy.mjs";
import { cn } from "@/app/lib/utils";

type CommandState = "running" | "complete" | "failed" | "waiting";
type CommandCategory = { label: string; accent: string };
type StatePresentation = { glyph: string; label: string; color: string };

function stateForEvent(event: WorkspaceRuntimeToolEvent): CommandState {
  const message = event.message ?? "";
  if (
    event.success === false
    || /^(?:error|failed|failure|blocked|denied)\b/i.test(message.trim())
    || /\b(?:command|tool)\s+(?:failed|error|blocked|denied)\b/i.test(message)
  ) return "failed";
  if (/waiting|approval|authorize/i.test(message) || event.harness_state === "waiting") return "waiting";
  if (event.event_type === "tool_start" || event.event_type === "tool_start_delta") return "running";
  return "complete";
}

function humanizeToolName(name: string): string {
  return name
    .replace(/^mcp__/, "")
    .replace(/__/g, " · ")
    .replace(/[_-]+/g, " ")
    .replace(/\b\w/g, (letter) => letter.toUpperCase());
}

function categoryForTool(name: string) {
  const normalized = name.toLowerCase();
  if (/bash|shell|exec|command|terminal|run/.test(normalized)) {
    return { label: "Terminal command", accent: "text-[#7ee787]" } satisfies CommandCategory;
  }
  if (/read|write|edit|patch|delete|file|directory/.test(normalized)) {
    return { label: "Workspace files", accent: "text-[#79c0ff]" } satisfies CommandCategory;
  }
  if (/search|research|web|fetch|source|memory/.test(normalized)) {
    return { label: "Context and sources", accent: "text-[#d2a8ff]" } satisfies CommandCategory;
  }
  if (/task|bead|issue|dispatch|approval/.test(normalized)) {
    return { label: "Governed operation", accent: "text-[#f2cc60]" } satisfies CommandCategory;
  }
  return { label: humanizeToolName(name || "Agent operation"), accent: "text-[#8b949e]" } satisfies CommandCategory;
}

function statePresentation(state: CommandState) {
  if (state === "failed") return { glyph: "×", label: "failed", color: "text-[#ff7b72]" } satisfies StatePresentation;
  if (state === "waiting") return { glyph: "◉", label: "waiting", color: "text-[#f2cc60]" } satisfies StatePresentation;
  if (state === "running") return { glyph: "○", label: "running", color: "text-[#79c0ff]" } satisfies StatePresentation;
  return { glyph: "✓", label: "complete", color: "text-[#3fb950]" } satisfies StatePresentation;
}

function messageForEvent(event: WorkspaceRuntimeToolEvent): string | null {
  const message = event.message?.trim();
  if (!message || /^tool (started|result|error)$/i.test(message)) return null;
  return operatorFacingAgentChatFailure(message);
}

/** Mole-style presentation for structured tool/command events in AgentChat. */
export function CommandActivityRow({ event }: { event: WorkspaceRuntimeToolEvent }) {
  const state = stateForEvent(event);
  const presentation = statePresentation(state);
  const toolName = event.tool_name?.trim() ?? "";
  const category = categoryForTool(toolName);
  const message = messageForEvent(event);
  const input = event.input !== undefined && !/bash|shell|exec|command|terminal/i.test(toolName)
    ? (() => {
        try {
          return JSON.stringify(event.input, null, 2);
        } catch {
          return null;
        }
      })()
    : null;

  return (
    <div
      className={cn(
        "chat-tool-row command-activity-row",
        state === "failed" && "command-activity-row--failed",
        state === "running" && "command-activity-row--running",
      )}
      data-testid="command-activity-row"
      data-command-state={state}
    >
      <span className={cn("command-activity-row__glyph", presentation.color)} aria-hidden>
        {presentation.glyph}
      </span>
      <div className="min-w-0 flex-1">
        <div className="flex min-w-0 items-baseline gap-2">
          <p className={cn("min-w-0 truncate font-mono text-[11px] leading-tight", category.accent)}>
            {category.label}
          </p>
          <span className={cn("shrink-0 font-mono text-[9px] uppercase tracking-[0.08em]", presentation.color)}>
            {presentation.label}
          </span>
        </div>
        {toolName && category.label !== toolName ? (
          <p className="mt-0.5 truncate font-mono text-[10px] text-[#555555]">{humanizeToolName(toolName)}</p>
        ) : null}
        {message ? (
          <p className={cn(
            "mt-1 max-h-32 overflow-y-auto whitespace-pre-wrap break-words font-mono text-[11px] leading-relaxed",
            state === "failed" ? "text-[#ff7b72]" : "text-[#b1bac4]",
          )}>
            {message}
          </p>
        ) : null}
        {input ? (
          <details className="mt-1 group/command-input">
            <summary className="flex cursor-pointer list-none items-center gap-1 font-mono text-[9px] uppercase tracking-[0.08em] text-[#555555] hover:text-[#8b949e] [&::-webkit-details-marker]:hidden">
              <ChevronRight className="size-2.5 transition-transform group-open/command-input:rotate-90" aria-hidden />
              input
            </summary>
            <pre className="mt-1 max-h-24 overflow-auto whitespace-pre-wrap break-words rounded bg-[#08090a] px-2 py-1.5 font-mono text-[10px] leading-relaxed text-[#6e7681]">
              {input.length > 1200 ? `${input.slice(0, 1200)}…` : input}
            </pre>
          </details>
        ) : null}
      </div>
    </div>
  );
}
