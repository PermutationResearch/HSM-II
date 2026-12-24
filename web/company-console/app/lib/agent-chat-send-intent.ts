import { isRecordValue, isBooleanValue, isStringValue } from "@/app/lib/json-value";
import { getAgentChatReplyStreamUrl } from "@/app/lib/console-api-base";

type PendingSend = {
  key: string;
  at: string;
  taskId: string | null;
  phase: "new" | "creating" | "ready" | "sending";
};

export type SendSlot = { pending?: { name: string; value: PendingSend } };

function decode(raw: string): PendingSend {
  const value: unknown = JSON.parse(raw);
  if (
    !isRecordValue(value) ||
    !isStringValue(value.key) ||
    !isStringValue(value.at) ||
    !(value.taskId === null || isStringValue(value.taskId)) ||
    !(value.phase === "creating" || value.phase === "ready" || value.phase === "sending")
  )
    throw new Error(
      "Unable to verify the previous send. Check the conversation before sending again.",
    );
  return { key: value.key, at: value.at, taskId: value.taskId, phase: value.phase };
}

// The digest locates an unresolved send in this tab. Only a random ID goes on
// the wire. Once settled, identical text starts an independent intent.
export async function openSendIntent(
  slot: SendSlot,
  selection: {
    apiBase: string;
    companyId: string;
    persona: string;
    registryId?: string | null;
    draft: string;
    skillSelectionMode: string;
    taskId: string | null;
  },
) {
  const scope = JSON.stringify([
    selection.apiBase,
    selection.companyId,
    selection.persona,
    selection.registryId,
    selection.skillSelectionMode,
    selection.draft,
  ]);
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(scope));
  const name =
    "agent-chat:pending:" +
    Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
  const storage = globalThis.sessionStorage;
  const raw = storage?.getItem(name);
  const previous = raw ? decode(raw) : slot.pending?.name === name ? slot.pending.value : null;
  const value: PendingSend =
    previous && (!selection.taskId || !previous.taskId || selection.taskId === previous.taskId)
      ? previous
      : {
          key: crypto.randomUUID(),
          at: new Date().toISOString(),
          taskId: selection.taskId,
          phase: "new",
        };
  return {
    value,
    save(phase: Exclude<PendingSend["phase"], "new">, taskId: string | null) {
      Object.assign(value, { phase, taskId });
      storage?.setItem(name, JSON.stringify(value));
      slot.pending = { name, value };
    },
    clear() {
      storage?.removeItem(name);
      delete slot.pending;
    },
  };
}

export type SendIntent = Awaited<ReturnType<typeof openSendIntent>>;

export async function checkTurnClaim(companyId: string, key: string, signal: AbortSignal) {
  const url = new URL(getAgentChatReplyStreamUrl(), globalThis.location?.origin);
  url.searchParams.set("companyId", companyId);
  const response = await fetch(url, {
    method: "GET",
    cache: "no-store",
    signal,
    headers: { "Idempotency-Key": key },
  });
  if (!response.ok) throw new Error("Unable to verify delivery. Retry to check again.");
  const result: unknown = await response.json();
  if (!isRecordValue(result) || !isBooleanValue(result.claimed)) {
    throw new Error("Unable to verify delivery. Retry to check again.");
  }
  return result.claimed;
}
