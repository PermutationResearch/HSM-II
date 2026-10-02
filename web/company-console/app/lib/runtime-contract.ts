export type RunStatus = "running" | "waiting" | "success" | "error" | "cancelled";

import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonObject, JsonValue } from "@/app/lib/json-value";

/** Which execution adapter ran the turn (orthogonal to lifecycle phase). */
export type ExecutionBackend =
  | "hsm_native_worker"
  | "rlm_repl"
  | "smol_code"
  | "ax"
  | "chat"
  | "unknown";

/** Lifecycle phase for agent-run execution telemetry. */
export type ExecutionPhase = "pending" | "running" | "done";

/**
 * Legacy wire token on `agent_runs.meta.execution_mode`.
 * Prefer `RunExecution` + `formatRunExecutionMeta` for new code.
 */
export type ExecutionMode =
  | "pending"
  | "worker"
  | "llm_simulated"
  | "smol_code"
  | "ax_gate";

export const EXECUTION_MODES = [
  "pending",
  "worker",
  "llm_simulated",
  "smol_code",
  "ax_gate",
] as const satisfies readonly ExecutionMode[];

export type RunExecution = {
  backend: ExecutionBackend;
  phase: ExecutionPhase;
  mode: ExecutionMode;
};
export type RunLoopState =
  | "running"
  | "waiting_tool"
  | "waiting_elicitation"
  | "waiting_approval"
  | "checkpointed"
  | "resuming"
  | "paused_auth"
  | "paused_approval"
  | "resumed"
  | "completed"
  | "cancelled";

export type CheckpointKind = "approval" | "auth";

export type PendingApprovalCheckpoint = {
  tool_name?: string;
  call_id?: string | null;
  message?: string;
  approval_key?: string | null;
  execution_id?: string | null;
  kind?: CheckpointKind;
  ts_ms?: number;
};

export type PendingElicitationCheckpoint = {
  tool_name?: string;
  call_id?: string | null;
  message?: string;
  resume_token?: string | null;
  interaction?: JsonObject | null;
  ts_ms?: number;
};

export type AgentRunMeta = {
  execution_mode?: ExecutionMode | string;
  execution_backend?: ExecutionBackend | string;
  execution_phase?: ExecutionPhase | string;
  loop_state?: RunLoopState | string;
  needs_human?: boolean;
  pending_approval_checkpoint?: PendingApprovalCheckpoint | null;
  pending_elicitation_checkpoint?: PendingElicitationCheckpoint | null;
  pending_interactions?: Array<{
    kind?: "approval" | "elicitation";
    resume_token?: string;
    tool_name?: string;
    call_id?: string | null;
    message?: string;
    interaction?: JsonObject | null;
    ts_ms?: number;
  }>;
  todo_queue?: Array<{
    id?: string;
    content?: string;
    status?: "pending" | "in_progress" | "completed" | "cancelled" | string;
    updated_at?: string;
  }>;
  subagent_tasks?: Array<{
    id?: string;
    description?: string;
    subagent_type?: string;
    model?: string;
    status?: "running" | "completed" | "failed" | string;
    updated_at?: string;
  }>;
  bridge_proxy?: {
    mode?: "local" | "proxy" | string;
    status?: "idle" | "active" | "error" | string;
    last_tool?: string | null;
    last_mcp_server?: string | null;
    last_mcp_tool?: string | null;
    last_error?: string | null;
    call_count?: number;
    updated_at?: string;
  } | null;
  [k: string]: JsonValue | undefined;
};

export type AgentRunRecord = {
  id?: string;
  status?: string;
  summary?: string | null;
  task_id?: string | null;
  /** Agent-run index timestamps used by the cross-run duration map. */
  started_at?: string | number | null;
  finished_at?: string | number | null;
  meta?: AgentRunMeta;
};

export type RunExecutionMeta = {
  execution_mode: ExecutionMode;
  execution_backend: ExecutionBackend;
  execution_phase: ExecutionPhase;
};

export type AgentRunResponse = { run?: AgentRunRecord | null; error?: string };
export type CompanyTasksResponse = { tasks?: unknown[]; error?: string };
export type AgentChatReplyResponse = {
  ok?: boolean;
  reply?: string;
  at?: string;
  context_notes?: unknown;
  error?: string;
  run_id?: string;
  skill?: string;
};
export type ResumeRunResponse = {
  ok?: boolean;
  error?: string;
  run_id?: string;
  status?: string;
  execution_mode?: string;
};

export const ALLOWED_LOOP_TRANSITIONS = {
  running: [
    "waiting_tool",
    "waiting_elicitation",
    "waiting_approval",
    "paused_auth",
    "paused_approval",
    "checkpointed",
    "completed",
    "cancelled",
  ],
  waiting_tool: ["running", "checkpointed", "resuming", "resumed", "cancelled"],
  waiting_elicitation: ["checkpointed", "resuming", "resumed", "cancelled"],
  waiting_approval: ["checkpointed", "resuming", "resumed", "cancelled"],
  checkpointed: ["resuming", "resumed", "running", "cancelled"],
  resuming: ["running", "resumed", "completed", "cancelled"],
  paused_auth: ["resumed", "cancelled"],
  paused_approval: ["resumed", "cancelled"],
  resumed: ["running", "completed", "cancelled"],
  completed: [],
  cancelled: [],
} satisfies Record<RunLoopState, RunLoopState[]>;

