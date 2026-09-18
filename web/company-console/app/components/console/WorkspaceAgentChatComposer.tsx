"use client";

import type { Ref } from "react";
import { Mic, Send, Sparkles, Square } from "lucide-react";

import { AgentChatRefinementPreview } from "@/app/components/console/AgentChatRefinementPreview";
import { Textarea } from "@/app/components/ui/textarea";
import { cn } from "@/app/lib/utils";

export type AgentChatRefinement = {
  original: string;
  refined: string;
  model?: string;
};

type DictationControl = {
  busy: boolean;
  listening: boolean;
  processing: boolean;
  toggleListening: () => void;
};

type WorkspaceAgentChatComposerProps = {
  inputRef: Ref<HTMLTextAreaElement>;
  persona: string;
  draft: string;
  sendError: string | null;
  sending: boolean;
  /** A turn is streaming: the composer stays closed and Send becomes Stop. */
  thinking: boolean;
  refining: boolean;
  refinement: AgentChatRefinement | null;
  refinementUndo: string | null;
  dictation: DictationControl;
  onDraftChange: (value: string) => void;
  onRefine: () => void;
  onSend: () => void;
  onStop: () => void;
  onCancelRefinement: () => void;
  onAcceptRefinement: () => void;
  onUndoRefinement: () => void;
};

export function WorkspaceAgentChatComposer({
  inputRef,
  persona,
  draft,
  sendError,
  sending,
  thinking,
  refining,
  refinement,
  refinementUndo,
  dictation,
  onDraftChange,
  onRefine,
  onSend,
  onStop,
  onCancelRefinement,
  onAcceptRefinement,
  onUndoRefinement,
}: WorkspaceAgentChatComposerProps) {
  const hasDraft = draft.trim().length > 0;
  /** One turn per session: nothing is editable or sendable until the current turn settles. */
  const turnInFlight = sending || thinking;
  const locked = turnInFlight || refining;
  return (
    <div className="chat-composer">
      {sendError ? <p className="mb-2 font-sans text-[12px] text-[#c45a5a]">{sendError}</p> : null}
      {refinement ? (
        <AgentChatRefinementPreview
          original={refinement.original}
          refined={refinement.refined}
          model={refinement.model}
          onCancel={onCancelRefinement}
          onAccept={onAcceptRefinement}
        />
      ) : null}
      <div className="relative">
        <Textarea
          ref={inputRef}
          value={draft}
          onChange={(event) => onDraftChange(event.target.value)}
          onKeyDown={(event) => {
            if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing) return;
            event.preventDefault();
            if (locked) return;
            onSend();
          }}
          placeholder={`Message ${persona}…`}
          rows={1}
          disabled={locked}
          className="chat-composer__input min-h-[44px] max-h-[160px] pr-28"
        />
        <button
          type="button"
          disabled={locked || dictation.busy || !hasDraft}
          title="Refine intent before sending"
          aria-label="Refine intent before sending"
          className={cn(
            "absolute bottom-2.5 right-[5.25rem] flex size-8 items-center justify-center rounded-lg transition-colors",
            refining
              ? "text-[#6f9ac9]"
              : hasDraft
                ? "text-[#7593b1] hover:bg-[#202a33] hover:text-[#b9d2ea]"
                : "text-[#444444]",
          )}
          onClick={onRefine}
        >
          <Sparkles className={cn("size-4", refining && "animate-pulse")} strokeWidth={1.5} />
        </button>
        <button
          type="button"
          disabled={locked || dictation.busy}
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
          onClick={dictation.toggleListening}
        >
          <Mic className="size-4" strokeWidth={1.5} />
        </button>
        {turnInFlight ? (
          <button
            type="button"
            title="Stop the reply"
            aria-label="Stop the reply"
            className="absolute bottom-2.5 right-3 flex size-8 items-center justify-center rounded-lg bg-white text-black transition-colors hover:bg-[#e0e0e0]"
            onClick={onStop}
          >
            <Square className="size-3.5 fill-current" strokeWidth={1.5} />
          </button>
        ) : (
          <button
            type="button"
            disabled={refining || !hasDraft}
            title="Send"
            className={cn(
              "absolute bottom-2.5 right-3 flex size-8 items-center justify-center rounded-lg transition-colors",
              hasDraft ? "bg-white text-black hover:bg-[#e0e0e0]" : "text-[#444444]",
            )}
            onClick={onSend}
          >
            <Send className="size-4" strokeWidth={1.5} />
          </button>
        )}
      </div>
      <div className="chat-composer__hint flex items-center justify-between gap-3">
        <p>
          {turnInFlight ? (
            <>
              <span className="font-sans">■</span> stop halts the reply and keeps what streamed
            </>
          ) : (
            <>
              <kbd className="font-sans">↵</kbd> send · <kbd className="font-sans">⇧↵</kbd> new line
              {dictation.busy
                ? " · FluidVoice listening…"
                : " · FluidVoice voice input · /refine previews intent"}
            </>
          )}
        </p>
        {refinementUndo ? (
          <button
            type="button"
            className="shrink-0 text-[#7593b1] hover:text-[#b9d2ea]"
            onClick={onUndoRefinement}
          >
            Undo refinement
          </button>
        ) : null}
      </div>
    </div>
  );
}
