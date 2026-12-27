"use client";

import { useCallback, useRef } from "react";
import { createAgentChatTurnLifecycle } from "@/app/lib/agent-chat-turn-lifecycle";

import type {
  AgentChatClientStreamEffect,
  AgentChatReplyState,
} from "@/app/lib/agent-chat-client-stream";
import {
  companyTaskExists,
  createCompanyTask,
  findTaskByIntent,
  getAgentRun,
  postTaskStigmergicNote,
} from "@/app/lib/company-runtime-client";
import { companyOsUrl } from "@/app/lib/company-api-url";
import {
  checkTurnClaim,
  openSendIntent,
  type SendIntent,
  type SendSlot,
} from "@/app/lib/agent-chat-send-intent";
import { getAgentChatReplyStreamUrl } from "@/app/lib/console-api-base";
import { adoptedModelBinding, type HostModelBinding } from "@/app/lib/host-model-binding";
import { detectAgentInviteSignal } from "@/app/lib/agent-chat-detectors";
import { isRecordValue, isStringValue, type JsonValue } from "@/app/lib/json-value";
import { parseRefinementTrigger } from "@/app/lib/agent-chat-refinement.mjs";
import {
  isTerminalAgentChatStatus,
  isWorkerDispatchRoutingStubText,
  shouldSkipAgentChatNotePoll,
  shouldSuppressAgentChatToolEvent,
} from "@/app/lib/agent-chat-stream-policy.mjs";
import {
  parseExecutionMode,
  parseRunStatus,
  type AgentRunRecord,
} from "@/app/lib/runtime-contract";
import type {
  WorkspaceRuntimeToolEvent as RuntimeToolEvent,
  WorkspaceStigNote as StigNote,
} from "@/app/components/console/WorkspaceAgentTranscript";
import { useAgentChatStreamController } from "@/app/lib/use-agent-chat-stream-controller";
import {
  EXPLICIT_TTL_MS,
  type AgentChatSkillSelectionMode,
} from "@/app/lib/agent-chat-turn-contract";

export type AgentChatSessionRunStart = {
  runId: string;
  skill: string;
  status: ReturnType<typeof parseRunStatus>;
  executionVerified: boolean;
  executionMode?: ReturnType<typeof parseExecutionMode>;
};

export type AgentChatSessionSelection = {
  apiBase: string;
  companyId: string | null;
  persona: string;
  draft: string;
  notes: StigNote[];
  taskId: string | null;
  title?: string | null;
  role?: string | null;
  registryId?: string | null;
  skillSelectionMode: AgentChatSkillSelectionMode;
  invalidateOperatorThread: boolean;
};

export type AgentChatSessionControllerPorts = {
  requestRefinement: (text: string) => Promise<void>;
  evictTask: (persona: string) => void;
  persistNotes: (
    persona: string,
    taskId: string,
    notes: StigNote[],
    toolEvents?: RuntimeToolEvent[] | null,
  ) => void;
  startPollingForReply: (
    taskId: string,
    registryId: string | null,
    knownKeys: Set<string>,
    persona: string,
    companionFingerprint: string | null,
  ) => void;
  consumeStreamEffect: (effect: AgentChatClientStreamEffect) => void;
  getStreamedText: () => string;
  getLiveToolEvents: () => RuntimeToolEvent[];
  resetStreamText: () => void;
  flushStreamText: () => void;
  beginTurn: () => void;
  beginStream: () => void;
  taskReady: () => void;
  resetTurnArtifacts: () => void;
  clearLiveToolEvents: () => void;
  setSending: (sending: boolean) => void;
  setThinking: (thinking: boolean) => void;
  setError: (message: string | null) => void;
  setTypeoutNote: (note: StigNote | null) => void;
  setInvite: (invite: { persona: string; reason: string } | null) => void;
  setRun: (run: AgentChatSessionRunStart) => void;
  mergeFetchedRun: (runId: string, run: AgentRunRecord | null | undefined) => void;
  refreshWorkspace: () => Promise<void>;
  invalidateThread: () => void;
};

/**
 * An accepted send has a receipt but no reply here. A retryable send reuses its
 * intent. An unknown send must check delivery before another submission.
 */
