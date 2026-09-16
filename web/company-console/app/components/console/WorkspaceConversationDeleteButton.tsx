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
 * Deletes the active conversation on the server (task notes plus the chat's
 * company-memory entries) and then clears the local session. The server call
 * happens first: a local-only clear would leave the data in place and make the
 * UI lie about it.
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
      `Delete this conversation with ${persona}? Its notes and the memory it wrote are removed from Company OS. Task events and receipts are kept.`,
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
      title="Delete conversation"
      aria-label="Delete conversation"
      disabled={disabled}
      onClick={handleClick}
      data-testid="delete-conversation"
      className="flex size-8 shrink-0 items-center justify-center rounded-lg text-[#555555] transition-colors hover:bg-white/[0.06] hover:text-[#e06c6c] disabled:cursor-not-allowed disabled:opacity-40"
    >
      <Trash2 className="size-3.5" strokeWidth={1.5} />
    </button>
  );
}
