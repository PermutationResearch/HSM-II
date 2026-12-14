import type { HostModelBinding } from "@/app/lib/host-model-binding";
import type { JsonValue } from "@/app/lib/json-value";
import type { PowerModeState } from "@/app/lib/power-mode";

/** A missing receipt after this window cannot establish that the turn was never admitted. */
export const EXPLICIT_TTL_MS = 10 * 60_000;

export type AgentChatNote = {
  at: string;
  actor: string;
  text: string;
};

/** Operator-selected Company Skill behavior for one AgentChat turn. */
export type AgentChatSkillSelectionMode = "off" | "recommend" | "auto_load";

export type AgentChatTurnRequest = {
  taskId: string;
  persona: string;
  companyId: string;
  title?: string;
  role?: string;
  notes: AgentChatNote[];
  /** Advisory by default; auto-load adds one verified skill's guidance for this turn only. */
  skillSelectionMode?: AgentChatSkillSelectionMode;
  forceWorkerDispatch?: boolean;
  /** Immutable host authority supplied by the attended host or Company fallback. */
  hostModelBinding?: HostModelBinding;
  cookieHeader?: string | null;
  powerMode?: PowerModeState | null;
  /** Server-only cancellation signal owned by the incoming request. */
  signal?: AbortSignal;
  /** Client replay key (body `idempotency_key`); see agent-chat-turn-idempotency.ts. */
  idempotencyKey?: string;
};

export type AgentChatTurnEventType =
  | "phase"
  | "runtime"
  | "runtime_raw"
  | "stream_event"
  | "operator_event"
  | "turn_plan"
  | "final_answer"
  | "notebook_sources"
  | "usage"
  | "error"
  | "done";

export type AgentChatTurnEventValue = JsonValue | undefined;

/**
 * Stable event envelope shared by the streaming and JSON adapters. Individual
 * phases carry domain-specific JSON fields, while `type` remains exhaustive.
 */
export type AgentChatTurnEvent = {
  type: AgentChatTurnEventType;
  [field: string]: AgentChatTurnEventValue;
};

export type AgentChatDoneEvent = AgentChatTurnEvent & {
  type: "done";
  ok: boolean;
  outcome: string;
  reply: string;
  at: string;
};

export type AgentChatErrorEvent = AgentChatTurnEvent & {
  type: "error";
  message: string;
  code?: string;
  http_status?: number;
};

export type AgentChatTurnResult =
  | { state: "done"; event: AgentChatDoneEvent }
  | { state: "error"; event: AgentChatErrorEvent }
  | { state: "incomplete" };

export type AgentChatTurnEventWriter = (event: AgentChatTurnEvent) => Promise<void>;