export type AgentChatHandoffOutcome =
  | "completed"
  | "accepted"
  | "retryable"
  | "unknown"
  | "stopped"
  | "refused"
  | "skipped";

export type AgentChatSessionController = {
  sendHandoff: () => Promise<AgentChatHandoffOutcome>;
  /** Abort the in-flight turn, if any. Returns whether there was one to stop. */
  stopHandoff: () => boolean;
};

/** Holds the AbortController of the one turn a session may have in flight. */
export type AgentChatInFlightTurn = { current: AbortController | null } & SendSlot;

export type AgentChatSessionStreamReader = ReturnType<typeof useAgentChatStreamController>;

export const AGENT_CHAT_TURN_IN_FLIGHT_MESSAGE =
  "A reply is still in progress — stop it before sending again.";
export const AGENT_CHAT_TURN_STOPPED_MESSAGE = "Stopped before the reply finished.";

function isLikelyCompanionNarration(text: string): boolean {
  const normalized = text.trim().toLowerCase();
  return (
    normalized.includes("i’ll begin by inspecting the repository layout") ||
    normalized.includes("i'll begin by inspecting the repository layout") ||
    normalized.includes("let me kick things off with a quick ls") ||
    normalized.includes("i’ll stream the tool events") ||
    normalized.includes("i'll stream the tool events")
  );
}

function networkAwareError(message: string): string {
  const normalized = message.toLowerCase();
  if (!normalized.includes("failed to fetch") && !normalized.includes("load failed"))
    return message;
  return `${message} — Network/CORS/offline: task APIs use NEXT_PUBLIC_API_BASE (Rust) when set; the chat stream is Next-only at /api/agent-chat-reply/stream on this page’s origin. Run the company-console app (e.g. next dev or the desktop UI port), or set NEXT_PUBLIC_AGENT_CHAT_STREAM_URL to the full stream URL if the UI is opened from elsewhere.`;
}

async function adoptedHostModelBinding(apiBase: string, companyId: string, signal: AbortSignal) {
  const response = await fetch(
    companyOsUrl(apiBase, `/api/company/companies/${companyId}/models/active`),
    { cache: "no-store", credentials: "include", signal },
  );
  const body: JsonValue = await response.json().catch(() => ({}));
  const binding = adoptedModelBinding(body);
  if (!response.ok || !binding) {
    throw new Error(
      "No verified Company model binding is available. Check the adopted model and provider.",
    );
  }
  return binding;
}

async function persistOperatorTurn(
  selection: AgentChatSessionSelection & { companyId: string },
  ports: AgentChatSessionControllerPorts,
  signal: AbortSignal,
  intent: SendIntent,
): Promise<{ taskId: string; notes: StigNote[] }> {
  let taskId = intent.value.taskId;
  const operatorNote: StigNote = {
    at: intent.value.at,
    actor: "operator",
    text: selection.draft.trim(),
  };
  const notes = selection.notes.some(
    (note) =>
      note.at === operatorNote.at && note.actor === "operator" && note.text === operatorNote.text,
  )
    ? selection.notes
    : [...selection.notes, operatorNote];
  if (taskId) {
    const exists = await companyTaskExists(selection.apiBase, selection.companyId, taskId);
    signal.throwIfAborted();
    if (!exists) {
      taskId = null;
      ports.evictTask(selection.persona);
    }
  }
  if (!taskId) {
    const label = `chat-task:${intent.value.key}`;
    if (intent.value.phase === "creating") {
      taskId = await findTaskByIntent(selection.apiBase, selection.companyId, label, signal);
      signal.throwIfAborted();
    }
    if (!taskId) {
      intent.save("creating", null);
      const response = await createCompanyTask(
        selection.apiBase,
        selection.companyId,
        {
          title: `Operator · ${selection.persona}`,
          specification: selection.draft.trim(),
          owner_persona: selection.persona,
          capability_refs: [{ kind: "label", ref: label }],
        },
        label,
      );
      if (!response.taskId) throw new Error("Created task missing id");
      taskId = response.taskId;
    }
  }
  intent.save("ready", taskId);
  signal.throwIfAborted();
  ports.persistNotes(selection.persona, taskId, notes, null);
  return { taskId, notes };
}

