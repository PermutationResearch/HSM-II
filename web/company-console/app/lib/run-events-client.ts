/**
 * Append to `run_execution_events` (Postgres) — unified trace beyond meta.turn_plan.
 */
import type { FallbackReason } from "@/app/lib/fallback-reason";
import type { TurnLane, TurnPlanV1 } from "@/app/lib/turn-plan";
import { isJsonValue, type JsonObject } from "@/app/lib/json-value";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/$/, "");

export type RunEventAppend = {
  event_type: string;
  phase?: string;
  lane?: TurnLane;
  backend?: string;
  model?: string;
  tool_name?: string;
  duration_ms?: number;
  error_code?: string;
  fallback_reason?: FallbackReason;
  payload?: JsonObject;
};

export async function appendRunExecutionEvent(
  companyId: string,
  runId: string,
  body: RunEventAppend,
): Promise<void> {
  if (!runId || !companyId) return;
  try {
    await fetch(
      `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}/execution-events`,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      },
    );
  } catch {
    // best-effort trace
  }
}

export async function logTurnPlanCommitted(companyId: string, plan: TurnPlanV1): Promise<void> {
  if (!plan.run_id) return;
  await appendRunExecutionEvent(companyId, plan.run_id, {
    event_type: "turn_plan",
    phase: "routed",
    lane: plan.lane,
    backend: plan.worker_backend ?? undefined,
    model: plan.model,
    payload: { plan: isJsonValue(plan) ? plan : null, grammar: "operator_stream_v1" },
  });
}

export async function logOperatorStreamEvent(
  companyId: string,
  runId: string,
  event: {
    event: string;
    phase?: string;
    lane?: TurnLane;
    backend?: string;
    model?: string;
    tool_name?: string;
    duration_ms?: number;
    error_code?: string;
    fallback_reason?: FallbackReason;
    payload?: JsonObject;
  },
): Promise<void> {
  await appendRunExecutionEvent(companyId, runId, {
    event_type: "operator_event",
    phase: event.phase,
    lane: event.lane,
    backend: event.backend,
    model: event.model,
    tool_name: event.tool_name,
    duration_ms: event.duration_ms,
    error_code: event.error_code,
    fallback_reason: event.fallback_reason,
    payload: { grammar: "operator_stream_v1", event: event.event, ...event.payload },
  });
}
