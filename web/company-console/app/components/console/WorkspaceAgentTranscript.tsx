"use client";

import type { ReactNode, Ref } from "react";
import { Bot } from "lucide-react";

import { MarkdownWithSourceFootnotes } from "@/app/components/console/MarkdownWithSourceFootnotes";
import { WorkspaceMarkdownBody } from "@/app/components/console/WorkspaceMarkdownBody";
import { formatLiveAgentTranscriptText } from "@/app/lib/llm-text-content";
import type { JsonObject } from "@/app/lib/json-value";
import type { NotebookSource } from "@/app/lib/notebook-sources";
import { cn } from "@/app/lib/utils";

export type WorkspaceStigNote = { at: string; actor: string; text: string };

export type WorkspaceRuntimeToolEvent = {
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

export type WorkspaceChatTranscriptItem =
  | { kind: "note"; key: string; note: WorkspaceStigNote; typing: boolean }
  | { kind: "tool"; key: string; event: WorkspaceRuntimeToolEvent }
  | { kind: "status"; key: string; text: string };

type WorkspaceAgentTranscriptProps = {
  scrollRef: Ref<HTMLDivElement>;
  items: WorkspaceChatTranscriptItem[];
  harnessLayoutActive: boolean;
  harnessContent: ReactNode;
  persona: string;
  typeoutNote: WorkspaceStigNote | null;
  typeoutIndex: number;
  lastAgentNoteKey: string | null;
  notebookSources: NotebookSource[];
  onSourceClick: (source: NotebookSource) => void;
  renderToolRow: (key: string, event: WorkspaceRuntimeToolEvent) => ReactNode;
};

export function WorkspaceAgentTranscript({
  scrollRef,
  items,
  harnessLayoutActive,
  harnessContent,
  persona,
  typeoutNote,
  typeoutIndex,
  lastAgentNoteKey,
  notebookSources,
  onSourceClick,
  renderToolRow,
}: WorkspaceAgentTranscriptProps) {
  if (items.length === 0 && !harnessLayoutActive) {
    return (
      <div ref={scrollRef} className="min-h-0 flex-1 overflow-y-auto px-4 py-5">
        <div className="flex h-full flex-col items-center justify-center gap-3 text-center">
          <Bot className="size-8 text-[#333333]" strokeWidth={1} aria-hidden />
          <p className="max-w-[220px] font-sans text-[14px] leading-relaxed text-[#555555]">
            Send a message to start a conversation with {persona}.
          </p>
        </div>
      </div>
    );
  }

  return (
    <div ref={scrollRef} className="min-h-0 flex-1 overflow-y-auto px-4 py-5">
      <div className="space-y-4">
        {items.map((item) => {
          if (item.kind === "tool") return renderToolRow(item.key, item.event);
          if (item.kind === "status") {
            return (
              <div key={item.key} className="flex items-center gap-2 px-1 py-1">
                <span className="size-1 shrink-0 rounded-full bg-[#333333]" aria-hidden />
                <p className="font-sans text-[12px] text-[#666666]">{item.text}</p>
              </div>
            );
          }

          const note = item.note;
          const isUser = note.actor === "operator" || note.actor === "operator_resume";
          const renderedText = isUser ? note.text : formatLiveAgentTranscriptText(note.text);
          const useNotebookFootnotes = !isUser && item.key === lastAgentNoteKey && notebookSources.length > 0;
          const typingText = typeoutNote
            ? isUser
              ? typeoutNote.text.slice(0, typeoutIndex)
              : formatLiveAgentTranscriptText(typeoutNote.text.slice(0, typeoutIndex))
            : "";
          return (
            <div key={item.key} className={cn("flex flex-col", isUser ? "items-end" : "items-start")}>
              <div className={cn("chat-bubble", isUser ? "chat-bubble--user" : "chat-bubble--agent")}>
                {item.typing && typeoutNote ? (
                  <div className="nd-stream-assistant__body">
                    <div className="min-w-0 flex-1">
                      {useNotebookFootnotes ? (
                        <MarkdownWithSourceFootnotes text={typingText} sources={notebookSources} onSourceClick={onSourceClick} />
                      ) : (
                        <WorkspaceMarkdownBody text={typingText} />
                      )}
                    </div>
                    {typeoutIndex < typeoutNote.text.length ? (
                      <span className="nd-stream-assistant__caret nd-stream-assistant__caret--pulse" aria-hidden />
                    ) : null}
                  </div>
                ) : useNotebookFootnotes ? (
                  <MarkdownWithSourceFootnotes text={renderedText} sources={notebookSources} onSourceClick={onSourceClick} />
                ) : (
                  <WorkspaceMarkdownBody text={renderedText} />
                )}
              </div>
              {note.at ? (
                <p className={cn("chat-bubble__time", isUser && "chat-bubble__time--right")}>
                  {note.at.slice(11, 16)}
                </p>
              ) : null}
            </div>
          );
        })}
        {harnessLayoutActive ? harnessContent : null}
      </div>
    </div>
  );
}