async function openTurnStream(
  selection: AgentChatSessionSelection & { companyId: string },
  taskId: string,
  notes: StigNote[],
  hostModelBinding: HostModelBinding,
  signal: AbortSignal,
  key: string,
): Promise<Response> {
  return fetch(getAgentChatReplyStreamUrl(), {
    method: "POST",
    headers: { "Content-Type": "application/json", "Idempotency-Key": key },
    signal,
    body: JSON.stringify({
      taskId,
      persona: selection.persona,
      companyId: selection.companyId,
      title: selection.title,
      role: selection.role,
      notes,
      skillSelectionMode: selection.skillSelectionMode,
      host_model_binding: hostModelBinding,
    }),
  });
}

export async function fetchCompanionTranscriptNotes(
  companyId: string,
  companionAgentId: string,
  signal?: AbortSignal,
): Promise<StigNote[]> {
  const query = new URLSearchParams({ companyId, companionAgentId });
  const response = await fetch(`/api/agent-chat-history?${query.toString()}`, {
    cache: "no-store",
    credentials: "include",
    signal,
  });
  const raw: JsonValue = await response.json().catch(() => ({}));
  const root = isRecordValue(raw) ? raw : null;
  if (!response.ok || !root) {
    throw new Error(
      isStringValue(root?.error)
        ? root.error
        : `Companion history load failed (${response.status})`,
    );
  }
  const context = isRecordValue(root.context) ? root.context : null;
  const messages = Array.isArray(context?.display_messages) ? context.display_messages : [];
  return messages.flatMap((item): StigNote[] => {
    if (!isRecordValue(item) || (item.role !== "user" && item.role !== "assistant")) return [];
    const text = isStringValue(item.text) ? item.text : "";
    if (!text) return [];
    return [
      {
        at: isStringValue(item.at) ? item.at : "",
        actor: isStringValue(item.actor)
          ? item.actor
          : item.role === "user"
            ? "operator"
            : "companion",
        text,
      },
    ];
  });
}

async function persistCompanionStream(params: {
  selection: AgentChatSessionSelection & { companyId: string };
  ports: AgentChatSessionControllerPorts;
  taskId: string;
  notes: StigNote[];
  reply: AgentChatReplyState;
  streamedText: string;
}): Promise<{
  baselineNotes: StigNote[];
  merged: boolean;
  fingerprint: string | null;
  suppressNarration: boolean;
}> {
  const { selection, ports, taskId, notes, reply, streamedText } = params;
  const suppressNarration = isLikelyCompanionNarration(streamedText);
  if (streamedText) {
    const invite = detectAgentInviteSignal(streamedText);
    if (invite?.persona && invite.persona !== selection.persona) ports.setInvite(invite);
  }
  const mayPersist = reply.worker_evidence === true || reply.execution_verified === true;
  if (
    !streamedText ||
    !reply.run_id ||
    reply.reply ||
    reply.ok !== true ||
    reply.error ||
    !mayPersist ||
    suppressNarration
  ) {
    return { baselineNotes: notes, merged: false, fingerprint: null, suppressNarration };
  }
  const agentNote: StigNote = {
    at: reply.at ?? new Date().toISOString(),
    actor: selection.persona,
    text: streamedText,
  };
  const baselineNotes = [...notes, agentNote];
  const tools = ports
    .getLiveToolEvents()
    .filter((event) => !shouldSuppressAgentChatToolEvent(event));
  ports.persistNotes(selection.persona, taskId, baselineNotes, tools.length > 0 ? tools : null);
  void postTaskStigmergicNote(selection.apiBase, taskId, {
    text: streamedText,
    actor: selection.persona,
  }).catch(() => {});
  ports.setTypeoutNote(null);
  ports.resetStreamText();
  return { baselineNotes, merged: true, fingerprint: streamedText, suppressNarration };
}

