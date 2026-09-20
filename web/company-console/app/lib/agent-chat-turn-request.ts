import { serverForceWorkerDispatch } from "@/app/lib/agent-chat-server";
import { parseHostModelBinding } from "@/app/lib/host-model-binding";
import { isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";
import { asObject } from "@/app/lib/runtime-contract";
import type {
  AgentChatNote,
  AgentChatSkillSelectionMode,
  AgentChatTurnRequest,
} from "@/app/lib/agent-chat-turn-contract";

export const AGENT_CHAT_MAX_NOTES = 500;
export const AGENT_CHAT_MAX_REQUEST_BYTES = 2 * 1024 * 1024;
export const AGENT_CHAT_MAX_NOTE_TEXT_CHARS = 20_000;

export class AgentChatRequestBodyTooLargeError extends Error {
  readonly code = "agent_chat_request_too_large";

  constructor() {
    super(`request body exceeds maximum size (${AGENT_CHAT_MAX_REQUEST_BYTES} bytes)`);
    this.name = "AgentChatRequestBodyTooLargeError";
  }
}

/** Read and parse an AgentChat request without trusting Content-Length. */
export async function readAgentChatRequestBody(req: Request): Promise<JsonObject | null> {
  const declared = Number.parseInt(req.headers.get("content-length") ?? "", 10);
  if (Number.isFinite(declared) && declared > AGENT_CHAT_MAX_REQUEST_BYTES) {
    throw new AgentChatRequestBodyTooLargeError();
  }
  if (!req.body) return null;

  const reader = req.body.getReader();
  const chunks: Uint8Array[] = [];
  let totalBytes = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      totalBytes += value.byteLength;
      if (totalBytes > AGENT_CHAT_MAX_REQUEST_BYTES) {
        await reader.cancel().catch(() => undefined);
        throw new AgentChatRequestBodyTooLargeError();
      }
      chunks.push(value);
    }
  } finally {
    reader.releaseLock();
  }

  const bytes = new Uint8Array(totalBytes);
  let offset = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, offset);
    offset += chunk.byteLength;
  }
  try {
    return asObject(JSON.parse(new TextDecoder().decode(bytes)));
  } catch {
    return null;
  }
}

export type AgentChatTurnRequestParseResult =
  | { ok: true; request: AgentChatTurnRequest }
  | { ok: false; status: 400; code: string; message: string };

function parseNote(value: JsonValue): AgentChatNote | null {
  const note = asObject(value);
  const text = isStringValue(note?.text) ? note.text : "";
  if (!text) return null;
  return {
    at: isStringValue(note?.at) ? note.at : "",
    actor: isStringValue(note?.actor) ? note.actor : "operator",
    text,
  };
}

function parseNotes(value: JsonObject["notes"]): AgentChatNote[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => {
    const note = parseNote(item);
    return note ? [note] : [];
  });
}

function parseSkillSelectionMode(value: JsonValue | undefined): AgentChatSkillSelectionMode | null {
  if (value === undefined) return "recommend";
  if (!isStringValue(value)) return null;
  const normalized = value.trim().toLowerCase();
  return normalized === "off" || normalized === "recommend" || normalized === "auto_load"
    ? normalized
    : null;
}

export function parseAgentChatTurnRequest(body: JsonObject): AgentChatTurnRequestParseResult {
  const taskId = isStringValue(body.taskId) ? body.taskId : "";
  const persona = isStringValue(body.persona) ? body.persona : "";
  const companyId = isStringValue(body.companyId) ? body.companyId.trim() : "";
  if (!taskId || !persona || !companyId) {
    return {
      ok: false,
      status: 400,
      code: "agent_chat_identity_required",
      message: "companyId, taskId, and persona required",
    };
  }

  const notes = parseNotes(body.notes);
  if (notes.length > AGENT_CHAT_MAX_NOTES) {
    return {
      ok: false,
      status: 400,
      code: "agent_chat_notes_limit",
      message: `notes array exceeds maximum length (${AGENT_CHAT_MAX_NOTES})`,
    };
  }
  if (notes.some((note) => note.text.length > AGENT_CHAT_MAX_NOTE_TEXT_CHARS)) {
    return {
      ok: false,
      status: 400,
      code: "agent_chat_note_too_large",
      message: `each note text must be a string no longer than ${AGENT_CHAT_MAX_NOTE_TEXT_CHARS} characters`,
    };
  }

  const rawSkillSelectionMode = body.skill_selection_mode ?? body.skillSelectionMode;
  const skillSelectionMode = parseSkillSelectionMode(rawSkillSelectionMode);
  if (!skillSelectionMode) {
    return {
      ok: false,
      status: 400,
      code: "agent_chat_skill_selection_mode_invalid",
      message: "skillSelectionMode must be off, recommend, or auto_load",
    };
  }

  const rawBinding = body.host_model_binding ?? body.hostModelBinding;
  const hostModelBinding = rawBinding === undefined ? undefined : parseHostModelBinding(rawBinding);
  if (rawBinding !== undefined && !hostModelBinding) {
    return {
      ok: false,
      status: 400,
      code: "host_model_binding_invalid",
      message: "host_model_binding_invalid",
    };
  }

  return {
    ok: true,
    request: {
      taskId,
      persona,
      companyId,
      title: isStringValue(body.title) ? body.title : undefined,
      role: isStringValue(body.role) ? body.role : undefined,
      notes,
      skillSelectionMode,
      hostModelBinding: hostModelBinding ?? undefined,
      forceWorkerDispatch: serverForceWorkerDispatch(body.forceWorkerDispatch === true),
      idempotencyKey: isStringValue(body.idempotency_key) ? body.idempotency_key : undefined,
    },
  };
}
