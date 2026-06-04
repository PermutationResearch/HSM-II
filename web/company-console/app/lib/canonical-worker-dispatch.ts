/**
 * Canonical worker entry: POST harness `/run` (driver=company), then internal execute-worker.
 * Direct execute-worker is fallback only — same run_id and meta contract.
 */
import {
  companyHarnessHealthy,
  runExtractedCompanyHarnessTurn,
  type ExtractedHarnessTurnResult,
} from "@/app/lib/agent-chat-company-harness";
import { normalizeFallbackReason, type FallbackReason } from "@/app/lib/fallback-reason";
import type { TurnPlanV1 } from "@/app/lib/turn-plan";
import { withFallback } from "@/app/lib/turn-plan";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/$/, "");

export type CanonicalWorkerStart = {
  plan: TurnPlanV1;
  harness?: ExtractedHarnessTurnResult;
  /** true when /run accepted and finished (success or harness-reported failure). */
  harnessCompleted: boolean;
  /** Internal fallback: execute-worker POST succeeded. */
  directExecuteStarted: boolean;
  error?: string;
  errorCode?: "executor_unavailable" | "harness_failed" | "execute_failed";
};

export async function executorReachable(): Promise<boolean> {
  const url = (process.env.HSM_EXECUTOR_URL ?? "http://127.0.0.1:3849").replace(/\/$/, "");
  if (process.env.HSM_EXECUTOR === "0") return false;
  try {
    const res = await fetch(`${url}/health`, { signal: AbortSignal.timeout(2500) });
    return res.ok;
  } catch {
    return false;
  }
}

export function canonicalRunPreferred(): boolean {
  return process.env.HSM_CANONICAL_WORKER_RUN !== "0";
}

/**
 * Run canonical `/run` when configured; returns harness result or signals fallback.
 */
export async function runCanonicalWorker(params: {
  plan: TurnPlanV1;
  taskId: string;
  companyId: string;
  prompt: string;
  skillSlug: string;
  runId?: string | null;
  workerLane?: "worker_lite" | "worker_full";
  maxWaitMs: number;
}): Promise<CanonicalWorkerStart> {
  let plan = params.plan;
  const backend = plan.worker_backend ?? "rlm_repl";

  if (plan.lane === "chat" || !backend) {
    return { plan, harnessCompleted: false, directExecuteStarted: false };
  }

  const execOk = await executorReachable();
  if (!execOk && backend === "rlm_repl") {
    return {
      plan,
      harnessCompleted: false,
      directExecuteStarted: false,
      error:
        "Executor unavailable (HSM_EXECUTOR_URL). Start company-os-up with HSM_EXECUTOR=1 or set HSM_EXECUTE_WORKER_BACKEND=native_hermes.",
      errorCode: "executor_unavailable",
    };
  }

  if (!canonicalRunPreferred()) {
    plan = withFallback(plan, "canonical_run_disabled");
    return { plan, harnessCompleted: false, directExecuteStarted: false };
  }

  const harnessUp = await companyHarnessHealthy();
  if (!harnessUp) {
    plan = withFallback(plan, "harness_unhealthy");
    return { plan, harnessCompleted: false, directExecuteStarted: false };
  }

  const harness = await runExtractedCompanyHarnessTurn({
    taskId: params.taskId,
    companyId: params.companyId,
    prompt: params.prompt,
    skillSlug: params.skillSlug,
    backend,
    workerLane: params.workerLane,
    runId: params.runId,
    maxWaitMs: params.maxWaitMs,
  });

  if (harness.error && !harness.events.length) {
    plan = withFallback(plan, normalizeFallbackReason(harness.error ?? "harness_error"));
    return {
      plan,
      harness,
      harnessCompleted: false,
      directExecuteStarted: false,
      error: harness.error,
      errorCode: "harness_failed",
    };
  }

  return {
    plan: { ...plan, harness_mode: "canonical_run" },
    harness,
    harnessCompleted: true,
    directExecuteStarted: false,
  };
}

export async function patchRunTurnPlan(
  companyId: string,
  runId: string,
  plan: TurnPlanV1,
  extraMeta?: Record<string, unknown>,
): Promise<void> {
  await fetch(
    `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}`,
    {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        meta: {
          turn_plan: plan,
          ...extraMeta,
        },
      }),
    },
  ).catch(() => undefined);
}