async function projectRun(params: {
  acceptsRunUpdate: () => boolean;
  selection: AgentChatSessionSelection & { companyId: string };
  ports: AgentChatSessionControllerPorts;
  taskId: string;
  baselineNotes: StigNote[];
  companionFingerprint: string | null;
  reply: AgentChatReplyState;
}): Promise<void> {
  const { selection, ports, taskId, baselineNotes, companionFingerprint, reply } = params;
  if (!reply.run_id) {
    ports.setThinking(false);
    return;
  }
  const runId = reply.run_id;
  const streamStatus =
    isStringValue(reply.status) && reply.status
      ? parseRunStatus(reply.status)
      : parseRunStatus("running");
  ports.setRun({
    runId,
    skill: reply.skill ?? "worker-dispatch",
    status: isTerminalAgentChatStatus(reply.status) ? streamStatus : "running",
    executionVerified: reply.execution_verified === true,
    executionMode: reply.execution_mode ? parseExecutionMode(reply.execution_mode) : undefined,
  });
  void getAgentRun(selection.apiBase, selection.companyId, runId)
    .then((response) => {
      if (params.acceptsRunUpdate()) ports.mergeFetchedRun(runId, response.run);
    })
    .catch(() => {});
  if (!shouldSkipAgentChatNotePoll(reply)) {
    const knownKeys = new Set(baselineNotes.map((note) => `${note.at}::${note.text.slice(0, 40)}`));
    ports.startPollingForReply(
      taskId,
      selection.registryId ?? null,
      knownKeys,
      selection.persona,
      companionFingerprint,
    );
  }
}

async function settleReply(params: {
  selection: AgentChatSessionSelection & { companyId: string };
  ports: AgentChatSessionControllerPorts;
  taskId: string;
  notes: StigNote[];
  reply: AgentChatReplyState;
  hadStreamedText: boolean;
}): Promise<void> {
  const { selection, ports, taskId, notes, reply, hadStreamedText } = params;
  const effectiveReply =
    isStringValue(reply.reply) && isWorkerDispatchRoutingStubText(reply.reply) ? "" : reply.reply;
  if (!reply.ok || reply.error) {
    ports.setThinking(false);
    ports.setError(reply.error ?? "Agent did not reply");
    return;
  }
  if (!effectiveReply) {
    ports.setThinking(false);
    return;
  }
  const agentNote: StigNote = {
    at: reply.at ?? new Date().toISOString(),
    actor: selection.persona,
    text: effectiveReply,
  };
  const notesToPersist = [...notes, agentNote];
  const rawTools = ports.getLiveToolEvents();
  const tools =
    rawTools.length > 0
      ? rawTools.filter((event) => !shouldSuppressAgentChatToolEvent(event))
      : undefined;
  ports.persistNotes(selection.persona, taskId, notesToPersist, tools);
  ports.setTypeoutNote(hadStreamedText ? null : agentNote);
  ports.setThinking(false);
}

/**
 * Settle a turn the operator stopped: keep whatever streamed as one persona note (local
 * channel only — the server never emitted `done`, so nothing is posted back), drop the live
 * bubble so that text is not shown twice, and clear every in-flight flag. Before the stream
 * opened the accumulator still holds the previous turn's kept bubble, so it is left alone.
 */
function settleStoppedTurn(params: {
  selection: AgentChatSessionSelection;
  ports: AgentChatSessionControllerPorts;
  taskId: string | null;
  notes: StigNote[];
  streamOpened: boolean;
}): void {
  const { selection, ports, taskId, notes, streamOpened } = params;
  if (streamOpened) {
    ports.flushStreamText();
    const streamedText = ports.getStreamedText().trim();
    if (taskId && streamedText) {
      const agentNote: StigNote = {
        at: new Date().toISOString(),
        actor: selection.persona,
        text: streamedText,
      };
      const tools = ports
        .getLiveToolEvents()
        .filter((event) => !shouldSuppressAgentChatToolEvent(event));
      ports.persistNotes(
        selection.persona,
        taskId,
        [...notes, agentNote],
        tools.length > 0 ? tools : null,
      );
    }
    ports.setTypeoutNote(null);
    ports.resetStreamText();
  }
  ports.setThinking(false);
  ports.resetTurnArtifacts();
  ports.clearLiveToolEvents();
  ports.setError(AGENT_CHAT_TURN_STOPPED_MESSAGE);
}

function keepStreamBubble(
  stream: Awaited<ReturnType<AgentChatSessionStreamReader>>,
  streamedText: string,
  companion: Awaited<ReturnType<typeof persistCompanionStream>>,
) {
  return (
    stream.hadStreamedText &&
    streamedText.length > 0 &&
    Boolean(stream.reply.run_id) &&
    !companion.merged &&
    !companion.suppressNarration
  );
}

