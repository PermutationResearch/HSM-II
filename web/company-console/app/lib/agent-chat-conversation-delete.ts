/**
 * Clear task handoff data associated with an AgentChat task.
 *
 * This removes task stigmergic notes (`tasks.context_notes`) and associated
 * company-memory entries. The append-only companion transcript is separate
 * and remains intact. The Rust route removes task data in one transaction
 * with a task receipt; this helper reaches it through the console's
 * authenticated proxy so the human principal is bound.
 */

import { isNumberValue, isRecordValue, isStringValue } from "@/app/lib/json-value";

export type ConversationDeleteResult = {
  ok: true;
  contextNotesRemoved: number;
  memoryEntriesRemoved: number;
  receiptId: string | null;
};

export type ConversationDeleteFailure = { ok: false; status: number; message: string };

export function conversationDeletePath(taskId: string): string {
  return `/api/company/tasks/${encodeURIComponent(taskId.trim())}/conversation`;
}

export async function deleteTaskConversation(
  apiBase: string,
  taskId: string,
  fetchImpl: typeof fetch = fetch,
): Promise<ConversationDeleteResult | ConversationDeleteFailure> {
  const id = taskId.trim();
  if (!id) return { ok: false, status: 400, message: "No active conversation to delete." };
  const base = apiBase.replace(/\/+$/, "");
  let response: Response;
  try {
    response = await fetchImpl(`${base}${conversationDeletePath(id)}`, { method: "DELETE" });
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return { ok: false, status: 0, message: `Could not reach Company OS: ${message}` };
  }
  const payload = await response.json().catch(() => null);
  const body = isRecordValue(payload) ? payload : null;
  if (!response.ok) {
    const message = isStringValue(body?.error) ? body.error : `Delete failed (${response.status}).`;
    return { ok: false, status: response.status, message };
  }
  return {
    ok: true,
    contextNotesRemoved: isNumberValue(body?.context_notes_removed) ? body.context_notes_removed : 0,
    memoryEntriesRemoved: isNumberValue(body?.memory_entries_removed) ? body.memory_entries_removed : 0,
    receiptId: isStringValue(body?.receipt_id) ? body.receipt_id : null,
  };
}
