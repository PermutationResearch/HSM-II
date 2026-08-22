/**
 * Unified operator NDJSON grammar (`operator_stream_v1`).
 * Stream `write()` payloads and harness CompletionEvents map into this shape.
 */
import type { TurnPlanV1 } from "@/app/lib/turn-plan";
import type { JsonObject } from "@/app/lib/json-value";

export const OPERATOR_STREAM_GRAMMAR = "operator_stream_v1" as const;

export type OperatorStreamEventV1 = {
  grammar: typeof OPERATOR_STREAM_GRAMMAR;
  event_type: string;
  phase?: string;
  ts_ms: number;
  tool_name?: string;
  success?: boolean;
  message?: string;
  harness_state?: string;
  payload?: JsonObject;
};

export function mapCompletionToOperatorEvent(ev: {
  event_type?: string;
  tool_name?: string;
  success?: boolean;
  message?: string;
  harness_state?: string;
  ts_ms?: number;
}): OperatorStreamEventV1 {
  const et = (ev.event_type ?? "harness_event").toLowerCase();
  let phase = "running_worker";
  if (et === "tool_start" || et === "tool_complete" || et === "tool_completion" || et === "tool_error" || et === "tool_end") {
    phase = "using_tools";
  }
  if (et === "background_completion") phase = "finalizing";
  if (et.includes("state")) phase = "running_worker";
  return {
    grammar: OPERATOR_STREAM_GRAMMAR,
    event_type: et,
    phase,
    ts_ms: ev.ts_ms ?? Date.now(),
    tool_name: ev.tool_name,
    success: ev.success,
    message: ev.message,
    harness_state: ev.harness_state,
  };
}

/** NDJSON line for stream consumers. */
export function operatorEventLine(ev: OperatorStreamEventV1): string {
  return JSON.stringify({ type: "operator_event", ...ev });
}

export function turnPlanStreamPayload(plan: TurnPlanV1) {
  const payload = {
    type: "turn_plan",
    grammar: OPERATOR_STREAM_GRAMMAR,
    plan,
    operator_intent: plan.operator_intent,
    operator_phase: plan.lane === "chat" ? "routed" : plan.intel_sources.length ? "gathering_context" : "running_worker",
    route_debug: plan.route_debug,
  };
  if (process.env.HSM_OPERATOR_CHAT_DEBUG_PLAN === "1") {
    return { ...payload, debug_route: plan.route_debug };
  }
  return payload;
}

export function turnUpgradedPayload(from: TurnPlanV1, toLane: TurnPlanV1["lane"], reason: string) {
  return {
    type: "operator_event",
    grammar: OPERATOR_STREAM_GRAMMAR,
    event_type: "turn_upgraded",
    phase: "routed",
    message: reason,
    payload: { from_lane: from.lane, to_lane: toLane, reason },
  };
}