type ChatSelection = AgentChatSessionSelection & { companyId: string };
type DeliveryOutcome = "accepted" | "retryable" | "unknown";

async function acknowledgeTurn(
  intent: SendIntent,
  ports: AgentChatSessionControllerPorts,
): Promise<"accepted"> {
  intent.clear();
  ports.taskReady();
  ports.setThinking(false);
  ports.setError("This message was received. Check the conversation for the reply.");
  await ports.refreshWorkspace();
  return "accepted";
}

/** Only an unexpired, unclaimed send can proceed after an ambiguous POST. */
async function reconcilePendingTurn(
  companyId: string,
  intent: SendIntent,
  ports: AgentChatSessionControllerPorts,
  signal: AbortSignal,
): Promise<"accepted" | "unknown" | null> {
  const claimed = await checkTurnClaim(companyId, intent.value.key, signal);
  signal.throwIfAborted();
  if (claimed) return acknowledgeTurn(intent, ports);
  if (Date.now() - Date.parse(intent.value.at) >= EXPLICIT_TTL_MS) {
    intent.clear();
    ports.setError(
      "Delivery could not be confirmed. Check the conversation before starting a new send.",
    );
    return "unknown";
  }
  intent.save("ready", intent.value.taskId);
  return null;
}

async function requestTurnStream(
  selected: ChatSelection,
  taskId: string,
  notes: StigNote[],
  binding: HostModelBinding,
  intent: SendIntent,
  ports: AgentChatSessionControllerPorts,
  signal: AbortSignal,
): Promise<{ outcome: DeliveryOutcome } | { body: ReadableStream<Uint8Array> }> {
  const { companyId } = selected;
  intent.save("sending", taskId);
  let response: Response;
  try {
    response = await openTurnStream(selected, taskId, notes, binding, signal, intent.value.key);
  } catch (error) {
    signal.throwIfAborted();
    const outcome = await reconcilePendingTurn(companyId, intent, ports, signal);
    if (outcome) return { outcome };
    throw error;
  }
  signal.throwIfAborted();
  if (response.ok && response.body) return { body: response.body };

  const message = await response.text().catch(() => response.statusText);
  if (response.status === 409 && message.includes("chat_turn_duplicate"))
    return { outcome: await acknowledgeTurn(intent, ports) };
  if (response.status >= 400 && response.status < 500) intent.save("ready", taskId);
  ports.setThinking(false);
  ports.setError(message || `Chat stream failed (${response.status})`);
  ports.resetTurnArtifacts();
  ports.clearLiveToolEvents();
  await ports.refreshWorkspace();
  return { outcome: intent.value.phase === "sending" ? "unknown" : "retryable" };
}

