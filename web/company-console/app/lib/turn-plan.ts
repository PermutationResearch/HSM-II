/**
 * Company OS agent-chat — canonical per-turn control plane (v1).
 * Produced before any model/worker call; logged on every turn for replay and ops.
 */
import type { FallbackReason } from "@/app/lib/fallback-reason";

export const TURN_PLAN_SCHEMA_VERSION = "1" as const;

export type TurnLane = "chat" | "worker_lite" | "worker_full";
export type OperatorIntent = "ask" | "inspect" | "execute";
export type HarnessMode = "canonical_run" | "direct_execute_fallback" | "none";
export type WorkerBackendPlan = "rlm_repl" | "native_hermes";
export type StreamMode = "conversational" | "worker";
export type WorkMode =
  | "research_brief"
  | "repo_diagnosis"
  | "decision_memo"
  | "document_extract"
  | "task_plan"
  | "direct_answer";

export type ContextBudget = {
  maxContextChars: number;
  maxToolCalls: number;
  maxEvidenceItems: number;
  requireEvidenceArtifact: boolean;
};

export type TurnPlanGateResult =
  | { ran: false }
  | { ran: true; ship: string; blocked: boolean; confidence?: number };

export type TurnPlanV1 = {
  schema_version: typeof TURN_PLAN_SCHEMA_VERSION;
  lane: TurnLane;
  reason: string;
  operator_intent: OperatorIntent;
  provider: string;
  model: string;
  worker_backend: WorkerBackendPlan | null;
  harness_mode: HarnessMode;
  gate_result: TurnPlanGateResult;
  intel_sources: string[];
  stream_mode: StreamMode;
  work_mode: WorkMode;
  context_budget: ContextBudget;
  artifact_schema: Record<string, unknown>;
  cheap_grader: Record<string, unknown>;
  promotion_gate: Record<string, unknown>;
  run_id: string | null;
  route_debug: string;
  fallback_reason?: FallbackReason;
};

/** Map TurnPlan lane → execute-worker mechanical envelope. */
export function turnPlanWorkerLane(plan: TurnPlanV1): "worker_lite" | "worker_full" {
  return plan.lane === "worker_full" ? "worker_full" : "worker_lite";
}

export type TurnSignals = {
  chitchat: boolean;
  capabilityOnly: boolean;
  execution: boolean;
  quickTool: boolean;
  actionable: boolean;
  repoOrTech: boolean;
  coding: boolean;
};

export type PlanTurnParams = {
  signals: TurnSignals;
  hasChatBackend: boolean;
  forceWorkerDispatch?: boolean;
  provider: string;
  model: string;
  workerBackend: WorkerBackendPlan | null;
  workMode: WorkMode;
  contextBudget: ContextBudget;
  artifactSchema: Record<string, unknown>;
  cheapGrader: Record<string, unknown>;
  promotionGate: Record<string, unknown>;
  runId?: string | null;
  intelSources?: string[];
  harnessCanonicalPreferred: boolean;
};

function mapIntent(lane: TurnLane, signals: TurnSignals): OperatorIntent {
  if (lane === "chat") return "ask";
  if (lane === "worker_full") return "execute";
  if (signals.execution || signals.quickTool) return "execute";
  if (signals.repoOrTech) return "inspect";
  return "inspect";
}

/** Conservative lane selection from precomputed signals (no model calls). */
export function planOperatorTurn(params: PlanTurnParams): TurnPlanV1 {
  const { signals: s } = params;

  let lane: TurnLane = "chat";
  let reason = "conversational_chat";

  if (process.env.HSM_FORCE_OPERATOR_WORKER_DISPATCH === "1" || params.forceWorkerDispatch) {
    lane = "worker_full";
    reason = params.forceWorkerDispatch ? "request_force_worker_dispatch" : "forced_worker_dispatch";
  } else if (s.execution || (s.quickTool && s.coding)) {
    lane = "worker_full";
    reason = s.quickTool ? "quick_tool_execution" : "execution_or_coding_intent";
  } else if (s.actionable && s.coding) {
    lane = "worker_full";
    reason = "actionable_coding_work";
  } else if (s.repoOrTech || s.actionable) {
    lane = "worker_lite";
    reason = s.repoOrTech ? "repo_or_system_inspect" : "actionable_ambiguous";
  } else if (
    process.env.HSM_OPERATOR_CHAT_WORKER_FIRST === "1" &&
    params.hasChatBackend &&
    params.provider === "ollama" &&
    !s.chitchat
  ) {
    lane = "worker_lite";
    reason = "ollama_no_chat_tools_conservative";
  } else if (process.env.HSM_OPERATOR_CHAT_WORKER_FIRST === "1" && s.actionable && !s.chitchat) {
    lane = "worker_lite";
    reason = "worker_first_actionable";
  } else if (!params.hasChatBackend && s.actionable) {
    lane = "worker_lite";
    reason = "no_chat_backend_actionable";
  } else if (s.capabilityOnly && s.chitchat) {
    lane = "chat";
    reason = "short_capability_or_chitchat";
  } else if (s.chitchat) {
    lane = "chat";
    reason = "pure_chitchat";
  } else if (!s.chitchat) {
    lane = "worker_lite";
    reason = "non_trivial_default_worker_lite";
  }

  const onWorker = lane !== "chat";

  return {
    schema_version: TURN_PLAN_SCHEMA_VERSION,
    lane,
    reason,
    operator_intent: mapIntent(lane, s),
    provider: params.provider,
    model: params.model,
    worker_backend: onWorker ? params.workerBackend : null,
    harness_mode: onWorker
      ? params.harnessCanonicalPreferred
        ? "canonical_run"
        : "direct_execute_fallback"
      : "none",
    gate_result: { ran: false },
    intel_sources: params.intelSources ?? [],
    stream_mode: onWorker ? "worker" : "conversational",
    work_mode: params.workMode,
    context_budget: params.contextBudget,
    artifact_schema: params.artifactSchema,
    cheap_grader: params.cheapGrader,
    promotion_gate: params.promotionGate,
    run_id: params.runId ?? null,
    route_debug: `${lane}:${reason}`,
  };
}

export function turnPlanToLegacyRoute(plan: TurnPlanV1): {
  routeWorker: boolean;
  executionIntent: boolean;
  codingIntent: boolean;
  quickToolIntent: boolean;
  reason: string;
} {
  const routeWorker = plan.lane !== "chat";
  return {
    routeWorker,
    executionIntent: plan.lane === "worker_full" || plan.operator_intent === "execute",
    codingIntent: plan.lane === "worker_full",
    quickToolIntent: plan.reason.includes("quick_tool"),
    reason: plan.reason,
  };
}

export function operatorFacingPhase(plan: TurnPlanV1): string {
  if (plan.lane === "chat") return "routed";
  if (plan.intel_sources.length > 0) return "gathering_context";
  return "running_worker";
}

export function attachGateResult(plan: TurnPlanV1, gate: TurnPlanGateResult): TurnPlanV1 {
  return { ...plan, gate_result: gate };
}

export function attachRunId(plan: TurnPlanV1, runId: string | null): TurnPlanV1 {
  return { ...plan, run_id: runId };
}

export function withFallback(plan: TurnPlanV1, reason: FallbackReason): TurnPlanV1 {
  return {
    ...plan,
    harness_mode: "direct_execute_fallback",
    fallback_reason: reason,
  };
}
