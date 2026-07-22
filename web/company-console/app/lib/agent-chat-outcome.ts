export type AgentChatOutcome =
  | "final_answer"
  | "verified_worker_completion"
  | "worker_handoff_pending"
  | "worker_rejected_unverified";

type WorkerDispatchOutcomeInput =
  | {
      ok: true;
      status?: string;
      executionVerified?: boolean;
      finalized?: boolean;
    }
  | {
      ok: false;
    };

export type WorkerLoopState = "running" | "waiting_elicitation" | "completed";

export function workerLoopStateForStatus(status?: string): WorkerLoopState {
  if (status === "running") return "running";
  if (status === "waiting") return "waiting_elicitation";
  return "completed";
}

export function classifyAgentChatOutcome(result: WorkerDispatchOutcomeInput): AgentChatOutcome {
  if (!result.ok) return "worker_rejected_unverified";
  if (result.status === "waiting") return "worker_handoff_pending";
  if (result.finalized === true && result.executionVerified === true) {
    return "verified_worker_completion";
  }
  if (result.finalized === false || result.status === "running") {
    return "worker_handoff_pending";
  }
  return "worker_rejected_unverified";
}
