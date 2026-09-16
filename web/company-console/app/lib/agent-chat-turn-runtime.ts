import type { NdjsonLine } from "@/app/lib/agent-chat-stream-runtime";
import { isNumberValue, isStringValue, type JsonObject } from "@/app/lib/json-value";
import type {
  AgentChatDoneEvent,
  AgentChatErrorEvent,
  AgentChatTurnEvent,
  AgentChatTurnEventWriter,
  AgentChatTurnRequest,
  AgentChatTurnResult,
} from "@/app/lib/agent-chat-turn-contract";

function isTurnEventType(value: string): value is AgentChatTurnEvent["type"] {
  return value === "phase"
    || value === "runtime"
    || value === "runtime_raw"
    || value === "stream_event"
    || value === "operator_event"
    || value === "turn_plan"
    || value === "final_answer"
    || value === "notebook_sources"
    || value === "usage"
    || value === "error"
    || value === "done";
}

function linePayload(line: NdjsonLine): JsonObject {
  const payload: JsonObject = {};
  for (const [field, value] of Object.entries(line)) {
    if (field !== "type" && value !== undefined) payload[field] = value;
  }
  return payload;
}

function parseTurnEvent(line: NdjsonLine): AgentChatTurnEvent {
  if (!isStringValue(line.type) || !isTurnEventType(line.type)) {
    return {
      type: "runtime_raw",
      message: "AgentChat implementation emitted an event without a known type",
      payload: linePayload(line),
    };
  }
  return { ...linePayload(line), type: line.type };
}

function doneEvent(event: AgentChatTurnEvent): AgentChatDoneEvent {
  return {
    ...event,
    type: "done",
    ok: event.ok === true,
    outcome: isStringValue(event.outcome) ? event.outcome : event.ok === true ? "final_answer" : "error",
    reply: isStringValue(event.reply) ? event.reply : "",
    at: isStringValue(event.at) ? event.at : new Date().toISOString(),
  };
}

function errorEvent(event: AgentChatTurnEvent): AgentChatErrorEvent {
  const normalized: AgentChatErrorEvent = {
    ...event,
    type: "error",
    message: isStringValue(event.message) ? event.message : "AgentChat turn failed",
  };
  if (isStringValue(event.code)) normalized.code = event.code;
  if (isNumberValue(event.http_status)) normalized.http_status = event.http_status;
  return normalized;
}

export type AgentChatTurnImplementation = (
  request: AgentChatTurnRequest,
  write: (line: NdjsonLine) => Promise<void>,
) => Promise<void>;

export type AgentChatTurnRunner = (
  request: AgentChatTurnRequest,
  emit: AgentChatTurnEventWriter,
) => Promise<AgentChatTurnResult>;

/** Construct the shared AgentChat turn interface around any implementation. */
export function createAgentChatTurnRunner(implementation: AgentChatTurnImplementation): AgentChatTurnRunner {
  return async (request, emit) => {
    let terminal: AgentChatTurnResult = { state: "incomplete" };
    const trackTerminal = async (line: NdjsonLine): Promise<void> => {
      const event = parseTurnEvent(line);
      if (event.type === "done" || event.type === "error") {
        if (terminal.state !== "incomplete") return;
        terminal = event.type === "done"
          ? { state: "done", event: doneEvent(event) }
          : { state: "error", event: errorEvent(event) };
      }
      await emit(event);
    };

    try {
      await implementation(request, trackTerminal);
    } catch (error) {
      if (terminal.state === "incomplete") {
        const event = errorEvent({
          type: "error",
          message: error instanceof Error ? error.message : String(error),
        });
        terminal = { state: "error", event };
        await emit(event);
      }
    }
    return terminal;
  };
}

export type AgentChatJsonResult = {
  body: JsonObject;
  status: number;
};

/** Convert the shared terminal result into the non-streaming transport shape. */
export function agentChatTurnJsonResult(result: AgentChatTurnResult): AgentChatJsonResult {
  if (result.state === "done") {
    const body = eventBody(result.event);
    const status = isNumberValue(result.event.http_status)
      ? result.event.http_status
      : result.event.outcome === "refused"
        ? 422
        : 200;
    return { body, status };
  }
  if (result.state === "error") {
    const body = eventBody(result.event);
    const message = result.event.message;
    delete body.message;
    const status = result.event.http_status ?? 502;
    return {
      body: { ok: false, error: message, ...body },
      status,
    };
  }
  return {
    body: { ok: false, error: "AgentChat turn ended without a terminal result" },
    status: 502,
  };
}

function eventBody(event: AgentChatTurnEvent): JsonObject {
  const body: JsonObject = {};
  for (const [field, value] of Object.entries(event)) {
    if (field !== "type" && value !== undefined) body[field] = value;
  }
  return body;
}
