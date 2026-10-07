"use client";

import { Trash2 } from "lucide-react";
import { useCallback, useState } from "react";

import { deleteTaskConversation } from "@/app/lib/agent-chat-conversation-delete";

type WorkspaceConversationDeleteButtonProps = {
  apiBase: string;
  taskId: string;
  persona: string;
  /** Runs after the server confirms deletion: clear local notes and stream state. */
  onDeleted: () => void;
  onError: (message: string) => void;
};

/**
 * Clears task handoff data on the server and then refreshes local chat state.
 * The append-only companion transcript remains available after this action.
 */
export function WorkspaceConversationDeleteButton({
  apiBase,
  taskId,
  persona,
  onDeleted,
  onError,
}: WorkspaceConversationDeleteButtonProps) {
  const [busy, setBusy] = useState(false);
  const disabled = busy || !taskId.trim();

  const handleClick = useCallback(async () => {
    if (disabled) return;
    const confirmed = globalThis.window?.confirm(
      `Clear task handoff notes and task memory for ${persona}? The append-only companion transcript is kept. Task events and receipts are also kept.`,
    );
    if (!confirmed) return;
    setBusy(true);
    try {
      const result = await deleteTaskConversation(apiBase, taskId);
      if (!result.ok) {
        onError(result.message);
        return;
      }
      onDeleted();
    } finally {
      setBusy(false);
    }
  }, [apiBase, disabled, onDeleted, onError, persona, taskId]);

  return (
    <button
      type="button"
      title="Clear task handoff data"
      aria-label="Clear task handoff data"
      disabled={disabled}
      onClick={handleClick}
      data-testid="delete-conversation"
      className="flex size-8 shrink-0 items-center justify-center rounded-lg text-[#555555] transition-colors hover:bg-white/[0.06] hover:text-[#e06c6c] disabled:cursor-not-allowed disabled:opacity-40"
    >
      <Trash2 className="size-3.5" strokeWidth={1.5} />
    </button>
  );
}