export function canTransitionRunLoopState(from: RunLoopState, to: RunLoopState): boolean {
  const allowed: readonly RunLoopState[] = ALLOWED_LOOP_TRANSITIONS[from];
  return allowed.includes(to);
}

export function isExecutionMode<T>(input: T): input is T & ExecutionMode {
  return isStringValue(input) && EXECUTION_MODES.some((mode) => mode === input);
}

export function parseExecutionMode<T>(input: T): ExecutionMode {
  const v = isStringValue(input) ? input.trim() : "";
  if (isExecutionMode(v)) return v;
  return "pending";
}

export function parseExecutionBackend<T>(input: T): ExecutionBackend {
  const v = isStringValue(input) ? input.trim().toLowerCase() : "";
  if (v === "rlm" || v === "rlm_repl") return "rlm_repl";
  if (
    v === "hsm_native_worker" ||
    v === "native_hermes" ||
    v === "hermes" ||
    v === "thin_react" ||
    v === "native"
  ) {
    return "hsm_native_worker";
  }
  if (v === "smol_code" || v === "ax" || v === "chat") return v;
  return "unknown";
}

export function parseExecutionPhase<T>(input: T): ExecutionPhase {
  const v = isStringValue(input) ? input.trim().toLowerCase() : "";
  if (v === "pending" || v === "running" || v === "done") return v;
  return "running";
}

export function backendPhaseFromMode(
  mode: ExecutionMode,
  runStatus?: RunStatus,
): Pick<RunExecution, "backend" | "phase"> {
  switch (mode) {
    case "pending":
      return { backend: "unknown", phase: "pending" };
    case "worker":
      return {
        backend: "hsm_native_worker",
        phase:
          runStatus === "success" ||
          runStatus === "error" ||
          runStatus === "cancelled" ||
          runStatus === "waiting"
            ? "done"
            : "running",
      };
    case "llm_simulated":
      return { backend: "chat", phase: "done" };
    case "smol_code":
      return {
        backend: "smol_code",
        phase:
          runStatus === "success" ||
          runStatus === "error" ||
          runStatus === "cancelled" ||
          runStatus === "waiting"
            ? "done"
            : "running",
      };
    case "ax_gate":
      return { backend: "ax", phase: "done" };
    default:
      return { backend: "unknown", phase: "pending" };
  }
}

export function wireExecutionMode(backend: ExecutionBackend, phase: ExecutionPhase): ExecutionMode {
  if (phase === "pending") return "pending";
  switch (backend) {
    case "hsm_native_worker":
    case "rlm_repl":
      return "worker";
    case "smol_code":
      return "smol_code";
    case "ax":
      return "ax_gate";
    case "chat":
      return "llm_simulated";
    default:
      return "pending";
  }
}

export function runExecutionFromParts(
  backend: ExecutionBackend,
  phase: ExecutionPhase,
): RunExecution {
  return { backend, phase, mode: wireExecutionMode(backend, phase) };
}

export function parseRunExecution(
  meta: JsonObject | null | undefined,
  runStatus?: RunStatus,
): RunExecution {
  const m = meta ?? {};
  if (m.execution_backend != null || m.execution_phase != null) {
    const backend = parseExecutionBackend(m.execution_backend);
    const phase =
      runStatus === "waiting" ||
      runStatus === "success" ||
      runStatus === "error" ||
      runStatus === "cancelled"
        ? "done"
        : parseExecutionPhase(m.execution_phase);
    return runExecutionFromParts(backend, phase);
  }
  const mode = parseExecutionMode(m.execution_mode);
  const { backend, phase } = backendPhaseFromMode(mode, runStatus);
  return { backend, phase, mode };
}

export function formatRunExecutionMeta(
  exec: RunExecution,
): RunExecutionMeta {
  return {
    execution_mode: exec.mode,
    execution_backend: exec.backend,
    execution_phase: exec.phase,
  };
}

export function formatRunExecutionLabel(exec: RunExecution): string {
  if (exec.phase === "pending" && exec.backend === "unknown") return "pending";
  return `${exec.backend} · ${exec.phase}`;
}

export function parseRunStatus<T>(input: T): RunStatus {
  const v: string = isStringValue(input) ? input : "";
  if (
    v === "running" ||
    v === "waiting" ||
    v === "success" ||
    v === "error" ||
    v === "cancelled"
  ) {
    return v;
  }
  return "running";
}

export function parseRunLoopState<T>(input: T): RunLoopState | null {
  const v: string = isStringValue(input) ? input : "";
  if (
    v === "running" ||
    v === "waiting_tool" ||
    v === "waiting_elicitation" ||
    v === "waiting_approval" ||
    v === "checkpointed" ||
    v === "resuming" ||
    v === "paused_auth" ||
    v === "paused_approval" ||
    v === "resumed" ||
    v === "completed" ||
    v === "cancelled"
  ) {
    return v;
  }
  return null;
}

export function asObject<T>(input: T): JsonObject | null {
  return isRecordValue(input) ? input : null;
}

export function asArray<T>(input: T): unknown[] {
  return Array.isArray(input) ? input : [];
}