async function executeHandoff(
  selection: AgentChatSessionSelection,
  ports: AgentChatSessionControllerPorts,
  readStream: AgentChatSessionStreamReader,
  inFlight: AgentChatInFlightTurn,
): Promise<AgentChatHandoffOutcome> {
  if (inFlight.current) {
    ports.setError(AGENT_CHAT_TURN_IN_FLIGHT_MESSAGE);
    return "refused";
  }
  const companyId = selection.companyId;
  const text = selection.draft.trim();
  if (!companyId || !selection.persona) return "skipped";
  if (!text) {
    ports.setError("Message required.");
    return "skipped";
  }
  if (parseRefinementTrigger(text)) {
    await ports.requestRefinement(text);
    return "skipped";
  }
  const turn = new AbortController();
  inFlight.current = turn;
  const lifecycle = createAgentChatTurnLifecycle(inFlight, turn.signal);
  ports.beginTurn();
  let taskId: string | null = null;
  let notes: StigNote[] = [];
  let streamOpened = false;
  let intent: SendIntent | undefined;
  try {
    const selected = { ...selection, companyId, draft: text };
    intent = await openSendIntent(inFlight, selected);
    turn.signal.throwIfAborted();
    if (intent.value.phase === "sending") {
      const outcome = await reconcilePendingTurn(companyId, intent, ports, turn.signal);
      if (outcome) return outcome;
    }
    const binding = await adoptedHostModelBinding(selected.apiBase, companyId, turn.signal);
    turn.signal.throwIfAborted();
    ({ taskId, notes } = await persistOperatorTurn(selected, ports, turn.signal, intent));
    turn.signal.throwIfAborted();
    const prepared = await requestTurnStream(
      selected,
      taskId,
      notes,
      binding,
      intent,
      ports,
      turn.signal,
    );
    if ("outcome" in prepared) return prepared.outcome;
    turn.signal.throwIfAborted();
    ports.taskReady();
    lifecycle.startStream();
    ports.beginStream();
    streamOpened = true;
    const stream = await readStream(
      prepared.body,
      (effect) => {
        if (lifecycle.acceptsStreamEffect()) ports.consumeStreamEffect(effect);
      },
      turn.signal,
    );
    intent.clear();
    if (turn.signal.aborted) {
      settleStoppedTurn({ selection: selected, ports, taskId, notes, streamOpened });
      return "stopped";
    }
    lifecycle.startSettlement();
    ports.flushStreamText();
    const streamedText = ports.getStreamedText().trim();
    const companion = await persistCompanionStream({
      selection: selected,
      ports,
      taskId,
      notes,
      reply: stream.reply,
      streamedText,
    });
    await projectRun({
      acceptsRunUpdate: lifecycle.acceptsRunUpdate,
      selection: selected,
      ports,
      taskId,
      baselineNotes: companion.baselineNotes,
      companionFingerprint: companion.fingerprint,
      reply: stream.reply,
    });
    if (!keepStreamBubble(stream, streamedText, companion)) ports.resetStreamText();
    await settleReply({
      selection: selected,
      ports,
      taskId,
      notes,
      reply: stream.reply,
      hadStreamedText: stream.hadStreamedText,
    });
    await ports.refreshWorkspace();
    ports.resetTurnArtifacts();
    ports.clearLiveToolEvents();
    if (selection.invalidateOperatorThread) ports.invalidateThread();
    return "completed";
  } catch (error) {
    // An abort before the stream opened rejects the fetch itself; settle it as a stop, not an error.
    if (turn.signal.aborted) {
      if (streamOpened) intent?.clear();
      settleStoppedTurn({ selection, ports, taskId, notes, streamOpened });
      return "stopped";
    }
    ports.setThinking(false);
    ports.resetTurnArtifacts();
    ports.clearLiveToolEvents();
    ports.setError(networkAwareError(error instanceof Error ? error.message : String(error)));
    return intent?.value.phase === "sending" ? "unknown" : "retryable";
  } finally {
    lifecycle.complete();
    ports.setSending(false);
    if (inFlight.current === turn) inFlight.current = null;
  }
}

function stopInFlightTurn(inFlight: AgentChatInFlightTurn): boolean {
  const turn = inFlight.current;
  if (!turn || turn.signal.aborted) return false;
  turn.abort();
  return true;
}

/**
 * Create the deep session module with either the browser reader or a deterministic test adapter.
 * Controllers sharing one `inFlight` slot share the one-turn-at-a-time guarantee.
 */
export function createAgentChatSessionController(
  selection: AgentChatSessionSelection,
  ports: AgentChatSessionControllerPorts,
  readStream: AgentChatSessionStreamReader,
  inFlight: AgentChatInFlightTurn = { current: null },
): AgentChatSessionController {
  return {
    sendHandoff: () => executeHandoff(selection, ports, readStream, inFlight),
    stopHandoff: () => stopInFlightTurn(inFlight),
  };
}

/** Deep AgentChat session module: one send action owns the complete browser turn lifecycle. */
export function useAgentChatSessionController(
  selection: AgentChatSessionSelection,
  ports: AgentChatSessionControllerPorts,
): AgentChatSessionController {
  const readStream = useAgentChatStreamController();
  const inFlight = useRef<AbortController | null>(null);
  const sendHandoff = useCallback(
    () => createAgentChatSessionController(selection, ports, readStream, inFlight).sendHandoff(),
    [ports, readStream, selection],
  );
  const stopHandoff = useCallback(() => stopInFlightTurn(inFlight), []);
  return { sendHandoff, stopHandoff };
}
